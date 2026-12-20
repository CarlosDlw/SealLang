//! Constant and static definitions and their initializer bodies.
//!
//! A constant or static initializer is an expression, not a block, but it is
//! still evaluated on its own: it gets a body with no parameters and the
//! declared type as its return type. The body is owned by the value definition,
//! never by the enclosing function, so a local static has one initializer even
//! when its function is instantiated several times.

use std::fmt::Write as _;

use seal_ast::{ExprId as AstExprId, GenericParams, ItemId, ItemKind, TypeId as AstTypeId};
use seal_def::{DefData, DefId, DefKind};
use seal_error_codes as codes;
use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};

use super::{CaptureContext, ItemRef, Lowering};
use crate::BodyId;
use crate::body::{Block, Body, BodyKind};

impl Lowering<'_> {
    /// Registers one file-scope constant or static in the value namespace.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn collect_value(
        &mut self,
        item_id: ItemId,
        kind: DefKind,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
        mutable: bool,
        span: Span,
    ) {
        let definition = self.define_item(
            item_id,
            DefData::new(kind, name, name_span, span, None, mutable),
        );
        self.register_generics(definition, &GenericParams::empty(span), None, false);
        self.value_items.push((self.item_ref(item_id), definition));
        self.reject_unspellable_name(definition, item_id, name, name_span, ctx);

        if let Some(first) = self.module_name_conflict(crate::module::Namespace::Value, name, ctx) {
            self.duplicate(
                first,
                name_span,
                format!(
                    "the value `{}` is defined twice",
                    self.interner.resolve(name)
                ),
                codes::E2068,
            );
        } else {
            self.insert_module_name(crate::module::Namespace::Value, name, ctx, definition);
        }
    }

    /// Lowers one file-scope constant or static initializer into its own body.
    ///
    /// The header phase queued the request from this item, so it still declares
    /// a value. An item of another kind lowers no body instead of reading one
    /// declaration's initializer as another's.
    pub(super) fn lower_value_owner(&mut self, item: ItemRef, owner: DefId) {
        let (ty, init, kind) = match &self.ast.item(item.id).kind {
            ItemKind::Const(declaration) => (declaration.ty, declaration.init, BodyKind::Const),
            ItemKind::Static(declaration) => (
                declaration.ty,
                declaration.init,
                BodyKind::Static {
                    mutable: declaration.mutable,
                },
            ),
            // An associated constant with no value is a required declaration:
            // the implementation supplies the body, so the trait declares none.
            ItemKind::AssocConst(declaration) => match declaration.value {
                Some(value) => (declaration.ty, value, BodyKind::Const),
                None => return,
            },
            _ => return,
        };
        self.lower_value_body(owner, ty, init, kind, None);
    }

    /// Defines a block-scope constant or static.
    ///
    /// The name is not inserted into the enclosing scope here: the initializer
    /// is lowered first, so a declaration is not visible in its own initializer.
    pub(super) fn define_local_value(
        &mut self,
        kind: DefKind,
        name: Symbol,
        name_span: Span,
        span: Span,
        mutable: bool,
    ) -> DefId {
        let parent = self.function;
        let definition = self.define(DefData::new(kind, name, name_span, span, parent, mutable));
        self.register_generics(definition, &GenericParams::empty(span), None, false);
        definition
    }

    /// Inserts a block-scope value into the innermost scope.
    ///
    /// A duplicate in the same block is `E2068`; shadowing an outer scope is
    /// allowed and needs no special case.
    pub(super) fn declare_local_value(&mut self, definition: DefId, name: Symbol, name_span: Span) {
        if let Some(first) = self.scopes.current(name) {
            let first_span = self.hir.definitions().get(first).name_span;
            self.error(
                codes::E2068,
                name_span,
                format!(
                    "the value `{}` is defined twice",
                    self.interner.resolve(name)
                ),
            )
            .secondary(first_span, "first defined here")
            .help("rename one of the declarations")
            .emit();
        } else {
            self.scopes.insert(name, definition);
        }
    }

    /// Lowers one anonymous type-level const expression into its own body.
    ///
    /// The body is owned by the enclosing item's generic environment and has
    /// the expected scalar type as its return type. It is checked as a constant
    /// initializer, with the enclosing const parameters and visible block-scope
    /// constants in scope and no runtime locals or captures in scope.
    pub(super) fn lower_const_expr_body(
        &mut self,
        init: AstExprId,
        expected: seal_ty::TyId,
        span: Span,
    ) -> (DefId, seal_hash::FxHashSet<DefId>) {
        let parent = self.generic_owner_stack.last().copied().or(self.function);
        let (definition, finished, value, used) =
            self.lower_const_expr_frame(init, Some(expected), span);
        let mut signature = String::new();
        canonical_const_expr(&finished, value, &mut signature);
        let key = (parent.unwrap_or(definition), expected.index(), signature);
        if let Some(existing) = self.const_expr_cache.get(&key).copied() {
            return (existing, used);
        }
        let mut text = String::new();
        render_const_expr(
            &finished,
            value,
            &self.interner,
            self.hir.definitions(),
            &mut text,
        );
        self.hir.ty_ctxt().set_const_expr_text(definition, text);
        self.const_expr_cache.insert(key, definition);
        let body = self.hir_mut().push_body(finished);
        self.hir_mut().set_body_of(definition, body);
        (definition, used)
    }

    /// Lowers a const expression whose scalar return type is not known yet.
    ///
    /// The expression is an explicit const argument of a method call, so its
    /// parameter type follows method resolution. The finished body stays out of
    /// the tree's body table until the end of the body phase and is marked in
    /// the type context so type checking can resolve its return type from the
    /// selected method and skip it until then.
    pub(super) fn lower_deferred_const_expr_body(
        &mut self,
        init: AstExprId,
        span: Span,
    ) -> (DefId, seal_hash::FxHashSet<DefId>) {
        let (definition, finished, value, used) = self.lower_const_expr_frame(init, None, span);
        let mut text = String::new();
        render_const_expr(
            &finished,
            value,
            &self.interner,
            self.hir.definitions(),
            &mut text,
        );
        self.hir.ty_ctxt().set_const_expr_text(definition, text);
        self.hir.ty_ctxt().mark_deferred_const_body(definition);
        self.deferred_bodies.push(finished);
        (definition, used)
    }

    /// Lowers one const expression into an anonymous body with an optional
    /// return type.
    fn lower_const_expr_frame(
        &mut self,
        init: AstExprId,
        ret: Option<seal_ty::TyId>,
        span: Span,
    ) -> (DefId, Body, crate::HirExprId, seal_hash::FxHashSet<DefId>) {
        let parent = self.generic_owner_stack.last().copied().or(self.function);
        let definition = self.define(DefData::new(
            DefKind::ConstExpr,
            Symbol::EMPTY,
            span,
            span,
            parent,
            false,
        ));
        self.register_generics(definition, &GenericParams::empty(span), parent, false);
        let inherited_env = parent
            .map(|parent| self.hir.param_env(parent))
            .unwrap_or_default();
        self.hir
            .ty_ctxt_mut()
            .set_param_env(definition, inherited_env);
        let saved_function = self.function.replace(definition);
        let saved_loop_depth = std::mem::replace(&mut self.loop_depth, 0);
        let saved_closures = std::mem::take(&mut self.closure_env);
        let previous_used = self
            .const_expr_used_params
            .replace(Some(seal_hash::FxHashSet::default()));
        let levels = self.push_generic_scope(definition);
        self.scopes.push();
        self.body_frames
            .push(Body::unfinished(definition, BodyKind::ConstExpr));
        let value = self.lower_expr(init);
        let value_span = self.expr(value).span;
        let root = self.push_block(Block {
            statements: Vec::new(),
            tail: Some(value),
            span: value_span,
        });
        self.scopes.pop();
        self.pop_generic_scope(levels);
        let used = self
            .const_expr_used_params
            .borrow_mut()
            .take()
            .unwrap_or_default();
        if let Some(mut outer) = previous_used {
            outer.extend(used.iter().copied());
            self.const_expr_used_params.replace(Some(outer));
        }
        self.closure_env = saved_closures;
        self.loop_depth = saved_loop_depth;
        self.function = saved_function;

        let mut finished = self
            .body_frames
            .pop()
            .expect("the const expression body frame is on top of the stack");
        finished.ret = ret;
        finished.root = root;
        (definition, finished, value, used)
    }

    /// Lowers the declared type of every constant and static that has no body
    /// yet.
    ///
    /// A constant's declared type is a header value: a cached header snapshot
    /// keeps no initializer body, so a consumer that reads the type before any
    /// body runs still needs it. The type is lowered in the owner's generic,
    /// `Self`, and trait environment exactly as the body would lower it; the
    /// body then reuses the recorded type instead of lowering it again. Trait
    /// associated constants are already lowered by `build_trait_definitions`.
    pub(super) fn lower_declared_value_types(&mut self) {
        let owners: Vec<(ItemRef, DefId)> = self
            .value_items
            .iter()
            .chain(self.assoc_const_items.iter())
            .copied()
            .filter(|(_, owner)| {
                self.hir.ty_ctxt().declared_ret(*owner).is_none()
                    && self.hir.body_id_of(*owner).is_none()
                    && self.hir.ty_ctxt().assoc_const_def(*owner).is_none()
            })
            .collect();
        for (item, owner) in owners {
            seal_cancel::checkpoint();
            let saved = self.saved_unit();
            self.enter_unit(item.unit);
            let ast_ty = match &self.ast.item(item.id).kind {
                ItemKind::Const(declaration) => Some(declaration.ty),
                ItemKind::Static(declaration) => Some(declaration.ty),
                ItemKind::AssocConst(declaration) => Some(declaration.ty),
                _ => None,
            };
            if let Some(ast_ty) = ast_ty {
                let member_self_ty = self.impl_self_ty_of_member.get(&owner).copied();
                let member_trait = self.impl_trait_of_member.get(&owner).copied();
                let saved_function = self.function.replace(owner);
                let saved_self = std::mem::replace(&mut self.self_ty, member_self_ty);
                let saved_trait = std::mem::replace(&mut self.current_impl_trait, member_trait);
                let levels = self.push_generic_scope(owner);
                let ty = self.lower_type(ast_ty);
                self.pop_generic_scope(levels);
                self.current_impl_trait = saved_trait;
                self.self_ty = saved_self;
                self.function = saved_function;
                self.hir.ty_ctxt().record_declared_ret(owner, ty);
            }
            self.restore_unit(saved);
        }
    }

    /// Lowers one constant or static initializer into its own body.
    ///
    /// `capture` is the barrier of the enclosing body for a local static. The
    /// initializer runs outside that frame, so resolution rejects names owned
    /// by the function or closures around it and their generic parameters. A
    /// module-scope value also has no `Self`; an associated constant is a member
    /// of an impl and keeps its owner's `Self` instead. The closure environment
    /// stack is cleared for the same reason: a static initializer never
    /// captures.
    pub(super) fn lower_value_body(
        &mut self,
        owner: DefId,
        ty: AstTypeId,
        init: AstExprId,
        kind: BodyKind,
        capture: Option<CaptureContext>,
    ) -> BodyId {
        // An associated constant is a member of an impl: inside its value, `Self`
        // is the implementation's target type and `Self::NAME` resolves through
        // the implemented trait, exactly as in a method body. A module-scope
        // value has neither, because it has no owner to be a member of.
        let member_self_ty = self.impl_self_ty_of_member.get(&owner).copied();
        let member_trait = self.impl_trait_of_member.get(&owner).copied();
        let saved_function = self.function.replace(owner);
        let saved_loop_depth = std::mem::replace(&mut self.loop_depth, 0);
        let saved_generics = std::mem::take(&mut self.generic_scopes);
        let saved_self = std::mem::replace(&mut self.self_ty, member_self_ty);
        let saved_trait = std::mem::replace(&mut self.current_impl_trait, member_trait);
        let saved_capture = std::mem::replace(&mut self.capture, capture);
        let saved_closures = std::mem::take(&mut self.closure_env);

        let levels = self.push_generic_scope(owner);
        self.scopes.push();
        self.body_frames.push(Body::unfinished(owner, kind));
        let ret = match self.hir.ty_ctxt().declared_ret(owner) {
            Some(ty) => ty,
            None => self.lower_type(ty),
        };
        let value = self.lower_expr(init);
        let span = self.ast.expr(init).span;
        let root = self.push_block(Block {
            statements: Vec::new(),
            tail: Some(value),
            span,
        });
        self.scopes.pop();
        self.pop_generic_scope(levels);

        self.closure_env = saved_closures;
        self.capture = saved_capture;
        self.current_impl_trait = saved_trait;
        self.self_ty = saved_self;
        self.generic_scopes = saved_generics;
        self.loop_depth = saved_loop_depth;
        self.function = saved_function;

        let mut finished = self
            .body_frames
            .pop()
            .expect("the value body frame is on top of the stack");
        finished.ret = Some(ret);
        finished.root = root;
        let body = self.hir_mut().push_body(finished);
        self.hir_mut().set_body_of(owner, body);
        body
    }
}

/// Renders one lowered const expression in source-like syntax for diagnostics.
///
/// The renderer covers every expression form a type-level const argument can
/// lower to. An unexpected variant falls back to a stable placeholder instead
/// of inventing syntax that would not parse back.
fn render_const_expr(
    body: &Body,
    expr: crate::HirExprId,
    interner: &seal_symbol::Interner,
    definitions: &seal_def::Definitions,
    out: &mut String,
) {
    use crate::ExprKind;
    let node = body.expr(expr);
    match &node.kind {
        ExprKind::Lit(literal) => match literal {
            seal_ast::Literal::Int { value, suffix, .. } => {
                let _ = write!(out, "{value}");
                if let Some(suffix) = suffix {
                    let _ = write!(out, "{}", interner.resolve(*suffix));
                }
            }
            seal_ast::Literal::Float { value, suffix } => {
                let _ = write!(out, "{value}");
                if let Some(suffix) = suffix {
                    let _ = write!(out, "{}", interner.resolve(*suffix));
                }
            }
            seal_ast::Literal::Str(_) => out.push_str("str"),
            seal_ast::Literal::CStr(_) => out.push_str("cstr"),
            seal_ast::Literal::Char(value) => {
                let _ = write!(out, "{value:?}");
            }
            seal_ast::Literal::Bool(value) => {
                let _ = write!(out, "{value}");
            }
        },
        ExprKind::Path { res, .. } => match res {
            crate::Res::ConstParam { def, .. } => {
                out.push_str(interner.resolve(definitions.name(*def)));
            }
            crate::Res::Const(def)
            | crate::Res::Static(def)
            | crate::Res::Function(def)
            | crate::Res::AssociatedFunction { function: def, .. }
            | crate::Res::Local(def) => {
                out.push_str(interner.resolve(definitions.name(*def)));
            }
            crate::Res::AssocConst { constant, .. } => {
                out.push_str(interner.resolve(definitions.name(*constant)));
            }
            crate::Res::TraitFunction { function, .. }
            | crate::Res::InferredTraitFunction { function, .. } => {
                out.push_str(interner.resolve(definitions.name(*function)));
            }
            crate::Res::Variant { def, .. } => {
                out.push_str(interner.resolve(definitions.name(*def)));
            }
            crate::Res::Capture { .. } => out.push('_'),
        },
        ExprKind::Field { base, name, .. } => {
            render_const_expr(body, *base, interner, definitions, out);
            let _ = write!(out, ".{}", interner.resolve(*name));
        }
        ExprKind::TupleField { base, index, .. } => {
            render_const_expr(body, *base, interner, definitions, out);
            let _ = write!(out, ".{index}");
        }
        ExprKind::Index { base, index } => {
            render_const_expr(body, *base, interner, definitions, out);
            out.push('[');
            render_const_expr(body, *index, interner, definitions, out);
            out.push(']');
        }
        ExprKind::Call { callee, args } => {
            render_const_expr(body, *callee, interner, definitions, out);
            out.push('(');
            for (position, argument) in args.iter().enumerate() {
                if position > 0 {
                    out.push_str(", ");
                }
                render_const_expr(body, *argument, interner, definitions, out);
            }
            out.push(')');
        }
        ExprKind::MethodCall {
            receiver,
            name,
            args,
            ..
        } => {
            render_const_expr(body, *receiver, interner, definitions, out);
            let _ = write!(out, ".{} (", interner.resolve(*name));
            for (position, argument) in args.iter().enumerate() {
                if position > 0 {
                    out.push_str(", ");
                }
                render_const_expr(body, *argument, interner, definitions, out);
            }
            out.push(')');
        }
        ExprKind::Cast { operand, .. } => {
            render_const_expr(body, *operand, interner, definitions, out);
            out.push_str(" as _");
        }
        ExprKind::Unary { op, operand } => {
            out.push_str(op.as_str());
            render_const_expr(body, *operand, interner, definitions, out);
        }
        ExprKind::Binary { op, lhs, rhs } => {
            out.push('(');
            render_const_expr(body, *lhs, interner, definitions, out);
            let _ = write!(out, " {} ", op.as_str());
            render_const_expr(body, *rhs, interner, definitions, out);
            out.push(')');
        }
        ExprKind::Tuple { elements } => {
            out.push('(');
            for (position, element) in elements.iter().enumerate() {
                if position > 0 {
                    out.push_str(", ");
                }
                render_const_expr(body, *element, interner, definitions, out);
            }
            out.push(')');
        }
        ExprKind::Array { elements } => {
            out.push('[');
            for (position, element) in elements.iter().enumerate() {
                if position > 0 {
                    out.push_str(", ");
                }
                render_const_expr(body, *element, interner, definitions, out);
            }
            out.push(']');
        }
        ExprKind::ArrayRepeat { value, .. } => {
            out.push('[');
            render_const_expr(body, *value, interner, definitions, out);
            out.push_str("; _]");
        }
        ExprKind::Block(block_id) => {
            let block = body.block(*block_id);
            if let Some(tail) = block.tail {
                render_const_expr(body, tail, interner, definitions, out);
            } else {
                out.push_str("{}");
            }
        }
        _ => out.push_str("{...}"),
    }
}

/// Writes a span-insensitive structural signature of one lowered const
/// expression.
///
/// Two expressions that differ only in whitespace or source position produce
/// the same signature and share one anonymous definition. Variants outside the
/// type-level expression grammar fall back to their span, which keeps them
/// distinct instead of merging expressions with different semantics.
fn canonical_const_expr(body: &Body, expr: crate::HirExprId, out: &mut String) {
    use crate::ExprKind;
    let node = body.expr(expr);
    match &node.kind {
        ExprKind::Lit(literal) => {
            let _ = write!(out, "L{literal:?}");
        }
        ExprKind::Path {
            res,
            args,
            function_args,
        } => {
            let _ = write!(
                out,
                "P{res:?}:{:?}:{:?}",
                args.map(|args| args.index()),
                function_args.map(|args| args.index())
            );
        }
        ExprKind::Field { base, name, .. } => {
            let _ = write!(out, "F{:?}:{name:?}(", base);
            canonical_const_expr(body, *base, out);
            let _ = write!(out, "){}", name.index());
        }
        ExprKind::TupleField { base, index, .. } => {
            let _ = write!(out, "T({base:?}:{index}=(");
            canonical_const_expr(body, *base, out);
            let _ = write!(out, "){index}");
        }
        ExprKind::Index { base, index } => {
            let _ = write!(out, "I(");
            canonical_const_expr(body, *base, out);
            let _ = write!(out, ",");
            canonical_const_expr(body, *index, out);
            let _ = write!(out, ")");
        }
        ExprKind::Call { callee, args } => {
            let _ = write!(out, "C(");
            canonical_const_expr(body, *callee, out);
            for argument in args {
                let _ = write!(out, ",");
                canonical_const_expr(body, *argument, out);
            }
            let _ = write!(out, ")");
        }
        ExprKind::MethodCall {
            receiver,
            name,
            generic_args,
            args,
            trait_ref,
            ..
        } => {
            let _ = write!(out, "M{name:?}:");
            if let Some(args) = generic_args {
                out.push('[');
                for argument in &args.args {
                    match argument {
                        crate::MethodGenericArg::Type { ty, .. } => {
                            let _ = write!(out, "T{}", ty.index());
                        }
                        crate::MethodGenericArg::ConstPath { param, name, .. } => {
                            let _ =
                                write!(out, "P{:?}:{name:?};", param.map(|param| param.index()));
                        }
                        crate::MethodGenericArg::ConstExpr { def, args, .. } => {
                            let _ = write!(out, "C{}:{}", def.index(), args.index());
                        }
                    }
                }
                out.push(']');
            }
            let _ = write!(out, ":{trait_ref:?}(");
            canonical_const_expr(body, *receiver, out);
            for argument in args {
                let _ = write!(out, ",");
                canonical_const_expr(body, *argument, out);
            }
            let _ = write!(out, ")");
        }
        ExprKind::Cast { operand, ty, .. } => {
            let _ = write!(out, "K{}(", ty.index());
            canonical_const_expr(body, *operand, out);
            let _ = write!(out, ")");
        }
        ExprKind::Unary { op, operand } => {
            let _ = write!(out, "U{op:?}(");
            canonical_const_expr(body, *operand, out);
            let _ = write!(out, ")");
        }
        ExprKind::Binary { op, lhs, rhs } => {
            let _ = write!(out, "B{op:?}(");
            canonical_const_expr(body, *lhs, out);
            let _ = write!(out, ",");
            canonical_const_expr(body, *rhs, out);
            let _ = write!(out, ")");
        }
        ExprKind::Tuple { elements } => {
            let _ = write!(out, "T(");
            for element in elements {
                canonical_const_expr(body, *element, out);
                let _ = write!(out, ",");
            }
            let _ = write!(out, ")");
        }
        ExprKind::Array { elements } => {
            let _ = write!(out, "A(");
            for element in elements {
                canonical_const_expr(body, *element, out);
                let _ = write!(out, ",");
            }
            let _ = write!(out, ")");
        }
        ExprKind::ArrayRepeat { value, length } => {
            let _ = write!(out, "R(");
            canonical_const_expr(body, *value, out);
            let _ = write!(out, ",{length:?})");
        }
        ExprKind::Struct {
            adt, args, fields, ..
        } => {
            let _ = write!(out, "S{adt:?}:{:?}(", args.map(|args| args.index()));
            for (field, value) in fields {
                let _ = write!(out, "{field:?}=");
                canonical_const_expr(body, *value, out);
                let _ = write!(out, ",");
            }
            let _ = write!(out, ")");
        }
        ExprKind::Variant {
            adt,
            variant,
            args,
            fields,
            ..
        } => {
            let _ = write!(
                out,
                "V{adt:?}:{variant:?}:{:?}(",
                args.map(|args| args.index())
            );
            for (field, value) in fields {
                let _ = write!(out, "{field:?}=");
                canonical_const_expr(body, *value, out);
                let _ = write!(out, ",");
            }
            let _ = write!(out, ")");
        }
        ExprKind::Slice { base, start, end } => {
            let _ = write!(out, "SL(");
            canonical_const_expr(body, *base, out);
            if let Some(start) = start {
                let _ = write!(out, ",");
                canonical_const_expr(body, *start, out);
            }
            if let Some(end) = end {
                let _ = write!(out, ",");
                canonical_const_expr(body, *end, out);
            }
            let _ = write!(out, ")");
        }
        ExprKind::Block(block_id) => {
            let block = body.block(*block_id);
            if block.statements.is_empty() {
                if let Some(tail) = block.tail {
                    let _ = write!(out, "X(");
                    canonical_const_expr(body, tail, out);
                    let _ = write!(out, ")");
                } else {
                    let _ = write!(out, "?{:?}", node.span);
                }
            } else {
                let _ = write!(out, "?{:?}", node.span);
            }
        }
        _ => {
            let _ = write!(out, "?{:?}", node.span);
        }
    }
}
