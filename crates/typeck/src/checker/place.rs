//! Places: assignment, compound assignment, increment/decrement, and the
//! initialization checks that read a place.

use seal_ast::{AssignOp, UpdateOp};
use seal_error_codes as codes;
use seal_hir::HirExprId;
use seal_span::Span;
use seal_ty::{InitState, TyId};

use super::Checker;
use super::PlaceMode;
use super::flow::Flow;
use crate::results::{PlaceProjection, PlaceRoot, ResolvedPlace};

impl Checker<'_> {
    pub(super) fn check_assign(
        &mut self,
        op: AssignOp,
        target: HirExprId,
        value: HirExprId,
        flow: &mut Flow,
        span: Span,
    ) -> TyId {
        let target_span = self.body().expr(target).span;
        let target_is_deref = matches!(
            self.body().expr(target).kind,
            seal_hir::ExprKind::Deref { .. }
        );
        if self.hir.place(self.body(), target).is_none() && !target_is_deref {
            self.report_bad_target(target, target_span);
            self.record_expr(target, self.error_ty());
            self.infer_expr(value, None, flow);
            return self.error_ty();
        }

        let plain = op == AssignOp::Assign;
        let ty = self.infer_place(target, flow);
        let resolved = self.results.place(self.body(), target).cloned();
        if self.guard_binding_place(resolved.as_ref()).is_some() {
            self.check_expr(value, ty, flow);
            return self.unit();
        }
        let Some(root) = resolved.as_ref().map(|place| place.root) else {
            // A dereference of a pointer value, such as `*(pointer.add(1))`,
            // has no local-rooted place; MIR materializes the pointer in a
            // temporary. Validate the write through its pointer kind.
            if let Some(kind) = self.raw_deref_kind(target) {
                if !kind.is_mut() {
                    self.error(
                        codes::E3075,
                        target_span,
                        "cannot write through a `*raw T` pointer",
                    )
                    .help("declare the pointer as `*raw mut T` to write through it")
                    .emit();
                }
                if !plain {
                    self.check_assign_op(op, ty, span);
                }
                self.check_expr(value, ty, flow);
                return self.unit();
            }
            if let Some(kind) = self.deref_kind(target) {
                if !kind.is_exclusive() {
                    self.report_shared_write(target_span);
                } else if !plain {
                    self.check_assign_op(op, ty, span);
                }
                self.check_expr(value, ty, flow);
                return self.unit();
            }
            if !self.is_error(ty) {
                self.report_bad_target(target, target_span);
            }
            self.check_expr(value, ty, flow);
            return self.unit();
        };

        // A write through a raw pointer needs `*raw mut T`; the last raw
        // dereference is the one that reaches the destination.
        if let Some(kind) = self.raw_deref_kind(target) {
            if !kind.is_mut() {
                self.error(
                    codes::E3075,
                    target_span,
                    "cannot write through a `*raw T` pointer",
                )
                .help("declare the pointer as `*raw mut T` to write through it")
                .emit();
            }
            if !plain {
                self.check_assign_op(op, ty, span);
            }
            self.check_expr(value, ty, flow);
            return self.unit();
        }

        // A write through a reference needs `*mut T`: the last dereference is
        // the one that reaches the destination. `*T` is read-only (D4).
        if let Some(kind) = self.deref_kind(target) {
            if !kind.is_exclusive() {
                self.report_shared_write(target_span);
                self.check_expr(value, ty, flow);
                return self.unit();
            }
            if !plain {
                self.check_assign_op(op, ty, span);
            }
            self.check_expr(value, ty, flow);
            return self.unit();
        }

        let mutable = self.root_is_writable(root);
        let whole = resolved.as_ref().is_none_or(ResolvedPlace::is_whole);
        let initialized = resolved
            .as_ref()
            .is_some_and(|place| self.place_state(place, flow) == InitState::Initialized);

        // A union field write reinitializes the whole union, but only when the
        // union still holds a value. Once it was moved, every field write is a
        // use of the moved value; a whole-union assignment is the way back.
        if plain
            && let Some(place) = resolved.as_ref()
            && place.root.is_local()
            && !place.contains_deref()
            && Self::innermost_union(place).is_some()
            && self.place_state(place, flow) == InitState::Moved
        {
            self.report_unusable_place(place, flow, target_span);
        }

        // A runtime index cannot prove which element is written, so the whole
        // array must already be initialized; otherwise the write would leave
        // the other elements in an unknown state.
        if plain
            && resolved
                .as_ref()
                .is_some_and(ResolvedPlace::has_dynamic_index)
            && !initialized
        {
            self.report_place_uninitialized(resolved.as_ref(), target_span);
            self.check_expr(value, ty, flow);
            return self.unit();
        }

        // D9: an uninitialized immutable binding may be initialized once by a
        // whole assignment. Field writes always require `mut`, because they do
        // not initialize the binding as a whole.
        if root.is_local() && !mutable && (!plain || !whole || initialized) {
            let name = self.def_name(root.def());
            self.error(
                codes::E3004,
                target_span,
                format!("cannot assign to `{name}`, as it is not declared as mutable"),
            )
            .help("declare it with `let mut` to allow assignment")
            .emit();
        }
        if !plain {
            if !initialized {
                match resolved.as_ref() {
                    Some(place) if place.root.is_local() && !place.contains_deref() => {
                        self.report_unusable_place(place, flow, target_span);
                    }
                    other => self.report_place_uninitialized(other, target_span),
                }
            }
            self.check_assign_op(op, ty, span);
        }

        // Active-field facts of the right-hand side must be captured before it
        // is checked, because checking may move the local they describe.
        let facts = self.active_facts(value, flow);
        self.check_expr(value, ty, flow);
        if let Some(place) = resolved
            && place.root.is_local()
            && !place.contains_custom_index()
        {
            flow.assign(place.root.def(), &place.path());
            self.apply_active_facts(flow, place.root.def(), &place.path(), facts);
        }
        self.unit()
    }

    pub(super) fn check_update(
        &mut self,
        op: UpdateOp,
        target: HirExprId,
        flow: &mut Flow,
        span: Span,
    ) -> TyId {
        let target_span = self.body().expr(target).span;
        let target_is_deref = matches!(
            self.body().expr(target).kind,
            seal_hir::ExprKind::Deref { .. }
        );
        if self.hir.place(self.body(), target).is_none() && !target_is_deref {
            self.report_bad_target(target, target_span);
            self.record_expr(target, self.error_ty());
            return self.error_ty();
        }

        let ty = self.infer_place(target, flow);
        let resolved = self.results.place(self.body(), target).cloned();
        if self.guard_binding_place(resolved.as_ref()).is_some() {
            return self.unit();
        }
        let Some(root) = resolved.as_ref().map(|place| place.root) else {
            if let Some(kind) = self.raw_deref_kind(target) {
                if !kind.is_mut() {
                    self.error(
                        codes::E3075,
                        target_span,
                        "cannot write through a `*raw T` pointer",
                    )
                    .help("declare the pointer as `*raw mut T` to write through it")
                    .emit();
                }
                self.check_update_numeric(op, ty, span);
                return self.unit();
            }
            if let Some(kind) = self.deref_kind(target) {
                if !kind.is_exclusive() {
                    self.report_shared_write(target_span);
                }
                self.check_update_numeric(op, ty, span);
                return self.unit();
            }
            if !self.is_error(ty) {
                self.report_bad_target(target, target_span);
            }
            return self.unit();
        };

        if let Some(kind) = self.raw_deref_kind(target) {
            if !kind.is_mut() {
                self.error(
                    codes::E3075,
                    target_span,
                    "cannot write through a `*raw T` pointer",
                )
                .help("declare the pointer as `*raw mut T` to write through it")
                .emit();
            }
            self.check_update_numeric(op, ty, span);
            return self.unit();
        }

        if let Some(kind) = self.deref_kind(target) {
            if !kind.is_exclusive() {
                self.report_shared_write(target_span);
                return self.unit();
            }
            self.check_update_numeric(op, ty, span);
            return self.unit();
        }

        if root.is_local() && !self.root_is_writable(root) {
            let name = self.def_name(root.def());
            self.error(
                codes::E3004,
                target_span,
                format!("cannot assign to `{name}`, as it is not declared as mutable"),
            )
            .help("declare it with `let mut` to allow assignment")
            .emit();
        }
        if !resolved
            .as_ref()
            .is_some_and(|place| self.place_state(place, flow) == InitState::Initialized)
        {
            match resolved.as_ref() {
                Some(place) if place.root.is_local() && !place.contains_deref() => {
                    self.report_unusable_place(place, flow, target_span);
                }
                other => self.report_place_uninitialized(other, target_span),
            }
        }
        self.check_update_numeric(op, ty, span);

        if let Some(place) = resolved
            && place.root.is_local()
            && !place.contains_custom_index()
        {
            flow.assign(place.root.def(), &place.path());
        }
        self.unit()
    }

    /// Returns `true` when the root definition permits writes.
    pub(super) fn root_is_writable(&self, root: PlaceRoot) -> bool {
        match root {
            PlaceRoot::Local(def) | PlaceRoot::Static(def) => {
                self.hir.definitions().is_mutable(def)
            }
            // A closure body may write a captured value; whether the enclosing
            // binding is mutable is decided when the closure borrows it.
            PlaceRoot::Capture { .. } => true,
            PlaceRoot::Const(_) | PlaceRoot::ConstParam { .. } => false,
        }
    }

    /// Requires a place expression to be initialized before it is read.
    pub(super) fn require_initialized(&mut self, expr: HirExprId, flow: &Flow, span: Span) {
        let Some(place) = self.results.place(self.body(), expr).cloned() else {
            return;
        };
        if place.contains_deref() || !place.root.is_local() {
            return;
        }
        let state = self.place_state(&place, flow);
        match state {
            InitState::Initialized => {}
            // A union field that is not the active one still has storage. The
            // field-access gate reports the missing proof, because only it
            // knows whether the access is a read, a borrow, or a write.
            InitState::Inactive | InitState::UnionUnknown => {}
            InitState::Moved => {
                let text = self.place_text(&place);
                self.error(
                    codes::E3011,
                    span,
                    format!("`{text}` was moved and cannot be used again"),
                )
                .help("reassign the value before using it")
                .emit();
            }
            _ => {
                let text = self.place_text(&place);
                self.error(
                    codes::E3011,
                    span,
                    format!("`{text}` is possibly uninitialized"),
                )
                .help(format!("assign a value to `{text}` before reading it"))
                .emit();
            }
        }
    }

    /// Reports a place that cannot be used for a read-modify-write operation.
    ///
    /// A moved place and an uninitialized place both need a value before they
    /// can be read; an inactive or unknown union field needs `unsafe` instead.
    pub(super) fn report_unusable_place(&mut self, place: &ResolvedPlace, flow: &Flow, span: Span) {
        match self.place_state(place, flow) {
            InitState::Moved => {
                let text = self.place_text(place);
                self.error(
                    codes::E3011,
                    span,
                    format!("`{text}` was moved and cannot be used again"),
                )
                .help("reassign the value before using it")
                .emit();
            }
            InitState::Inactive | InitState::UnionUnknown => {
                if let Some((_, field)) = Self::innermost_union(place) {
                    let active = self.proven_active_field(place, flow);
                    self.report_union_not_active(place, field, active, PlaceMode::Read, span);
                } else {
                    self.report_place_uninitialized(Some(place), span);
                }
            }
            _ => self.report_place_uninitialized(Some(place), span),
        }
    }

    /// Returns the initialization state of a resolved place.
    pub(super) fn place_state(&self, place: &ResolvedPlace, flow: &Flow) -> InitState {
        if !place.root.is_local() {
            return InitState::Initialized;
        }
        flow.state(
            place.root.def(),
            &place.path(),
            place.root_ty,
            self.hir.ty_ctxt(),
        )
    }

    /// Renders a place as written, for diagnostics.
    pub(super) fn place_text(&self, place: &ResolvedPlace) -> String {
        let mut text = self.def_name(place.root.def()).to_owned();
        for projection in &place.projections {
            match projection {
                PlaceProjection::Field(field) | PlaceProjection::UnionField(field) => {
                    text.push('.');
                    text.push_str(self.def_name(*field));
                }
                PlaceProjection::TupleField(index) => {
                    text.push('.');
                    text.push_str(&index.to_string());
                }
                PlaceProjection::Index {
                    constant: Some(index),
                    ..
                } => {
                    text.push_str(&format!("[{index}]"));
                }
                PlaceProjection::Index { constant: None, .. }
                | PlaceProjection::CustomIndex { .. } => text.push_str("[..]"),
                PlaceProjection::Deref
                | PlaceProjection::RawDeref
                | PlaceProjection::ProtocolDeref { .. } => {}
            }
        }
        text
    }

    fn report_place_uninitialized(&self, place: Option<&ResolvedPlace>, span: Span) {
        let text = place
            .map(|place| self.place_text(place))
            .unwrap_or_else(|| "this place".to_owned());
        self.error(
            codes::E3011,
            span,
            format!("`{text}` is possibly uninitialized"),
        )
        .help(format!("assign a value to `{text}` before reading it"))
        .emit();
    }

    fn check_update_numeric(&self, op: UpdateOp, ty: TyId, span: Span) {
        if let seal_ty::TyKind::Param(param) = self.hir.ty_ctxt().kind(ty) {
            let name = self
                .interner
                .resolve(self.hir.ty_ctxt().param_data(param).name);
            self.error(
                codes::E3041,
                span,
                format!(
                    "operator `{}` is not available for the type parameter `{name}`",
                    op.as_str()
                ),
            )
            .help("add a bound that provides the operation, or make the function concrete")
            .emit();
            return;
        }
        if !self.is_numeric(ty) && !self.is_error(ty) {
            self.error(
                codes::E3002,
                span,
                format!(
                    "`{}` requires a numeric place, found `{}`",
                    op.as_str(),
                    self.ty_text(ty)
                ),
            )
            .help("increment and decrement work on integer and floating-point places")
            .emit();
        }
    }

    fn report_shared_write(&self, span: Span) {
        self.error(
            codes::E3014,
            span,
            "cannot write through a shared reference",
        )
        .help("`*T` is read-only; use a `*mut T` reference to write through it")
        .emit();
    }

    fn report_bad_target(&self, target: HirExprId, span: Span) {
        if self.is_function_target(target) {
            self.error(codes::E3005, span, "cannot assign to a function")
                .help("only local bindings are assignable")
                .emit();
        } else if !self.is_error_target(target) {
            self.error(codes::E3005, span, "invalid assignment target")
                .help("assign to a local binding or one of its fields")
                .emit();
        }
    }

    fn is_function_target(&self, target: HirExprId) -> bool {
        matches!(
            self.body().expr(target).kind,
            seal_hir::ExprKind::Path {
                res: seal_hir::Res::Function(_) | seal_hir::Res::AssociatedFunction { .. },
                ..
            }
        )
    }

    fn is_error_target(&self, target: HirExprId) -> bool {
        matches!(self.body().expr(target).kind, seal_hir::ExprKind::Error)
    }
}
