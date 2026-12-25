//! Function bodies and trait default bodies.

use seal_ast::{BlockId as AstBlockId, ItemKind, ParamId, TypeId as AstTypeId};
use seal_def::DefId;
use seal_error_codes as codes;
use seal_span::Span;
use seal_ty::{RegionKind, TyId};

use super::{ItemRef, Lowering};
use crate::body::{Body, BodyKind, ParamData};
use crate::signature::FunctionSignature;

/// The two signature markers that are copied onto a lowered body.
#[derive(Clone, Copy)]
struct BodyFlags {
    is_const: bool,
    is_unsafe: bool,
}

impl Lowering<'_> {
    /// Lowers one function body into the tree.
    ///
    /// The header phase queued the request from this item, so it still declares
    /// a function. An item of another kind lowers no body instead of reading one
    /// declaration's nodes as another's.
    pub(super) fn lower_function_owner(&mut self, item: ItemRef, owner: DefId) {
        let (ret, params, body, is_const, is_unsafe) = {
            let declaration = match &self.ast.item(item.id).kind {
                ItemKind::Func(declaration) => declaration,
                _ => return,
            };
            (
                declaration.ret,
                declaration.params.clone(),
                declaration.body,
                declaration.is_const,
                declaration.is_unsafe,
            )
        };
        // A declaration ends with `;` and has no body to lower. The header phase
        // still queued it, so this is the one place that knows the request has
        // nothing behind it.
        let Some(body) = body else {
            return;
        };

        let self_ty = self.impl_self_ty_of_member.get(&owner).copied();
        let flags = BodyFlags {
            is_const,
            is_unsafe,
        };
        // A valid macro body is already lowered by the definition pass. A
        // declaration whose contract was rejected falls through to the regular
        // body pass, and it still keeps the authoring scope: the author is
        // writing a macro and the remaining mistakes must be the only ones the
        // editor reports.
        if self.is_supermacro_declaration(owner) {
            self.with_macro_prelude(owner, |this| {
                this.lower_body(owner, ret, &params, body, self_ty, flags)
            });
        } else {
            self.lower_body(owner, ret, &params, body, self_ty, flags);
        }
    }

    /// Lowers one trait method's default body into the tree.
    ///
    /// A default body belongs to the trait method itself, not to an impl, so
    /// `Self` stays the trait's implicit parameter. The body is otherwise an
    /// ordinary function body and is checked and lowered like one.
    pub(super) fn lower_trait_method_owner(&mut self, item: ItemRef, owner: DefId) {
        let (ret, params, body, is_unsafe) = {
            let declaration = match &self.ast.item(item.id).kind {
                ItemKind::TraitMethod(declaration) => declaration,
                _ => return,
            };
            let Some(body) = declaration.body else {
                return;
            };
            (
                declaration.ret,
                declaration.params.clone(),
                body,
                declaration.is_unsafe,
            )
        };

        self.lower_body(
            owner,
            ret,
            &params,
            body,
            None,
            BodyFlags {
                is_const: false,
                is_unsafe,
            },
        );
    }

    /// Lowers the signature of every function declaration that has no body yet.
    ///
    /// The header phase knows every declaration but no body, and type checking a
    /// macro definition happens before the body phase: a macro body may call any
    /// function of the plan, and the call needs the callee's declared types. The
    /// types are lowered here, in the owner's generic scope, and the body reuses
    /// them, so a declaration is lowered once however many phases read it.
    ///
    /// Trait methods with default bodies are included: a macro body can call one
    /// through an implementation, and the default body is lowered with the rest.
    pub(super) fn lower_declared_signatures(&mut self) {
        let owners: Vec<(ItemRef, DefId)> = self
            .function_items
            .iter()
            .chain(self.trait_method_items.iter())
            .copied()
            .filter(|(_, owner)| {
                self.hir.declared_signature(*owner).is_none()
                    && self.hir.body_id_of(*owner).is_none()
            })
            .collect();
        for (item, owner) in owners {
            self.lower_declared_signature_of(item, owner);
        }
    }

    /// Lowers the signatures a macro body can reach before item expansion.
    ///
    /// The definitions and the standard library are enough for the macro body
    /// itself; a source signature that names a generated item cannot be lowered
    /// yet, so it waits for the regular signature pass after expansion.
    pub(super) fn lower_signatures_for_expansion(&mut self) {
        let primary = self.hir.primary_package();
        let owners: Vec<(ItemRef, DefId)> = self
            .function_items
            .iter()
            .chain(self.trait_method_items.iter())
            .copied()
            .filter(|(item, owner)| {
                self.hir.definitions().package(*owner) != primary
                    || self.is_macro_definition(*owner)
                    || self.files[item.unit]
                        .ast
                        .item(item.id)
                        .attributes
                        .iter()
                        .any(|attribute| self.interner.resolve(attribute.name) == "macro_helper")
            })
            .collect();
        for (item, owner) in owners {
            self.lower_declared_signature_of(item, owner);
        }
    }

    /// Lowers one declaration's signature if it has none yet.
    pub(super) fn lower_declared_signature_of(&mut self, item: ItemRef, owner: DefId) {
        if self.hir.declared_signature(owner).is_some() || self.hir.body_id_of(owner).is_some() {
            return;
        }
        // A signature is lowered while the caller's body runs, and the caller
        // keeps the tree its ids index.
        let saved = self.saved_unit();
        self.enter_unit(item.unit);
        let Some((ret, params, is_unsafe, is_const)) = self.function_declaration(item) else {
            self.restore_unit(saved);
            return;
        };
        let self_ty = self.impl_self_ty_of_member.get(&owner).copied();
        // A macro declaration is one scope: the signature sees the same
        // supermacro prelude as the body, even though every signature is lowered
        // before the definition unit runs. An ordinary function is unchanged.
        let signature = if self.is_supermacro_declaration(owner) {
            self.with_macro_prelude(owner, |this| {
                this.lower_signature(owner, ret, &params, self_ty, is_unsafe, is_const)
            })
        } else {
            self.lower_signature(owner, ret, &params, self_ty, is_unsafe, is_const)
        };
        self.hir_mut().insert_declared_signature(owner, signature);
        self.restore_unit(saved);
    }

    /// Returns the declaration a function or trait-method item writes.
    fn function_declaration(
        &self,
        item: ItemRef,
    ) -> Option<(Option<AstTypeId>, Vec<ParamId>, bool, bool)> {
        match &self.ast.item(item.id).kind {
            ItemKind::Func(declaration) => Some((
                declaration.ret,
                declaration.params.clone(),
                declaration.is_unsafe,
                declaration.is_const,
            )),
            ItemKind::TraitMethod(declaration) => Some((
                declaration.ret,
                declaration.params.clone(),
                declaration.is_unsafe,
                false,
            )),
            _ => None,
        }
    }

    /// Lowers one declaration's signature in its owner's environment.
    fn lower_signature(
        &mut self,
        owner: DefId,
        ret: Option<AstTypeId>,
        params: &[ParamId],
        self_ty: Option<TyId>,
        is_unsafe: bool,
        is_const: bool,
    ) -> FunctionSignature {
        let saved_function = self.function.replace(owner);
        let generic_levels = self.push_generic_scope(owner);
        let saved_self = self.self_ty;
        let saved_trait = std::mem::replace(
            &mut self.current_impl_trait,
            self.impl_trait_of_member.get(&owner).copied(),
        );
        self.self_ty = self_ty;
        let ret_id = ret;
        let ret = ret.map(|ty| self.lower_type(ty));
        let mut param_spans = Vec::with_capacity(params.len());
        let mut param_names = Vec::with_capacity(params.len());
        let params: Vec<TyId> = params
            .iter()
            .map(|param| {
                let declaration = self.ast.param(*param);
                param_spans.push(declaration.span);
                param_names.push(
                    self.ast
                        .simple_binding(declaration.pattern)
                        .map_or(seal_symbol::Symbol::EMPTY, |binding| binding.name),
                );
                self.lower_type(declaration.ty)
            })
            .collect();
        let ret = ret.map(|ty| self.resolve_inferred_result(ty, &params));
        self.validate_region_signature(owner, ret_id, ret, &params);
        self.self_ty = saved_self;
        self.current_impl_trait = saved_trait;
        self.pop_generic_scope(generic_levels);
        self.function = saved_function;
        FunctionSignature {
            params,
            param_spans,
            param_names,
            ret,
            is_unsafe,
            is_const,
        }
    }

    /// Resolves `'_` on a result to the region it names.
    ///
    /// With no input reference the result promises program lifetime. With
    /// exactly one input reference, `'_` is that input's region, so the result
    /// continues that loan and no other. Several inputs are ambiguous: `E3145`
    /// reports it, and the name stays inferred, so the contract check stays
    /// quiet instead of reporting a second error for the same mistake.
    fn resolve_inferred_result(&self, ty: TyId, params: &[TyId]) -> TyId {
        let tcx = self.hir.ty_ctxt();
        let Some((kind, region, pointee)) = tcx.ref_parts_with_region(ty) else {
            return ty;
        };
        if !region.is_inferred() {
            return ty;
        }
        let mut inputs = params.iter().filter_map(|param| tcx.ref_region(*param));
        let first = inputs.next();
        if inputs.next().is_some() {
            return ty;
        }
        let region = first.unwrap_or(RegionKind::Static);
        tcx.ref_ty_with_region(kind, region, pointee)
    }

    /// Checks the region promises a signature makes against its own types.
    ///
    /// A declared region that no type mentions cannot be inferred at a call and
    /// promises nothing, and `'_` on a result is ambiguous when the function has
    /// more than one input reference. Both are reported here, where the
    /// declaration and its lowered types are both available.
    fn validate_region_signature(
        &mut self,
        owner: DefId,
        ret_id: Option<AstTypeId>,
        ret: Option<TyId>,
        params: &[TyId],
    ) {
        let tcx = self.hir.ty_ctxt();
        let input_count = params
            .iter()
            .filter(|ty| tcx.contains_reference(**ty))
            .count();
        if let Some(ret_ty) = ret
            && input_count > 1
            && let Some(region) = tcx.ref_region(ret_ty)
            && region.is_inferred()
        {
            let span = ret_id.map_or_else(Span::default, |id| self.ast.ty(id).span);
            self.error(
                codes::E3145,
                span,
                "`'_` on the result is ambiguous: the function has several input regions",
            )
            .help("name the region the result borrows from, such as `-> *'a T`")
            .emit();
        }
        let Some(generics) = self.hir.generics(owner) else {
            return;
        };
        if generics.regions.is_empty() {
            return;
        }
        let mut used = Vec::new();
        for ty in params.iter().copied().chain(ret) {
            tcx.collect_regions(ty, &mut used);
        }
        for region in &generics.regions {
            if used.contains(&seal_ty::RegionKind::Param(region.id)) {
                continue;
            }
            self.error(
                codes::E3146,
                region.span,
                format!(
                    "the region parameter `'{}` is unused",
                    self.interner.resolve(region.id.name)
                ),
            )
            .help("use the region in a reference or an aggregate type, or remove it")
            .emit();
        }
    }

    /// Lowers one body under its owner's generic scope.
    ///
    /// `self_ty` replaces `Self` for an impl member; trait methods and free
    /// functions pass `None`, which leaves `Self` as a generic parameter.
    fn lower_body(
        &mut self,
        owner: DefId,
        ret: Option<AstTypeId>,
        params: &[ParamId],
        body: AstBlockId,
        self_ty: Option<TyId>,
        flags: BodyFlags,
    ) {
        // Bodies are independent: a closure frame left behind by the enclosing
        // body must not reach the next one. Macro compilation can lower
        // another owner's body while this one is running, so the lexical
        // scopes, generic scopes, capture barrier, and const-expression state
        // of the caller are saved and cleared as well. The owner and the loop
        // depth are restored for the same reason: a pass that runs after every
        // body, such as the deprecation check on an import, must not read the
        // last body's state.
        let saved_scopes = std::mem::take(&mut self.scopes);
        let saved_generics = std::mem::take(&mut self.generic_scopes);
        let saved_generic_owners = std::mem::take(&mut self.generic_owner_stack);
        let saved_capture = self.capture.take();
        let saved_const_expr_used = self.const_expr_used_params.replace(None);
        let saved_ptr_regions = std::mem::take(&mut self.ptr_regions);
        let saved_closures = std::mem::take(&mut self.closure_env);
        let saved_function = self.function.replace(owner);
        let saved_loop_depth = std::mem::replace(&mut self.loop_depth, 0);
        let declared = self.hir.declared_signature(owner).cloned();
        let generic_levels = self.push_generic_scope(owner);
        let saved_self = self.self_ty;
        let saved_trait = std::mem::replace(
            &mut self.current_impl_trait,
            self.impl_trait_of_member.get(&owner).copied(),
        );
        self.self_ty = self_ty;
        self.scopes.push();
        self.body_frames
            .push(Body::unfinished(owner, BodyKind::Function));
        let ret = match &declared {
            Some(signature) => signature.ret,
            None => ret.map(|ty| self.lower_type(ty)),
        };
        let params = params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let ty = declared.as_ref().map(|signature| signature.params[index]);
                self.lower_param(*param, owner, ty)
            })
            .collect();
        let root = self.lower_block(body);
        self.scopes.pop();
        self.self_ty = saved_self;
        self.current_impl_trait = saved_trait;
        self.pop_generic_scope(generic_levels);
        self.ptr_regions = saved_ptr_regions;
        self.const_expr_used_params.replace(saved_const_expr_used);
        self.capture = saved_capture;
        self.generic_owner_stack = saved_generic_owners;
        self.generic_scopes = saved_generics;
        self.scopes = saved_scopes;
        self.closure_env = saved_closures;
        self.loop_depth = saved_loop_depth;
        self.function = saved_function;

        let mut finished = self
            .body_frames
            .pop()
            .expect("the body frame is on top of the stack");
        finished.ret = ret;
        finished.is_const = flags.is_const;
        finished.is_unsafe = flags.is_unsafe;
        finished.params = params;
        finished.root = root;
        let body = self.hir_mut().push_body(finished);
        self.hir_mut().set_body_of(owner, body);
    }

    /// Defines one parameter, reusing a declared type when the signature pass
    /// already lowered it.
    fn lower_param(
        &mut self,
        param: seal_ast::ParamId,
        function: DefId,
        lowered: Option<TyId>,
    ) -> ParamData {
        let (pattern, ty, span) = {
            let param = self.ast.param(param);
            (param.pattern, param.ty, param.span)
        };
        let ty = match lowered {
            Some(ty) => ty,
            None => self.lower_type(ty),
        };
        self.lower_parameter_pattern(pattern, function, ty, span)
    }
}
