//! Function bodies and trait default bodies.

use seal_ast::{BlockId as AstBlockId, ItemKind, ParamId, TypeId as AstTypeId};
use seal_def::DefId;
use seal_ty::TyId;

use super::{ItemRef, Lowering};
use crate::body::{Body, BodyKind, ParamData};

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
        self.lower_body(
            owner,
            ret,
            &params,
            body,
            self_ty,
            BodyFlags {
                is_const,
                is_unsafe,
            },
        );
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
        // body must not reach the next one. The owner and the loop depth are
        // restored for the same reason: a pass that runs after every body, such
        // as the deprecation check on an import, must not read the last body's
        // state.
        let saved_closures = std::mem::take(&mut self.closure_env);
        let saved_function = self.function.replace(owner);
        let saved_loop_depth = std::mem::replace(&mut self.loop_depth, 0);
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
        let ret = ret.map(|ty| self.lower_type(ty));
        let params = params
            .iter()
            .map(|param| self.lower_param(*param, owner))
            .collect();
        let root = self.lower_block(body);
        self.scopes.pop();
        self.self_ty = saved_self;
        self.current_impl_trait = saved_trait;
        self.pop_generic_scope(generic_levels);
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
        let body = self.hir.push_body(finished);
        self.hir.set_body_of(owner, body);
    }

    fn lower_param(&mut self, param: seal_ast::ParamId, function: DefId) -> ParamData {
        let (name, name_span, name_ctx, ty, span) = {
            let param = self.ast.param(param);
            (
                param.name,
                param.name_span,
                param.name_ctx,
                param.ty,
                param.span,
            )
        };
        let ty = self.lower_type(ty);
        self.define_param(function, name, name_span, name_ctx, span, ty)
    }
}
