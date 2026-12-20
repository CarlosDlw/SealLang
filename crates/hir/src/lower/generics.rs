//! Generic parameter registration, scopes, and bound lowering.

use seal_ast::{
    BoundKind, ExprKind, GenericArg as AstGenericArg, GenericArgs,
    GenericParamKind as AstGenericParamKind, GenericParams, ItemKind, Literal, PrimitiveType,
    TraitPath, UnaryOp, WhereClause,
};
use seal_def::{DefData, DefId, DefKind};
use seal_error_codes as codes;
use seal_hash::{FxHashMap, FxHashSet};
use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};
use seal_ty::{
    AssocConstDef, AssocTypeDef, BindingsId, Bound, ConstArg, ConstScalar, GenericArg,
    GenericParamDef, GenericParamKind, Generics, ParamEnv, ParamTyId, Sizedness, SubstsId,
    TraitRef, TyId, TyKind,
};

use super::Lowering;
use super::paths::TraitPathMiss;
use crate::{MethodGenericArg, MethodGenericArgs};

/// A trait path lowered to its declaration, arguments, and bindings.
///
/// The three parts travel together because a caller that lowers a path almost
/// always needs all of them, and a binding set is meaningless without the trait
/// that declares its names.
#[derive(Clone, Copy, Debug)]
pub(super) struct LoweredTraitPath {
    /// The trait the path names.
    pub(super) trait_def: DefId,
    /// The trait's arguments, excluding the implicit `Self`.
    pub(super) args: SubstsId,
    /// The associated types the path binds, in canonical order.
    pub(super) bindings: BindingsId,
    /// The regions the path names for the trait's region parameters.
    pub(super) regions: seal_ty::RegionList,
}

impl Lowering<'_> {
    /// Registers one owner's parameters before any of its types are lowered.
    ///
    /// Bounds are queued separately: a bound may name a type declared later in
    /// the file, so it cannot be lowered while the definition is collected.
    pub(super) fn register_generics(
        &mut self,
        owner: DefId,
        params: &GenericParams,
        parent: Option<DefId>,
        implicit_self: bool,
    ) {
        if self.hir.generics(owner).is_some() {
            return;
        }
        let flattened_parent = parent
            .map(|parent| self.hir.flattened_generics(parent))
            .unwrap_or_default();
        let base = flattened_parent.len() as u32;
        let mut names: FxHashSet<Symbol> = flattened_parent
            .iter()
            .map(|parameter| parameter.name)
            .collect();
        let mut declared = Vec::new();
        let mut declared_regions = Vec::new();
        let mut declared_region_spans: FxHashMap<Symbol, Span> = FxHashMap::default();
        let mut region_names: FxHashSet<Symbol> = parent
            .and_then(|parent| self.hir.generics(parent))
            .map(|generics| {
                generics
                    .regions
                    .iter()
                    .map(|region| region.id.name)
                    .collect()
            })
            .unwrap_or_default();

        if implicit_self {
            let name = self.self_symbol;
            let span = self.hir.definitions().get(owner).name_span;
            names.insert(name);
            declared.push(
                self.define_generic_param(owner, name, span, SyntaxContextId::ROOT, base)
                    .as_self(),
            );
        }

        for declaration in &params.regions {
            let name = declaration.name;
            let name_span = declaration.name_span;
            if self.interner.resolve(name) == "static" {
                self.error(
                    codes::E3149,
                    name_span,
                    "`'static` cannot be declared as a region parameter",
                )
                .help("use `'static` directly in the type, and remove it from the parameter list")
                .emit();
                continue;
            }
            if self.interner.resolve(name) == "_" {
                self.error(
                    codes::E3147,
                    name_span,
                    "`'_` cannot be declared as a region parameter",
                )
                .help("write a name such as `'a`, or use `'_` directly in the type")
                .emit();
                continue;
            }
            let first = declared_region_spans.get(&name).copied();
            if !region_names.insert(name) {
                let first = first.unwrap_or(name_span);
                self.error(
                    codes::E3147,
                    name_span,
                    format!(
                        "the region parameter `'{}` is declared twice in this scope",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first, "first declared here")
                .help("rename one of the parameters")
                .emit();
                continue;
            }
            declared_region_spans.insert(name, name_span);
            let index = declared_regions.len() as u32;
            declared_regions.push(seal_ty::RegionParamDef::new(
                seal_ty::RegionParamId::new(owner, index, name),
                declaration.ctx,
                name_span,
            ));
        }

        for declaration_id in &params.params {
            let declaration = self.ast.generic_param(*declaration_id);
            let name = declaration.name;
            let name_span = declaration.name_span;
            let name_ctx = declaration.ctx;
            if !names.insert(name) {
                let first = self
                    .generic_param_names
                    .get(&name)
                    .copied()
                    .unwrap_or(name_span);
                self.error(
                    codes::E2051,
                    name_span,
                    format!(
                        "the generic parameter `{}` is declared twice in this scope",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first, "first declared here")
                .help("rename one of the parameters")
                .emit();
            }
            if PrimitiveType::from_name(self.interner.resolve(name)).is_some() {
                self.error(
                    codes::E2061,
                    name_span,
                    format!(
                        "the generic parameter `{}` shadows a built-in type",
                        self.interner.resolve(name)
                    ),
                )
                .help("rename the parameter")
                .emit();
            }
            self.generic_param_names.entry(name).or_insert(name_span);
            let index = base + declared.len() as u32;
            match declaration.kind.clone() {
                AstGenericParamKind::Type { .. } => {
                    declared
                        .push(self.define_generic_param(owner, name, name_span, name_ctx, index));
                }
                AstGenericParamKind::Const { ty, .. } => {
                    declared.push(
                        self.define_const_generic_param(
                            owner, name, name_span, name_ctx, index, ty,
                        ),
                    );
                }
            }
        }

        self.hir
            .ty_ctxt_mut()
            .insert_generics(Generics::new(owner, parent, declared).with_regions(declared_regions));
        self.pending_defaults.push(super::PendingDefault {
            owner,
            unit: self.current_unit,
            params: params.clone(),
        });
    }

    fn define_const_generic_param(
        &mut self,
        owner: DefId,
        name: Symbol,
        name_span: Span,
        name_ctx: SyntaxContextId,
        index: u32,
        ast_ty: seal_ast::TypeId,
    ) -> GenericParamDef {
        // Register the parameter now so every use resolves to one identity;
        // the scalar type is lowered once all module type names exist, because
        // declarations are collected by item kind and a type alias can be
        // collected after the struct or enum that names it.
        let placeholder = self.hir.ty_ctxt_mut().error_ty();
        let definition = self.define(DefData::new(
            DefKind::GenericParam,
            name,
            name_span,
            self.hir.definitions().get(owner).span,
            Some(owner),
            false,
        ));
        let param =
            self.hir
                .ty_ctxt_mut()
                .push_const_param(definition, owner, index, name, placeholder);
        self.pending_const_param_types
            .push(super::PendingConstParamType {
                unit: self.current_unit,
                param,
                ast_ty,
            });
        GenericParamDef::new_const(definition, param, placeholder, name, index).with_ctx(name_ctx)
    }

    /// Lowers the declared scalar types of registered const parameters.
    ///
    /// Runs after every item collector has filled module scopes, so a scalar
    /// type written through a type alias resolves regardless of the item kinds'
    /// collection order. An unsupported type is diagnosed here and keeps the
    /// error type as its scalar type, so later uses do not cascade.
    pub(super) fn lower_pending_const_types(&mut self) {
        let pending = std::mem::take(&mut self.pending_const_param_types);
        if pending.is_empty() {
            return;
        }
        let saved = self.saved_unit();
        for entry in pending {
            self.enter_unit(entry.unit);
            let ty = self.lower_type(entry.ast_ty);
            let ty_span = self.ast.ty(entry.ast_ty).span;
            if self.validate_const_scalar_type(ty, ty_span, true) {
                self.hir.ty_ctxt_mut().set_const_param_type(entry.param, ty);
            }
        }
        self.restore_unit(saved);
    }

    /// Reports a const parameter type that is not a concrete scalar.
    fn validate_const_scalar_type(&mut self, ty: TyId, span: Span, declaration: bool) -> bool {
        match self.hir.ty_ctxt().kind(ty) {
            TyKind::Bool | TyKind::Char | TyKind::Int(_) | TyKind::Uint(_) => true,
            TyKind::Error => false,
            _ => {
                let display = self
                    .hir
                    .ty_ctxt()
                    .display_with(ty, &self.interner)
                    .to_string();
                if declaration {
                    self.error(
                        codes::E3154,
                        span,
                        format!("the const parameter type `{display}` is not a concrete scalar"),
                    )
                    .help(
                        "use an integer type, `usize`, `bool`, or `char`; float, pointer, reference, \
                         aggregate, and generic types are not const parameter types",
                    )
                    .emit();
                } else {
                    self.error(
                        codes::E3154,
                        span,
                        format!("the const value type `{display}` is not a concrete scalar"),
                    )
                    .help("a const generic value must have an integer, `usize`, `bool`, or `char` type")
                    .emit();
                }
                false
            }
        }
    }

    fn define_generic_param(
        &mut self,
        owner: DefId,
        name: Symbol,
        name_span: Span,
        name_ctx: seal_symbol::SyntaxContextId,
        index: u32,
    ) -> GenericParamDef {
        let span = self.hir.definitions().get(owner).span;
        let definition = self.define(DefData::new(
            DefKind::GenericParam,
            name,
            name_span,
            span,
            Some(owner),
            false,
        ));
        let param = self
            .hir
            .ty_ctxt_mut()
            .push_param(definition, owner, index, name);
        GenericParamDef::new(definition, param, name, index).with_ctx(name_ctx)
    }

    /// Queues bounds until every type declaration and impl header is known.
    pub(super) fn queue_bounds(
        &mut self,
        owner: DefId,
        params: &GenericParams,
        supertraits: &[TraitPath],
        where_clause: &WhereClause,
        self_ty: Option<TyId>,
    ) {
        self.pending_bounds.push(super::PendingBounds {
            owner,
            unit: self.current_unit,
            params: params.clone(),
            supertraits: supertraits.to_vec(),
            where_clause: where_clause.clone(),
            self_ty,
        });
    }

    /// Lowers inline and where-clause bounds for every owner.
    pub(super) fn lower_pending_bounds(&mut self) {
        let pending = std::mem::take(&mut self.pending_bounds);
        for bounds in pending {
            self.lower_owner_bounds(&bounds);
        }
    }

    /// Lowers every declared default type argument.
    ///
    /// Defaults are lowered after all declarations are collected, so a default
    /// may name a type declared later in the file. Each default is lowered in
    /// the declaration's generic scope with the file that owns its syntax. A
    /// default that expands another default resolves it on demand, so the order
    /// between declarations does not matter and cycles stay detectable.
    pub(super) fn lower_pending_defaults(&mut self) {
        let pending = std::mem::take(&mut self.pending_defaults);
        self.default_decls.clear();
        for entry in &pending {
            let ast = self.files[entry.unit].ast.clone();
            for (position, declaration_id) in entry.params.params.iter().enumerate() {
                let declaration = ast.generic_param(*declaration_id);
                let value = match &declaration.kind {
                    AstGenericParamKind::Type {
                        default: Some(default),
                        ..
                    } => super::DefaultValue::Type(*default),
                    AstGenericParamKind::Const {
                        default: Some(default),
                        ..
                    } => super::DefaultValue::Const(*default),
                    _ => continue,
                };
                self.default_decls.insert(
                    (entry.owner, position),
                    super::DefaultDecl {
                        unit: entry.unit,
                        value,
                    },
                );
            }
        }

        for entry in &pending {
            let kind = self.hir.definitions().kind(entry.owner);
            if !matches!(
                kind,
                DefKind::Struct
                    | DefKind::Enum
                    | DefKind::Union
                    | DefKind::Trait
                    | DefKind::TypeAlias
            ) {
                self.report_unsupported_defaults(entry, kind);
                continue;
            }
            self.report_default_order(entry);
            for position in 0..entry.params.params.len() {
                let _ = self.ensure_generic_default(entry.owner, position);
            }
        }

        self.default_decls.clear();
        self.default_stack.clear();
    }

    /// Reports a default on a declaration form that cannot have one.
    fn report_unsupported_defaults(&mut self, entry: &super::PendingDefault, kind: DefKind) {
        let noun = match kind {
            DefKind::Function => "function",
            DefKind::Impl => "implementation",
            _ => "declaration",
        };
        let owner_name = self.hir.definitions().name(entry.owner);
        let ast = self.files[entry.unit].ast.clone();
        for declaration_id in &entry.params.params {
            let declaration = ast.generic_param(*declaration_id);
            let span = match &declaration.kind {
                AstGenericParamKind::Type {
                    default: Some(default),
                    ..
                } => ast.ty(*default).span,
                AstGenericParamKind::Const {
                    default: Some(default),
                    ..
                } => ast.expr(*default).span,
                _ => continue,
            };
            self.error(
                codes::E3119,
                span,
                format!(
                    "the {noun} `{}` cannot declare a default generic argument",
                    self.interner.resolve(owner_name)
                ),
            )
            .help(
                "defaults are allowed only on struct, enum, union, trait, and type alias \
                 declarations; remove `= ...`",
            )
            .emit();
        }
    }

    /// Reports a parameter without a default that follows a defaulted one.
    ///
    /// Defaults must form a suffix, so every parameter after the first default
    /// also needs a default. `T, U = i32` is legal; `T = i32, U` is not.
    fn report_default_order(&mut self, entry: &super::PendingDefault) {
        let ast = self.files[entry.unit].ast.clone();
        let mut first_default = None;
        for (position, declaration_id) in entry.params.params.iter().enumerate() {
            if super::default_span(&ast, *declaration_id).is_some() {
                first_default = Some(position);
                break;
            }
        }
        let Some(first_default) = first_default else {
            return;
        };
        let defaulted = ast.generic_param(entry.params.params[first_default]);
        let Some(default_span) = super::default_span(&ast, entry.params.params[first_default])
        else {
            return;
        };
        let default_name = self.interner.resolve(defaulted.name);
        for declaration_id in &entry.params.params[first_default + 1..] {
            let declaration = ast.generic_param(*declaration_id);
            if super::default_span(&ast, *declaration_id).is_some() {
                continue;
            }
            let later_name = self.interner.resolve(declaration.name);
            let later_span = declaration.name_span;
            self.error(
                codes::E3119,
                default_span,
                format!(
                    "the parameter `{default_name}` has a default, but `{later_name}` does not"
                ),
            )
            .secondary(later_span, "this parameter has no default")
            .help(format!(
                "defaults must be trailing: give every parameter after `{default_name}` a \
                 default, or move `{later_name}` before it"
            ))
            .emit();
            return;
        }
    }

    /// Resolves one declared default, lowering it on first use.
    ///
    /// Returns `None` when the declaration has no default at this position.
    /// An invalid default is stored as the error type, so uses stop cascading
    /// while the declaration keeps a complete argument list.
    pub(super) fn ensure_generic_default(
        &mut self,
        owner: DefId,
        position: usize,
    ) -> Option<GenericArg> {
        let generics = self.hir.generics(owner)?;
        let offset = usize::from(generics.params.first().is_some_and(|param| param.is_self));
        let index = offset + position;
        if let Some(default) = generics.params.get(index)?.default {
            return Some(default);
        }
        let declaration = self.default_decls.get(&(owner, position)).copied()?;
        let key = (owner, position);
        let value = declaration.value;
        let span = match value {
            super::DefaultValue::Type(ty) => self.files[declaration.unit].ast.ty(ty).span,
            super::DefaultValue::Const(expr) => self.files[declaration.unit].ast.expr(expr).span,
        };
        let error_argument = match generics.params[index].kind {
            GenericParamKind::Type(_) => {
                let error = self.hir.ty_ctxt_mut().error_ty();
                GenericArg::Type(error)
            }
            GenericParamKind::Const { .. } => GenericArg::Const(ConstArg::Error),
        };

        if let Some(start) = self.default_stack.iter().position(|entry| *entry == key) {
            let current = self.describe_default(key);
            let mut path: Vec<String> = self.default_stack[start..]
                .iter()
                .map(|entry| self.describe_default(*entry))
                .collect();
            path.push(current.clone());
            self.error(
                codes::E3119,
                span,
                format!("the default argument for {current} expands recursively"),
            )
            .help(format!("the expansion cycle is {}", path.join(" -> ")))
            .emit();
            self.hir
                .ty_ctxt_mut()
                .set_generic_default(owner, index, error_argument);
            return Some(error_argument);
        }

        self.default_stack.push(key);
        // A default can be lowered from a fragment tree while a macro query
        // runs, so restoring only the unit index would replace that tree.
        let saved = self.saved_unit();
        self.enter_unit(declaration.unit);
        let levels = self.push_generic_scope(owner);
        let lowered = match value {
            super::DefaultValue::Type(ty) => GenericArg::Type(self.lower_type(ty)),
            super::DefaultValue::Const(expr) => {
                let expected = match generics.params[index].kind {
                    GenericParamKind::Const { ty, .. } => ty,
                    GenericParamKind::Type(_) => self.hir.ty_ctxt().error_ty(),
                };
                GenericArg::Const(self.lower_const_expr_arg(expr, expected))
            }
        };
        self.pop_generic_scope(levels);
        self.restore_unit(saved);
        self.default_stack.pop();

        if let Some(offender) = self.default_forward_reference(owner, index, lowered) {
            let current = self.interner.resolve(generics.params[index].name);
            self.error(
                codes::E3119,
                span,
                format!(
                    "the default for `{current}` mentions `{offender}`, which is not declared \
                     before it"
                ),
            )
            .help(
                "use a parameter declared earlier in the same declaration; a trait default may \
                 also use `Self`",
            )
            .emit();
            self.hir
                .ty_ctxt_mut()
                .set_generic_default(owner, index, error_argument);
            return Some(error_argument);
        }

        self.hir
            .ty_ctxt_mut()
            .set_generic_default(owner, index, lowered);
        Some(lowered)
    }

    /// Returns the first parameter in `value` that the default may not mention.
    ///
    /// A default may mention earlier parameters of the same declaration and,
    /// in a trait, the implicit `Self` parameter.
    fn default_forward_reference(
        &self,
        owner: DefId,
        index: usize,
        value: GenericArg,
    ) -> Option<String> {
        let generics = self.hir.generics(owner)?;
        let current = generics.params.get(index)?.index;
        let self_param = generics
            .params
            .iter()
            .find(|param| param.is_self)
            .and_then(GenericParamDef::ty_param);
        match value {
            GenericArg::Type(ty) => {
                for param in self.hir.ty_ctxt().free_params(ty) {
                    if Some(param) == self_param {
                        continue;
                    }
                    let data = self.hir.ty_ctxt().param_data(param);
                    if data.owner == owner && data.index < current {
                        continue;
                    }
                    return Some(self.interner.resolve(data.name).to_owned());
                }
                None
            }
            GenericArg::Const(ConstArg::Param(param)) => {
                let data = self.hir.ty_ctxt().const_param_data(param);
                if data.owner == owner && data.index < current {
                    None
                } else {
                    Some(self.interner.resolve(data.name).to_owned())
                }
            }
            GenericArg::Const(ConstArg::Unevaluated { def, .. }) => {
                let mut seen = FxHashMap::default();
                self.const_expr_forward_reference(owner, current, self_param, def, &mut seen)
            }
            GenericArg::Const(_) => None,
        }
    }

    /// Returns the first parameter a const expression body mentions that is
    /// not declared before the default being checked.
    fn const_expr_forward_reference(
        &self,
        owner: DefId,
        current: u32,
        self_param: Option<ParamTyId>,
        def: DefId,
        seen: &mut FxHashMap<DefId, ()>,
    ) -> Option<String> {
        if seen.insert(def, ()).is_some() {
            return None;
        }
        let body = self.hir.body_of(def)?;
        let tcx = self.hir.ty_ctxt();
        for expr in body.exprs().iter() {
            match &expr.kind {
                crate::ExprKind::Path {
                    res,
                    args,
                    function_args,
                } => {
                    if let crate::Res::ConstParam { param, .. } = res {
                        let data = tcx.const_param_data(*param);
                        if !(data.owner == owner && data.index < current) {
                            return Some(self.interner.resolve(data.name).to_owned());
                        }
                    }
                    if let crate::Res::AssocConst { self_ty, .. } = res
                        && let Some(name) =
                            self.type_forward_reference(owner, current, self_param, *self_ty)
                    {
                        return Some(name);
                    }
                    for substs in [*args, *function_args].into_iter().flatten() {
                        if let Some(name) =
                            self.substs_forward_reference(owner, current, self_param, substs, seen)
                        {
                            return Some(name);
                        }
                    }
                }
                crate::ExprKind::Cast { ty, .. }
                | crate::ExprKind::TypeName { ty }
                | crate::ExprKind::SizeOf { ty }
                | crate::ExprKind::AlignOf { ty }
                | crate::ExprKind::NeedsDrop { ty }
                | crate::ExprKind::OffsetOf { ty, .. } => {
                    if let Some(name) = self.type_forward_reference(owner, current, self_param, *ty)
                    {
                        return Some(name);
                    }
                }
                crate::ExprKind::Struct { args, .. } | crate::ExprKind::Variant { args, .. } => {
                    if let Some(substs) = args
                        && let Some(name) =
                            self.substs_forward_reference(owner, current, self_param, *substs, seen)
                    {
                        return Some(name);
                    }
                }
                crate::ExprKind::MethodCall {
                    generic_args,
                    trait_ref,
                    ..
                } => {
                    if let Some(args) = generic_args {
                        for argument in &args.args {
                            let reference = match argument {
                                MethodGenericArg::Type { ty, .. } => {
                                    self.type_forward_reference(owner, current, self_param, *ty)
                                }
                                MethodGenericArg::ConstPath {
                                    param: Some(param), ..
                                } => {
                                    let ty = self.hir.ty_ctxt().const_param_data(*param).ty;
                                    self.type_forward_reference(owner, current, self_param, ty)
                                }
                                MethodGenericArg::ConstPath { param: None, .. } => None,
                                MethodGenericArg::ConstExpr { args, .. } => self
                                    .substs_forward_reference(
                                        owner, current, self_param, *args, seen,
                                    ),
                            };
                            if let Some(name) = reference {
                                return Some(name);
                            }
                        }
                    }
                    if let Some(trait_ref) = trait_ref {
                        if let Some(name) = self.type_forward_reference(
                            owner,
                            current,
                            self_param,
                            trait_ref.self_ty,
                        ) {
                            return Some(name);
                        }
                        if let Some(name) = self.substs_forward_reference(
                            owner,
                            current,
                            self_param,
                            trait_ref.args,
                            seen,
                        ) {
                            return Some(name);
                        }
                    }
                }
                crate::ExprKind::ArrayRepeat { length, .. } => {
                    if let Some(name) =
                        self.const_arg_forward_reference(owner, current, self_param, *length, seen)
                    {
                        return Some(name);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn type_forward_reference(
        &self,
        owner: DefId,
        current: u32,
        self_param: Option<ParamTyId>,
        ty: TyId,
    ) -> Option<String> {
        let tcx = self.hir.ty_ctxt();
        for param in tcx.free_params(ty) {
            if Some(param) == self_param {
                continue;
            }
            let data = tcx.param_data(param);
            if !(data.owner == owner && data.index < current) {
                return Some(self.interner.resolve(data.name).to_owned());
            }
        }
        for param in tcx.free_const_params(ty) {
            let data = tcx.const_param_data(param);
            if !(data.owner == owner && data.index < current) {
                return Some(self.interner.resolve(data.name).to_owned());
            }
        }
        None
    }

    fn substs_forward_reference(
        &self,
        owner: DefId,
        current: u32,
        self_param: Option<ParamTyId>,
        substs: SubstsId,
        seen: &mut FxHashMap<DefId, ()>,
    ) -> Option<String> {
        let tcx = self.hir.ty_ctxt();
        for argument in tcx.substs_args(substs) {
            match argument {
                GenericArg::Type(ty) => {
                    if let Some(name) = self.type_forward_reference(owner, current, self_param, ty)
                    {
                        return Some(name);
                    }
                }
                GenericArg::Const(value) => {
                    if let Some(name) =
                        self.const_arg_forward_reference(owner, current, self_param, value, seen)
                    {
                        return Some(name);
                    }
                }
            }
        }
        None
    }

    fn const_arg_forward_reference(
        &self,
        owner: DefId,
        current: u32,
        self_param: Option<ParamTyId>,
        value: ConstArg,
        seen: &mut FxHashMap<DefId, ()>,
    ) -> Option<String> {
        let tcx = self.hir.ty_ctxt();
        match value {
            ConstArg::Param(param) => {
                let data = tcx.const_param_data(param);
                if data.owner == owner && data.index < current {
                    None
                } else {
                    Some(self.interner.resolve(data.name).to_owned())
                }
            }
            ConstArg::Unevaluated { def, .. } => {
                self.const_expr_forward_reference(owner, current, self_param, def, seen)
            }
            ConstArg::Value { ty, .. } => {
                self.type_forward_reference(owner, current, self_param, ty)
            }
            ConstArg::Hole { ty } => self.type_forward_reference(owner, current, self_param, ty),
            ConstArg::Infer(_) | ConstArg::Error => None,
        }
    }

    /// Substitutes the captured arguments of a default const expression.
    ///
    /// A default is lowered in its owner's full generic scope, so its captured
    /// identity list names parameters declared at or after the default itself.
    /// Those parameters cannot be referenced by a valid default (the forward
    /// reference check rejects that); they still need a closed placeholder so
    /// the expression can be evaluated when the default is used.
    fn fill_const_expr_args(&self, captured: SubstsId, previous: SubstsId) -> SubstsId {
        let tcx = self.hir.ty_ctxt();
        let previous_args = tcx.substs_args(previous);
        let mapped: Vec<GenericArg> = tcx
            .substs_args(captured)
            .into_iter()
            .map(|argument| self.fill_captured_arg(argument, &previous_args))
            .collect();
        tcx.generic_substs(&mapped)
    }

    fn fill_captured_arg(&self, argument: GenericArg, previous: &[GenericArg]) -> GenericArg {
        let tcx = self.hir.ty_ctxt();
        match argument {
            GenericArg::Type(ty) => {
                let in_range =
                    tcx.free_params(ty)
                        .into_iter()
                        .all(|param| (tcx.param_data(param).index as usize) < previous.len())
                        && tcx.free_const_params(ty).into_iter().all(|param| {
                            (tcx.const_param_data(param).index as usize) < previous.len()
                        });
                if in_range {
                    GenericArg::Type(tcx.substitute(ty, tcx.generic_substs(previous)))
                } else {
                    GenericArg::Type(tcx.error_ty())
                }
            }
            GenericArg::Const(ConstArg::Param(param)) => {
                let data = tcx.const_param_data(param);
                let index = data.index as usize;
                match previous.get(index).copied() {
                    Some(GenericArg::Const(value)) => GenericArg::Const(value),
                    Some(GenericArg::Type(_)) => GenericArg::Const(ConstArg::Error),
                    None => GenericArg::Const(neutral_const(tcx, data.ty)),
                }
            }
            GenericArg::Const(ConstArg::Unevaluated { def, args }) => {
                let args = self.fill_const_expr_args(args, tcx.generic_substs(previous));
                GenericArg::Const(ConstArg::Unevaluated { def, args })
            }
            GenericArg::Const(ConstArg::Hole { ty }) => GenericArg::Const(neutral_const(tcx, ty)),
            GenericArg::Const(ConstArg::Infer(_)) => GenericArg::Const(ConstArg::Error),
            other => other,
        }
    }

    /// Describes one declaration and parameter for a cycle path.
    fn describe_default(&self, (owner, position): (DefId, usize)) -> String {
        let owner_name = self.hir.definitions().name(owner);
        let parameter = self.hir.generics(owner).and_then(|generics| {
            let offset = usize::from(generics.params.first().is_some_and(|param| param.is_self));
            generics
                .params
                .get(offset + position)
                .map(|param| param.name)
        });
        match parameter {
            Some(name) => format!(
                "`{}::{}`",
                self.interner.resolve(owner_name),
                self.interner.resolve(name)
            ),
            None => format!("`{}`", self.interner.resolve(owner_name)),
        }
    }

    fn lower_owner_bounds(&mut self, pending: &super::PendingBounds) {
        let owner = pending.owner;
        let saved_unit = self.saved_unit();
        self.enter_unit(pending.unit);
        let levels = self.push_generic_scope(owner);
        let saved = self.self_ty;

        let Some(mut generics) = self.hir.generics(owner) else {
            self.pop_generic_scope(levels);
            self.restore_unit(saved_unit);
            return;
        };
        if let Some(self_ty) = pending.self_ty {
            self.self_ty = Some(self_ty);
        }

        let offset = usize::from(generics.params.first().is_some_and(|param| param.is_self));
        let mut relaxed_spans: FxHashMap<ParamTyId, Span> = FxHashMap::default();
        for (position, declaration_id) in pending.params.params.iter().enumerate() {
            let declaration = self.ast.generic_param(*declaration_id);
            let AstGenericParamKind::Type { bounds, .. } = &declaration.kind else {
                continue;
            };
            let bounds = bounds.clone();
            let parameter = &generics.params[offset + position];
            let Some(type_param) = parameter.ty_param() else {
                continue;
            };
            let target = self.hir.ty_ctxt().param_ty(type_param);
            self.record_relaxed_bounds(target, &bounds, &mut relaxed_spans);
            let lowered = self.lower_bound_ids(target, &bounds, true);
            merge_bounds(&mut generics.params[offset + position].bounds, lowered);
        }

        // Supertraits are bounds on the implicit `Self` parameter, so they go
        // through the same environment as inline and where-clause bounds.
        if let Some(position) = generics.params.iter().position(|param| param.is_self)
            && let Some(self_param) = generics.params[position].ty_param()
        {
            let target = self.hir.ty_ctxt().param_ty(self_param);
            let mut lowered = Vec::with_capacity(pending.supertraits.len());
            for path in &pending.supertraits {
                if let Some(bound) = self.lower_trait_bound(target, path)
                    && !lowered.contains(&bound)
                {
                    lowered.push(bound);
                }
            }
            merge_bounds(&mut generics.params[position].bounds, lowered);
        }

        let mut extra: FxHashMap<ParamTyId, Vec<Bound>> = FxHashMap::default();
        let mut env = ParamEnv::new();
        for predicate in &pending.where_clause.predicates {
            let target = self.lower_type(predicate.ty);
            let TyKind::Param(param) = self.hir.ty_ctxt().kind(target) else {
                if !matches!(self.hir.ty_ctxt().kind(target), TyKind::Error) {
                    if self.has_relaxed_bound(&predicate.bounds) {
                        self.error(
                            codes::E2099,
                            predicate.span,
                            "`?Sized` is only allowed on a generic type parameter",
                        )
                        .help("move the relaxation to the parameter declaration, such as `<T: ?Sized>`")
                        .emit();
                    } else {
                        self.error(
                            codes::E2062,
                            predicate.span,
                            "a where clause may only constrain a type parameter",
                        )
                        .help("move the bound to a type parameter, or remove the predicate")
                        .emit();
                    }
                    let _ = self.lower_bound_ids(target, &predicate.bounds, false);
                }
                continue;
            };
            let is_self = generics
                .params
                .iter()
                .any(|parameter| parameter.is_self && parameter.ty_param() == Some(param));
            if is_self && self.has_relaxed_bound(&predicate.bounds) {
                self.error(
                    codes::E2099,
                    predicate.span,
                    "`?Sized` on `Self` is not supported in this item",
                )
                .help("relax the generic parameter that stores the value, or keep `Self` sized")
                .emit();
            }
            self.record_relaxed_bounds(target, &predicate.bounds, &mut relaxed_spans);
            let lowered = self.lower_bound_ids(target, &predicate.bounds, !is_self);
            merge_bounds(extra.entry(param).or_default(), lowered);
        }

        for parameter in &mut generics.params {
            let Some(type_param) = parameter.ty_param() else {
                continue;
            };
            if let Some(bounds) = extra.remove(&type_param) {
                merge_bounds(&mut parameter.bounds, bounds);
            }
        }
        if !extra.is_empty() {
            for parameter in &generics.params {
                let Some(type_param) = parameter.ty_param() else {
                    continue;
                };
                if let Some(bounds) = extra.remove(&type_param) {
                    env.insert(type_param, bounds);
                }
            }
        }
        for parameter in &generics.params {
            let Some(type_param) = parameter.ty_param() else {
                continue;
            };
            let sizedness = if parameter.is_self {
                Sizedness::Sized
            } else {
                final_sizedness(&parameter.bounds)
            };
            self.hir
                .ty_ctxt_mut()
                .set_param_sizedness(type_param, sizedness);
        }
        let mut outlives: Vec<(seal_ty::RegionParamId, seal_ty::RegionParamId)> = Vec::new();
        for declaration in &pending.params.regions {
            let Some(longer) = generics.region_by_name(declaration.name, declaration.ctx) else {
                continue;
            };
            for bound in &declaration.bounds {
                self.lower_outlives(longer, *bound, bound.span, &mut outlives);
            }
        }
        for predicate in &pending.where_clause.outlives {
            let longer = self.lower_region(Some(predicate.longer));
            let shorter = self.lower_region(Some(predicate.shorter));
            match (longer.param(), shorter.param()) {
                (Some(longer), Some(shorter)) => outlives.push((longer, shorter)),
                (None, _) if longer.is_static() => {}
                _ => {
                    self.error(
                        codes::E3150,
                        predicate.span,
                        "an outlives bound must relate two declared regions",
                    )
                    .help("write `where 'longer: 'shorter` with regions the item declares")
                    .emit();
                }
            }
        }
        generics.outlives = outlives;
        self.validate_function_trait_results(owner, &generics);
        self.hir.ty_ctxt_mut().insert_generics(generics);

        for parameter in self.hir.ty_ctxt().flattened_generics(owner) {
            let Some(type_param) = parameter.ty_param() else {
                continue;
            };
            let mut merged = Vec::new();
            merge_bounds(&mut merged, parameter.bounds.clone());
            if let Some(bounds) = extra.remove(&type_param) {
                merge_bounds(&mut merged, bounds);
            }
            let mut local = Vec::new();
            merge_bounds(&mut local, env.bounds(type_param).to_vec());
            merge_bounds(&mut merged, local);
            if !merged.is_empty() {
                env.insert(type_param, merged);
            }
        }
        self.hir.ty_ctxt_mut().set_param_env(owner, env);

        self.self_ty = saved;
        self.pop_generic_scope(levels);
        self.restore_unit(saved_unit);
    }

    /// Records one inline outlives bound, reporting a malformed one.
    fn lower_outlives(
        &mut self,
        longer: seal_ty::RegionParamId,
        bound: seal_ast::Region,
        span: Span,
        outlives: &mut Vec<(seal_ty::RegionParamId, seal_ty::RegionParamId)>,
    ) {
        let shorter = self.lower_region(Some(bound));
        match shorter.param() {
            Some(shorter) => outlives.push((longer, shorter)),
            None if shorter.is_static() => {}
            None => {
                self.error(
                    codes::E3150,
                    span,
                    "an outlives bound must name a declared region",
                )
                .help("write a region parameter after `:`, or remove the bound")
                .emit();
            }
        }
    }

    fn lower_bound_ids(
        &mut self,
        target: TyId,
        ids: &[seal_ast::BoundId],
        allow_relaxed: bool,
    ) -> Vec<Bound> {
        let mut bounds = Vec::new();
        let mut seen = FxHashSet::default();
        for &id in ids {
            if let Some(bound) = self.lower_bound(target, id, allow_relaxed) {
                if seen.insert(bound) {
                    bounds.push(bound);
                }
            }
        }
        bounds
    }

    fn lower_bound(
        &mut self,
        target: TyId,
        id: seal_ast::BoundId,
        allow_relaxed: bool,
    ) -> Option<Bound> {
        match self.ast.bound(id).kind.clone() {
            BoundKind::Copy => Some(Bound::Copy),
            BoundKind::Sized { relaxed } => {
                if relaxed && !allow_relaxed {
                    return None;
                }
                Some(Bound::Sized { relaxed })
            }
            BoundKind::Trait(path) => self.lower_trait_bound(target, &path),
        }
    }

    /// Reports duplicate `?Sized` bounds across inline and `where` positions.
    ///
    /// The parser catches duplicates inside one bound list. This pass catches a
    /// relaxation written once inline and again in a `where` predicate, which is
    /// the case that reaches lowering as two independent lists.
    fn record_relaxed_bounds(
        &mut self,
        target: TyId,
        bounds: &[seal_ast::BoundId],
        seen: &mut FxHashMap<ParamTyId, Span>,
    ) {
        let TyKind::Param(param) = self.hir.ty_ctxt().kind(target) else {
            return;
        };
        for &id in bounds {
            let bound = self.ast.bound(id);
            if !matches!(bound.kind, BoundKind::Sized { relaxed: true }) {
                continue;
            }
            if let Some(first) = seen.insert(param, bound.span) {
                self.error(
                    codes::E2098,
                    bound.span,
                    "the `?Sized` relaxation is written more than once",
                )
                .secondary(first, "first written here")
                .help("keep one `?Sized` bound")
                .emit();
            }
        }
    }

    fn has_relaxed_bound(&self, bounds: &[seal_ast::BoundId]) -> bool {
        bounds
            .iter()
            .any(|id| matches!(self.ast.bound(*id).kind, BoundKind::Sized { relaxed: true }))
    }

    /// Rechecks function-trait results after every parameter has its final
    /// sizedness. The result type is returned by value, so a relaxed parameter
    /// is not a valid result even though it is valid behind a pointer.
    fn validate_function_trait_results(&mut self, owner: DefId, generics: &Generics) {
        let span = self.hir.definitions().get(owner).span;
        for parameter in &generics.params {
            for bound in &parameter.bounds {
                let Bound::Trait(trait_ref) = bound else {
                    continue;
                };
                if self.hir.fn_trait_kind(trait_ref.trait_def).is_none() {
                    continue;
                }
                let args = self.hir.ty_ctxt().type_args(trait_ref.args);
                let Some(output) = args.get(1).copied() else {
                    continue;
                };
                if self.hir.ty_ctxt().is_sized(output)
                    || matches!(self.hir.ty_ctxt().kind(output), TyKind::Error)
                {
                    continue;
                }
                let name = self.hir.fn_trait_kind(trait_ref.trait_def);
                let name = name.map_or("function trait", |kind| kind.as_str());
                let display = self.display_ty(output);
                self.error(
                    codes::E3096,
                    span,
                    format!("the result `{display}` of `{name}` must be sized"),
                )
                .help("return the value behind a pointer, or use a sized result type")
                .emit();
            }
        }
    }

    fn lower_trait_bound(&mut self, target: TyId, path: &TraitPath) -> Option<Bound> {
        let lowered = self.lower_bound_trait_path(path, Some(target))?;
        let trait_def = lowered.trait_def;
        if self.hir.is_drop_trait(trait_def) {
            let name = self.interner.resolve(path.name);
            self.error(
                codes::E3064,
                path.name_span,
                format!("`{name}` cannot be used as a trait bound"),
            )
            .help(
                "implement `Drop` for the concrete type instead; the destructor runs automatically when a value goes out of scope",
            )
            .emit();
            return None;
        }
        Some(Bound::Trait(
            TraitRef::new(trait_def, target, lowered.args)
                .with_bindings(lowered.bindings)
                .with_regions(lowered.regions),
        ))
    }

    /// Lowers the associated-type bindings of a trait path.
    ///
    /// Every name must be declared by the trait itself: a supertrait's
    /// associated type belongs to the supertrait and cannot be bound through
    /// the sub-trait. A duplicate name in one path is rejected before interning.
    /// An invalid binding is reported and left out, so the rest of the path stays
    /// usable.
    fn lower_trait_bindings(&mut self, trait_def: DefId, args: Option<&GenericArgs>) -> BindingsId {
        let Some(args) = args else {
            return self.hir.ty_ctxt().empty_bindings();
        };
        if args.bindings.is_empty() {
            return self.hir.ty_ctxt().empty_bindings();
        }
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(trait_def))
            .to_owned();
        let mut entries: Vec<(DefId, TyId)> = Vec::new();
        let mut seen: Vec<(DefId, Span)> = Vec::new();
        for binding in &args.bindings {
            let Some(assoc) = self.assoc_def_of(trait_def, binding.name) else {
                self.report_unknown_assoc_binding(trait_def, &trait_name, binding);
                continue;
            };
            if let Some((_, first)) = seen.iter().find(|(existing, _)| *existing == assoc) {
                self.error(
                    codes::E3124,
                    binding.name_span,
                    format!(
                        "the associated type `{}` is bound twice in one trait path",
                        self.interner.resolve(binding.name)
                    ),
                )
                .secondary(*first, "first bound here")
                .help("keep one binding for each associated type")
                .emit();
                continue;
            }
            seen.push((assoc, binding.name_span));
            let lowered = self.lower_type_inner(binding.ty, true, false);
            entries.push((assoc, lowered));
        }
        self.hir.ty_ctxt().bindings(&entries)
    }

    /// Lowers the associated-type bindings of a trait object.
    ///
    /// A trait object may bind an associated type declared by any trait in the
    /// object's supertrait graph, not only by the principal trait. The binding is
    /// stored on the object and reaches the declaring supertrait through
    /// [`seal_ty::TyCtxt::instantiate_supertrait`].
    fn lower_object_bindings(
        &mut self,
        trait_def: DefId,
        args: Option<&GenericArgs>,
    ) -> BindingsId {
        let Some(args) = args else {
            return self.hir.ty_ctxt().empty_bindings();
        };
        if args.bindings.is_empty() {
            return self.hir.ty_ctxt().empty_bindings();
        }
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(trait_def))
            .to_owned();
        let mut entries: Vec<(DefId, TyId)> = Vec::new();
        let mut seen: Vec<(DefId, Span)> = Vec::new();
        for binding in &args.bindings {
            let declaring = self.object_assoc_candidates(trait_def, binding.name);
            let assoc = match declaring.as_slice() {
                [assoc] => *assoc,
                [] => {
                    self.report_unknown_assoc_binding(trait_def, &trait_name, binding);
                    continue;
                }
                found => {
                    let name = self.interner.resolve(binding.name).to_owned();
                    let owners = found
                        .iter()
                        .filter_map(|assoc| self.hir.ty_ctxt().assoc_type_trait(*assoc))
                        .map(|trait_def| {
                            format!(
                                "`{}`",
                                self.interner
                                    .resolve(self.hir.definitions().name(trait_def))
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.error(
                        codes::E3125,
                        binding.name_span,
                        format!(
                            "the trait object's path binds `{name}` through more than one supertrait"
                        ),
                    )
                    .help(format!(
                        "the associated type is declared by {owners}; bind it through a trait object that names one of them"
                    ))
                    .emit();
                    continue;
                }
            };
            if let Some((_, first)) = seen.iter().find(|(existing, _)| *existing == assoc) {
                self.error(
                    codes::E3124,
                    binding.name_span,
                    format!(
                        "the associated type `{}` is bound twice in one trait path",
                        self.interner.resolve(binding.name)
                    ),
                )
                .secondary(*first, "first bound here")
                .help("keep one binding for each associated type")
                .emit();
                continue;
            }
            seen.push((assoc, binding.name_span));
            let lowered = self.lower_type_inner(binding.ty, true, false);
            entries.push((assoc, lowered));
        }
        self.hir.ty_ctxt().bindings(&entries)
    }

    /// Returns the associated types named `name` in a trait object's graph.
    ///
    /// The search follows every reachable supertrait and stops on cycles. More
    /// than one definition means the written name is ambiguous.
    fn object_assoc_candidates(&self, trait_def: DefId, name: Symbol) -> Vec<DefId> {
        let mut found = Vec::new();
        let mut seen = FxHashSet::default();
        self.collect_object_assoc_candidates(trait_def, name, &mut found, &mut seen);
        found
    }

    fn collect_object_assoc_candidates(
        &self,
        trait_def: DefId,
        name: Symbol,
        found: &mut Vec<DefId>,
        seen: &mut FxHashSet<DefId>,
    ) {
        if !seen.insert(trait_def) {
            return;
        }
        if let Some(assoc) = self.assoc_def_of(trait_def, name) {
            found.push(assoc);
        }
        let Some(declaration) = self.hir.ty_ctxt().trait_def(trait_def) else {
            return;
        };
        for supertrait in &declaration.supertraits {
            self.collect_object_assoc_candidates(supertrait.trait_def, name, found, seen);
        }
    }

    /// Reports a binding that names an associated type of another trait.
    fn report_unknown_assoc_binding(
        &mut self,
        trait_def: DefId,
        trait_name: &str,
        binding: &seal_ast::AssocBinding,
    ) {
        let name = self.interner.resolve(binding.name).to_owned();
        if let Some(owner) = self.supertrait_declaring(trait_def, binding.name) {
            let owner = self
                .interner
                .resolve(self.hir.definitions().name(owner))
                .to_owned();
            self.error(
                codes::E3125,
                binding.name_span,
                format!("the trait `{trait_name}` does not declare the associated type `{name}`"),
            )
            .help(format!(
                "`{name}` belongs to the supertrait `{owner}`; bound it there, as in \
                 `{owner}<{name} = Type>`"
            ))
            .emit();
        } else {
            self.error(
                codes::E3125,
                binding.name_span,
                format!("the trait `{trait_name}` does not declare the associated type `{name}`"),
            )
            .help("check the spelling against the trait declaration")
            .emit();
        }
    }

    /// Returns the supertrait of `trait_def` that declares `name`.
    ///
    /// A supertrait's associated type belongs to the supertrait, so a path that
    /// binds it must name that trait. Finding the owner lets the diagnostic say
    /// which trait the name came from instead of only rejecting it.
    pub(super) fn supertrait_declaring(&self, trait_def: DefId, name: Symbol) -> Option<DefId> {
        let declaration = self.hir.ty_ctxt().trait_def(trait_def)?;
        for supertrait in &declaration.supertraits {
            let Some(definition) = self.hir.ty_ctxt().trait_def(supertrait.trait_def) else {
                continue;
            };
            if definition.assoc_type(name).is_some() {
                return Some(supertrait.trait_def);
            }
        }
        None
    }

    /// Lowers a trait path used in a bound, supertrait, impl header, or object.
    ///
    /// `self_ty` is the concrete self type for a bound or impl header. `None`
    /// means a trait object is being built, where the implicit `Self` has no
    /// concrete value: a default that mentions `Self` cannot be expanded and is
    /// rejected, asking for the argument explicitly.
    pub(super) fn lower_bound_trait_path(
        &mut self,
        path: &TraitPath,
        self_ty: Option<TyId>,
    ) -> Option<LoweredTraitPath> {
        // A bound names a trait, not data: the region of the value belongs to
        // the reference type or to the object, never to the requirement.
        if let Some(region) = path.region {
            self.error(
                codes::E3152,
                region.span,
                "a region cannot be written on a bound",
            )
            .help("write the region on the reference type, or on the trait object it describes")
            .emit();
        }
        let resolved = if path.segments.is_empty() {
            self.trait_def(path.name, path.name_span, path.ctx)
        } else {
            match self.qualified_trait_def(path) {
                Ok(definition) => Some(definition),
                Err(TraitPathMiss::Path) => return None,
                Err(TraitPathMiss::Type(name, span)) => {
                    let name = self.interner.resolve(name);
                    self.error(codes::E2060, span, format!("`{name}` is not a trait"))
                        .help("declare the requirement as a trait, then implement it")
                        .emit();
                    return None;
                }
                Err(TraitPathMiss::Unknown(name, span)) => {
                    let name = self.interner.resolve(name);
                    self.error(
                        codes::E2057,
                        span,
                        format!("cannot find trait `{name}` in this module"),
                    )
                    .help("declare the trait, or check its spelling")
                    .emit();
                    return None;
                }
            }
        };
        let Some(trait_def) = resolved else {
            let name = self.interner.resolve(path.name);
            if self.type_exists(path.name) || self.value_exists(path.name) {
                self.error(
                    codes::E2060,
                    path.name_span,
                    format!("`{name}` is not a trait"),
                )
                .help("declare the requirement as a trait, then implement it")
                .emit();
            } else {
                self.error(
                    codes::E2057,
                    path.name_span,
                    format!("cannot find trait `{name}` in this scope"),
                )
                .help("declare the trait, or check its spelling")
                .emit();
            }
            if let Some(args) = &path.args {
                for argument in &args.args {
                    if let AstGenericArg::Type(ty) = argument {
                        let _ = self.lower_type_inner(*ty, true, false);
                    }
                }
            }
            return None;
        };
        self.warn_deprecated(trait_def, path.name_span);
        let regions = self.instance_region_arguments(trait_def, path.args.as_ref(), path.name_span);
        let bindings = if self_ty.is_none() {
            self.lower_object_bindings(trait_def, path.args.as_ref())
        } else {
            self.lower_trait_bindings(trait_def, path.args.as_ref())
        };
        if let Some(kind) = self.hir.fn_trait_kind(trait_def) {
            return self
                .lower_fn_trait_arguments(kind, path)
                .map(|args| LoweredTraitPath {
                    trait_def,
                    args,
                    bindings,
                    regions,
                });
        }
        let generics = self.hir.generics(trait_def);
        let self_param = generics.as_ref().and_then(|generics| {
            generics
                .params
                .first()
                .filter(|param| param.is_self)
                .and_then(GenericParamDef::ty_param)
        });
        let Some(self_param) = self_param else {
            let expected = generics.as_ref().map_or(0, |generics| generics.len());
            let args =
                self.lower_type_arguments(path.args.as_ref(), expected, true, path.name_span)?;
            return Some(LoweredTraitPath {
                trait_def,
                args,
                bindings,
                regions,
            });
        };
        let (prefix, placeholder) = match self_ty {
            Some(self_ty) => (vec![self_ty], false),
            None => (vec![self.hir.ty_ctxt().param_ty(self_param)], true),
        };
        let args = self.complete_type_arguments(
            trait_def,
            &prefix,
            path.args.as_ref(),
            true,
            path.name_span,
        )?;

        if placeholder {
            let explicit = path.args.as_ref().map_or(0, |args| args.args.len());
            let arguments = self.hir.ty_ctxt().substs_args(args);
            for argument in arguments.iter().skip(explicit) {
                let mentions_self = match argument {
                    GenericArg::Type(ty) => {
                        self.hir.ty_ctxt().free_params(*ty).contains(&self_param)
                    }
                    GenericArg::Const(_) => false,
                };
                if mentions_self {
                    let name = self.interner.resolve(path.name);
                    self.error(
                        codes::E3119,
                        path.name_span,
                        format!(
                            "the trait object `dyn {name}` needs every defaulted argument \
                             explicitly when its default mentions `Self`"
                        ),
                    )
                    .help("write the trait argument explicitly, as in `dyn Trait<Type>`")
                    .emit();
                    return None;
                }
            }
        }
        Some(LoweredTraitPath {
            trait_def,
            args,
            bindings,
            regions,
        })
    }

    /// Lowers and validates the two arguments of a function trait.
    ///
    /// The sugar always supplies a tuple of parameter types and a result type.
    /// The explicit spelling has to follow the same shape: the first argument
    /// must be a tuple (or `()`), and the result must be `Sized`.
    fn lower_fn_trait_arguments(
        &mut self,
        kind: seal_ty::ClosureKind,
        path: &TraitPath,
    ) -> Option<seal_ty::SubstsId> {
        let name = kind.as_str();
        let Some(args) = &path.args else {
            self.error(
                codes::E3096,
                path.name_span,
                format!("the function trait `{name}` needs argument and result types"),
            )
            .help(format!("write the bound as `{name}(A, B) -> R`"))
            .emit();
            return None;
        };
        if args.args.len() != 2 {
            self.error(
                codes::E3096,
                args.span,
                format!(
                    "the function trait `{name}` takes two type arguments, a tuple of parameters and a result, but {} were supplied",
                    args.args.len()
                ),
            )
            .help(format!("write the bound as `{name}(A, B) -> R`"))
            .emit();
            for argument in &args.args {
                if let AstGenericArg::Type(ty) = argument {
                    let _ = self.lower_type_inner(*ty, true, false);
                }
            }
            return None;
        }
        let mut lowered: Vec<TyId> = Vec::with_capacity(args.args.len());
        for argument in &args.args {
            match argument {
                AstGenericArg::Type(ty) => {
                    lowered.push(self.lower_type_inner(*ty, true, false));
                }
                AstGenericArg::Const(expr) => {
                    let span = self.ast.expr(*expr).span;
                    self.error(
                        codes::E3157,
                        span,
                        "a function trait takes type arguments only",
                    )
                    .emit();
                    return None;
                }
            }
        }
        let parameters = lowered[0];
        if !matches!(
            self.hir.ty_ctxt().kind(parameters),
            TyKind::Tuple(_) | TyKind::Unit
        ) {
            let display = self.display_ty(parameters);
            self.error(
                codes::E3096,
                args.span,
                format!(
                    "the first argument of `{name}` must be a tuple of parameter types, found `{display}`"
                ),
            )
            .help(format!("write the bound as `{name}(A, B) -> R`, or remove the bound"))
            .emit();
            return None;
        }
        Some(self.hir.ty_ctxt().substs(&lowered))
    }

    /// Builds the semantic declaration of every trait from its lowered bounds
    /// and method signatures.
    ///
    /// Trait signatures keep `Self` as the trait's first parameter. A concrete
    /// type is substituted only when an implementation is validated.
    pub(super) fn build_trait_definitions(&mut self) {
        let traits = self.trait_items.clone();
        for (item, trait_def) in traits {
            self.enter_unit(item.unit);
            let Some(generics) = self.hir.generics(trait_def) else {
                continue;
            };
            let Some(order) = self.trait_method_order.get(&trait_def).cloned() else {
                continue;
            };
            let name = self.hir.definitions().name(trait_def);
            let mut methods = Vec::new();
            for method_name in order {
                let Some(raw) = self.trait_methods.get(&(trait_def, method_name)).cloned() else {
                    continue;
                };
                let levels = self.push_generic_scope(raw.def);
                let params = raw
                    .params
                    .iter()
                    .map(|(ty, _)| self.lower_type(*ty))
                    .collect();
                let ret = match raw.ret {
                    Some(ty) => self.lower_type(ty),
                    None => self.hir.ty_ctxt().unit_ty(),
                };
                self.pop_generic_scope(levels);
                let method_generics = self
                    .hir
                    .generics(raw.def)
                    .unwrap_or_else(|| Generics::new(raw.def, Some(trait_def), Vec::new()));
                let receiver = raw.receiver.map(|receiver| seal_ty::TraitMethodReceiver {
                    reference: match receiver {
                        crate::ReceiverKind::Value => None,
                        crate::ReceiverKind::Shared => Some(seal_ty::RefKind::Shared),
                        crate::ReceiverKind::Exclusive => Some(seal_ty::RefKind::Exclusive),
                    },
                });
                methods.push(
                    seal_ty::TraitMethodDef::new(
                        raw.def,
                        raw.name,
                        seal_ty::GenericSignature::new(params, ret),
                        method_generics,
                        receiver,
                    )
                    .with_body(raw.body.is_some())
                    .with_unsafe(raw.is_unsafe),
                );
            }

            // A region parameter of a trait promises the loans a method result
            // borrows from. A parameter no method signature mentions promises
            // nothing, exactly as a field type does for an aggregate.
            let mut mentioned: Vec<seal_ty::TyId> = Vec::new();
            for method in &methods {
                mentioned.extend(method.signature.params.iter().copied());
                mentioned.push(method.signature.ret);
            }
            self.check_region_parameters_used(trait_def, &mentioned);

            let self_param = generics
                .params
                .iter()
                .find(|parameter| parameter.is_self)
                .and_then(GenericParamDef::ty_param);
            // Every method declared by the trait has the implicit `Self: Trait`
            // bound, not only a method with a default body: a signature-only
            // method may name `Self::Name` just as well, and its environment is
            // the only place that bound can come from.
            let method_defs: Vec<seal_def::DefId> =
                methods.iter().map(|method| method.def).collect();
            let trait_arguments: Vec<GenericArg> = generics
                .params
                .iter()
                .filter(|parameter| !parameter.is_self)
                .map(|parameter| match parameter.kind {
                    GenericParamKind::Type(param) => {
                        GenericArg::Type(self.hir.ty_ctxt().param_ty(param))
                    }
                    GenericParamKind::Const { param, .. } => {
                        GenericArg::Const(ConstArg::Param(param))
                    }
                })
                .collect();
            let trait_args = self.hir.ty_ctxt().generic_substs(&trait_arguments);
            let mut supertraits = Vec::new();
            if let Some(self_param) = self_param {
                for bound in self.hir.param_env(trait_def).bounds(self_param) {
                    if let Bound::Trait(trait_ref) = bound {
                        if !supertraits.contains(trait_ref) {
                            supertraits.push(*trait_ref);
                        }
                    }
                }
            }
            let assoc_types = self.build_assoc_types(trait_def, &generics);
            let assoc_consts = self.build_assoc_consts(trait_def, &generics);
            self.hir.ty_ctxt_mut().insert_trait_def(
                seal_ty::TraitDef::new(trait_def, name, generics, supertraits, methods)
                    .with_assoc_types(assoc_types)
                    .with_assoc_consts(assoc_consts),
            );

            // A method may call any method of its own trait through `self`, and a
            // signature may name `Self::Name`. The implicit `Self: Trait` bound is
            // visible while checking that member, but it is not a declared bound:
            // keeping it out of `Generics` leaves coherence, object safety, and the
            // trait's own supertrait list unchanged.
            if let Some(self_param) = self_param {
                let self_ty = self.hir.ty_ctxt().param_ty(self_param);
                let trait_ref = seal_ty::TraitRef::new(trait_def, self_ty, trait_args);
                for method in method_defs {
                    let mut env = self.hir.param_env(method);
                    let already = env.bounds(self_param).iter().any(|bound| {
                        matches!(bound, Bound::Trait(existing) if existing.trait_def == trait_def && existing.self_ty == self_ty)
                    });
                    if !already {
                        env.insert(self_param, vec![Bound::Trait(trait_ref)]);
                        self.hir.ty_ctxt_mut().set_param_env(method, env);
                    }
                }
            }
        }
    }

    /// Builds the semantic declaration of every associated type of one trait.
    ///
    /// Each declaration's bounds constrain the type an implementation chooses, so
    /// they are lowered against the projection `<Self as Trait<..>>::Name` and
    /// kept on the declaration. The projection is the only self type that is
    /// meaningful before an implementation is selected.
    fn build_assoc_types(&mut self, trait_def: DefId, generics: &Generics) -> Vec<AssocTypeDef> {
        let Some(order) = self.trait_assoc_types.get(&trait_def).cloned() else {
            return Vec::new();
        };
        let Some(self_param) = generics
            .params
            .iter()
            .find(|parameter| parameter.is_self)
            .and_then(GenericParamDef::ty_param)
        else {
            return Vec::new();
        };
        let trait_arguments: Vec<GenericArg> = generics
            .params
            .iter()
            .filter(|parameter| !parameter.is_self)
            .map(|parameter| match parameter.kind {
                GenericParamKind::Type(param) => {
                    GenericArg::Type(self.hir.ty_ctxt().param_ty(param))
                }
                GenericParamKind::Const { param, .. } => GenericArg::Const(ConstArg::Param(param)),
            })
            .collect();
        let trait_substs = self.hir.ty_ctxt().generic_substs(&trait_arguments);
        let levels = self.push_generic_scope(trait_def);
        let saved = self
            .self_ty
            .replace(self.hir.ty_ctxt().param_ty(self_param));

        let mut declarations = Vec::with_capacity(order.len());
        for name in order {
            let Some(definition) = self.trait_assoc_def(trait_def, name) else {
                continue;
            };
            let item = self.trait_assoc_items.get(&(trait_def, name)).copied();
            let bounds = item
                .and_then(|item| match &self.ast_of(item).item(item.id).kind {
                    ItemKind::AssocTypeDecl(declaration) => Some(declaration.bounds.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let projection = self.hir.ty_ctxt().projection_ty(
                definition,
                self.hir.ty_ctxt().param_ty(self_param),
                trait_substs,
            );
            let declared = self
                .hir
                .generics(definition)
                .unwrap_or_else(|| Generics::new(definition, Some(trait_def), Vec::new()));
            let mut declaration = AssocTypeDef::new(definition, name, declared);
            for bound in self.lower_bound_ids(projection, &bounds, true) {
                declaration = declaration.with_bound(bound);
            }
            declarations.push(declaration);
        }

        self.self_ty = saved;
        self.pop_generic_scope(levels);
        declarations
    }

    /// Builds the semantic declaration of every associated constant of one
    /// trait.
    ///
    /// The declared type is lowered here, with the trait's own generic scope and
    /// `Self` in place, because only a default carries a body: a required
    /// declaration has nothing else to hold the type, and type checking compares
    /// every implementation against it. Whether a default exists is answered by
    /// the HIR flag the declarations already carry, so it is not duplicated here.
    fn build_assoc_consts(&mut self, trait_def: DefId, generics: &Generics) -> Vec<AssocConstDef> {
        let declarations = self.hir.trait_consts(trait_def).to_vec();
        if declarations.is_empty() {
            return Vec::new();
        }
        let Some(self_param) = generics
            .params
            .iter()
            .find(|parameter| parameter.is_self)
            .and_then(GenericParamDef::ty_param)
        else {
            return Vec::new();
        };
        let levels = self.push_generic_scope(trait_def);
        let saved = self
            .self_ty
            .replace(self.hir.ty_ctxt().param_ty(self_param));

        let mut built = Vec::with_capacity(declarations.len());
        for (name, definition) in declarations {
            let Some(item) = self.assoc_const_item(definition) else {
                continue;
            };
            let declared = match &self.ast_of(item).item(item.id).kind {
                ItemKind::AssocConst(declaration) => declaration.ty,
                _ => continue,
            };
            let ty = self.lower_type(declared);
            built.push(AssocConstDef::new(definition, name, ty));
        }

        self.self_ty = saved;
        self.pop_generic_scope(levels);
        built
    }

    /// Returns the syntax of one associated constant declaration.
    ///
    /// Trait declarations and implementation definitions are collected into the
    /// same list, so the owner is checked through the definition instead of the
    /// item kind of the caller's loop.
    pub(super) fn assoc_const_item(&self, definition: DefId) -> Option<super::ItemRef> {
        self.assoc_const_items
            .iter()
            .find_map(|(item, candidate)| (*candidate == definition).then_some(*item))
    }

    /// Returns the definition of the associated type `name` declared by `trait_def`.
    pub(super) fn trait_assoc_def(&self, trait_def: DefId, name: Symbol) -> Option<DefId> {
        self.trait_assoc_defs.get(&(trait_def, name)).copied()
    }

    /// Returns the definition a trait path may name as an associated type.
    ///
    /// The syntactic registry is authoritative while lowering: a trait's method
    /// signatures and an implementation's header are lowered before the semantic
    /// `TraitDef` exists, so `Self::Name` has to resolve from the declaration
    /// alone. Once the definition is built the two agree, and the fallback keeps
    /// a declaration reached from another module working.
    pub(super) fn assoc_def_of(&self, trait_def: DefId, name: Symbol) -> Option<DefId> {
        if let Some(definition) = self.trait_assoc_def(trait_def, name) {
            return Some(definition);
        }
        self.hir
            .ty_ctxt()
            .trait_def(trait_def)?
            .assoc_type(name)
            .map(|declaration| declaration.def)
    }

    /// Enters the generic scopes of `owner` and every parent.
    ///
    /// Returns the number of ribs pushed so the caller can pop the same count.
    pub(super) fn push_generic_scope(&mut self, owner: DefId) -> usize {
        let mut chain = Vec::new();
        let mut current = Some(owner);
        while let Some(def) = current {
            let Some(generics) = self.hir.generics(def) else {
                break;
            };
            current = generics.parent;
            chain.push(generics);
        }
        chain.reverse();
        let count = chain.len();
        for generics in chain {
            self.generic_owner_stack.push(generics.owner);
            self.generic_scopes
                .push(&generics.params, &generics.regions);
        }
        count
    }

    pub(super) fn pop_generic_scope(&mut self, levels: usize) {
        for _ in 0..levels {
            self.generic_scopes.pop();
            self.generic_owner_stack.pop();
        }
    }

    /// Returns the generic parameter `name` when it was written in `ctx`.
    pub(super) fn generic_scope_param(
        &self,
        name: Symbol,
        ctx: seal_symbol::SyntaxContextId,
    ) -> Option<ParamTyId> {
        let param = self.generic_scopes.lookup(name, ctx)?;
        if let Some(used) = self.const_expr_used_params.borrow_mut().as_mut() {
            used.insert(self.hir.ty_ctxt().param_data(param).def);
        }
        Some(param)
    }

    /// Returns the region parameter `name` when it was written in `ctx`.
    pub(super) fn region_scope_param(
        &self,
        name: Symbol,
        ctx: seal_symbol::SyntaxContextId,
    ) -> Option<seal_ty::RegionParamId> {
        self.generic_scopes.lookup_region(name, ctx)
    }

    /// Returns the enclosing trait's or impl's `Self` parameter.
    ///
    /// `Self` is not a path and is lexical to the expansion's context, so it is
    /// looked up without a context (M5).
    pub(super) fn generic_self_param(&self) -> Option<ParamTyId> {
        self.generic_scopes.lookup_ignoring_ctx(self.self_symbol)
    }

    pub(super) fn generic_parameter_declared_somewhere(&self, name: Symbol) -> Option<Span> {
        self.generic_param_names.get(&name).copied()
    }

    /// Lowers one const literal or path accepted in this slice.
    pub(super) fn lower_const_expr_arg(
        &mut self,
        expr: seal_ast::ExprId,
        expected: TyId,
    ) -> ConstArg {
        let ast_expr = self.ast.expr(expr).clone();
        if matches!(self.hir.ty_ctxt().kind(expected), TyKind::Error) {
            return ConstArg::Error;
        }
        match ast_expr.kind {
            ExprKind::Lit(literal) => self.lower_const_literal(literal, expected, ast_expr.span),
            ExprKind::Unary {
                op: UnaryOp::Neg,
                operand,
            } => {
                let operand_expr = self.ast.expr(operand).clone();
                if let ExprKind::Lit(Literal::Int { value, suffix, .. }) = operand_expr.kind {
                    return match self.hir.ty_ctxt().kind(expected) {
                        TyKind::Int(_) => {
                            if !self.const_literal_suffix_matches(suffix, expected, ast_expr.span) {
                                return ConstArg::Error;
                            }
                            let bits = truncate_const(
                                0u128.wrapping_sub(value),
                                expected,
                                self.hir.ty_ctxt(),
                            );
                            if !value_fits_negative(value, expected, self.hir.ty_ctxt()) {
                                self.report_const_out_of_range(
                                    ast_expr.span,
                                    value,
                                    true,
                                    expected,
                                );
                                return ConstArg::Error;
                            }
                            ConstArg::Value {
                                ty: expected,
                                value: ConstScalar::Int(bits),
                            }
                        }
                        TyKind::Error => ConstArg::Error,
                        _ => {
                            self.report_const_type_mismatch(
                                ast_expr.span,
                                expected,
                                "a negative integer",
                            );
                            ConstArg::Error
                        }
                    };
                }
                self.lower_unevaluated_const_expr(expr, expected, ast_expr.span)
            }
            ExprKind::Path {
                ref name,
                name_span,
                ctx,
                ..
            } => {
                if self.interner.resolve(*name) == "_" {
                    return ConstArg::Hole { ty: expected };
                }
                if self.generic_scopes.lookup_const(*name, ctx).is_some() {
                    return self.lower_const_path(*name, name_span, ctx, expected, ast_expr.span);
                }
                self.lower_unevaluated_const_expr(expr, expected, ast_expr.span)
            }
            ExprKind::Error => ConstArg::Error,
            _ => self.lower_unevaluated_const_expr(expr, expected, ast_expr.span),
        }
    }

    /// Lowers a complete const expression into an anonymous body and returns
    /// the symbolic argument naming that body.
    fn lower_unevaluated_const_expr(
        &mut self,
        expr: seal_ast::ExprId,
        expected: TyId,
        span: Span,
    ) -> ConstArg {
        let (definition, used) = self.lower_const_expr_body(expr, expected, span);
        let args = self.const_expr_arguments(definition, &used);
        ConstArg::Unevaluated {
            def: definition,
            args,
        }
    }

    /// Builds the generic argument list for an anonymous const expression.
    ///
    /// Every enclosing parameter the expression uses is passed as that
    /// parameter; every unused one becomes a neutral value so the body still
    /// matches its owner's generic list.
    fn const_expr_arguments(&self, definition: DefId, used: &FxHashSet<DefId>) -> SubstsId {
        let tcx = self.hir.ty_ctxt();
        let unit = tcx.unit_ty();
        let arguments: Vec<GenericArg> = self
            .hir
            .flattened_generics(definition)
            .iter()
            .map(|parameter| {
                let used = used.contains(&parameter.def);
                match parameter.kind {
                    GenericParamKind::Type(param) if used => GenericArg::Type(tcx.param_ty(param)),
                    GenericParamKind::Type(_) => GenericArg::Type(unit),
                    GenericParamKind::Const { param, .. } if used => {
                        GenericArg::Const(ConstArg::Param(param))
                    }
                    GenericParamKind::Const { ty, .. } => GenericArg::Const(neutral_const(tcx, ty)),
                }
            })
            .collect();
        self.hir.ty_ctxt().generic_substs(&arguments)
    }

    /// Lowers the explicit generic arguments written on a method call.
    ///
    /// Method resolution happens later, so each argument keeps the form the
    /// author wrote. A bare path that may name a const parameter stays a path;
    /// every scalar literal or braced expression becomes an anonymous
    /// const body whose return type is resolved from the selected method.
    pub(super) fn lower_method_arguments(
        &mut self,
        args: Option<&GenericArgs>,
    ) -> Option<MethodGenericArgs> {
        let args = args?;
        self.reject_assoc_bindings(Some(args), "in a turbofish");
        self.reject_expression_region_arguments(Some(args));
        let mut lowered = Vec::with_capacity(args.args.len());
        for argument in &args.args {
            let lowered_arg = match argument {
                AstGenericArg::Type(ty) => self.lower_method_type_argument(*ty),
                AstGenericArg::Const(expr) => {
                    let span = self.ast.expr(*expr).span;
                    let (definition, used) = self.lower_deferred_const_expr_body(*expr, span);
                    let arguments = self.const_expr_arguments(definition, &used);
                    MethodGenericArg::ConstExpr {
                        def: definition,
                        args: arguments,
                        span,
                    }
                }
            };
            lowered.push(lowered_arg);
        }
        Some(MethodGenericArgs {
            args: lowered,
            span: args.span,
        })
    }

    /// Lowers one written method type argument that may actually name a const
    /// parameter or the `_` placeholder.
    fn lower_method_type_argument(&mut self, ty: seal_ast::TypeId) -> MethodGenericArg {
        let ast_type = self.ast.ty(ty).clone();
        if let seal_ast::TypeKind::Path(path) = &ast_type.kind
            && path.args.is_none()
        {
            if let Some(param) = self.generic_scopes.lookup_const(path.name, path.ctx) {
                let data = self.hir.ty_ctxt().const_param_data(param);
                if let Some(used) = self.const_expr_used_params.borrow_mut().as_mut() {
                    used.insert(data.def);
                }
                return MethodGenericArg::ConstPath {
                    param: Some(param),
                    name: path.name,
                    span: ast_type.span,
                };
            }
            if self.interner.resolve(path.name) == "_" {
                return MethodGenericArg::ConstPath {
                    param: None,
                    name: path.name,
                    span: ast_type.span,
                };
            }
        }
        MethodGenericArg::Type {
            ty: self.lower_type_inner(ty, false, true),
            span: ast_type.span,
        }
    }

    fn lower_const_literal(&mut self, literal: Literal, expected: TyId, span: Span) -> ConstArg {
        match (literal, self.hir.ty_ctxt().kind(expected)) {
            (Literal::Bool(value), TyKind::Bool) => ConstArg::Value {
                ty: expected,
                value: ConstScalar::Bool(value),
            },
            (Literal::Char(value), TyKind::Char) => ConstArg::Value {
                ty: expected,
                value: ConstScalar::Char(value),
            },
            (Literal::Int { value, suffix, .. }, TyKind::Int(_) | TyKind::Uint(_)) => {
                if !self.const_literal_suffix_matches(suffix, expected, span) {
                    return ConstArg::Error;
                }
                if !value_fits_nonnegative(value, expected, self.hir.ty_ctxt()) {
                    self.report_const_out_of_range(span, value, false, expected);
                    return ConstArg::Error;
                }
                let bits = truncate_const(value, expected, self.hir.ty_ctxt());
                ConstArg::Value {
                    ty: expected,
                    value: ConstScalar::Int(bits),
                }
            }
            (Literal::Int { .. }, TyKind::Error)
            | (Literal::Bool(_), TyKind::Error)
            | (Literal::Char(_), TyKind::Error) => ConstArg::Error,
            _ => {
                let found = match literal {
                    Literal::Bool(_) => "`bool`",
                    Literal::Char(_) => "`char`",
                    Literal::Int { .. } => "an integer",
                    _ => "a literal",
                };
                self.report_const_type_mismatch(span, expected, found);
                ConstArg::Error
            }
        }
    }

    /// Checks an integer literal suffix against the expected const type.
    ///
    /// A suffix selects a scalar type; a const argument of another scalar type
    /// is a mismatch, even when the value would fit. An unsuffixed literal
    /// adopts the expected type.
    fn const_literal_suffix_matches(
        &mut self,
        suffix: Option<Symbol>,
        expected: TyId,
        span: Span,
    ) -> bool {
        let Some(suffix) = suffix else {
            return true;
        };
        let expected_name = match self.hir.ty_ctxt().kind(expected) {
            TyKind::Int(int) => Some(int.as_str()),
            TyKind::Uint(uint) => Some(uint.as_str()),
            _ => None,
        };
        let written = self.interner.resolve(suffix);
        if expected_name.is_some_and(|name| name != written) {
            self.error(
                codes::E3155,
                span,
                format!(
                    "the const argument has type `{written}`, expected `{}`",
                    expected_name.unwrap_or("integer")
                ),
            )
            .emit();
            return false;
        }
        true
    }

    fn lower_const_path(
        &mut self,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        expected: TyId,
        span: Span,
    ) -> ConstArg {
        if self.interner.resolve(name) == "_" {
            return ConstArg::Hole { ty: expected };
        }
        let Some(param) = self.generic_scopes.lookup_const(name, ctx) else {
            let text = self.interner.resolve(name).to_owned();
            self.error(
                codes::E3156,
                span,
                format!("cannot find const parameter `{text}` in this scope"),
            )
            .help("declare it as a `const` parameter in this item's generic list")
            .emit();
            return ConstArg::Error;
        };
        let data = self.hir.ty_ctxt().const_param_data(param);
        if self.query_dcx.is_none() {
            self.hir_mut().insert_const_param_use(crate::ConstParamUse {
                def: data.def,
                span: name_span,
            });
        }
        if let Some(used) = self.const_expr_used_params.borrow_mut().as_mut() {
            used.insert(data.def);
        }
        if data.ty != expected && !matches!(self.hir.ty_ctxt().kind(expected), TyKind::Error) {
            let found = self
                .hir
                .ty_ctxt()
                .display_with(data.ty, &self.interner)
                .to_string();
            let wanted = self
                .hir
                .ty_ctxt()
                .display_with(expected, &self.interner)
                .to_string();
            self.error(
                codes::E3155,
                span,
                format!(
                    "the const parameter `{}` has type `{found}`, expected `{wanted}`",
                    self.interner.resolve(data.name)
                ),
            )
            .emit();
            return ConstArg::Error;
        }
        ConstArg::Param(param)
    }

    /// Lowers a bare type path written where a const argument is expected.
    ///
    /// The parser cannot distinguish a const parameter path from a type path in
    /// argument position, so the declared parameter kind decides here. A name
    /// that resolves to a type is a kind mismatch; an unknown name is a missing
    /// const parameter.
    fn lower_const_type_arg(&mut self, ast_ty: seal_ast::TypeId, expected: TyId) -> ConstArg {
        let ast_type = self.ast.ty(ast_ty).clone();
        match ast_type.kind {
            seal_ast::TypeKind::Path(path) if path.args.is_none() => {
                if self
                    .generic_scopes
                    .lookup_const(path.name, path.ctx)
                    .is_none()
                    && self.type_exists(path.name)
                {
                    let name = self.interner.resolve(path.name).to_owned();
                    self.error(
                        codes::E3157,
                        ast_type.span,
                        format!(
                            "the type `{name}` was supplied where a const argument is required"
                        ),
                    )
                    .help("write a const parameter name or a scalar literal")
                    .emit();
                    return ConstArg::Error;
                }
                self.lower_const_path(
                    path.name,
                    path.name_span,
                    path.ctx,
                    expected,
                    path.name_span,
                )
            }
            seal_ast::TypeKind::Error => ConstArg::Error,
            _ => {
                self.error(
                    codes::E3157,
                    ast_type.span,
                    "a type was supplied where a const argument is required",
                )
                .help("write a const parameter name or a scalar literal")
                .emit();
                ConstArg::Error
            }
        }
    }

    fn report_const_type_mismatch(&mut self, span: Span, expected: TyId, found: &str) {
        let expected_text = self
            .hir
            .ty_ctxt()
            .display_with(expected, &self.interner)
            .to_string();
        self.error(
            codes::E3155,
            span,
            format!("the const argument has type {found}, expected `{expected_text}`"),
        )
        .help("write a value of the parameter's declared scalar type")
        .emit();
    }

    fn report_const_out_of_range(
        &mut self,
        span: Span,
        value: u128,
        negative: bool,
        expected: TyId,
    ) {
        let expected_text = self
            .hir
            .ty_ctxt()
            .display_with(expected, &self.interner)
            .to_string();
        let signed = if negative {
            format!("-{value}")
        } else {
            value.to_string()
        };
        self.error(
            codes::E3155,
            span,
            format!("the const value `{signed}` does not fit in `{expected_text}`"),
        )
        .emit();
    }

    /// Lowers an array length expression and checks the array bound.
    pub(super) fn lower_array_length(&mut self, expr: seal_ast::ExprId, span: Span) -> ConstArg {
        let ast_expr = self.ast.expr(expr).clone();
        if let ExprKind::Unary {
            op: UnaryOp::Neg,
            operand,
        } = ast_expr.kind
            && matches!(
                self.ast.expr(operand).kind,
                ExprKind::Lit(Literal::Int { .. })
            )
        {
            self.error(
                codes::E3158,
                ast_expr.span,
                "the array length cannot be negative",
            )
            .help("write a non-negative `usize` length")
            .emit();
            return ConstArg::Error;
        }
        let usize_ty = self.hir.ty_ctxt().uint_ty(seal_ty::UintTy::Usize);
        let lowered = self.lower_const_expr_arg(expr, usize_ty);
        if let ConstArg::Value {
            value: ConstScalar::Int(bits),
            ..
        } = lowered
            && bits > u128::from(u32::MAX)
        {
            let ast_expr = self.ast.expr(expr).clone();
            let _ = span;
            self.error(
                codes::E3158,
                ast_expr.span,
                "the array length exceeds the supported maximum",
            )
            .help(format!(
                "the maximum supported array length is {} elements",
                u32::MAX
            ))
            .emit();
            return ConstArg::Error;
        }
        lowered
    }

    /// Lowers an explicit type-argument list.
    ///
    /// Returns `None` when the list is omitted or malformed; type annotations
    /// require a complete list because there is no expression to infer from.
    pub(super) fn lower_type_arguments(
        &mut self,
        args: Option<&GenericArgs>,
        expected: usize,
        unknown_parameter: bool,
        span: Span,
    ) -> Option<seal_ty::SubstsId> {
        let Some(args) = args else {
            if expected == 0 {
                return Some(self.hir.ty_ctxt().empty_substs());
            }
            self.error(
                codes::E2052,
                span,
                format!("expected {expected} type argument(s), but none were supplied"),
            )
            .help("supply exactly one argument per declared parameter")
            .emit();
            return None;
        };
        if args.args.len() != expected {
            self.report_argument_count(args, expected);
            for argument in &args.args {
                match argument {
                    AstGenericArg::Type(ty) => {
                        let _ = self.lower_type_inner(*ty, unknown_parameter, true);
                    }
                    AstGenericArg::Const(_) => {}
                }
            }
            return None;
        }
        let mut lowered = Vec::with_capacity(args.args.len());
        for argument in &args.args {
            match argument {
                AstGenericArg::Type(ty) => {
                    let ty = self.lower_type_inner(*ty, unknown_parameter, true);
                    lowered.push(GenericArg::Type(ty));
                }
                AstGenericArg::Const(expr) => {
                    let span = self.ast.expr(*expr).span;
                    self.error(
                        codes::E3157,
                        span,
                        "a const argument was supplied where a type argument is required",
                    )
                    .help("write a type argument instead")
                    .emit();
                    lowered.push(GenericArg::Type(self.hir.ty_ctxt().error_ty()));
                }
            }
        }
        Some(self.hir.ty_ctxt().generic_substs(&lowered))
    }

    /// Lowers a type-position argument list, filling trailing defaults.
    ///
    /// `prefix` holds the arguments that precede the owner's written parameters:
    /// one self type for a trait reference, empty for an aggregate, union, or
    /// type alias. The returned substitution covers only the written parameters,
    /// so a caller can keep the existing complete-`Substs` invariant.
    pub(super) fn complete_type_arguments(
        &mut self,
        owner: DefId,
        prefix: &[TyId],
        args: Option<&GenericArgs>,
        unknown_parameter: bool,
        span: Span,
    ) -> Option<seal_ty::SubstsId> {
        let prefix: Vec<GenericArg> = prefix.iter().copied().map(GenericArg::Type).collect();
        self.complete_generic_arguments(owner, &prefix, args, unknown_parameter, span)
    }

    /// Lowers a generic argument list with mixed type and const parameters,
    /// filling trailing defaults.
    pub(super) fn complete_generic_arguments(
        &mut self,
        owner: DefId,
        prefix: &[GenericArg],
        args: Option<&GenericArgs>,
        unknown_parameter: bool,
        span: Span,
    ) -> Option<seal_ty::SubstsId> {
        let Some(generics) = self.hir.generics(owner) else {
            if let Some(args) = args {
                self.report_argument_count(args, 0);
                for argument in &args.args {
                    match argument {
                        AstGenericArg::Type(ty) => {
                            let _ = self.lower_type_inner(*ty, unknown_parameter, true);
                        }
                        AstGenericArg::Const(_) => {}
                    }
                }
            }
            return Some(self.hir.ty_ctxt().empty_substs());
        };

        for position in 0..generics.explicit_params().len() {
            let _ = self.ensure_generic_default(owner, position);
        }
        let generics = self.hir.generics(owner)?;
        let own = generics.explicit_params();
        let explicit = args.map_or(&[][..], |args| args.args.as_slice());

        if explicit.len() > own.len() {
            if let Some(args) = args {
                if own.is_empty() {
                    self.report_argument_count(args, 0);
                } else {
                    self.report_too_many_arguments(args, own.len());
                }
                for argument in explicit {
                    match argument {
                        AstGenericArg::Type(ty) => {
                            let _ = self.lower_type_inner(*ty, unknown_parameter, true);
                        }
                        AstGenericArg::Const(_) => {}
                    }
                }
            }
            return None;
        }

        let mut resolved: Vec<GenericArg> = prefix.to_vec();
        for (position, parameter) in own.iter().enumerate() {
            let expected_ty = match parameter.kind {
                GenericParamKind::Const { ty, .. } => Some(ty),
                GenericParamKind::Type(_) => None,
            };
            if let Some(argument) = explicit.get(position) {
                let lowered = match (&parameter.kind, argument) {
                    (GenericParamKind::Type(_), AstGenericArg::Type(ty)) => {
                        GenericArg::Type(self.lower_type_inner(*ty, unknown_parameter, true))
                    }
                    (GenericParamKind::Type(_), AstGenericArg::Const(expr)) => {
                        let span = self.ast.expr(*expr).span;
                        self.error(
                            codes::E3157,
                            span,
                            "a const argument was supplied where a type argument is required",
                        )
                        .help("write a type argument instead")
                        .emit();
                        GenericArg::Type(self.hir.ty_ctxt().error_ty())
                    }
                    (GenericParamKind::Const { ty, .. }, AstGenericArg::Const(expr)) => {
                        GenericArg::Const(self.lower_const_expr_arg(*expr, *ty))
                    }
                    (GenericParamKind::Const { ty, .. }, AstGenericArg::Type(ast_ty)) => {
                        GenericArg::Const(self.lower_const_type_arg(*ast_ty, *ty))
                    }
                };
                resolved.push(lowered);
                continue;
            }
            let Some(default) = parameter.default else {
                let name = self.interner.resolve(parameter.name).to_owned();
                match expected_ty {
                    Some(ty) => {
                        let ty_text = self
                            .hir
                            .ty_ctxt()
                            .display_with(ty, &self.interner)
                            .to_string();
                        self.error(
                            codes::E3156,
                            span,
                            format!("missing const argument for `{name}: {ty_text}`"),
                        )
                        .help(format!(
                            "`{name}` has no default; supply its const argument, or give it a default in the declaration"
                        ))
                        .emit();
                    }
                    None => {
                        self.error(
                            codes::E2052,
                            span,
                            format!(
                                "expected {} type argument(s), but {} were supplied",
                                own.len(),
                                explicit.len()
                            ),
                        )
                        .help(format!(
                            "`{name}` has no default; supply its type argument, or give it a default in the declaration"
                        ))
                        .emit();
                    }
                }
                return None;
            };
            let previous = self.hir.ty_ctxt().generic_substs(&resolved);
            let filled = match default {
                GenericArg::Const(ConstArg::Unevaluated { def, args }) => {
                    let args = self.fill_const_expr_args(args, previous);
                    GenericArg::Const(ConstArg::Unevaluated { def, args })
                }
                other => self.hir.ty_ctxt().substitute_generic_arg(other, previous),
            };
            resolved.push(filled);
        }
        Some(self.hir.ty_ctxt().generic_substs(&resolved[prefix.len()..]))
    }

    /// Reports more type arguments than a declaration accepts.
    fn report_too_many_arguments(&mut self, args: &GenericArgs, expected: usize) {
        self.error(
            codes::E2052,
            args.span,
            format!(
                "expected {expected} type argument(s), but {} were supplied",
                args.args.len()
            ),
        )
        .help("trailing parameters with a default may be omitted; remove the extra arguments")
        .emit();
    }

    /// Lowers an expression turbofish, filling trailing defaults.
    ///
    /// `None` means the expression wrote no turbofish: omitted arguments stay
    /// available for inference, exactly as before. A written partial list is
    /// completed here, so inference never receives a partial substitution.
    pub(super) fn complete_expr_arguments(
        &mut self,
        owner: DefId,
        args: Option<&GenericArgs>,
        span: Span,
    ) -> Option<seal_ty::SubstsId> {
        let args = args?;
        self.complete_type_arguments(owner, &[], Some(args), false, span)
    }

    /// Lowers the region arguments an argument list writes for `owner`.
    ///
    /// `None` means the list wrote no region argument, so the caller decides
    /// whether an omitted region is inferred or erased. `Some` has exactly one
    /// entry per declared region parameter; a wrong count is reported as
    /// `E3152` and also yields `None`, so the rest of the type stays usable.
    pub(super) fn lower_region_arguments(
        &mut self,
        owner: DefId,
        args: Option<&GenericArgs>,
        span: Span,
    ) -> Option<seal_ty::RegionList> {
        let args = args?;
        if args.regions.is_empty() {
            return None;
        }
        let declared = self
            .hir
            .generics(owner)
            .map_or(0, |generics| generics.regions.len());
        if args.regions.len() != declared {
            self.report_region_argument_count(owner, &args.regions, declared, span);
            return None;
        }
        let lowered: Vec<seal_ty::RegionKind> = args
            .regions
            .iter()
            .map(|region| self.lower_region(Some(*region)))
            .collect();
        Some(self.hir.ty_ctxt().region_list(&lowered))
    }

    /// Returns the region list of one aggregate or alias instantiation.
    ///
    /// A written list is lowered as written. An omitted list becomes one erased
    /// region per declared parameter, so a field type never keeps a parameter of
    /// a declaration the value is not an instance of: erasure is the exact
    /// meaning of a type that writes no contract.
    pub(super) fn instance_region_arguments(
        &mut self,
        owner: DefId,
        args: Option<&GenericArgs>,
        span: Span,
    ) -> seal_ty::RegionList {
        if let Some(list) = self.lower_region_arguments(owner, args, span) {
            return list;
        }
        let declared = self
            .hir
            .generics(owner)
            .map_or(0, |generics| generics.regions.len());
        if declared == 0 {
            return seal_ty::RegionList::EMPTY;
        }
        let erased = vec![seal_ty::RegionKind::Erased; declared];
        self.hir.ty_ctxt().region_list(&erased)
    }

    /// Reports a declared region parameter that no type of its owner mentions.
    ///
    /// A region parameter is a promise about the loans a caller passes. On an
    /// aggregate it says which owner a field borrows from, and on an alias it
    /// says which owner the alias writes into its target. A parameter no type
    /// mentions promises nothing, so `E3146` names the declaration to remove.
    pub(super) fn check_region_parameters_used(&mut self, owner: DefId, types: &[TyId]) {
        let Some(generics) = self.hir.generics(owner) else {
            return;
        };
        let owner_name = self.hir.definitions().name(owner);
        let regions = generics.regions.clone();
        for region in regions {
            let used = types.iter().any(|ty| {
                self.hir
                    .ty_ctxt()
                    .regions_of(*ty)
                    .contains(&seal_ty::RegionKind::Param(region.id))
            });
            if used {
                continue;
            }
            let name = self.interner.resolve(region.id.name).to_owned();
            self.error(
                codes::E3146,
                region.span,
                format!(
                    "the region parameter `'{name}` is not used by any type of `{}`",
                    self.interner.resolve(owner_name)
                ),
            )
            .help(match self.hir.definitions().kind(owner) {
                DefKind::TypeAlias => {
                    "write the region in the alias target, or remove it from the parameter list"
                }
                DefKind::Trait => {
                    "write the region on a method's reference type, or remove it from the \
                     parameter list"
                }
                _ => {
                    "write the region on a field's reference type, or remove it from the parameter \
                     list"
                }
            })
            .emit();
        }
    }

    /// Reports a region argument list that does not match the declaration.
    fn report_region_argument_count(
        &mut self,
        owner: DefId,
        written: &[seal_ast::Region],
        declared: usize,
        span: Span,
    ) {
        let name = self.interner.resolve(self.hir.definitions().name(owner));
        let list_span = written
            .first()
            .map(|region| region.span.cover(written[written.len() - 1].span))
            .unwrap_or(span);
        let parameters = if declared == 0 {
            "no region parameter".to_owned()
        } else {
            format!("{declared} region parameter(s)")
        };
        self.error(
            codes::E3152,
            list_span,
            format!(
                "`{name}` declares {parameters}, but {} region argument(s) were supplied",
                written.len()
            ),
        )
        .help(if declared == 0 {
            "remove the region from the argument list".to_owned()
        } else {
            "write exactly one region per declared parameter, such as `<'a>` for a single \
             parameter"
                .to_owned()
        })
        .emit();
    }

    /// Reports a region argument written where an expression names arguments.
    ///
    /// A turbofish and an associated-function qualifier name type arguments
    /// only: the region of a value comes from the signature the expression
    /// calls, so a written region there could not be checked against anything.
    pub(super) fn reject_expression_region_arguments(&mut self, args: Option<&GenericArgs>) {
        let Some(args) = args else {
            return;
        };
        for region in &args.regions {
            self.error(
                codes::E3152,
                region.span,
                "a region argument cannot be written in an expression",
            )
            .help(
                "write the region in the signature the expression calls, or on the type of a \
                   binding",
            )
            .emit();
        }
    }

    /// Reports `Name = Type` bindings written where only type arguments fit.
    ///
    /// A binding constrains an associated type, which only a bound, a trait
    /// object, or an implementation header can do. A type path, a path segment,
    /// a turbofish, and a type alias name their arguments positionally, so a
    /// binding there has no meaning and is reported instead of being dropped.
    pub(super) fn reject_assoc_bindings(&mut self, args: Option<&GenericArgs>, place: &str) {
        let Some(args) = args else {
            return;
        };
        for binding in &args.bindings {
            let name = self.interner.resolve(binding.name).to_owned();
            self.error(
                codes::E3127,
                binding.name_span,
                format!("the associated type `{name}` cannot be bound {place}"),
            )
            .help("bind it in a generic bound, a trait object, or an impl header")
            .emit();
        }
    }

    /// Lowers an expression's explicit type-argument list.
    ///
    /// Omitted arguments remain `None` so type checking can infer them.
    pub(super) fn lower_expr_arguments(
        &mut self,
        owner: DefId,
        args: Option<&GenericArgs>,
        expected: usize,
    ) -> Option<seal_ty::SubstsId> {
        let args = args?;
        self.reject_assoc_bindings(Some(args), "in a turbofish");
        self.reject_expression_region_arguments(Some(args));
        let generics = self.hir.generics(owner);
        let own: Vec<GenericParamDef> = generics
            .as_ref()
            .map(|generics| generics.explicit_params().to_vec())
            .unwrap_or_default();
        let valid = args.args.len() == expected;
        if !valid {
            self.report_argument_count(args, expected);
        }
        let mut lowered = Vec::with_capacity(args.args.len());
        for (position, argument) in args.args.iter().enumerate() {
            let kind = own.get(position).map(|parameter| parameter.kind);
            let lowered_arg = match (kind, argument) {
                (Some(GenericParamKind::Type(_)), AstGenericArg::Type(ty)) => {
                    GenericArg::Type(self.lower_type_inner(*ty, false, true))
                }
                (Some(GenericParamKind::Type(_)), AstGenericArg::Const(expr)) => {
                    let span = self.ast.expr(*expr).span;
                    self.error(
                        codes::E3157,
                        span,
                        "a const argument was supplied where a type argument is required",
                    )
                    .help("write a type argument instead")
                    .emit();
                    GenericArg::Type(self.hir.ty_ctxt().error_ty())
                }
                (Some(GenericParamKind::Const { ty, .. }), AstGenericArg::Const(expr)) => {
                    GenericArg::Const(self.lower_const_expr_arg(*expr, ty))
                }
                (Some(GenericParamKind::Const { ty, .. }), AstGenericArg::Type(ast_ty)) => {
                    GenericArg::Const(self.lower_const_type_arg(*ast_ty, ty))
                }
                (None, AstGenericArg::Type(ty)) => {
                    GenericArg::Type(self.lower_type_inner(*ty, false, true))
                }
                (None, AstGenericArg::Const(_)) => GenericArg::Const(ConstArg::Error),
            };
            lowered.push(lowered_arg);
        }
        valid.then(|| self.hir.ty_ctxt().generic_substs(&lowered))
    }

    fn report_argument_count(&mut self, args: &GenericArgs, expected: usize) {
        if expected == 0 {
            self.error(
                codes::E2053,
                args.span,
                format!(
                    "this declaration is not generic, but {} type argument(s) were supplied",
                    args.args.len()
                ),
            )
            .help("remove the type argument list")
            .emit();
        } else {
            self.error(
                codes::E2052,
                args.span,
                format!(
                    "expected {expected} type argument(s), but {} were supplied",
                    args.args.len()
                ),
            )
            .help("supply exactly one argument per declared parameter")
            .emit();
        }
    }
}

/// Returns the bit width of an integer type for this target.
///
/// `isize` and `usize` have no fixed width in the type itself; they follow the
/// pointer width installed on the context.
fn const_integer_width(ty: TyId, ctxt: &seal_ty::TyCtxt) -> u16 {
    match ctxt.kind(ty) {
        TyKind::Int(int) => int.bits().unwrap_or(u16::from(ctxt.pointer_width())),
        TyKind::Uint(uint) => uint.bits().unwrap_or(u16::from(ctxt.pointer_width())),
        _ => 128,
    }
}

fn truncate_const(value: u128, ty: TyId, ctxt: &seal_ty::TyCtxt) -> u128 {
    let width = u32::from(const_integer_width(ty, ctxt));
    if width >= 128 {
        value
    } else {
        value & ((1u128 << width) - 1)
    }
}

fn value_fits_nonnegative(value: u128, ty: TyId, ctxt: &seal_ty::TyCtxt) -> bool {
    match ctxt.kind(ty) {
        TyKind::Uint(_) => {
            let width = u32::from(const_integer_width(ty, ctxt));
            width >= 128 || value <= ((1u128 << width) - 1)
        }
        TyKind::Int(_) => {
            let width = u32::from(const_integer_width(ty, ctxt));
            width >= 128 || value <= ((1u128 << (width - 1)) - 1)
        }
        _ => true,
    }
}

fn value_fits_negative(value: u128, ty: TyId, ctxt: &seal_ty::TyCtxt) -> bool {
    match ctxt.kind(ty) {
        TyKind::Int(_) => {
            let width = u32::from(const_integer_width(ty, ctxt));
            if width >= 128 {
                value <= (1u128 << 127)
            } else {
                value <= (1u128 << (width - 1))
            }
        }
        _ => false,
    }
}

fn merge_bounds(existing: &mut Vec<Bound>, additional: Vec<Bound>) {
    for bound in additional {
        if !existing.contains(&bound) {
            existing.push(bound);
        }
    }
}

/// Computes the single sizedness answer after every bound is known.
///
/// Explicit `Sized` and `Copy` are stronger than `?Sized`, independent of the
/// order they were written in. A parameter with no sizedness bound keeps the
/// implicit `Sized` default.
fn final_sizedness(bounds: &[Bound]) -> Sizedness {
    let mut relaxed = false;
    for bound in bounds {
        match bound {
            Bound::Copy | Bound::Sized { relaxed: false } => return Sizedness::Sized,
            Bound::Sized { relaxed: true } => relaxed = true,
            Bound::Trait(_) => {}
        }
    }
    if relaxed {
        Sizedness::MaybeUnsized
    } else {
        Sizedness::Sized
    }
}

/// Returns a closed placeholder value of a const parameter's scalar type.
///
/// The placeholder is only used for captured arguments of a default expression
/// that the forward-reference check proved the body never reads.
fn neutral_const(tcx: &seal_ty::TyCtxt, ty: TyId) -> ConstArg {
    match tcx.kind(ty) {
        TyKind::Bool => ConstArg::Value {
            ty,
            value: ConstScalar::Bool(false),
        },
        TyKind::Char => ConstArg::Value {
            ty,
            value: ConstScalar::Char('\0'),
        },
        TyKind::Int(_) | TyKind::Uint(_) => ConstArg::int(ty, 0),
        _ => ConstArg::Error,
    }
}
