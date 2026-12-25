//! Expression checking.

use seal_ast::Literal;
use seal_error_codes as codes;
use seal_hir::{ExprKind, HirBlockId, HirExprId, HirPatternId, Res};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{FnPtrDef, InitState, Instance, PathElem, TyCtxt, TyId, TyKind};

use super::deref::{FieldBase, FieldChain, FieldProbe};
use super::flow::Flow;
use super::protocol::IndexAccess;
use super::{Checker, PlaceMode};
use crate::results::{DerefStep, PlaceProjection, PlaceRoot, ReceiverAdjust, ResolvedPlace};

/// The pieces of an index expression before its base type is known.
struct IndexExpression {
    expr: HirExprId,
    base: HirExprId,
    index: HirExprId,
    span: Span,
    mode: PlaceMode,
    expected: Option<TyId>,
}

/// The pieces of a field access needed to resolve and type it.
struct FieldAccess {
    base: HirExprId,
    name: Symbol,
    name_span: Span,
}

/// One struct literal under construction.
struct StructLiteral<'a> {
    expr: HirExprId,
    definition: seal_def::DefId,
    explicit: Option<seal_ty::SubstsId>,
    regions: Option<seal_ty::RegionList>,
    fields: &'a [(seal_def::DefId, HirExprId)],
    expected: Option<TyId>,
    span: Span,
}

/// One enum variant literal under construction.
struct VariantLiteral<'a> {
    expr: HirExprId,
    definition: seal_def::DefId,
    variant: seal_ty::VariantIdx,
    explicit: Option<seal_ty::SubstsId>,
    regions: Option<seal_ty::RegionList>,
    fields: &'a [(seal_def::DefId, HirExprId)],
    expected: Option<TyId>,
    span: Span,
}

impl Checker<'_> {
    /// Checks `expr` against `expected`, reporting a mismatch at the expression.
    ///
    /// Every expected-type boundary routes through here, so a trait-object
    /// coercion is selected exactly once and recorded on the expression.
    pub(super) fn check_expr(&mut self, expr: HirExprId, expected: TyId, flow: &mut Flow) {
        self.check_expr_against(expr, expected, flow);
    }

    /// Checks the value of a `return` and marks the flow as diverging.
    ///
    /// The statement and expression forms share this check, so a missing or
    /// mistyped value reports the same diagnostic in both positions.
    pub(super) fn check_return_value(
        &mut self,
        value: Option<HirExprId>,
        span: Span,
        flow: &mut Flow,
    ) {
        match value {
            Some(value) => self.check_expr(value, self.ret, flow),
            None if self.ret != self.unit() && !self.is_error(self.ret) => {
                self.dcx
                    .error("mismatched types")
                    .code(codes::E3001.diag_code())
                    .primary(
                        span,
                        format!("expected `{}`, found `()`", self.ty_text(self.ret)),
                    )
                    .help("return a value of the declared type")
                    .emit();
            }
            None => {}
        }
        flow.diverges = true;
    }

    /// Computes the type of `expr`, using `expected` as a hint where it changes
    /// inference (literals and conditional branches).
    pub(super) fn infer_expr(
        &mut self,
        expr: HirExprId,
        expected: Option<TyId>,
        flow: &mut Flow,
    ) -> TyId {
        self.infer_expr_mode(expr, expected, flow, PlaceMode::Read)
    }

    /// Types a place used as an assignment target: the place itself is not
    /// required to be initialized, because the assignment initializes it.
    pub(super) fn infer_place(&mut self, expr: HirExprId, flow: &mut Flow) -> TyId {
        self.infer_expr_mode(expr, None, flow, PlaceMode::Write)
    }

    /// Rejects reading a non-`Copy` pointee by value through a reference.
    ///
    /// A move would leave the storage the reference reaches without a value,
    /// and this function does not own that storage.
    pub(super) fn report_move_out_of_reference(&mut self, pointee: TyId, span: Span) {
        self.error(
            seal_error_codes::E3018,
            span,
            format!(
                "cannot move out of a reference to `{}`",
                self.ty_text(pointee)
            ),
        )
        .help("borrow the pointee instead, as in `&*reference`, or read its fields one by one")
        .emit();
    }

    pub(super) fn infer_expr_mode(
        &mut self,
        expr: HirExprId,
        expected: Option<TyId>,
        flow: &mut Flow,
        mode: PlaceMode,
    ) -> TyId {
        let ty = self.infer_expr_mode_inner(expr, expected, flow, mode);
        if !self.checking_place_base
            && self.guard_bindings.is_some()
            && !matches!(mode, PlaceMode::BorrowExclusive)
            && !self.is_error(ty)
        {
            let place = self.results.place(self.body(), expr).cloned();
            if let Some(violation) = self.guard_place_violation(place.as_ref(), ty, mode)
                && let Some(place) = place
            {
                let span = self.body().expr(expr).span;
                self.report_guard_violation(span, &place, ty, violation);
            }
        }
        // A node an invocation produced carries the fragment's spans, so nothing
        // downstream can ask for its type by looking the call up. The type is
        // known exactly once, here, and a later phase that answers "what does
        // this call evaluate to" reads the record instead of re-inferring.
        if self.is_production(expr) {
            self.results.record_produced(self.body().id(), expr, ty);
        }
        ty
    }

    /// Returns whether `expr` is a node a macro call produced.
    ///
    /// One body has one record per macro call in it, so the scan is bounded by
    /// the calls the author wrote; a body with none - almost every body - pays
    /// one emptiness check.
    fn is_production(&self, expr: HirExprId) -> bool {
        self.body.is_some_and(|body| {
            body.macro_productions().iter().any(|production| {
                matches!(production.produced, seal_hir::Produced::Expr(produced) if produced == expr)
            })
        })
    }

    fn infer_expr_mode_inner(
        &mut self,
        expr: HirExprId,
        expected: Option<TyId>,
        flow: &mut Flow,
        mode: PlaceMode,
    ) -> TyId {
        seal_cancel::checkpoint();
        let (span, kind) = {
            let expr = self.body().expr(expr);
            (expr.span, expr.kind.clone())
        };
        // The match below consumes parts of `kind`; keep a copy for the
        // constant-context checks that run after the expression is typed.
        let dispatch_kind = kind.clone();
        // A parameter may already have been bound by an expected return type;
        // passing the resolved type lets literals adopt it instead of falling
        // back to their default and then failing unification.
        let expected = expected.map(|expected| self.resolve(expected));

        let ty = match kind {
            ExprKind::Lit(literal) => self.literal_ty(literal, expected, span, false),
            ExprKind::Path { res, .. } => self.check_path(expr, res, span, expected, flow, mode),
            ExprKind::Borrow { operand, kind } => {
                self.check_borrow(operand, kind, expected, flow, span)
            }
            ExprKind::OwnedView { owner, source } => {
                self.check_owned_view(owner, source, span, flow)
            }
            ExprKind::RawView { source } => self.check_raw_view(source, span, flow),
            ExprKind::Deref { operand } => {
                let ty = self.check_deref(expr, operand, mode, flow, span);
                if let Some(chain) = self
                    .results
                    .deref_chain(self.body(), expr)
                    .map(<[crate::results::ProtocolCall]>::to_vec)
                {
                    if let Some(mut place) = self.results.place(self.body(), operand).cloned() {
                        place
                            .projections
                            .push(PlaceProjection::ProtocolDeref { expr, step: 0 });
                        place.ty = ty;
                        place.deref = chain.first().map(|call| {
                            if call.method.receiver_adjust == ReceiverAdjust::ExclusiveBorrow {
                                seal_ty::RefKind::Exclusive
                            } else {
                                seal_ty::RefKind::Shared
                            }
                        });
                        place.raw_deref = None;
                        place.exclusive_deref &= chain.iter().all(|call| {
                            call.method.receiver_adjust == ReceiverAdjust::ExclusiveBorrow
                        });
                        self.record_place(expr, place);
                    }
                    if mode == PlaceMode::Read
                        && !self.checking_place_base
                        && !self.is_error(ty)
                        && !self.is_copy(ty)
                        && self
                            .guard_binding_place(self.results.place(self.body(), expr))
                            .is_none()
                    {
                        self.report_move_out_of_deref(ty, span);
                    }
                } else {
                    let raw = self
                        .results
                        .expr_ty(self.body(), operand)
                        .and_then(|pointer| self.hir.ty_ctxt().raw_parts(pointer))
                        .map(|(kind, _)| kind);
                    let deref = self.reference_kind(operand);
                    if let Some(mut place) = self.results.place(self.body(), operand).cloned() {
                        place.projections.push(match raw {
                            Some(_) => PlaceProjection::RawDeref,
                            None => PlaceProjection::Deref,
                        });
                        place.ty = ty;
                        place.deref = if raw.is_some() { None } else { deref };
                        place.raw_deref = raw;
                        place.exclusive_deref &= match raw {
                            Some(kind) => kind.is_mut(),
                            None => deref.is_some_and(seal_ty::RefKind::is_exclusive),
                        };
                        self.record_place(expr, place);
                    }
                    // A raw pointer dereference moves a non-`Copy` value; only
                    // a reference dereference is a read that cannot give up
                    // ownership.
                    if raw.is_none()
                        && mode == PlaceMode::Read
                        && !self.checking_place_base
                        && !self.is_error(ty)
                        && !self.is_copy(ty)
                        && self
                            .guard_binding_place(self.results.place(self.body(), expr))
                            .is_none()
                    {
                        self.report_move_out_of_reference(ty, span);
                    }
                }
                ty
            }
            ExprKind::Field {
                base,
                name,
                name_span,
            } => self.check_field(
                expr,
                FieldAccess {
                    base,
                    name,
                    name_span,
                },
                span,
                flow,
                mode,
            ),
            ExprKind::TupleField {
                base,
                index,
                index_span,
            } => self.check_tuple_field(expr, base, index, index_span, flow, mode),
            ExprKind::Tuple { elements } => self.check_tuple(&elements, expected, flow),
            ExprKind::Struct {
                adt,
                args,
                regions,
                fields,
            } => self.check_struct_literal(
                StructLiteral {
                    expr,
                    definition: adt,
                    explicit: args,
                    regions,
                    fields: &fields,
                    expected,
                    span,
                },
                flow,
            ),
            ExprKind::Variant {
                adt,
                variant,
                args,
                regions,
                fields,
            } => self.check_variant_literal(
                VariantLiteral {
                    expr,
                    definition: adt,
                    variant,
                    explicit: args,
                    regions,
                    fields: &fields,
                    expected,
                    span,
                },
                flow,
            ),
            ExprKind::Array { elements } => self.check_array(&elements, expected, flow, span),
            ExprKind::ArrayRepeat { value, length } => {
                self.check_array_repeat(value, length, expected, flow, span)
            }
            ExprKind::Index { base, index } => self.check_index(
                IndexExpression {
                    expr,
                    base,
                    index,
                    span,
                    mode,
                    expected,
                },
                flow,
            ),
            ExprKind::Slice { base, start, end } => self.check_slice(base, start, end, span, flow),
            ExprKind::SliceRef {
                base,
                start,
                end,
                kind,
            } => self.check_slice_ref(base, start, end, kind, span, flow),
            ExprKind::Len { operand } => self.check_len(operand, span, flow),
            ExprKind::Assert { condition, .. } => self.check_assert(condition, span, flow),
            ExprKind::AssertEq {
                lhs, rhs, equal, ..
            } => self.check_equality_assert(expr, lhs, rhs, equal, flow),
            ExprKind::Panic { message } => self.check_panic(message, flow),
            ExprKind::Exit { code } => self.check_exit(code, flow),
            ExprKind::CallerLocation { location_ty, .. } => self.check_caller_location(location_ty),
            ExprKind::ModulePath { .. } => self.check_module_path(),
            ExprKind::TypeName { .. } => self.check_type_name(),
            ExprKind::TypeOf { operand } => self.check_type_of(operand, flow),
            ExprKind::SizeOf { ty } => self.check_type_layout(ty, span, "a size query"),
            ExprKind::AlignOf { ty } => self.check_type_layout(ty, span, "an alignment query"),
            ExprKind::SizeOfVal { operand } => {
                self.check_value_layout(operand, span, "size_of_val", flow)
            }
            ExprKind::AlignOfVal { operand } => {
                self.check_value_layout(operand, span, "align_of_val", flow)
            }
            ExprKind::NeedsDrop { ty } => self.check_needs_drop(ty),
            ExprKind::OffsetOf { ty, path } => self.check_offset_of(expr, ty, &path, span),
            ExprKind::Drop { operand } => self.check_drop(operand, span, flow),
            ExprKind::Forget { operand } => self.check_forget(operand, span, flow),
            ExprKind::DropInPlace { pointer } => self.check_drop_in_place(pointer, span, flow),
            ExprKind::Unary { op, operand } => self.check_unary(op, operand, expected, flow, span),
            ExprKind::Binary { op, lhs, rhs } => {
                self.check_binary(expr, op, lhs, rhs, expected, flow)
            }
            ExprKind::Cast {
                operand,
                ty,
                as_span,
                target_span,
            } => self.check_cast(expr, operand, ty, as_span, target_span, flow),
            ExprKind::Assign { op, target, value } => {
                self.check_assign(op, target, value, flow, span)
            }
            ExprKind::Update {
                op,
                target,
                postfix: _,
            } => self.check_update(op, target, flow, span),
            ExprKind::Call { callee, args } => {
                self.check_call(expr, callee, &args, expected, flow, span)
            }
            ExprKind::MethodCall {
                receiver,
                name,
                name_span,
                generic_args,
                args,
                trait_ref,
            } => self.check_method_call(
                super::method::MethodCall {
                    expr,
                    receiver,
                    name,
                    name_span,
                    generic_args,
                    args: &args,
                    trait_ref,
                    span,
                },
                expected,
                flow,
            ),
            ExprKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, &arms, expected, flow, span)
            }
            ExprKind::Block(block) => {
                let outcome = self.check_block(block, expected, flow.clone());
                *flow = outcome.flow;
                outcome.ty
            }
            ExprKind::Unsafe { block } => {
                self.unsafe_depth += 1;
                let outcome = self.check_block(block, expected, flow.clone());
                self.unsafe_depth -= 1;
                *flow = outcome.flow;
                outcome.ty
            }
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => self.check_if(condition, then_branch, else_branch, expected, flow, span),
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => self.check_if_let(
                (pattern, scrutinee),
                then_branch,
                else_branch,
                expected,
                flow,
                span,
            ),
            ExprKind::Closure { closure, .. } => self.check_closure(closure, expected, flow, span),
            ExprKind::Capture { closure, index } => {
                self.check_capture(expr, closure, index, mode, span)
            }
            ExprKind::Try {
                operand,
                question_span,
            } => self.check_try(expr, operand, question_span, flow),
            ExprKind::Return(value) => {
                self.check_return_value(value, span, flow);
                self.never()
            }
            ExprKind::Break | ExprKind::Continue => {
                flow.diverges = true;
                self.never()
            }
            ExprKind::Error => self.error_ty(),
        };

        let ty = self.resolve_deep(ty);
        self.record_expr(expr, ty);
        self.check_static_move(expr, ty, mode);
        self.note_const_mut_ref(ty, span);
        if !self.is_error(ty) {
            match &dispatch_kind {
                ExprKind::Call { callee, .. } => {
                    if let ExprKind::Path { res, .. } = self.body().expr(*callee).kind.clone() {
                        match res {
                            Res::Function(function) | Res::AssociatedFunction { function, .. } => {
                                self.check_const_call(function, span)
                            }
                            Res::TraitFunction { .. } | Res::InferredTraitFunction { .. } => {
                                self.report_const_dispatch(span)
                            }
                            _ => {}
                        }
                    }
                }
                ExprKind::MethodCall { receiver, .. } => {
                    self.check_const_method(expr, *receiver, span);
                }
                ExprKind::Index { .. } => self.check_const_index(expr, span),
                _ => {}
            }
        }
        ty
    }

    /// Rejects reading a non-`Copy` static by value.
    ///
    /// A static is permanent storage, so a read that would move out of it is
    /// invalid. A `Copy` field read is allowed, and borrowing never moves.
    fn check_static_move(&mut self, expr: HirExprId, ty: TyId, mode: PlaceMode) {
        if mode != PlaceMode::Read
            || self.checking_place_base
            || self.is_error(ty)
            || self.is_copy(ty)
        {
            return;
        }
        let Some(place) = self.results.place(self.body(), expr) else {
            return;
        };
        if !matches!(place.root, PlaceRoot::Static(_)) || place.contains_deref() {
            return;
        }
        let span = self.body().expr(expr).span;
        let name = self.def_name(place.root.def());
        self.error(
            seal_error_codes::E3058,
            span,
            format!(
                "cannot move `{name}` out of a static, because `{}` is not `Copy`",
                self.ty_text(ty)
            ),
        )
        .help("borrow the static, or read one of its `Copy` fields")
        .emit();
    }

    fn check_path(
        &mut self,
        expr: HirExprId,
        res: Res,
        span: Span,
        expected: Option<TyId>,
        flow: &Flow,
        mode: PlaceMode,
    ) -> TyId {
        match res {
            Res::Local(local) => {
                let ty = self.local_type(local);
                self.record_place(
                    expr,
                    ResolvedPlace {
                        root: PlaceRoot::Local(local),
                        root_ty: ty,
                        projections: Vec::new(),
                        ty,
                        deref: None,
                        raw_deref: None,
                        exclusive_deref: true,
                    },
                );
                if !self.checking_place_base && mode.requires_initialized() && !self.is_error(ty) {
                    self.require_initialized(expr, flow, span);
                }
                ty
            }
            Res::ConstParam { param, def, ty } => {
                if matches!(mode, PlaceMode::Write | PlaceMode::BorrowExclusive) {
                    self.error(
                        seal_error_codes::E3005,
                        span,
                        format!(
                            "cannot assign to the const parameter `{}`",
                            self.def_name(def)
                        ),
                    )
                    .help("a const parameter is a value, not storage; assign to a `mut` binding instead")
                    .emit();
                }
                self.record_place(
                    expr,
                    ResolvedPlace {
                        root: PlaceRoot::ConstParam { param, def },
                        root_ty: ty,
                        projections: Vec::new(),
                        ty,
                        deref: None,
                        raw_deref: None,
                        exclusive_deref: true,
                    },
                );
                ty
            }
            Res::Const(def) | Res::Static(def) => {
                let external = self.hir.extern_static(def).cloned();
                let ty = match &external {
                    Some(data) => data.ty,
                    None => self.hir.body_ret(def).unwrap_or_else(|| self.error_ty()),
                };
                let is_static = matches!(res, Res::Static(_));
                let mutable = is_static && self.hir.definitions().is_mutable(def);
                let assignment = mode == PlaceMode::Write;
                let writes = assignment || mode == PlaceMode::BorrowExclusive;
                if external.is_some() {
                    if self.in_const_context() {
                        let access = if writes {
                            super::const_context::StaticAccess::Write
                        } else {
                            super::const_context::StaticAccess::Read
                        };
                        self.report_const_static_access(access, span);
                    } else if self.unsafe_depth == 0 {
                        self.error(
                            seal_error_codes::E3086,
                            span,
                            format!(
                                "access to the external static `{}` requires an `unsafe` block",
                                self.def_name(def)
                            ),
                        )
                        .help("wrap the access in `unsafe { ... }`")
                        .emit();
                    } else if assignment && !mutable {
                        self.error(
                            seal_error_codes::E3086,
                            span,
                            format!(
                                "cannot assign to the external static `{}`",
                                self.def_name(def)
                            ),
                        )
                        .help("declare it as `extern \"c\" static mut` to allow writes")
                        .emit();
                    }
                } else if mutable {
                    if self.in_const_context() {
                        let access = if writes {
                            super::const_context::StaticAccess::Write
                        } else {
                            super::const_context::StaticAccess::Read
                        };
                        self.report_const_static_access(access, span);
                    } else if self.unsafe_depth == 0 {
                        self.error(
                            seal_error_codes::E3063,
                            span,
                            format!(
                                "access to the mutable static `{}` requires an `unsafe` block",
                                self.def_name(def)
                            ),
                        )
                        .help("wrap the access in `unsafe { ... }`")
                        .emit();
                    }
                } else if assignment {
                    if is_static {
                        self.error(
                            seal_error_codes::E3059,
                            span,
                            format!(
                                "cannot assign to the immutable static `{}`",
                                self.def_name(def)
                            ),
                        )
                        .help("declare it as `static mut` to allow writes")
                        .emit();
                    } else {
                        self.error(
                            seal_error_codes::E3005,
                            span,
                            format!("cannot assign to the constant `{}`", self.def_name(def)),
                        )
                        .help(
                            "a constant is a value, not storage; assign to a `mut` binding instead",
                        )
                        .emit();
                    }
                }
                let root = match res {
                    Res::Const(_) => PlaceRoot::Const(def),
                    _ => PlaceRoot::Static(def),
                };
                self.record_place(
                    expr,
                    ResolvedPlace {
                        root,
                        root_ty: ty,
                        projections: Vec::new(),
                        ty,
                        deref: None,
                        raw_deref: None,
                        exclusive_deref: true,
                    },
                );
                ty
            }
            Res::AssocConst {
                constant,
                self_ty,
                trait_ref,
            } => self.check_assoc_const_read(expr, constant, self_ty, trait_ref, span),
            Res::Function(function) | Res::AssociatedFunction { function, .. } => {
                self.check_function_value(expr, function, span, expected)
            }
            // A capture is reached through `ExprKind::Capture`; a path that
            // still resolves to one is recovery from another error.
            Res::Capture { .. } => self.error_ty(),
            // A variant path is lowered to `ExprKind::Variant`; a path that
            // still resolves to one is recovery from another error.
            Res::Variant { .. } => self.error_ty(),
            Res::TraitFunction { .. } | Res::InferredTraitFunction { .. } => {
                self.error(
                    codes::E3099,
                    span,
                    "a trait method cannot be used as a function pointer",
                )
                .help("call the method through a value, or use a free function")
                .emit();
                self.error_ty()
            }
        }
    }

    /// Types a function item used as a value.
    ///
    /// The item becomes a [`FnPtrDef`] with its instantiated signature. A
    /// generic function needs explicit type arguments: the signature of a
    /// function pointer is fixed by its type, so nothing else could select one
    /// instantiation. The instance is recorded for MIR and code generation,
    /// which emit the address of exactly that function.
    fn check_function_value(
        &mut self,
        expr: HirExprId,
        function: seal_def::DefId,
        span: Span,
        expected: Option<TyId>,
    ) -> TyId {
        let name = self.def_name(function).to_owned();
        if self.hir.is_track_caller(function) {
            self.error(
                codes::E3099,
                span,
                format!(
                    "the `@track_caller` function `{name}` cannot be used as a function pointer"
                ),
            )
            .note(
                "the caller location is passed as a hidden argument, which a function pointer cannot carry",
            )
            .help("call the function directly, or wrap the call in a closure")
            .emit();
            return self.error_ty();
        }
        if self.hir.extern_function(function).is_some() {
            self.error(
                codes::E3099,
                span,
                format!("the external function `{name}` cannot be used as a Seal function pointer"),
            )
            .note("a function implemented outside Seal uses the C ABI")
            .help("cast it to `*raw extern \"c\" func(...)` inside an `unsafe` block")
            .emit();
            return self.error_ty();
        }
        if self.hir.receiver(function).is_some() {
            self.error(
                codes::E3099,
                span,
                format!("the method `{name}` has a receiver, so it is not a function pointer"),
            )
            .help("use a free function, or bind the receiver inside a closure")
            .emit();
            return self.error_ty();
        }
        // A macro helper may only be called from a macro body, so a value of it
        // could be invoked where no invocation exists.
        if self.hir.is_macro_helper(function) {
            let name = self.hir.definitions().name(function);
            self.error(
                codes::E2308,
                span,
                format!(
                    "the macro helper `{}` cannot be used as a value",
                    self.interner.resolve(name)
                ),
            )
            .help("call the helper from a `@supermacro` function instead of storing it")
            .emit();
            return self.error_ty();
        }
        // A host operation has no body in the program, so it has no address: it
        // exists only as a call the interpreter dispatches into the host.
        if self.hir.is_host_function(function) {
            let op = self
                .hir
                .host_function(function)
                .map(|declaration| self.interner.resolve(declaration.op).to_owned())
                .unwrap_or(name);
            self.error(
                codes::E2308,
                span,
                format!("the host operation `{op}` cannot be used as a value"),
            )
            .note("the compiler supplies the implementation, so there is no body to point at")
            .help("call the operation instead of storing it")
            .emit();
            return self.error_ty();
        }

        let explicit = self
            .body()
            .expr_args(expr)
            .map(|substs| self.hir.ty_ctxt().substs_args(substs));
        let explicit_function = self
            .body()
            .expr_function_args(expr)
            .map(|substs| self.hir.ty_ctxt().substs_args(substs));
        let all_generics = self.hir.flattened_generics(function).len();
        let own_generics = self
            .hir
            .generics(function)
            .map_or(0, |generics| generics.params.len());
        let has_explicit = explicit_function
            .as_ref()
            .or(explicit.as_ref())
            .is_some_and(|args| !args.is_empty());
        if all_generics > 0 && (own_generics == 0 || !has_explicit) {
            self.error(
                codes::E3099,
                span,
                format!(
                    "the address of the generic function `{name}` needs explicit type arguments"
                ),
            )
            .help(format!(
                "write the instantiation before the value, as in `{name}::<i32>`"
            ))
            .emit();
            return self.error_ty();
        }

        let from_impl = self.impl_of_function(function).is_some();
        let associated_self = self.body().expr_associated_self(expr);
        let (seed, const_seed) = if from_impl {
            match self.associated_seed(function, explicit.as_deref(), None, associated_self, span) {
                Some(seed) => seed,
                None => return self.error_ty(),
            }
        } else {
            Default::default()
        };
        let explicit_own = explicit_function
            .as_deref()
            .or_else(|| (!from_impl).then_some(explicit.as_deref()).flatten());
        let instantiated =
            self.instantiate_function_with_consts(function, &seed, &const_seed, explicit_own, None);
        let Some((params, ret, substs)) =
            self.finish_function_instantiation(expr, function, instantiated, span)
        else {
            return self.error_ty();
        };
        let is_unsafe = self
            .signature(function)
            .is_some_and(|signature| signature.is_unsafe);
        let natural = self.hir.ty_ctxt().fn_ptr_ty(FnPtrDef {
            params,
            ret,
            is_unsafe,
        });
        self.record_function_address(expr, Instance::new(function, substs));

        // An expected pointer type with the same signature is adopted directly,
        // including a safe function used where an `unsafe` pointer is required.
        // Any other difference is left to the ordinary coercion diagnostic.
        if let Some(expected) = expected.map(|expected| self.resolve_deep(expected))
            && let Some(expected_def) = self.hir.ty_ctxt().fn_ptr_parts(expected)
            && let Some(natural_def) = self.hir.ty_ctxt().fn_ptr_parts(natural)
            && expected_def.params == natural_def.params
            && expected_def.ret == natural_def.ret
            && (expected_def.is_unsafe == natural_def.is_unsafe
                || (!natural_def.is_unsafe && expected_def.is_unsafe))
        {
            return expected;
        }
        natural
    }

    fn check_field(
        &mut self,
        expr: HirExprId,
        access: FieldAccess,
        span: Span,
        flow: &mut Flow,
        mode: PlaceMode,
    ) -> TyId {
        let FieldAccess {
            base,
            name,
            name_span,
        } = access;
        // The base of a field is a place, so infer it without requiring the
        // whole place to be initialized: only the selected field is read or
        // written. The mode still propagates so custom indexing selects the
        // protocol the field access needs.
        let saved = self.checking_place_base;
        self.checking_place_base = true;
        let base_ty = self.infer_expr_mode(base, None, flow, mode);
        self.checking_place_base = saved;
        let base_place = self.results.place(self.body(), base).cloned();
        let exclusive = matches!(mode, PlaceMode::Write | PlaceMode::BorrowExclusive);
        let name_text = self.interner.resolve(name).to_owned();
        let target = format!("field `{name_text}`");
        let outcome = self.field_chain(
            FieldBase {
                expr: base,
                ty: base_ty,
                place: base_place.as_ref(),
                target: &target,
            },
            exclusive,
            span,
            |checker, layer_ty| match checker.hir.ty_ctxt().kind(layer_ty) {
                TyKind::Adt { adt, args, .. } => {
                    match checker.hir.ty_ctxt().field_by_name(adt, name) {
                        Some(field) => {
                            let field_ty = checker.hir.ty_ctxt().substitute(field.ty, args);
                            let field_def = field.def;
                            let _ = checker.require_item_visible(field_def, name_span);
                            checker.warn_deprecated(field_def, name_span);
                            let is_union = checker.hir.ty_ctxt().adt(adt).is_union();
                            FieldProbe::Found((field_ty, field_def, is_union))
                        }
                        None => FieldProbe::Missing(layer_ty),
                    }
                }
                TyKind::Error => FieldProbe::Failed,
                _ => FieldProbe::Skip,
            },
        );

        let mut union_move = None;
        let ty = match outcome {
            FieldChain::Found { value, steps } => {
                let (ty, field, is_union) = value;
                if steps
                    .iter()
                    .any(|step| matches!(step, DerefStep::Protocol(_)))
                {
                    self.report_const_protocol(span);
                }
                let member = if is_union {
                    PlaceProjection::UnionField(field)
                } else {
                    PlaceProjection::Field(field)
                };
                self.record_field_place(expr, base, &steps, member, ty);
                if is_union
                    && let Some(place) = self.results.place(self.body(), expr).cloned()
                    && self.check_union_field_access(&place, field, mode, flow, span)
                {
                    union_move = Some(place);
                }
                ty
            }
            FieldChain::Missing { candidate } => {
                self.report_missing_field(name, candidate.unwrap_or(base_ty), name_span, span);
                self.error_ty()
            }
            FieldChain::Failed => self.error_ty(),
        };
        self.check_capture_subplace_move(base, ty, mode, span);
        if mode.requires_initialized() && !self.is_error(ty) {
            self.require_initialized(expr, flow, span);
        }
        self.report_field_move(expr, ty, mode, span);
        // The move is recorded after the initialization check, which reads the
        // same place: a move made first would make the move itself look like a
        // use of a moved value.
        if let Some(place) = union_move {
            flow.move_out(place.root.def(), &place.path());
        }
        ty
    }

    /// Records the place of a field or tuple-field access reached through an
    /// autoderef chain.
    fn record_field_place(
        &mut self,
        expr: HirExprId,
        base: HirExprId,
        steps: &[DerefStep],
        member: PlaceProjection,
        ty: TyId,
    ) {
        let Some(mut place) = self.results.place(self.body(), base).cloned() else {
            return;
        };
        // The last step decides the access kind, exactly as the last
        // dereference of an explicit place does. A base that already reads
        // through a reference only constrains the steps that borrow it, which
        // `field_chain` already checked.
        let mut access = seal_ty::RefKind::Exclusive;
        let mut calls = Vec::new();
        for step in steps {
            match step {
                DerefStep::Ref { kind } => {
                    access = combined_access(access, *kind);
                    place.projections.push(PlaceProjection::Deref);
                }
                DerefStep::Protocol(call) => {
                    let kind = if call.method.receiver_adjust == ReceiverAdjust::ExclusiveBorrow {
                        seal_ty::RefKind::Exclusive
                    } else {
                        seal_ty::RefKind::Shared
                    };
                    access = combined_access(access, kind);
                    place.projections.push(PlaceProjection::ProtocolDeref {
                        expr,
                        step: calls.len(),
                    });
                    calls.push(call.clone());
                }
            }
        }
        if !steps.is_empty() {
            place.deref = Some(access);
            place.raw_deref = None;
            place.exclusive_deref &= access.is_exclusive();
        }
        if !calls.is_empty() {
            self.record_deref_chain(expr, calls);
        }
        place.projections.push(member);
        place.ty = ty;
        self.record_place(expr, place);
    }

    /// Reports a read that would move a non-`Copy` field or tuple element out
    /// of storage reached through a custom `Deref` chain.
    ///
    /// A plain checked-reference layer keeps its existing rule: reading a field
    /// of a `*Self` receiver stays legal, including a field of a generic type.
    /// A captured sub-place already has its own move diagnostic, so this check
    /// leaves that path to [`Checker::check_capture_subplace_move`].
    fn report_field_move(&mut self, expr: HirExprId, ty: TyId, mode: PlaceMode, span: Span) {
        if mode != PlaceMode::Read
            || self.is_error(ty)
            || self.is_copy(ty)
            || self
                .guard_binding_place(self.results.place(self.body(), expr))
                .is_some()
        {
            return;
        }
        let through_protocol = self.results.place(self.body(), expr).is_some_and(|place| {
            place.contains_protocol_deref() && !matches!(place.root, PlaceRoot::Capture { .. })
        });
        if through_protocol {
            self.report_move_out_of_deref(ty, span);
        }
    }

    /// Reports a named field that no layer of the chain declares.
    fn report_missing_field(&self, name: Symbol, ty: TyId, name_span: Span, span: Span) {
        if matches!(self.hir.ty_ctxt().kind(ty), TyKind::Adt { .. }) {
            self.error(
                seal_error_codes::E2007,
                name_span,
                format!(
                    "the type `{}` has no field `{}`",
                    self.ty_text(ty),
                    self.interner.resolve(name)
                ),
            )
            .help("check the field name against the struct declaration")
            .emit();
        } else {
            self.error(
                seal_error_codes::E3015,
                span,
                format!("a value of type `{}` has no fields", self.ty_text(ty)),
            )
            .help("only struct and union values have named fields")
            .emit();
        }
    }

    /// Applies the union active-field rules to a field projection.
    ///
    /// A write is always allowed because it selects the new active field. An
    /// exclusive borrow is allowed too, but it makes the active field unknown
    /// for every later access. A read, shared borrow, or move needs the field
    /// to be the proven active one, unless the access is inside `unsafe`.
    ///
    /// Returns whether the access moves the union, so the caller can record the
    /// move after checking that the place is initialized.
    fn check_union_field_access(
        &mut self,
        place: &ResolvedPlace,
        field: seal_def::DefId,
        mode: PlaceMode,
        flow: &mut Flow,
        span: Span,
    ) -> bool {
        match mode {
            PlaceMode::Write => {}
            PlaceMode::BorrowExclusive => {
                if place.root.is_local() {
                    flow.invalidate_unions(place.root.def(), &place.path());
                }
            }
            PlaceMode::Read | PlaceMode::Borrow => {
                // A union that holds no value has no active field to prove.
                // The initialization check reports the missing value, so the
                // active-field rule stays silent instead of doubling the
                // diagnostic.
                if !matches!(
                    self.place_state(place, flow),
                    InitState::Initialized | InitState::Inactive | InitState::UnionUnknown
                ) {
                    return false;
                }
                let active = self.proven_active_field(place, flow);
                if active != Some(field) && self.unsafe_depth == 0 {
                    self.report_union_not_active(place, field, active, mode, span);
                }
                if mode != PlaceMode::Read
                    || self.checking_place_base
                    || self.is_error(place.ty)
                    || place.contains_deref()
                    || self.is_copy(place.ty)
                {
                    return false;
                }
                if let Some(union_def) = self.drop_union_in_path(place) {
                    let place_text = self.place_text(place);
                    let union_text = self.def_name(union_def).to_owned();
                    self.error(
                        codes::E2114,
                        span,
                        format!(
                            "cannot move `{place_text}` out of the union `{union_text}`, which implements `Drop`"
                        ),
                    )
                    .help("move or copy the whole union instead of one of its fields")
                    .emit();
                }
                if !place.root.is_local() {
                    return false;
                }
                return true;
            }
        }
        false
    }

    /// Returns the field proven active for the union that owns `field`.
    pub(super) fn proven_active_field(
        &self,
        place: &ResolvedPlace,
        flow: &Flow,
    ) -> Option<seal_def::DefId> {
        if !place.root.is_local() || place.contains_deref() {
            return None;
        }
        let (index, _) = Self::innermost_union(place)?;
        let path = projection_path(&place.projections[..index])?;
        flow.union_active(place.root.def(), &path)
    }

    /// Returns the outermost union in `place` that implements `Drop`.
    pub(super) fn drop_union_in_path(&self, place: &ResolvedPlace) -> Option<seal_def::DefId> {
        let tcx = self.hir.ty_ctxt();
        for (index, projection) in place.projections.iter().enumerate() {
            if !matches!(projection, PlaceProjection::UnionField(_)) {
                continue;
            }
            let Some(prefix_ty) = projection_type(tcx, place.root_ty, &place.projections[..index])
            else {
                continue;
            };
            if !self.needs_drop(prefix_ty) {
                continue;
            }
            if let TyKind::Adt { adt, .. } = tcx.kind(prefix_ty) {
                return Some(tcx.adt(adt).def);
            }
        }
        None
    }

    /// Reports an access that needs `unsafe` because the field is not proven
    /// active.
    pub(super) fn report_union_not_active(
        &mut self,
        place: &ResolvedPlace,
        field: seal_def::DefId,
        active: Option<seal_def::DefId>,
        mode: PlaceMode,
        span: Span,
    ) {
        let place_text = self.place_text(place);
        let field_text = self.def_name(field).to_owned();
        let verb = if mode == PlaceMode::Borrow {
            "borrow"
        } else {
            "read"
        };
        let help = match active {
            Some(active) => format!(
                "the active field is `{}`; prove `{field_text}` is active, or wrap the {verb} in `unsafe {{ ... }}`",
                self.def_name(active)
            ),
            None => format!(
                "the active field is unknown; construct the union with `{field_text}` active, or wrap the {verb} in `unsafe {{ ... }}`"
            ),
        };
        self.error(
            codes::E3110,
            span,
            format!(
                "cannot {verb} `{place_text}` without an `unsafe` block, because it is not the proven active union field"
            ),
        )
        .help(help)
        .emit();
    }

    fn check_tuple_field(
        &mut self,
        expr: HirExprId,
        base: HirExprId,
        index: u32,
        index_span: Span,
        flow: &mut Flow,
        mode: PlaceMode,
    ) -> TyId {
        let saved = self.checking_place_base;
        self.checking_place_base = true;
        let base_ty = self.infer_expr_mode(base, None, flow, mode);
        self.checking_place_base = saved;
        let base_place = self.results.place(self.body(), base).cloned();
        let exclusive = matches!(mode, PlaceMode::Write | PlaceMode::BorrowExclusive);
        let target = format!("tuple element `.{index}`");
        let outcome = self.field_chain(
            FieldBase {
                expr: base,
                ty: base_ty,
                place: base_place.as_ref(),
                target: &target,
            },
            exclusive,
            index_span,
            |checker, layer_ty| match checker.hir.ty_ctxt().kind(layer_ty) {
                TyKind::Tuple(tuple) => {
                    let arity = checker.hir.ty_ctxt().tuple_len(tuple);
                    match checker.hir.ty_ctxt().tuple_element(tuple, index as usize) {
                        Some(element) => FieldProbe::Found(element),
                        None => {
                            checker.report_tuple_index(index, arity, index_span);
                            FieldProbe::Failed
                        }
                    }
                }
                TyKind::Unit => {
                    checker
                        .error(
                            seal_error_codes::E3036,
                            index_span,
                            "the unit value `()` has no tuple elements",
                        )
                        .help("the empty tuple cannot be indexed")
                        .emit();
                    FieldProbe::Failed
                }
                TyKind::Error => FieldProbe::Failed,
                _ => FieldProbe::Skip,
            },
        );

        let ty = match outcome {
            FieldChain::Found { value, steps } => {
                if steps
                    .iter()
                    .any(|step| matches!(step, DerefStep::Protocol(_)))
                {
                    self.report_const_protocol(index_span);
                }
                self.record_field_place(
                    expr,
                    base,
                    &steps,
                    PlaceProjection::TupleField(index),
                    value,
                );
                value
            }
            FieldChain::Missing { .. } => {
                self.error(
                    seal_error_codes::E3015,
                    index_span,
                    format!(
                        "a value of type `{}` has no tuple elements",
                        self.ty_text(base_ty)
                    ),
                )
                .help("numeric field access is only valid on tuples")
                .emit();
                self.error_ty()
            }
            FieldChain::Failed => self.error_ty(),
        };

        self.check_capture_subplace_move(base, ty, mode, index_span);
        if mode.requires_initialized() && !self.is_error(ty) {
            self.require_initialized(expr, flow, index_span);
        }
        self.report_field_move(expr, ty, mode, index_span);
        ty
    }

    fn report_tuple_index(&self, index: u32, arity: usize, span: Span) {
        self.error(
            seal_error_codes::E3036,
            span,
            format!("tuple index `.{index}` is out of bounds for a tuple with {arity} element(s)"),
        )
        .help(if arity == 0 {
            "the unit value `()` has no elements".to_owned()
        } else {
            format!("valid indices are `0` through `{}`", arity - 1)
        })
        .emit();
    }

    fn check_tuple(
        &mut self,
        elements: &[HirExprId],
        expected: Option<TyId>,
        flow: &mut Flow,
    ) -> TyId {
        let expected_elements =
            expected.and_then(|expected| match self.hir.ty_ctxt().kind(expected) {
                TyKind::Tuple(tuple) => {
                    let declared = self.hir.ty_ctxt().tuple_elements(tuple);
                    (declared.len() == elements.len()).then_some(declared)
                }
                TyKind::Unit if elements.is_empty() => Some(Vec::new()),
                _ => None,
            });

        for (position, element) in elements.iter().enumerate() {
            match expected_elements
                .as_ref()
                .and_then(|types| types.get(position))
            {
                Some(expected) => self.check_expr(*element, *expected, flow),
                None => {
                    self.infer_expr(*element, None, flow);
                }
            }
        }

        if elements.is_empty() {
            return self.unit();
        }
        let types: Vec<TyId> = elements
            .iter()
            .map(|element| {
                self.results
                    .expr_ty(self.body(), *element)
                    .unwrap_or_else(|| {
                        panic!("a checked tuple element has no type; this is a compiler bug")
                    })
            })
            .collect();
        self.hir.ty_ctxt().tuple_ty(&types)
    }

    fn check_array(
        &mut self,
        elements: &[HirExprId],
        expected: Option<TyId>,
        flow: &mut Flow,
        span: Span,
    ) -> TyId {
        let expected_parts = expected.and_then(|ty| self.array_parts_arg(ty));
        if elements.is_empty() {
            if let Some((element, length)) = expected_parts {
                let expected = expected.expect("an array with a known element type");
                let zero = self.hir.ty_ctxt().usize_const(0);
                if self
                    .infer
                    .unify_const(self.hir.ty_ctxt(), length, zero)
                    .is_err()
                {
                    self.mismatch(span, expected, self.array_ty(element, 0));
                    return self.error_ty();
                }
                return expected;
            }
            if let Some(expected) = expected {
                self.mismatch(span, expected, self.array_ty(self.error_ty(), 0));
                return self.error_ty();
            }
            self.error(
                seal_error_codes::E3019,
                span,
                "cannot infer the element type of an empty array",
            )
            .help("annotate the binding with an array type, such as `[i32; 0]`")
            .emit();
            return self.error_ty();
        }

        let element_expected = expected_parts.map(|(element, _)| element);
        let first = match element_expected {
            Some(expected) => self.check_expr_against(elements[0], expected, flow),
            None => self.infer_expr(elements[0], None, flow),
        };
        let element_ty = element_expected.unwrap_or(first);
        for element in &elements[1..] {
            self.check_expr(*element, element_ty, flow);
        }

        let actual = self.array_ty(element_ty, elements.len() as u64);
        if let Some((_, length)) = expected_parts {
            let count = self.hir.ty_ctxt().usize_const(elements.len() as u64);
            if self
                .infer
                .unify_const(self.hir.ty_ctxt(), length, count)
                .is_err()
            {
                self.mismatch(span, expected.expect("an expected array type"), actual);
                return self.error_ty();
            }
        }
        if expected.is_none() && self.array_exceeds_address_space(actual) {
            self.report_array_too_large(span, actual, "array literal");
            return self.error_ty();
        }
        actual
    }

    fn check_array_repeat(
        &mut self,
        value: HirExprId,
        length: seal_ty::ConstArg,
        expected: Option<TyId>,
        flow: &mut Flow,
        span: Span,
    ) -> TyId {
        let expected_parts = expected.and_then(|ty| self.array_parts_arg(ty));
        let element_expected = expected_parts.map(|(element, _)| element);
        let value_ty = match element_expected {
            Some(expected) => self.check_expr_against(value, expected, flow),
            None => self.infer_expr(value, None, flow),
        };
        if !self.is_error(value_ty) && !self.is_copy(value_ty) {
            self.error(
                seal_error_codes::E3020,
                self.body().expr(value).span,
                format!(
                    "cannot repeat a value of type `{}` because it is not `Copy`",
                    self.ty_text(value_ty)
                ),
            )
            .help("build each element separately, or use a `Copy` element type")
            .emit();
        }

        let mut length = self.normalize_const_arg(length);
        length = self.check_array_length_arg(length, span);
        if let Some((_, expected_length)) = expected_parts {
            let actual = self.hir.ty_ctxt().array_ty_with(value_ty, length);
            if self
                .infer
                .unify_const(self.hir.ty_ctxt(), expected_length, length)
                .is_err()
            {
                self.mismatch(span, expected.expect("an expected array type"), actual);
                return self.error_ty();
            }
            length = self.normalize_const_arg(length);
            length = self.check_array_length_arg(length, span);
        }
        let actual = self.hir.ty_ctxt().array_ty_with(value_ty, length);
        if self.const_arg_contains_infer(length) {
            self.report_unresolved_const_length(span);
            return self.error_ty();
        }
        if expected.is_none() && self.array_exceeds_address_space(actual) {
            self.report_array_too_large(span, actual, "array repeat");
            return self.error_ty();
        }
        actual
    }

    /// Validates an array length or repeat count after normalization.
    pub(super) fn check_array_length_arg(
        &mut self,
        length: seal_ty::ConstArg,
        span: Span,
    ) -> seal_ty::ConstArg {
        match length {
            seal_ty::ConstArg::Error => seal_ty::ConstArg::Error,
            seal_ty::ConstArg::Value { ty, value } => {
                if !self.hir.ty_ctxt().same_type(ty, self.usize_ty()) {
                    self.error(
                        codes::E3155,
                        span,
                        format!(
                            "the array length has type `{}`, expected `usize`",
                            self.ty_text(ty)
                        ),
                    )
                    .emit();
                    return seal_ty::ConstArg::Error;
                }
                match value {
                    seal_ty::ConstScalar::Int(bits) if bits > u128::from(u32::MAX) => {
                        self.error(
                            codes::E3158,
                            span,
                            "the array length exceeds the supported maximum",
                        )
                        .help(format!(
                            "the maximum supported array length is {} elements",
                            u32::MAX
                        ))
                        .emit();
                        seal_ty::ConstArg::Error
                    }
                    seal_ty::ConstScalar::Int(_) => length,
                    seal_ty::ConstScalar::Bool(_) | seal_ty::ConstScalar::Char(_) => {
                        self.error(
                            codes::E3155,
                            span,
                            "the array length must be an integer, expected `usize`",
                        )
                        .emit();
                        seal_ty::ConstArg::Error
                    }
                }
            }
            seal_ty::ConstArg::Param(_)
            | seal_ty::ConstArg::Unevaluated { .. }
            | seal_ty::ConstArg::Hole { .. }
            | seal_ty::ConstArg::Infer(_) => length,
        }
    }

    fn report_unresolved_const_length(&self, span: Span) {
        self.error(
            codes::E3156,
            span,
            "the array length `_` cannot be inferred in this position",
        )
        .help("write a concrete length or add an array type annotation")
        .emit();
    }

    fn check_index(&mut self, access: IndexExpression, flow: &mut Flow) -> TyId {
        let IndexExpression {
            expr,
            base,
            index,
            span,
            mode,
            expected,
        } = access;
        // The base is a place, so indexing checks initialization on the
        // selected element or through the protocol call, not on the whole base
        // expression. The mode still propagates so nested custom indices use
        // `Index` for reads and `IndexMut` for writes.
        let saved = self.checking_place_base;
        self.checking_place_base = true;
        let mut base_ty = self.infer_expr_mode(base, None, flow, mode);
        self.checking_place_base = saved;
        let mut auto_deref = None;
        if let TyKind::Ref { kind, pointee, .. } = self.hir.ty_ctxt().kind(base_ty)
            && matches!(
                self.hir.ty_ctxt().kind(pointee),
                TyKind::Array { .. } | TyKind::Slice { .. }
            )
        {
            auto_deref = Some(kind);
            base_ty = pointee;
        }

        let (element, length, dynamic_length) = match self.hir.ty_ctxt().kind(base_ty) {
            TyKind::Array { element, length } => (element, Some(length), false),
            TyKind::Slice { element } => (element, None, true),
            _ => {
                if let Some(ty) = self.resolve_index(
                    IndexAccess {
                        expr,
                        base,
                        base_ty,
                        index,
                        mode,
                        span,
                        expected,
                    },
                    flow,
                ) {
                    return ty;
                }
                self.check_expr(index, self.usize_ty(), flow);
                if !self.is_error(base_ty) {
                    self.error(
                        seal_error_codes::E3021,
                        span,
                        format!("cannot index a value of type `{}`", self.ty_text(base_ty)),
                    )
                    .help("only arrays and slices can be indexed")
                    .emit();
                }
                return self.error_ty();
            }
        };

        let index_ty = self.infer_expr(index, Some(self.usize_ty()), flow);
        if index_ty != self.usize_ty() && !self.is_error(index_ty) {
            self.mismatch(self.body().expr(index).span, self.usize_ty(), index_ty);
        }

        let constant = if dynamic_length {
            None
        } else {
            let concrete = length.and_then(|length| self.hir.ty_ctxt().const_to_u64(length));
            concrete.and_then(|length| self.constant_index(index, length))
        };

        if mode == PlaceMode::Read
            && !self.checking_place_base
            && auto_deref.is_some()
            && !self.is_error(element)
            && !self.is_copy(element)
            && self
                .guard_binding_place(self.results.place(self.body(), base))
                .is_none()
        {
            self.report_move_out_of_reference(element, span);
        }

        if let Some(mut place) = self.results.place(self.body(), base).cloned() {
            if let Some(kind) = auto_deref {
                place.projections.push(PlaceProjection::Deref);
                place.deref = Some(kind);
                place.exclusive_deref &= kind.is_exclusive();
            }
            let length = length.unwrap_or_else(|| self.hir.ty_ctxt().usize_const(0));
            place.projections.push(PlaceProjection::Index {
                index,
                constant,
                length,
                dynamic_length,
            });
            place.ty = element;
            self.record_place(expr, place);
            self.check_capture_subplace_move(base, element, mode, span);
        }
        if mode.requires_initialized() && !self.is_error(element) && index_ty == self.usize_ty() {
            self.require_initialized(expr, flow, span);
        }
        element
    }

    /// Returns the constant value of an index, reporting an out-of-range literal.
    fn constant_index(&self, index: HirExprId, length: u64) -> Option<u64> {
        let index_span = self.body().expr(index).span;
        let ExprKind::Lit(Literal::Int {
            value, ref suffix, ..
        }) = self.body().expr(index).kind
        else {
            return None;
        };
        if !suffix.is_none_or(|suffix| self.interner.resolve(suffix) == "usize") {
            return None;
        }
        if value >= u128::from(length) {
            self.error(
                seal_error_codes::E3022,
                index_span,
                format!("array index `{value}` is out of bounds for an array of length {length}"),
            )
            .help(if length == 0 {
                "an array of length 0 has no valid indices"
            } else {
                "the last valid index is `length - 1`"
            })
            .emit();
            None
        } else {
            Some(value as u64)
        }
    }

    fn check_struct_literal(&mut self, literal: StructLiteral<'_>, flow: &mut Flow) -> TyId {
        let StructLiteral {
            expr,
            definition,
            explicit,
            regions,
            fields,
            expected,
            span,
        } = literal;
        let Some(adt) = self.hir.adt(definition) else {
            return self.error_ty();
        };
        let generics = self.aggregate_generics(definition);
        let args = self.aggregate_arguments(adt, &generics, explicit, expected);
        let substs = self.hir.ty_ctxt().generic_substs(&args);
        // Name resolution already enforces exactly one initializer; repeating
        // the check here keeps a malformed tree from reaching MIR.
        if self.hir.ty_ctxt().adt(adt).is_union() && fields.len() != 1 {
            self.error(
                seal_error_codes::E2111,
                span,
                format!(
                    "this union literal initializes {} field(s), but a union literal initializes exactly one",
                    fields.len()
                ),
            )
            .help("name exactly one field inside the braces")
            .emit();
        }
        for (field, value) in fields {
            let _ = self.require_item_visible(*field, self.body().expr(*value).span);
            let field_ty = match self.hir.ty_ctxt().field(adt, *field) {
                Some(field) => self.substitute(field.ty, substs),
                None => {
                    self.error(
                        seal_error_codes::E2007,
                        span,
                        "this struct literal names a field that no longer exists",
                    )
                    .emit();
                    self.error_ty()
                }
            };
            self.check_expr(*value, field_ty, flow);
        }
        let regions = self.aggregate_regions(adt, regions, expected, fields, None);
        let ty = self.hir.ty_ctxt().adt_ty_with_regions(adt, substs, regions);
        if let Some(expected) = expected {
            self.mismatch(span, expected, ty);
        }
        let Some(args) =
            self.finish_aggregate_instantiation(expr, definition, &generics, &args, span)
        else {
            return self.error_ty();
        };
        self.hir.ty_ctxt().adt_ty_with_regions(
            adt,
            self.hir.ty_ctxt().generic_substs(&args),
            regions,
        )
    }

    /// Checks a constructed enum variant against its declared fields.
    fn check_variant_literal(&mut self, literal: VariantLiteral<'_>, flow: &mut Flow) -> TyId {
        let VariantLiteral {
            expr,
            definition,
            variant,
            explicit,
            regions,
            fields,
            expected,
            span,
        } = literal;
        let Some(adt) = self.hir.adt(definition) else {
            return self.error_ty();
        };
        let Some(variant_def) = self.hir.ty_ctxt().variant(adt, variant) else {
            self.error(
                seal_error_codes::E2032,
                span,
                "this enum variant no longer exists",
            )
            .emit();
            return self.error_ty();
        };
        let generics = self.aggregate_generics(definition);
        let args = self.aggregate_arguments(adt, &generics, explicit, expected);
        let substs = self.hir.ty_ctxt().generic_substs(&args);
        for (field, value) in fields {
            let field_ty = match variant_def.field(*field) {
                Some(field) => self.substitute(field.ty, substs),
                None => {
                    self.error(
                        seal_error_codes::E2007,
                        span,
                        "this variant literal names a field that no longer exists",
                    )
                    .emit();
                    self.error_ty()
                }
            };
            self.check_expr(*value, field_ty, flow);
        }
        let regions = self.aggregate_regions(adt, regions, expected, fields, Some(variant));
        let ty = self.hir.ty_ctxt().adt_ty_with_regions(adt, substs, regions);
        if let Some(expected) = expected {
            self.mismatch(span, expected, ty);
        }
        let Some(args) =
            self.finish_aggregate_instantiation(expr, definition, &generics, &args, span)
        else {
            return self.error_ty();
        };
        self.hir.ty_ctxt().adt_ty_with_regions(
            adt,
            self.hir.ty_ctxt().generic_substs(&args),
            regions,
        )
    }

    /// Checks that `condition` has type `bool`.
    pub(super) fn check_condition(&mut self, condition: HirExprId, flow: &mut Flow) {
        let ty = self.infer_expr(condition, Some(self.bool_ty()), flow);
        if !self.is_bool(ty) && !self.is_error(ty) && !self.is_never(ty) {
            self.error(
                seal_error_codes::E3003,
                self.body().expr(condition).span,
                format!("expected `bool`, found `{}`", self.ty_text(ty)),
            )
            .help("conditions must have type `bool`")
            .emit();
        }
    }

    fn check_if(
        &mut self,
        condition: HirExprId,
        then_branch: HirBlockId,
        else_branch: Option<HirBlockId>,
        expected: Option<TyId>,
        flow: &mut Flow,
        span: Span,
    ) -> TyId {
        self.check_condition(condition, flow);
        let start = flow.clone();

        let Some(else_branch) = else_branch else {
            let then_out = self.check_block(then_branch, None, start.clone());
            return self.finish_if_without_else(
                "if",
                (then_branch, then_out),
                expected,
                flow,
                start,
                span,
            );
        };

        let then_out = self.check_block(then_branch, expected, start.clone());
        let else_expected = match expected {
            Some(expected) => Some(expected),
            None if self.is_never(then_out.ty) => None,
            None => Some(then_out.ty),
        };
        let else_out = self.check_block(else_branch, else_expected, start);
        self.finish_if_with_else(then_out, else_out, expected, flow)
    }

    /// Checks an `if let` expression.
    ///
    /// The scrutinee is evaluated once. The pattern may be refutable; when it
    /// matches, its bindings are initialized in the then branch only. The else
    /// branch starts from the state before the pattern, because no binding is
    /// available when the match fails.
    fn check_if_let(
        &mut self,
        (pattern, scrutinee): (HirPatternId, HirExprId),
        then_branch: HirBlockId,
        else_branch: Option<HirBlockId>,
        expected: Option<TyId>,
        flow: &mut Flow,
        span: Span,
    ) -> TyId {
        let scrutinee_ty = self.infer_expr(scrutinee, None, flow);
        let start = flow.clone();
        let mut matched = start.clone();
        let place = self.results.place(self.body(), scrutinee).cloned();
        let moves = self.check_pattern(pattern, scrutinee_ty, &mut matched, place.as_ref());
        self.apply_pattern_moves(&mut matched, &moves);

        let Some(else_branch) = else_branch else {
            let then_out = self.check_block(then_branch, None, matched);
            return self.finish_if_without_else(
                "if let",
                (then_branch, then_out),
                expected,
                flow,
                start,
                span,
            );
        };

        let then_out = self.check_block(then_branch, expected, matched);
        let else_expected = match expected {
            Some(expected) => Some(expected),
            None if self.is_never(then_out.ty) => None,
            None => Some(then_out.ty),
        };
        let else_out = self.check_block(else_branch, else_expected, start);
        self.finish_if_with_else(then_out, else_out, expected, flow)
    }

    /// Combines the branches of a conditional that has no `else`, where the
    /// missing branch produces `()`.
    fn finish_if_without_else(
        &mut self,
        construct: &str,
        (then_branch, then_out): (HirBlockId, super::stmt::BlockOutcome),
        expected: Option<TyId>,
        flow: &mut Flow,
        otherwise: Flow,
        span: Span,
    ) -> TyId {
        let result = match expected {
            Some(expected) if expected != self.unit() && !self.is_error(expected) => {
                self.mismatch(span, expected, self.unit());
                if self.is_error(then_out.ty) {
                    self.error_ty()
                } else {
                    expected
                }
            }
            Some(expected) => {
                if !self.is_unit(then_out.ty)
                    && !self.is_never(then_out.ty)
                    && !self.is_error(then_out.ty)
                {
                    self.report_if_without_else(construct, then_branch, then_out.ty);
                }
                expected
            }
            None => {
                if !self.is_unit(then_out.ty)
                    && !self.is_never(then_out.ty)
                    && !self.is_error(then_out.ty)
                {
                    self.report_if_without_else(construct, then_branch, then_out.ty);
                }
                self.unit()
            }
        };
        flow.merge(then_out.flow, otherwise);
        result
    }

    /// Combines the branches of a conditional that has an `else`.
    fn finish_if_with_else(
        &mut self,
        then_out: super::stmt::BlockOutcome,
        else_out: super::stmt::BlockOutcome,
        expected: Option<TyId>,
        flow: &mut Flow,
    ) -> TyId {
        flow.merge(then_out.flow, else_out.flow);

        if let Some(expected) = expected {
            if self.is_error(then_out.ty) || self.is_error(else_out.ty) {
                return self.error_ty();
            }
            return expected;
        }

        if self.is_never(then_out.ty) {
            else_out.ty
        } else if self.is_never(else_out.ty) {
            then_out.ty
        } else if self.is_error(then_out.ty) || self.is_error(else_out.ty) {
            self.error_ty()
        } else if then_out.ty == else_out.ty {
            then_out.ty
        } else {
            // `check_block` already reported the mismatch against `then_out.ty`.
            self.error_ty()
        }
    }

    fn report_if_without_else(&self, construct: &str, then_branch: HirBlockId, found: TyId) {
        self.error(
            seal_error_codes::E3001,
            self.body().block(then_branch).span,
            format!(
                "`{construct}` without `else` requires the branch to have type `()`, found `{}`",
                self.ty_text(found)
            ),
        )
        .help("add an `else` branch, or make the branch evaluate to `()`")
        .emit();
    }
}

/// Combines two access kinds, keeping the weaker one.
///
/// A shared layer in the middle of a path makes everything after it read-only,
/// even when the last reference is exclusive.
fn combined_access(left: seal_ty::RefKind, right: seal_ty::RefKind) -> seal_ty::RefKind {
    if left.is_exclusive() && right.is_exclusive() {
        seal_ty::RefKind::Exclusive
    } else {
        seal_ty::RefKind::Shared
    }
}

/// Converts projections to move-path elements, or `None` when the path is not
/// statically known.
///
/// A dereference or a dynamic index stops the correspondence: the fact belongs
/// to storage in another frame, or to an element the compiler cannot name.
fn projection_path(projections: &[PlaceProjection]) -> Option<Vec<PathElem>> {
    let mut path = Vec::with_capacity(projections.len());
    for projection in projections {
        match projection {
            PlaceProjection::Field(field) => path.push(PathElem::Field(*field)),
            PlaceProjection::UnionField(field) => path.push(PathElem::UnionField(*field)),
            PlaceProjection::TupleField(index) => path.push(PathElem::TupleField(*index)),
            PlaceProjection::Index {
                constant: Some(index),
                ..
            } => path.push(PathElem::Index(*index)),
            PlaceProjection::Deref
            | PlaceProjection::RawDeref
            | PlaceProjection::Index { constant: None, .. }
            | PlaceProjection::CustomIndex { .. }
            | PlaceProjection::ProtocolDeref { .. } => return None,
        }
    }
    Some(path)
}

/// Returns the type reached by applying `projections` to `root_ty`.
fn projection_type(tcx: &TyCtxt, root_ty: TyId, projections: &[PlaceProjection]) -> Option<TyId> {
    let mut ty = root_ty;
    for projection in projections {
        ty = match (tcx.kind(ty), projection) {
            (TyKind::Adt { adt, args, .. }, PlaceProjection::Field(field))
            | (TyKind::Adt { adt, args, .. }, PlaceProjection::UnionField(field)) => {
                tcx.field_ty(adt, args, *field)?
            }
            (TyKind::Tuple(tuple), PlaceProjection::TupleField(index)) => {
                tcx.tuple_element(tuple, *index as usize)?
            }
            (TyKind::Array { element, .. }, PlaceProjection::Index { .. }) => element,
            _ => return None,
        };
    }
    Some(ty)
}
