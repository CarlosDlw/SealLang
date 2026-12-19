//! Type lowering.

use seal_ast::{GenericArg as AstGenericArg, PathSegment, TypeId, TypeKind};
use seal_def::DefId;
use seal_error_codes as codes;
use seal_hash::FxHashSet;
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{Abi, FnSigDef, ParamTyId, RawPtrKind, TraitRef, TyCtxt, TyId, TyKind};

use super::Lowering;
use crate::primitives::primitive_kind;

impl Lowering<'_> {
    /// Lowers a type annotation into the shared type context.
    ///
    /// Every occurrence of the same type returns the same [`TyId`], so the
    /// checker can compare types by identity. Explicit type arguments are
    /// resolved here; an omitted argument list on a generic type is an arity
    /// error because an annotation has nothing to infer from.
    pub(super) fn lower_type(&mut self, ty: TypeId) -> TyId {
        self.lower_type_inner(ty, false, false)
    }

    /// Resolves one written region in the current item scope.
    ///
    /// `'_` and `'static` are fixed meanings; every other name must be a region
    /// parameter of the item or of an enclosing impl or trait. An undeclared name
    /// is reported here and becomes erased, so one typo does not cascade into
    /// every later comparison.
    pub(super) fn lower_region(&mut self, region: Option<seal_ast::Region>) -> seal_ty::RegionKind {
        let Some(region) = region else {
            return seal_ty::RegionKind::Erased;
        };
        if self.ptr_regions.contains(&(region.name, region.ctx)) {
            return seal_ty::RegionKind::Erased;
        }
        match self.interner.resolve(region.name) {
            "_" => self.hir.ty_ctxt().fresh_region(),
            "static" => seal_ty::RegionKind::Static,
            name => match self.region_scope_param(region.name, region.ctx) {
                Some(param) => seal_ty::RegionKind::Param(param),
                None => {
                    self.error(
                        codes::E3144,
                        region.span,
                        format!("the region `'{name}` is not declared"),
                    )
                    .help(format!(
                        "declare it in the parameter list, such as `<'{name}>`, or write `'static`"
                    ))
                    .emit();
                    seal_ty::RegionKind::Erased
                }
            },
        }
    }

    /// Lowers a type, choosing the diagnostic for an unknown parameter name.
    ///
    /// Bound arguments use `E2054` because an unknown name there is most often a
    /// missing type parameter; ordinary annotations keep `E2002`.
    ///
    /// `opaque_allowed` is set only where naming the type does not lay it out:
    /// the pointee of a raw pointer, which Seal never reads, and a generic type
    /// argument, whose layout the instantiation decides. Every other position
    /// still reports `E3087` for an opaque type and `E3089` for a C function
    /// signature.
    pub(super) fn lower_type_inner(
        &mut self,
        ty: TypeId,
        unknown_parameter: bool,
        opaque_allowed: bool,
    ) -> TyId {
        match self.ast.ty(ty).kind.clone() {
            TypeKind::Primitive(primitive) => {
                let c_abi = self.hir.ty_ctxt().c_abi();
                self.hir
                    .ty_ctxt_mut()
                    .intern(primitive_kind(primitive, c_abi))
            }
            TypeKind::Pointer {
                region,
                pointee,
                mutable,
            } => {
                let region = self.lower_region(region);
                let pointee = self.lower_type_inner(pointee, unknown_parameter, false);
                let kind = if mutable {
                    seal_ty::RefKind::Exclusive
                } else {
                    seal_ty::RefKind::Shared
                };
                self.hir.ty_ctxt().ref_ty_with_region(kind, region, pointee)
            }
            TypeKind::RawPointer { pointee, mutable } => {
                let pointee = self.lower_type_inner(pointee, unknown_parameter, true);
                let kind = if mutable {
                    RawPtrKind::Mut
                } else {
                    RawPtrKind::Const
                };
                self.hir.ty_ctxt().raw_ptr_ty_with(kind, pointee)
            }
            TypeKind::Array {
                element,
                length,
                length_span,
            } => {
                let span = self.ast.ty(element).span;
                let element = self.lower_type_inner(element, unknown_parameter, false);
                self.require_sized(element, span, "an array element");
                let length = self.lower_array_length(length, span);
                let _ = length_span;
                self.hir.ty_ctxt().array_ty_with(element, length)
            }
            TypeKind::QualifiedPath {
                self_ty,
                trait_path,
                assoc,
                assoc_span,
                args,
            } => {
                let span = self.ast.ty(ty).span;
                let base = self.lower_type_inner(self_ty, unknown_parameter, false);
                let Some(lowered) = self.lower_bound_trait_path(&trait_path, Some(base)) else {
                    return self.hir.ty_ctxt().error_ty();
                };
                let assoc_name = self.interner.resolve(assoc).to_owned();
                let Some(assoc_def) = self.resolve_assoc_type_name(
                    lowered.trait_def,
                    assoc,
                    assoc_span,
                    trait_path.name,
                ) else {
                    return self.hir.ty_ctxt().error_ty();
                };
                if let Some(arguments) = &args {
                    if !arguments.args.is_empty() || !arguments.bindings.is_empty() {
                        self.error(
                            codes::E3123,
                            arguments.span,
                            "a generic associated type is not supported",
                        )
                        .help("remove the argument list; the form is reserved for a later language item")
                        .emit();
                    }
                }
                // A concrete base states its own type, so a missing implementation
                // is a declaration error here rather than a failed proof later: the
                // projection would never have a definition.
                if !self.hir.ty_ctxt().contains_param(base)
                    && !matches!(self.hir.ty_ctxt().kind(base), TyKind::Error)
                    && self
                        .hir
                        .ty_ctxt()
                        .trait_impls_for(lowered.trait_def, base)
                        .is_empty()
                {
                    let trait_name = self
                        .interner
                        .resolve(self.hir.definitions().name(lowered.trait_def))
                        .to_owned();
                    let base_text = self
                        .hir
                        .ty_ctxt()
                        .display_with(base, &self.interner)
                        .to_string();
                    self.error(
                        codes::E3129,
                        span,
                        format!(
                            "cannot resolve the associated type `{assoc_name}` of `{base_text}`"
                        ),
                    )
                    .help(format!(
                        "`{base_text}` does not implement `{trait_name}`; implement it, or name a \
                         type that does"
                    ))
                    .emit();
                    return self.hir.ty_ctxt().error_ty();
                }
                self.hir
                    .ty_ctxt()
                    .projection_ty(assoc_def, base, lowered.args)
            }
            TypeKind::PathMulti {
                root,
                root_span,
                args,
                segments,
            } => {
                self.reject_assoc_bindings(args.as_ref(), "in a type path");
                for segment in &segments {
                    self.reject_assoc_bindings(segment.args.as_ref(), "in a type path");
                }
                let span = self.ast.ty(ty).span;
                let ctx = segments
                    .last()
                    .map_or(seal_symbol::SyntaxContextId::ROOT, |segment| segment.ctx);
                let site = self.resolve_site(ctx);
                if segments.len() == 1 {
                    let segment = &segments[0];
                    let projection = if root == self.self_symbol {
                        Some(self.lower_self_projection(segment, span))
                    } else if let Some(param) = self.generic_scope_param(root, ctx) {
                        Some(self.lower_param_projection(param, segment, span))
                    } else if self.with_resolve_site(site, |this| {
                        this.type_exists(root) && this.module_named(root, root_span, ctx).is_none()
                    }) {
                        Some(self.lower_type_base_projection(
                            root,
                            root_span,
                            args.as_ref(),
                            segment,
                            span,
                        ))
                    } else {
                        None
                    };
                    if let Some(projection) = projection {
                        return projection;
                    }
                }
                enum Resolved {
                    Type(DefId, Option<seal_ast::GenericArgs>, seal_span::Span),
                    Missing,
                }
                let resolved = self.with_resolve_site(site, |this| {
                    let Some((module, Some(last))) =
                        this.resolve_module_path(root, root_span, &segments, ctx)
                    else {
                        return Resolved::Missing;
                    };
                    if let Some((definition, export)) =
                        this.module_item(module, last.name, crate::module::Namespace::Type)
                    {
                        if !this.export_reachable(export, last.name_span) {
                            return Resolved::Missing;
                        }
                        if !this.require_visible(definition, last.name_span) {
                            return Resolved::Missing;
                        }
                        return Resolved::Type(definition, last.args, last.name_span);
                    }
                    let name = this.interner.resolve(last.name);
                    if this
                        .module_item(module, last.name, crate::module::Namespace::Trait)
                        .is_some()
                    {
                        this.error(
                            codes::E2027,
                            span,
                            format!("`{name}` is a trait, not a type"),
                        )
                        .help("name the struct that implements it, or call a method on a value")
                        .emit();
                    } else if this
                        .module_item(module, last.name, crate::module::Namespace::Value)
                        .is_some()
                    {
                        this.error(
                            codes::E2011,
                            span,
                            format!("`{name}` is a value, not a type"),
                        )
                        .help("annotations accept primitive types, references, and struct names")
                        .emit();
                    } else if !this.report_def_site_invisible(last.name, span) {
                        this.error(
                            codes::E2002,
                            span,
                            format!("cannot find type `{name}` in this module"),
                        )
                        .help("declare it with `struct`, or check the path")
                        .emit();
                    }
                    Resolved::Missing
                });
                let Resolved::Type(definition, last_args, name_span) = resolved else {
                    return self.hir.ty_ctxt().error_ty();
                };
                let generic_args = last_args.as_ref().or(args.as_ref());
                self.lower_type_definition(
                    definition,
                    generic_args,
                    name_span,
                    span,
                    opaque_allowed,
                )
            }
            TypeKind::Tuple(elements) => {
                let mut lowered = Vec::with_capacity(elements.len());
                for element in elements {
                    let span = self.ast.ty(element).span;
                    let element = self.lower_type_inner(element, unknown_parameter, false);
                    self.require_sized(element, span, "a tuple element");
                    lowered.push(element);
                }
                self.hir.ty_ctxt().tuple_ty(&lowered)
            }
            TypeKind::Slice { element } => {
                let span = self.ast.ty(element).span;
                let element = self.lower_type_inner(element, unknown_parameter, false);
                self.require_sized(element, span, "a slice element");
                self.hir.ty_ctxt().slice_ty(element)
            }
            TypeKind::FnSig {
                abi,
                abi_span,
                params,
                ret,
                variadic,
                ..
            } => {
                let span = self.ast.ty(ty).span;
                if !opaque_allowed {
                    self.error(
                        codes::E3089,
                        span,
                        "a C function signature must appear behind `*raw`",
                    )
                    .help(
                        "write `*raw extern \"c\" func(...)` for a callable C function pointer, \
                         or name it as a generic type argument",
                    )
                    .emit();
                }
                let abi_name = self.interner.resolve(abi);
                let abi = match Abi::from_name(abi_name) {
                    Some(abi) => abi,
                    None => {
                        self.error(
                            codes::E3080,
                            abi_span,
                            format!("unknown or unavailable ABI `{abi_name}`"),
                        )
                        .help("available conventions are `\"c\"`, `\"cdecl\"`, and `\"system\"`")
                        .emit();
                        Abi::C
                    }
                };
                let params: Vec<TyId> = params
                    .into_iter()
                    .map(|parameter| self.lower_type_inner(parameter, unknown_parameter, false))
                    .collect();
                let ret = match ret {
                    Some(ret) => self.lower_type_inner(ret, unknown_parameter, false),
                    None => self.hir.ty_ctxt().unit_ty(),
                };
                let signature = self.hir.ty_ctxt().fn_sig_ty(FnSigDef {
                    abi,
                    params,
                    ret,
                    variadic,
                });
                // A signature only a query lowered belongs to no source item,
                // so there is nothing for a later phase to validate.
                if self.query_dcx.is_none() {
                    self.hir_mut().insert_fn_sig(crate::FnSigUse {
                        ty: signature,
                        span,
                    });
                }
                signature
            }
            TypeKind::Dyn(path) => {
                let span = self.ast.ty(ty).span;
                // `dyn Trait + 'a` names the owner of the data behind the object.
                // An object that writes no region reaches data with no contract.
                let region = self.lower_region(path.region);
                let mut path = path;
                path.region = None;
                let Some(lowered) = self.lower_bound_trait_path(&path, None) else {
                    return self.hir.ty_ctxt().error_ty();
                };
                let object = self.hir.ty_ctxt().dyn_ty_with_regions(
                    lowered.trait_def,
                    lowered.args,
                    lowered.bindings,
                    lowered.regions,
                    region,
                );
                self.require_complete_object_bindings(object, span);
                if self.query_dcx.is_none() {
                    self.hir_mut()
                        .insert_dyn_type(crate::DynTypeUse { ty: object, span });
                }
                object
            }
            TypeKind::Path(path) if path.name == self.self_symbol => {
                if self.capture.is_some() {
                    let span = self.ast.ty(ty).span;
                    self.error(codes::E3060, span, "a local static cannot mention `Self`")
                        .help("write the concrete type, or move the declaration to file scope")
                        .emit();
                    return self.hir.ty_ctxt().error_ty();
                }
                if let Some(args) = &path.args {
                    self.error(
                        codes::E2053,
                        args.span,
                        "`Self` does not take type arguments",
                    )
                    .help("remove the type argument list")
                    .emit();
                    for argument in &args.args {
                        if let AstGenericArg::Type(ty) = argument {
                            let _ = self.lower_type(*ty);
                        }
                    }
                }
                if let Some(param) = self.generic_self_param() {
                    return self.hir.ty_ctxt().param_ty(param);
                }
                let span = self.ast.ty(ty).span;
                match self.self_ty {
                    Some(self_ty) => self_ty,
                    None => {
                        self.error(
                            codes::E2059,
                            span,
                            "`Self` is only allowed in a trait or impl context",
                        )
                        .help("write the concrete type instead")
                        .emit();
                        self.hir.ty_ctxt().error_ty()
                    }
                }
            }
            TypeKind::Path(path) => {
                let symbol = path.name;
                if let Some(param) = self.generic_scope_param(symbol, path.ctx) {
                    if self.capture.is_some() {
                        let span = self.ast.ty(ty).span;
                        self.error(
                            codes::E3060,
                            span,
                            format!(
                                "a local static cannot mention the generic parameter `{}`",
                                self.interner.resolve(symbol)
                            ),
                        )
                        .help("write a concrete type, or move the declaration to file scope")
                        .emit();
                        return self.hir.ty_ctxt().error_ty();
                    }
                    if let Some(args) = &path.args {
                        self.error(
                            codes::E2053,
                            args.span,
                            format!(
                                "the type parameter `{}` does not take type arguments",
                                self.interner.resolve(symbol)
                            ),
                        )
                        .help("remove the type argument list")
                        .emit();
                        for argument in &args.args {
                            if let AstGenericArg::Type(ty) = argument {
                                let _ = self.lower_type(*ty);
                            }
                        }
                    }
                    return self.hir.ty_ctxt().param_ty(param);
                }

                let site = self.resolve_site(path.ctx);
                let definition = self.with_resolve_site(site, |this| {
                    this.type_def(symbol, path.name_span, path.ctx)
                });
                if let Some(definition) = definition {
                    let span = self.ast.ty(ty).span;
                    return self.lower_type_definition(
                        definition,
                        path.args.as_ref(),
                        path.name_span,
                        span,
                        opaque_allowed,
                    );
                }
                if self.with_resolve_site(site, |this| this.trait_exists(symbol)) {
                    if let Some(args) = &path.args {
                        for argument in &args.args {
                            if let AstGenericArg::Type(ty) = argument {
                                let _ = self.lower_type(*ty);
                            }
                        }
                    }
                    let span = self.ast.ty(ty).span;
                    let name = self.interner.resolve(symbol);
                    self.error(
                        codes::E2027,
                        span,
                        format!("`{name}` is a trait, not a type"),
                    )
                    .help("name the struct that implements it, or call a method on a value")
                    .emit();
                    return self.hir.ty_ctxt().error_ty();
                }

                if self.with_resolve_site(site, |this| this.import_failed(symbol, path.ctx)) {
                    return self.hir.ty_ctxt().error_ty();
                }
                let span = self.ast.ty(ty).span;
                let name = self.interner.resolve(symbol);
                if self.with_resolve_site(site, |this| this.value_exists(symbol)) {
                    self.error(
                        codes::E2011,
                        span,
                        format!("`{name}` is a value, not a type"),
                    )
                    .help("annotations accept primitive types, references, and struct names")
                    .emit();
                } else if self.capture.is_some()
                    && self.generic_parameter_declared_somewhere(symbol).is_some()
                {
                    self.error(
                        codes::E3060,
                        span,
                        format!("a local static cannot mention the generic parameter `{name}`"),
                    )
                    .help("write a concrete type, or move the declaration to file scope")
                    .emit();
                } else if let Some(first) = self.generic_parameter_declared_somewhere(symbol) {
                    self.error(
                        codes::E2055,
                        span,
                        format!("the type parameter `{name}` is not in scope here"),
                    )
                    .secondary(first, "declared here")
                    .help("use a parameter of the current declaration, or pass the type explicitly")
                    .emit();
                } else if unknown_parameter {
                    self.error(
                        codes::E2054,
                        span,
                        format!("cannot find type parameter `{name}` in this scope"),
                    )
                    .help("declare the parameter, or use a concrete type")
                    .emit();
                } else if !self.report_def_site_invisible(symbol, span) {
                    self.error(
                        codes::E2002,
                        span,
                        format!("cannot find type `{name}` in this scope"),
                    )
                    .help("declare it with `struct`, or use a built-in type")
                    .emit();
                }
                self.hir.ty_ctxt().error_ty()
            }
            TypeKind::FnPtr {
                params,
                ret,
                is_unsafe,
                for_regions,
            } => {
                // The pointer is universal over the regions it names: a name in
                // the binder lowers to an erased region, and the stored type
                // carries no contract of its own.
                let depth = self.ptr_regions.len();
                for declaration in &for_regions {
                    self.ptr_regions.push((declaration.name, declaration.ctx));
                }
                let mut lowered = Vec::with_capacity(params.len());
                for parameter in params {
                    let span = self.ast.ty(parameter).span;
                    let parameter = self.lower_type_inner(parameter, unknown_parameter, false);
                    self.require_sized(parameter, span, "a function pointer parameter");
                    lowered.push(parameter);
                }
                let ret = match ret {
                    Some(ret) => {
                        let span = self.ast.ty(ret).span;
                        let ret = self.lower_type_inner(ret, unknown_parameter, false);
                        self.require_sized(ret, span, "a function pointer result");
                        ret
                    }
                    None => self.hir.ty_ctxt().unit_ty(),
                };
                self.ptr_regions.truncate(depth);
                // A region that survives the binder names a declaration outside
                // the pointer, so the pointer would capture a caller's loan
                // without naming it.
                let captured = lowered
                    .iter()
                    .chain(std::iter::once(&ret))
                    .flat_map(|ty| self.hir.ty_ctxt().regions_of(*ty))
                    .find_map(seal_ty::RegionKind::param);
                if captured.is_some() {
                    let span = self.ast.ty(ty).span;
                    self.error(
                        codes::E3151,
                        span,
                        "a function-pointer type captures a region from an enclosing scope",
                    )
                    .help(
                        "declare the region in the pointer's binder, as in `for<'a> func(*'a T)`, \
                         or take it as a parameter of the call",
                    )
                    .emit();
                }
                let erased: Vec<TyId> = lowered
                    .iter()
                    .map(|parameter| self.hir.ty_ctxt().erase_regions(*parameter))
                    .collect();
                let ret = self.hir.ty_ctxt().erase_regions(ret);
                self.hir.ty_ctxt().fn_ptr_ty(seal_ty::FnPtrDef {
                    params: erased,
                    ret,
                    is_unsafe,
                })
            }
            TypeKind::MacroCall(call) => {
                // Expanding a type-position call would start a second expansion
                // while the pass is suspended, so the answer belongs to a later
                // phase instead of being guessed or half-applied.
                if self.query_dcx.is_some() {
                    let span = self.ast.ty(ty).span;
                    self.error(
                        codes::E2361,
                        span,
                        "a type produced by a macro has no answer at this phase",
                    )
                    .help("resolve the expansion result instead of the call's syntax")
                    .emit();
                    return self.hir.ty_ctxt().error_ty();
                }
                self.lower_macro_type(&call)
            }
            TypeKind::Error => self.hir.ty_ctxt().error_ty(),
        }
    }

    /// Reports every associated type a trait object leaves undetermined.
    ///
    /// A `dyn` type erases the concrete type, so the only source for an
    /// associated type is the object's own bindings or a supertrait declaration
    /// that binds it. `dyn_trait_refs` already substitutes a supertrait's
    /// declaration bindings, so one walk over the flattened references covers the
    /// principal trait and every supertrait without a special case.
    fn require_complete_object_bindings(&mut self, object: TyId, span: Span) {
        let tcx = self.hir.ty_ctxt();
        let mut missing: Vec<(String, String)> = Vec::new();
        for trait_ref in tcx.dyn_trait_refs(object) {
            let Some(declaration) = tcx.trait_def(trait_ref.trait_def) else {
                continue;
            };
            for assoc in &declaration.assoc_types {
                if tcx.binding_of(trait_ref.bindings, assoc.def).is_none() {
                    missing.push((
                        self.interner.resolve(declaration.name).to_owned(),
                        self.interner.resolve(assoc.name).to_owned(),
                    ));
                }
            }
        }
        if missing.is_empty() {
            return;
        }
        missing.sort();
        missing.dedup();
        let description = missing
            .iter()
            .map(|(trait_name, assoc)| format!("`{trait_name}::{assoc}`"))
            .collect::<Vec<_>>()
            .join(", ");
        self.error(
            codes::E3130,
            span,
            format!("this trait object does not determine {description}"),
        )
        .help("write the binding in the `dyn` type, as in `dyn Trait<Name = Type>`")
        .emit();
    }

    /// Resolves the associated-type name of a qualified path.
    ///
    /// The name must belong to the named trait itself; an associated type of a
    /// supertrait is reached by naming the supertrait, so the diagnostic says
    /// which trait declares it.
    fn resolve_assoc_type_name(
        &mut self,
        trait_def: DefId,
        name: Symbol,
        name_span: Span,
        trait_symbol: Symbol,
    ) -> Option<DefId> {
        if let Some(assoc) = self.assoc_def_of(trait_def, name) {
            return Some(assoc);
        }
        let trait_name = self.interner.resolve(trait_symbol).to_owned();
        let assoc_name = self.interner.resolve(name).to_owned();
        if let Some(owner) = self.supertrait_declaring(trait_def, name) {
            let owner = self
                .interner
                .resolve(self.hir.definitions().name(owner))
                .to_owned();
            self.error(
                codes::E3125,
                name_span,
                format!(
                    "the trait `{trait_name}` does not declare the associated type `{assoc_name}`"
                ),
            )
            .help(format!(
                "`{assoc_name}` belongs to the supertrait `{owner}`; write `<Type as {owner}>::{assoc_name}`"
            ))
            .emit();
        } else {
            self.error(
                codes::E3125,
                name_span,
                format!(
                    "the trait `{trait_name}` does not declare the associated type `{assoc_name}`"
                ),
            )
            .help("check the spelling against the trait declaration")
            .emit();
        }
        None
    }

    /// Lowers `Self::Name` into the projection the context selects.
    ///
    /// Inside a trait, `Self` is the declaring trait's own parameter. Inside an
    /// implementation member or definition, `Self` is the concrete type and the
    /// candidate is the implementation's principal trait.
    fn lower_self_projection(&mut self, segment: &PathSegment, span: Span) -> TyId {
        if let Some(trait_ref) = self.current_impl_trait {
            let candidates = self.trait_refs_with_supertraits(trait_ref);
            return self.lower_projection_from(candidates, segment, span);
        }
        let Some(param) = self.generic_self_param() else {
            self.error(
                codes::E2059,
                span,
                "`Self` is only allowed in a trait or impl context",
            )
            .help("write the concrete type instead")
            .emit();
            return self.hir.ty_ctxt().error_ty();
        };
        let owner = self.hir.ty_ctxt().param_data(param).owner;
        let Some(trait_ref) = self.trait_ref_for_owner(owner, param) else {
            let name = self.interner.resolve(segment.name);
            self.error(
                codes::E3129,
                span,
                format!("cannot resolve the associated type `{name}`"),
            )
            .help("`Self` is not the `Self` of a trait here")
            .emit();
            return self.hir.ty_ctxt().error_ty();
        };
        let candidates = self.trait_refs_with_supertraits(trait_ref);
        self.lower_projection_from(candidates, segment, span)
    }

    /// Builds the trait reference a trait's own `Self` parameter stands for.
    fn trait_ref_for_owner(&self, owner: DefId, self_param: ParamTyId) -> Option<TraitRef> {
        if !matches!(self.hir.definitions().kind(owner), seal_def::DefKind::Trait) {
            return None;
        }
        let generics = self.hir.generics(owner)?;
        let arguments: Vec<seal_ty::GenericArg> = generics
            .params
            .iter()
            .filter(|parameter| !parameter.is_self)
            .map(|parameter| match parameter.kind {
                seal_ty::GenericParamKind::Type(param) => {
                    seal_ty::GenericArg::Type(self.hir.ty_ctxt().param_ty(param))
                }
                seal_ty::GenericParamKind::Const { param, .. } => {
                    seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(param))
                }
            })
            .collect();
        Some(TraitRef::new(
            owner,
            self.hir.ty_ctxt().param_ty(self_param),
            self.hir.ty_ctxt().generic_substs(&arguments),
        ))
    }

    /// Lowers `T::Name` for a generic parameter `T`.
    fn lower_param_projection(
        &mut self,
        param: ParamTyId,
        segment: &PathSegment,
        span: Span,
    ) -> TyId {
        let owner = self.hir.ty_ctxt().param_data(param).owner;
        let env = self.hir.param_env(owner);
        let mut candidates = Vec::new();
        for bound in env.bounds(param) {
            let seal_ty::Bound::Trait(trait_ref) = bound else {
                continue;
            };
            for candidate in self.trait_refs_with_supertraits(*trait_ref) {
                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }
        self.lower_projection_from(candidates, segment, span)
    }

    /// Returns `true` when the written type is a projection, before lowering.
    ///
    /// An implementation header is lowered before any bound is in scope, so a
    /// projection written there cannot be resolved. Detecting it in the syntax is
    /// what lets the header report the placement error with the argument's own
    /// span instead of a resolution error caused by the ordering.
    pub(super) fn syntax_contains_projection(&self, ty: TypeId) -> bool {
        let ast = self.ast.clone();
        match &ast.ty(ty).kind {
            TypeKind::QualifiedPath {
                self_ty,
                trait_path,
                args,
                ..
            } => {
                self.syntax_contains_projection(*self_ty)
                    || trait_path.args.as_ref().is_some_and(|args| {
                        args.args.iter().any(|argument| match argument {
                            AstGenericArg::Type(ty) => self.syntax_contains_projection(*ty),
                            AstGenericArg::Const(_) => false,
                        })
                    })
                    || args.as_ref().is_some_and(|args| {
                        args.args.iter().any(|argument| match argument {
                            AstGenericArg::Type(ty) => self.syntax_contains_projection(*ty),
                            AstGenericArg::Const(_) => false,
                        })
                    })
            }
            TypeKind::PathMulti {
                root,
                root_span,
                args,
                segments,
            } => {
                let single_segment = segments.len() == 1 && args.is_none();
                let ctx = segments
                    .last()
                    .map_or(seal_symbol::SyntaxContextId::ROOT, |segment| segment.ctx);
                let base_is_type = *root == self.self_symbol
                    || self.generic_scope_param(*root, ctx).is_some()
                    || (self.type_exists(*root)
                        && self.module_named(*root, *root_span, ctx).is_none());
                (single_segment && base_is_type)
                    || segments.iter().any(|segment| {
                        segment.args.as_ref().is_some_and(|args| {
                            args.args.iter().any(|argument| match argument {
                                AstGenericArg::Type(ty) => self.syntax_contains_projection(*ty),
                                AstGenericArg::Const(_) => false,
                            })
                        })
                    })
            }
            TypeKind::Pointer { pointee, .. } | TypeKind::RawPointer { pointee, .. } => {
                self.syntax_contains_projection(*pointee)
            }
            TypeKind::Array { element, .. } | TypeKind::Slice { element } => {
                self.syntax_contains_projection(*element)
            }
            TypeKind::Tuple(elements) => elements
                .iter()
                .any(|element| self.syntax_contains_projection(*element)),
            TypeKind::Path(path) => path.args.as_ref().is_some_and(|args| {
                args.args.iter().any(|argument| match argument {
                    AstGenericArg::Type(ty) => self.syntax_contains_projection(*ty),
                    AstGenericArg::Const(_) => false,
                })
            }),
            TypeKind::Dyn(path) => path.args.as_ref().is_some_and(|args| {
                args.args.iter().any(|argument| match argument {
                    AstGenericArg::Type(ty) => self.syntax_contains_projection(*ty),
                    AstGenericArg::Const(_) => false,
                }) || args
                    .bindings
                    .iter()
                    .any(|binding| self.syntax_contains_projection(binding.ty))
            }),
            TypeKind::FnPtr { params, ret, .. } | TypeKind::FnSig { params, ret, .. } => {
                params
                    .iter()
                    .any(|parameter| self.syntax_contains_projection(*parameter))
                    || ret.is_some_and(|ret| self.syntax_contains_projection(ret))
            }
            _ => false,
        }
    }

    /// Returns `true` when `ty` names an associated-type projection anywhere.
    ///
    /// An implementation's identity must not depend on a type that is only known
    /// after an implementation is selected, so the impl header is the one place
    /// that rejects a projection outright. The walk follows the type's structure
    /// and never expands an aggregate's fields, so a recursive declaration cannot
    /// make it loop.
    pub(super) fn type_contains_projection(&self, ty: TyId) -> bool {
        let tcx = self.hir.ty_ctxt();
        match tcx.kind(ty) {
            TyKind::Projection { .. } => true,
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                self.type_contains_projection(pointee)
            }
            TyKind::Array { element, .. } | TyKind::Slice { element } => {
                self.type_contains_projection(element)
            }
            TyKind::Tuple(tuple) => tcx
                .tuple_elements(tuple)
                .into_iter()
                .any(|element| self.type_contains_projection(element)),
            TyKind::Adt { args, .. } | TyKind::Dyn { args, .. } => tcx
                .type_args(args)
                .into_iter()
                .any(|argument| self.type_contains_projection(argument)),
            TyKind::FnPtr(id) => {
                let definition = tcx.fn_ptr_def(id);
                definition
                    .params
                    .iter()
                    .any(|parameter| self.type_contains_projection(*parameter))
                    || self.type_contains_projection(definition.ret)
            }
            TyKind::FnSig(id) => {
                let signature = tcx.fn_sig(id);
                signature
                    .params
                    .iter()
                    .any(|parameter| self.type_contains_projection(*parameter))
                    || self.type_contains_projection(signature.ret)
            }
            _ => false,
        }
    }

    /// Reports `Type::Name` written over a concrete type.
    ///
    /// A concrete base does not name its trait: `Bytes::Item` would have to pick
    /// an implementation, and the trait's arguments are only known from that
    /// implementation. Only `Self`, a generic parameter, and the qualified form
    /// carry enough information, so this reports the fix instead of guessing.
    fn lower_type_base_projection(
        &mut self,
        root: Symbol,
        root_span: Span,
        args: Option<&seal_ast::GenericArgs>,
        segment: &PathSegment,
        span: Span,
    ) -> TyId {
        let name = self.interner.resolve(segment.name);
        let base = self.interner.resolve(root).to_owned();
        let _ = root_span;
        let _ = args;
        self.error(
            codes::E3129,
            span,
            format!("cannot resolve the associated type `{name}` through `{base}`"),
        )
        .help(format!(
            "write `<{base} as Trait>::{name}` to name the trait explicitly"
        ))
        .emit();
        self.hir.ty_ctxt().error_ty()
    }

    /// Selects the unique trait reference that declares the segment's name.
    fn lower_projection_from(
        &mut self,
        candidates: Vec<TraitRef>,
        segment: &PathSegment,
        span: Span,
    ) -> TyId {
        let name = segment.name;
        if let Some(args) = &segment.args
            && (!args.args.is_empty() || !args.bindings.is_empty())
        {
            self.error(
                codes::E3123,
                args.span,
                "a generic associated type is not supported",
            )
            .help("remove the argument list; the form is reserved for a later language item")
            .emit();
        }
        let mut declaring: Vec<(TraitRef, DefId)> = Vec::new();
        for candidate in candidates {
            let Some(assoc) = self.assoc_def_of(candidate.trait_def, name) else {
                continue;
            };
            if declaring.iter().any(|(existing, _)| *existing == candidate) {
                continue;
            }
            declaring.push((candidate, assoc));
        }
        match declaring.as_slice() {
            [(trait_ref, assoc)] => {
                // The declaration carries the deprecation, and naming it through
                // a projection is the only way to use it.
                self.warn_deprecated(*assoc, span);
                self.hir
                    .ty_ctxt()
                    .projection_ty(*assoc, trait_ref.self_ty, trait_ref.args)
            }
            [] => {
                // A placement error already named the projection; reporting that it
                // does not resolve would be a second diagnostic for one mistake.
                if self.suppress_projection_errors {
                    return self.hir.ty_ctxt().error_ty();
                }
                let text = self.interner.resolve(name).to_owned();
                let nearest = self.describe_traits_declaring(name);
                let mut diagnostic = self.error(
                    codes::E3129,
                    span,
                    format!("cannot resolve the associated type `{text}`"),
                );
                if let Some(nearest) = nearest {
                    diagnostic =
                        diagnostic.help(format!("no visible trait declares `{text}`; {nearest}"));
                } else {
                    diagnostic = diagnostic.help(format!(
                        "no visible trait declares `{text}`; write `<Type as Trait>::{text}` with the trait that does"
                    ));
                }
                diagnostic.emit();
                self.hir.ty_ctxt().error_ty()
            }
            found => {
                let text = self.interner.resolve(name).to_owned();
                let mut names: Vec<String> = found
                    .iter()
                    .map(|(trait_ref, _)| {
                        self.interner
                            .resolve(self.hir.definitions().name(trait_ref.trait_def))
                            .to_owned()
                    })
                    .collect();
                names.sort();
                self.error(
                    codes::E3129,
                    span,
                    format!("the associated type `{text}` is ambiguous"),
                )
                .help(format!(
                    "several visible traits declare `{text}`: {}; write `<Type as Trait>::{text}`",
                    names.join(", ")
                ))
                .emit();
                self.hir.ty_ctxt().error_ty()
            }
        }
    }

    /// Returns `trait_ref` and every supertrait instantiated through it.
    fn trait_refs_with_supertraits(&self, trait_ref: TraitRef) -> Vec<TraitRef> {
        let mut refs = Vec::new();
        let mut seen = FxHashSet::default();
        self.collect_supertrait_refs(trait_ref, &mut refs, &mut seen);
        refs
    }

    fn collect_supertrait_refs(
        &self,
        trait_ref: TraitRef,
        refs: &mut Vec<TraitRef>,
        seen: &mut FxHashSet<TraitRef>,
    ) {
        if !seen.insert(trait_ref) {
            return;
        }
        refs.push(trait_ref);
        let Some(declaration) = self.hir.ty_ctxt().trait_def(trait_ref.trait_def) else {
            return;
        };
        for supertrait in &declaration.supertraits {
            if let Some(instantiated) = self
                .hir
                .ty_ctxt()
                .instantiate_supertrait(*supertrait, trait_ref)
            {
                self.collect_supertrait_refs(instantiated, refs, seen);
            }
        }
    }

    /// Returns every trait visible in this module that declares `name`.
    ///
    /// The list is ordered by trait name so a diagnostic is deterministic.
    fn traits_declaring(&self, name: Symbol) -> Vec<DefId> {
        let mut found: Vec<(String, DefId)> = Vec::new();
        let mut definitions: Vec<DefId> = self
            .module_scopes
            .values()
            .flat_map(|scope| {
                scope
                    .names(crate::module::Namespace::Trait)
                    .map(|(_, def)| def)
            })
            .collect();
        definitions.extend(self.builtin_traits.values().copied());
        for definition in definitions {
            if self.assoc_def_of(definition, name).is_none() {
                continue;
            }
            found.push((
                self.interner
                    .resolve(self.hir.definitions().name(definition))
                    .to_owned(),
                definition,
            ));
        }
        found.sort();
        found.dedup();
        found
            .into_iter()
            .map(|(_, definition)| definition)
            .collect()
    }

    /// Names the traits that declare `name`, when any do.
    fn describe_traits_declaring(&self, name: Symbol) -> Option<String> {
        let mut names: Vec<String> = self
            .traits_declaring(name)
            .into_iter()
            .map(|trait_def| {
                self.interner
                    .resolve(self.hir.definitions().name(trait_def))
                    .to_owned()
            })
            .collect();
        names.sort();
        names.dedup();
        if names.is_empty() {
            None
        } else {
            Some(format!(
                "{} declare it",
                names
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        }
    }

    /// Lowers a type name that resolved to `definition`.
    fn lower_type_definition(
        &mut self,
        definition: seal_def::DefId,
        args: Option<&seal_ast::GenericArgs>,
        name_span: seal_span::Span,
        span: seal_span::Span,
        opaque_allowed: bool,
    ) -> TyId {
        self.warn_deprecated(definition, name_span);
        self.reject_assoc_bindings(args, "on a type path");
        if self.hir.definitions().kind(definition) == seal_def::DefKind::TypeAlias {
            return self.lower_type_alias_use(definition, args, name_span, span);
        }
        if self.hir.definitions().kind(definition) == seal_def::DefKind::OpaqueType {
            let name = self.hir.definitions().name(definition);
            let opaque = self.hir.ty_ctxt().opaque_ty(definition, name);
            if opaque_allowed {
                return opaque;
            }
            let display = self.interner.resolve(name).to_owned();
            self.error(
                codes::E3087,
                span,
                format!("the opaque type `{display}` has no size or alignment"),
            )
            .help(format!(
                "keep the value behind `*raw {display}` or `*raw mut {display}` and let C own \
                 the storage"
            ))
            .emit();
            return self.hir.ty_ctxt().error_ty();
        }
        let regions = self.instance_region_arguments(definition, args, name_span);
        let adt = self
            .hir
            .adt(definition)
            .expect("every struct definition reserves an aggregate");
        let Some(args) = self.complete_type_arguments(definition, &[], args, false, name_span)
        else {
            return self.hir.ty_ctxt().error_ty();
        };
        self.hir.ty_ctxt().adt_ty_with_regions(adt, args, regions)
    }

    /// Reports `ty` when a function pointer parameter or result is unsized.
    ///
    /// The signature describes calls, so every parameter and the result are
    /// passed by value and need a size fixed at compile time. The function
    /// pointer itself is always sized.
    fn require_sized(&mut self, ty: TyId, span: seal_span::Span, what: &str) {
        if self.hir.ty_ctxt().is_sized(ty) {
            return;
        }
        let text = self
            .hir
            .ty_ctxt()
            .display_with(ty, &self.interner)
            .to_string();
        self.error(
            codes::E3010,
            span,
            format!("{what} cannot have the unsized type `{text}`"),
        )
        .help("pass a pointer, such as `*str` or `*[T]`, instead of the value")
        .emit();
    }
}

/// Interns every type the checker can create without mutating the context.
///
/// The checker does not own the type context, so lowering guarantees these
/// canonical types exist: all primitive scalars, `()`, `!`, the error type, and
/// the string-literal type `*str`. A later phase that introduces aggregate types
/// will extend this set or take the context mutably.
pub(crate) fn intern_primitives(ctxt: &mut TyCtxt) {
    let c_abi = ctxt.c_abi();
    for primitive in seal_ast::PrimitiveType::ALL {
        ctxt.intern(primitive_kind(primitive, c_abi));
    }
    ctxt.unit_ty();
    ctxt.never_ty();
    ctxt.error_ty();
    let str_ty = ctxt.str_ty();
    ctxt.ref_ty(str_ty);
}
