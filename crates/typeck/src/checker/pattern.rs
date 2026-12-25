//! Match expressions and pattern checking.

use seal_ast::{BindingRef, Literal, PatternLiteral};
use seal_def::DefId;
use seal_error_codes as codes;
use seal_hash::FxHashMap;
use seal_hir::{HirExprId, HirPatternId, MatchArm, PatternKind};
use seal_span::Span;
use seal_ty::{AdtId, PathElem, RefKind, TyId, TyKind};

use super::Checker;
use super::exhaustive::domains;
use super::flow::Flow;
use super::guard::GuardBinding;
use crate::results::{BindingMode, PlaceProjection, ResolvedPlace};

impl Checker<'_> {
    /// Checks a `match` expression.
    ///
    /// The scrutinee is evaluated and typed once. Every arm pattern is checked
    /// against that type, bindings receive their types and are marked
    /// initialized, guards must be `bool`, and arm bodies share one result type.
    /// Coverage is checked on the patterns alone: a guard can fail, so it never
    /// makes an arm exhaustive.
    pub(super) fn check_match(
        &mut self,
        scrutinee: HirExprId,
        arms: &[MatchArm],
        expected: Option<TyId>,
        flow: &mut Flow,
        span: Span,
    ) -> TyId {
        let scrutinee_ty = self.infer_expr(scrutinee, None, flow);
        let start = flow.clone();

        let mut result_expected = expected;
        let mut outcomes: Vec<(TyId, Flow)> = Vec::with_capacity(arms.len());
        for arm in arms {
            let mut arm_flow = start.clone();
            let place = self.results.place(self.body(), scrutinee).cloned();
            let saved_collector = self.pattern_guard_bindings.take();
            if arm.guard.is_some() {
                self.pattern_guard_bindings = Some(FxHashMap::default());
            }
            let moves =
                self.check_pattern(arm.pattern, scrutinee_ty, &mut arm_flow, place.as_ref());
            let bindings = self.pattern_guard_bindings.take().unwrap_or_default();
            self.pattern_guard_bindings = saved_collector;

            if let Some(guard) = arm.guard {
                let mut guard_bindings = self.guard_bindings.clone().unwrap_or_default();
                guard_bindings.extend(bindings);
                let previous = self.guard_bindings.replace(guard_bindings);
                self.check_condition(guard, &mut arm_flow);
                self.guard_bindings = previous;
            }
            self.apply_pattern_moves(&mut arm_flow, &moves);

            let body_ty = match result_expected {
                Some(expected) => {
                    self.check_expr(arm.body, expected, &mut arm_flow);
                    expected
                }
                None => {
                    let ty = self.infer_expr(arm.body, None, &mut arm_flow);
                    if !self.is_never(ty) {
                        result_expected = Some(ty);
                    }
                    ty
                }
            };
            outcomes.push((body_ty, arm_flow));
        }

        let result_ty = result_expected.unwrap_or_else(|| {
            outcomes
                .iter()
                .map(|(ty, _)| *ty)
                .find(|ty| !self.is_never(*ty))
                .unwrap_or_else(|| self.never())
        });

        let exhaustive =
            !self.is_error(scrutinee_ty) && self.check_match_coverage(scrutinee_ty, arms, span);

        let mut continuing: Vec<Flow> = outcomes
            .into_iter()
            .filter_map(|(_, flow)| (!flow.diverges).then_some(flow))
            .collect();
        if !exhaustive {
            continuing.push(start);
        }

        if continuing.is_empty() {
            flow.diverges = true;
        } else {
            let mut merged = continuing.remove(0);
            for other in continuing {
                let previous = merged.clone();
                merged.merge(previous, other);
            }
            *flow = merged;
        }

        result_ty
    }

    /// Checks a pattern against the scrutinee type and records its bindings.
    ///
    /// `place` is the scrutinee's resolved place when the pattern matches a
    /// place. It lets a union pattern verify that the field it reads is the
    /// proven active one; a pattern matched against a value with no place, or
    /// through a reference, has no such proof.
    pub(super) fn check_pattern(
        &mut self,
        pattern: HirPatternId,
        expected: TyId,
        flow: &mut Flow,
        place: Option<&ResolvedPlace>,
    ) -> Vec<PatternMove> {
        let target = place
            .filter(|place| place.root.is_local() && !place.contains_deref())
            .map(|place| (place.root.def(), place.path()));
        let mut moves = Vec::new();
        self.check_pattern_with_mode(
            pattern,
            expected,
            flow,
            place,
            BindingMode::Value,
            target,
            &mut moves,
        );
        moves
    }

    /// Applies the source paths a successful pattern moves out of the checked
    /// place. Guards run before these moves are committed, and `if let` applies
    /// them only to the matched branch so the failure flow keeps its state.
    pub(super) fn apply_pattern_moves(&self, flow: &mut Flow, moves: &[PatternMove]) {
        for moved in moves {
            flow.move_out(moved.root, &moved.path);
        }
    }

    /// Checks a pattern with the binding mode inherited from enclosing patterns.
    ///
    /// A shared or exclusive reference makes non-`Copy` payloads bind by
    /// reference. `Copy` payloads keep their by-value binding, so existing
    /// patterns observe exactly the same values.
    #[allow(clippy::too_many_arguments)]
    fn check_pattern_with_mode(
        &mut self,
        pattern: HirPatternId,
        expected: TyId,
        flow: &mut Flow,
        place: Option<&ResolvedPlace>,
        mode: BindingMode,
        target: Option<(DefId, Vec<PathElem>)>,
        moves: &mut Vec<PatternMove>,
    ) {
        seal_cancel::checkpoint();
        let (span, kind) = {
            let pattern = self.body().pattern(pattern);
            (pattern.span, pattern.kind.clone())
        };

        match kind {
            PatternKind::Wildcard | PatternKind::Error => {}
            PatternKind::Reference { mutable, pattern } => {
                let peeled = match self.hir.ty_ctxt().kind(expected) {
                    TyKind::Ref { kind, pointee, .. } => Some((kind, pointee)),
                    _ => None,
                };
                match peeled {
                    Some((kind, pointee)) => {
                        if mutable {
                            if !kind.is_exclusive() {
                                self.error(
                                    codes::E2127,
                                    span,
                                    format!(
                                        "a `&mut` pattern needs an exclusive reference, found `{}`",
                                        self.ty_text(expected)
                                    ),
                                )
                                .help("use `&` to match a shared reference, or make the reference exclusive")
                                .emit();
                            } else if mode == BindingMode::Ref(RefKind::Shared) {
                                self.error(
                                    codes::E2127,
                                    span,
                                    "a `&mut` pattern cannot match through a shared reference",
                                )
                                .help("use `&` for shared access, or match through a `*mut T` reference")
                                .emit();
                            }
                            let child_mode = if kind.is_exclusive()
                                && mode != BindingMode::Ref(RefKind::Shared)
                            {
                                mode.through(RefKind::Exclusive)
                            } else {
                                mode.through(RefKind::Shared)
                            };
                            self.check_pattern_with_mode(
                                pattern, pointee, flow, None, child_mode, None, moves,
                            );
                        } else {
                            let child_mode = mode.through(RefKind::Shared);
                            self.check_pattern_with_mode(
                                pattern, pointee, flow, None, child_mode, None, moves,
                            );
                        }
                    }
                    None => {
                        if !self.is_error(expected) {
                            let text = if mutable { "&mut" } else { "&" };
                            self.error(
                                codes::E2126,
                                span,
                                format!(
                                    "a `{text}` pattern needs a reference, found `{}`",
                                    self.ty_text(expected)
                                ),
                            )
                            .help("remove the `&`, or match a reference value")
                            .emit();
                        }
                        let error = self.error_ty();
                        let child_mode = mode.through(RefKind::Shared);
                        self.check_pattern_with_mode(
                            pattern, error, flow, None, child_mode, None, moves,
                        );
                    }
                }
            }
            PatternKind::Binding {
                def,
                by_ref,
                pattern,
                ..
            } => {
                let binding_mode = match by_ref {
                    Some(BindingRef::Shared) => BindingMode::Ref(RefKind::Shared),
                    Some(BindingRef::Exclusive) => {
                        let shared_path = mode == BindingMode::Ref(RefKind::Shared);
                        let immutable_place = match mode {
                            BindingMode::Value => match place {
                                None => false,
                                Some(place) if place.contains_deref() => !place.exclusive_deref,
                                Some(place) => !self.root_is_writable(place.root),
                            },
                            BindingMode::Ref(_) => false,
                        };
                        let name = self.def_name(def).to_owned();
                        if shared_path {
                            self.error(
                                codes::E2127,
                                span,
                                format!(
                                    "the `ref mut` binding `{name}` needs exclusive access, but this pattern matches through a shared reference"
                                ),
                            )
                            .help("use `ref` for a shared binding, or match through a `*mut T` reference")
                            .emit();
                        } else if immutable_place {
                            let text = place.map_or_else(
                                || "this place".to_owned(),
                                |place| self.place_text(place),
                            );
                            self.error(
                                codes::E2127,
                                span,
                                format!(
                                    "the `ref mut` binding `{name}` cannot borrow `{text}` as mutable"
                                ),
                            )
                            .help("declare the place with `let mut`, match a `*mut T` reference, or use `ref`")
                            .emit();
                        }
                        BindingMode::Ref(RefKind::Exclusive)
                    }
                    None => {
                        if self.is_copy(expected) {
                            BindingMode::Value
                        } else {
                            mode
                        }
                    }
                };
                let local_ty = match binding_mode {
                    BindingMode::Value => expected,
                    BindingMode::Ref(kind) => self.hir.ty_ctxt().ref_ty_with(kind, expected),
                };
                // A by-value binding owns its storage, so an unsized matched
                // value is rejected here just as it is in a `let` annotation.
                // Reference bindings produce a sized pointer and keep the
                // unsized tail behind it.
                let local_ty = if self.contains_infer(local_ty) {
                    local_ty
                } else {
                    self.storage_ty(local_ty, span, "binding")
                };
                self.results.record_local(def, local_ty);
                self.results.record_binding_mode(def, binding_mode);
                if let Some(bindings) = self.pattern_guard_bindings.as_mut() {
                    bindings.insert(
                        def,
                        GuardBinding {
                            source: place.cloned(),
                            ty: expected,
                            mode: binding_mode,
                        },
                    );
                }
                flow.assign(def, &[]);
                if binding_mode == BindingMode::Value
                    && !self.is_copy(expected)
                    && let Some((root, path)) = &target
                {
                    moves.push(PatternMove {
                        root: *root,
                        path: path.clone(),
                    });
                }
                // A by-value binding holds the matched value, so an active
                // union field proven in the matched place is proven here too.
                // A reference binding observes borrowed storage and carries no
                // such fact.
                if binding_mode == BindingMode::Value
                    && let Some(place) = place
                {
                    self.bind_active_facts(flow, place, def);
                }
                if let Some(pattern) = pattern {
                    self.check_pattern_with_mode(
                        pattern,
                        expected,
                        flow,
                        place,
                        mode,
                        target.clone(),
                        moves,
                    );
                    // An outer by-value non-`Copy` binding moves the whole
                    // matched place. A nested by-value non-`Copy` binding would
                    // move a part of that same place, leaving the outer binding
                    // partially moved before the arm body runs. Copy
                    // subbindings and reference bindings do not move, so they
                    // remain valid.
                    if binding_mode == BindingMode::Value
                        && !self.is_copy(expected)
                        && self.pattern_has_moving_binding(pattern)
                    {
                        let name = self.def_name(def).to_owned();
                        self.error(
                            codes::E2124,
                            span,
                            format!(
                                "the `@` binding `{name}` overlaps a by-value binding in its subpattern"
                            ),
                        )
                        .help(
                            "bind the outer value by reference, or bind only the fields you use",
                        )
                        .emit();
                    }
                }
            }
            PatternKind::Literal(literal) => {
                let (expected, _) = self.deref_pattern_expected(expected);
                self.check_pattern_literal(literal, expected, span);
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                let (expected, _) = self.deref_pattern_expected(expected);
                self.check_pattern_range(start, end, inclusive, expected, span);
            }
            PatternKind::Variant {
                adt,
                variant,
                fields,
            } => {
                let Some(adt_id) = self.hir.adt(adt) else {
                    return;
                };
                let (expected, through_reference) = self.deref_pattern_expected(expected);
                let child_mode = match through_reference {
                    Some(kind) => mode.through(kind),
                    None => mode,
                };
                let args = match self.hir.ty_ctxt().kind(expected) {
                    TyKind::Adt {
                        adt: expected_adt,
                        args,
                        ..
                    } if expected_adt == adt_id => Some(args),
                    _ => None,
                };
                let pattern_ty = match args {
                    Some(args) => self.hir.ty_ctxt().adt_ty_with(adt_id, args),
                    None => self.pattern_adt_ty(adt_id),
                };
                if !self.is_compatible(expected, pattern_ty) {
                    self.mismatch(span, expected, pattern_ty);
                }
                let Some(definition) = self.hir.ty_ctxt().variant(adt_id, variant) else {
                    return;
                };
                for (field, field_pattern) in fields {
                    let Some(field) = definition.field(field) else {
                        continue;
                    };
                    let field_ty = match args {
                        Some(args) => self.hir.ty_ctxt().substitute(field.ty, args),
                        None => self.error_ty(),
                    };
                    let child_place = child_pattern_place(
                        place,
                        through_reference.is_none(),
                        PlaceProjection::Field(field.def),
                        field_ty,
                    );
                    let child_target = if through_reference.is_none() {
                        extend_target(&target, PathElem::Field(field.def))
                    } else {
                        None
                    };
                    self.check_pattern_with_mode(
                        field_pattern,
                        field_ty,
                        flow,
                        child_place.as_ref(),
                        child_mode,
                        child_target,
                        moves,
                    );
                }
            }
            PatternKind::Struct { adt, fields } => {
                let Some(adt_id) = self.hir.adt(adt) else {
                    return;
                };
                let (expected, through_reference) = self.deref_pattern_expected(expected);
                let child_mode = match through_reference {
                    Some(kind) => mode.through(kind),
                    None => mode,
                };
                let args = match self.hir.ty_ctxt().kind(expected) {
                    TyKind::Adt {
                        adt: expected_adt,
                        args,
                        ..
                    } if expected_adt == adt_id => Some(args),
                    _ => None,
                };
                let pattern_ty = match args {
                    Some(args) => self.hir.ty_ctxt().adt_ty_with(adt_id, args),
                    None => self.pattern_adt_ty(adt_id),
                };
                if !self.is_compatible(expected, pattern_ty) {
                    self.mismatch(span, expected, pattern_ty);
                }
                let definition = self.hir.ty_ctxt().adt(adt_id);
                let is_union = definition.is_union();
                for (field, field_pattern) in fields {
                    let Some(field) = definition.field(field) else {
                        continue;
                    };
                    let field_ty = match args {
                        Some(args) => self.hir.ty_ctxt().substitute(field.ty, args),
                        None => self.error_ty(),
                    };
                    let child_place = child_pattern_place(
                        place,
                        through_reference.is_none(),
                        if is_union {
                            PlaceProjection::UnionField(field.def)
                        } else {
                            PlaceProjection::Field(field.def)
                        },
                        field_ty,
                    );
                    // The subpattern is checked before the field move is
                    // recorded: moving the union first would make a nested
                    // pattern see its own union as already moved.
                    // A reference binding cannot move the union, and its
                    // child place is unknown, so the field check reports no
                    // move while still checking the active field.
                    let union_move = is_union
                        && self.check_union_pattern_field(
                            field.def,
                            field_ty,
                            child_place.as_ref(),
                            field_pattern,
                            flow,
                            span,
                        );
                    let child_target = if through_reference.is_none() {
                        extend_target(
                            &target,
                            if is_union {
                                PathElem::UnionField(field.def)
                            } else {
                                PathElem::Field(field.def)
                            },
                        )
                    } else {
                        None
                    };
                    self.check_pattern_with_mode(
                        field_pattern,
                        field_ty,
                        flow,
                        child_place.as_ref(),
                        child_mode,
                        child_target,
                        moves,
                    );
                    if union_move
                        && let Some(place) = child_place.as_ref()
                        && place.root.is_local()
                    {
                        moves.push(PatternMove {
                            root: place.root.def(),
                            path: place.path(),
                        });
                    }
                }
            }
            PatternKind::Tuple(elements) => {
                self.check_tuple_pattern(
                    &elements, expected, flow, span, place, mode, target, moves,
                );
            }
            PatternKind::Array {
                prefix,
                has_rest,
                suffix,
            } => {
                let source_ty = expected;
                let (expected, through_reference) = self.deref_pattern_expected(expected);
                let child_mode = match through_reference {
                    Some(kind) => mode.through(kind),
                    None => mode,
                };
                if let TyKind::Slice { element } = self.hir.ty_ctxt().kind(expected) {
                    for pattern in prefix.iter().chain(suffix.iter()) {
                        self.check_pattern_with_mode(
                            *pattern, element, flow, None, child_mode, None, moves,
                        );
                    }
                    return;
                }
                let (element_ty, length) = match self.hir.ty_ctxt().kind(expected) {
                    TyKind::Array { element, length } => (element, length),
                    TyKind::Error => {
                        for pattern in prefix.iter().chain(suffix.iter()) {
                            self.check_pattern_with_mode(
                                *pattern, expected, flow, None, child_mode, None, moves,
                            );
                        }
                        return;
                    }
                    _ => {
                        if !self.is_error(expected) {
                            self.error(
                                codes::E2049,
                                span,
                                format!(
                                    "an array pattern needs an array, found `{}`",
                                    self.ty_text(source_ty)
                                ),
                            )
                            .help("match an array value, or use `_`")
                            .emit();
                        }
                        let error = self.error_ty();
                        for pattern in prefix.iter().chain(suffix.iter()) {
                            self.check_pattern_with_mode(
                                *pattern, error, flow, None, child_mode, None, moves,
                            );
                        }
                        return;
                    }
                };
                let length = self.hir.ty_ctxt().const_to_u64(length);
                let fixed = prefix.len() + suffix.len();
                if let Some(length) = length {
                    if has_rest {
                        if fixed as u64 > length {
                            self.error(
                                codes::E2049,
                                span,
                                format!(
                                    "this pattern needs at least {fixed} element(s), but the array has {length}"
                                ),
                            )
                            .help("remove patterns until they fit, or use `..` for the middle")
                            .emit();
                        }
                    } else if fixed as u64 != length {
                        self.error(
                            codes::E2049,
                            span,
                            format!(
                                "this pattern has {fixed} element(s), but the array has {length}"
                            ),
                        )
                        .help("write one pattern per element, or `..` for a run you ignore")
                        .emit();
                    }
                }
                for (position, element) in prefix.iter().enumerate() {
                    let child_target = if through_reference.is_none()
                        && length.is_some_and(|length| (position as u64) < length)
                    {
                        extend_target(&target, PathElem::Index(position as u64))
                    } else {
                        None
                    };
                    self.check_pattern_with_mode(
                        *element,
                        element_ty,
                        flow,
                        None,
                        child_mode,
                        child_target,
                        moves,
                    );
                }
                for (position, element) in suffix.iter().enumerate() {
                    let child_target = if through_reference.is_none() {
                        length.and_then(|length| {
                            let offset = length.checked_sub(suffix.len() as u64)?;
                            let index = offset.checked_add(position as u64)?;
                            if index < length {
                                extend_target(&target, PathElem::Index(index))
                            } else {
                                None
                            }
                        })
                    } else {
                        None
                    };
                    self.check_pattern_with_mode(
                        *element,
                        element_ty,
                        flow,
                        None,
                        child_mode,
                        child_target,
                        moves,
                    );
                }
            }
            PatternKind::Or(alternatives) => {
                let mut first: FxHashMap<DefId, (TyId, Option<BindingMode>)> = FxHashMap::default();
                for (index, alternative) in alternatives.iter().enumerate() {
                    let alt_defs = self.pattern_binding_defs(*alternative);
                    self.check_pattern_with_mode(
                        *alternative,
                        expected,
                        flow,
                        place,
                        mode,
                        target.clone(),
                        moves,
                    );
                    for (def, def_span) in &alt_defs {
                        let ty = self.local_type(*def);
                        let recorded_mode = self.results.binding_mode(*def);
                        if index == 0 {
                            first.insert(*def, (ty, recorded_mode));
                        } else if let Some((first_ty, first_mode)) = first.get(def) {
                            let types_differ = ty != *first_ty;
                            let modes_differ = recorded_mode != *first_mode;
                            if types_differ || modes_differ {
                                let name = self.def_name(*def).to_owned();
                                let detail = match (types_differ, modes_differ) {
                                    (true, true) => "types or binding modes",
                                    (true, false) => "types",
                                    (false, true) => "binding modes",
                                    (false, false) => unreachable!(),
                                };
                                self.error(
                                    codes::E2041,
                                    *def_span,
                                    format!(
                                        "the alternatives of this pattern bind `{name}` with different {detail}"
                                    ),
                                )
                                .help("bind the same names with the same types and binding modes in every alternative")
                                .emit();
                            }
                        }
                    }
                    if index > 0 {
                        for (def, _) in &alt_defs {
                            if let Some((ty, recorded_mode)) = first.get(def) {
                                self.results.record_local(*def, *ty);
                                if let Some(mode) = recorded_mode {
                                    self.results.record_binding_mode(*def, *mode);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Builds the type of an aggregate pattern the expected type does not
    /// determine.
    ///
    /// A generic aggregate gets fresh arguments, so a pattern used against a
    /// value of another type reports one mismatch instead of becoming the
    /// error type, which would hide the mismatch and leave code generation to
    /// read a discriminant from an unrelated value.
    pub(super) fn pattern_adt_ty(&mut self, adt: AdtId) -> TyId {
        let count = self.hir.ty_ctxt().adt_generic_count(adt);
        if count == 0 {
            return self.hir.ty_ctxt().adt_ty(adt);
        }
        let definition = self.hir.ty_ctxt().adt(adt).def;
        let params = self.hir.flattened_generics(definition);
        let args: Vec<seal_ty::GenericArg> = params
            .iter()
            .take(count as usize)
            .map(|parameter| match parameter.kind {
                seal_ty::GenericParamKind::Type(_) => {
                    seal_ty::GenericArg::Type(self.infer.fresh_ty_var(self.hir.ty_ctxt()))
                }
                seal_ty::GenericParamKind::Const { .. } => {
                    seal_ty::GenericArg::Const(self.infer.fresh_const_var())
                }
            })
            .collect();
        let substs = self.hir.ty_ctxt().generic_substs(&args);
        self.hir.ty_ctxt().adt_ty_with(adt, substs)
    }

    /// Applies the union active-field and move rules to one pattern field.
    ///
    /// A pattern that ignores its field (`_`) reads nothing, so it needs no
    /// proof. A binding or a refutable subpattern reads the field: it must be
    /// the proven active one, or the match must be inside `unsafe`.
    fn check_union_pattern_field(
        &mut self,
        field: DefId,
        field_ty: TyId,
        place: Option<&ResolvedPlace>,
        subpattern: HirPatternId,
        flow: &mut Flow,
        span: Span,
    ) -> bool {
        if !self.pattern_reads_value(subpattern) {
            return false;
        }
        let field_text = self.def_name(field).to_owned();
        let active = place.and_then(|place| self.proven_active_field(place, flow));
        if active != Some(field) && self.unsafe_depth == 0 {
            let (message, help) = match active {
                Some(active) => (
                    format!(
                        "matching `{field_text}` requires an `unsafe` block, because the active field is `{}`",
                        self.def_name(active)
                    ),
                    format!(
                        "prove `{field_text}` is active, or wrap the match in `unsafe {{ ... }}`"
                    ),
                ),
                None => (
                    format!(
                        "matching `{field_text}` requires an `unsafe` block, because the active field is unknown"
                    ),
                    format!(
                        "construct the union with `{field_text}` active, or wrap the match in `unsafe {{ ... }}`"
                    ),
                ),
            };
            self.error(codes::E3110, span, message).help(help).emit();
        }

        if self.is_copy(field_ty) || !self.pattern_binds_anything(subpattern) {
            return false;
        }
        let Some(place) = place else {
            return false;
        };
        if let Some(union_def) = self.drop_union_in_path(place) {
            let union_text = self.def_name(union_def).to_owned();
            self.error(
                codes::E2114,
                span,
                format!(
                    "cannot move a field out of the union `{union_text}`, which implements `Drop`"
                ),
            )
            .help("match the field by reference, or move the whole union")
            .emit();
        }
        place.root.is_local()
    }

    /// Returns `true` when the pattern observes the value it matches.
    ///
    /// A binding observes the value even when it has no subpattern: it copies
    /// or moves the field into a new local.
    fn pattern_reads_value(&self, pattern: HirPatternId) -> bool {
        match &self.body().pattern(pattern).kind {
            PatternKind::Wildcard | PatternKind::Error => false,
            PatternKind::Binding { .. } => true,
            PatternKind::Reference { pattern, .. } => self.pattern_reads_value(*pattern),
            PatternKind::Literal(_) | PatternKind::Range { .. } => true,
            PatternKind::Variant { fields, .. } | PatternKind::Struct { fields, .. } => fields
                .iter()
                .any(|(_, pattern)| self.pattern_reads_value(*pattern)),
            PatternKind::Tuple(elements) => elements
                .iter()
                .any(|pattern| self.pattern_reads_value(*pattern)),
            PatternKind::Array { prefix, suffix, .. } => prefix
                .iter()
                .chain(suffix.iter())
                .any(|pattern| self.pattern_reads_value(*pattern)),
            PatternKind::Or(alternatives) => alternatives
                .iter()
                .any(|alternative| self.pattern_reads_value(*alternative)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_tuple_pattern(
        &mut self,
        elements: &[HirPatternId],
        expected: TyId,
        flow: &mut Flow,
        span: Span,
        place: Option<&ResolvedPlace>,
        mode: BindingMode,
        target: Option<(DefId, Vec<PathElem>)>,
        moves: &mut Vec<PatternMove>,
    ) {
        let (expected, through_reference) = self.deref_pattern_expected(expected);
        let child_mode = match through_reference {
            Some(kind) => mode.through(kind),
            None => mode,
        };
        let declared = match self.hir.ty_ctxt().kind(expected) {
            TyKind::Tuple(tuple) => self.hir.ty_ctxt().tuple_elements(tuple),
            TyKind::Unit => Vec::new(),
            TyKind::Error => {
                let error = self.error_ty();
                for element in elements {
                    self.check_pattern_with_mode(
                        *element, error, flow, None, child_mode, None, moves,
                    );
                }
                return;
            }
            _ => {
                self.error(
                    codes::E3037,
                    span,
                    format!(
                        "a tuple pattern needs a tuple, found `{}`",
                        self.ty_text(expected)
                    ),
                )
                .help("match a tuple value, or use `_`")
                .emit();
                let error = self.error_ty();
                for element in elements {
                    self.check_pattern_with_mode(
                        *element, error, flow, None, child_mode, None, moves,
                    );
                }
                return;
            }
        };

        if declared.len() != elements.len() {
            self.error(
                codes::E3037,
                span,
                format!(
                    "this tuple pattern has {} element(s), but the tuple has {}",
                    elements.len(),
                    declared.len()
                ),
            )
            .help("write one pattern per tuple element, using `_` for ignored values")
            .emit();
        }

        for (position, element) in elements.iter().enumerate() {
            let element_ty = declared
                .get(position)
                .copied()
                .unwrap_or_else(|| self.error_ty());
            let child_place = child_pattern_place(
                place,
                through_reference.is_none(),
                PlaceProjection::TupleField(position as u32),
                element_ty,
            );
            let child_target = if through_reference.is_none() {
                extend_target(&target, PathElem::TupleField(position as u32))
            } else {
                None
            };
            self.check_pattern_with_mode(
                *element,
                element_ty,
                flow,
                child_place.as_ref(),
                child_mode,
                child_target,
                moves,
            );
        }
    }

    /// Unwraps the references a struct or variant pattern matches through.
    ///
    /// The returned kind is shared when any layer is shared: a shared layer
    /// limits the access even if the inner reference is exclusive.
    fn deref_pattern_expected(&self, mut ty: TyId) -> (TyId, Option<RefKind>) {
        let mut through_reference = None;
        while let TyKind::Ref { pointee, kind, .. } = self.hir.ty_ctxt().kind(ty) {
            ty = pointee;
            through_reference = Some(match (through_reference, kind) {
                (Some(RefKind::Shared), _) | (_, RefKind::Shared) => RefKind::Shared,
                _ => RefKind::Exclusive,
            });
        }
        (ty, through_reference)
    }

    /// Returns `true` when a pattern binds at least one value, which means it
    /// moves the matched value unless its type is `Copy`.
    fn pattern_binds_anything(&self, pattern: HirPatternId) -> bool {
        match &self.body().pattern(pattern).kind {
            PatternKind::Binding { .. } => true,
            PatternKind::Reference { pattern, .. } => self.pattern_binds_anything(*pattern),
            PatternKind::Variant { fields, .. } | PatternKind::Struct { fields, .. } => fields
                .iter()
                .any(|(_, pattern)| self.pattern_binds_anything(*pattern)),
            PatternKind::Tuple(elements) => elements
                .iter()
                .any(|pattern| self.pattern_binds_anything(*pattern)),
            PatternKind::Array { prefix, suffix, .. } => prefix
                .iter()
                .chain(suffix.iter())
                .any(|pattern| self.pattern_binds_anything(*pattern)),
            PatternKind::Or(alternatives) => alternatives
                .iter()
                .any(|alternative| self.pattern_binds_anything(*alternative)),
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::Error => false,
        }
    }

    fn check_pattern_literal(&mut self, literal: PatternLiteral, expected: TyId, span: Span) {
        let (literal, allow_signed_min) = match literal {
            PatternLiteral::Int {
                value,
                negative,
                suffix,
            } => (
                Literal::Int {
                    value,
                    base: 10,
                    suffix,
                },
                negative,
            ),
            PatternLiteral::Float { value, suffix } => (Literal::Float { value, suffix }, false),
            PatternLiteral::Char(value) => (Literal::Char(value), false),
            PatternLiteral::Bool(value) => (Literal::Bool(value), false),
        };
        let ty = self.literal_ty(literal, Some(expected), span, allow_signed_min);
        self.mismatch(span, expected, ty);
    }

    /// Checks both endpoints of a range and rejects empty or non-scalar ranges.
    fn check_pattern_range(
        &mut self,
        start: PatternLiteral,
        end: PatternLiteral,
        inclusive: bool,
        expected: TyId,
        span: Span,
    ) {
        let kind = self.hir.ty_ctxt().kind(expected);
        let integer = matches!(kind, TyKind::Int(_) | TyKind::Uint(_));
        let character = matches!(kind, TyKind::Char);
        if !integer && !character {
            if !self.is_error(expected) {
                self.error(
                    codes::E1011,
                    span,
                    format!("a range pattern cannot match `{}`", self.ty_text(expected)),
                )
                .help("range patterns need an integer or `char` value")
                .emit();
            }
            return;
        }

        self.check_range_bound(start, expected, span);
        self.check_range_bound(end, expected, span);

        let empty = match (start, end) {
            (
                PatternLiteral::Int {
                    value: start_value,
                    negative: start_negative,
                    ..
                },
                PatternLiteral::Int {
                    value: end_value,
                    negative: end_negative,
                    ..
                },
            ) => match kind {
                TyKind::Int(_) | TyKind::Uint(_) => domains::int_range_is_empty(
                    self.hir.ty_ctxt(),
                    expected,
                    (start_negative, start_value),
                    (end_negative, end_value),
                    inclusive,
                    self.pointer_width,
                ),
                _ => false,
            },
            (PatternLiteral::Char(start), PatternLiteral::Char(end)) => {
                if inclusive {
                    start > end
                } else {
                    start >= end
                }
            }
            _ => false,
        };
        if empty {
            self.error(codes::E2050, span, "this range pattern is empty")
                .help("swap the endpoints, or remove the arm")
                .emit();
        }
    }

    fn check_range_bound(&mut self, literal: PatternLiteral, expected: TyId, span: Span) {
        let (literal, allow_signed_min) = match literal {
            PatternLiteral::Int {
                value,
                negative,
                suffix,
            } => (
                Literal::Int {
                    value,
                    base: 10,
                    suffix,
                },
                negative,
            ),
            PatternLiteral::Float { value, suffix } => (Literal::Float { value, suffix }, false),
            PatternLiteral::Char(value) => (Literal::Char(value), false),
            PatternLiteral::Bool(value) => (Literal::Bool(value), false),
        };
        let ty = self.literal_ty(literal, Some(expected), span, allow_signed_min);
        self.mismatch(span, expected, ty);
    }

    /// Collects the binding definitions of one pattern alternative.
    fn pattern_binding_defs(&self, pattern: HirPatternId) -> Vec<(DefId, Span)> {
        fn walk(body: &seal_hir::Body, pattern: HirPatternId, out: &mut Vec<(DefId, Span)>) {
            let (span, kind) = {
                let pattern = body.pattern(pattern);
                (pattern.span, pattern.kind.clone())
            };
            match kind {
                PatternKind::Binding { def, pattern, .. } => {
                    if !out.iter().any(|(existing, _)| *existing == def) {
                        out.push((def, span));
                    }
                    if let Some(pattern) = pattern {
                        walk(body, pattern, out);
                    }
                }
                PatternKind::Reference { pattern, .. } => walk(body, pattern, out),
                PatternKind::Variant { fields, .. } | PatternKind::Struct { fields, .. } => {
                    for (_, field) in fields {
                        walk(body, field, out);
                    }
                }
                PatternKind::Tuple(elements) => {
                    for element in elements {
                        walk(body, element, out);
                    }
                }
                PatternKind::Array { prefix, suffix, .. } => {
                    for element in prefix.iter().chain(suffix.iter()) {
                        walk(body, *element, out);
                    }
                }
                PatternKind::Or(alternatives) => {
                    for alternative in alternatives {
                        walk(body, alternative, out);
                    }
                }
                PatternKind::Wildcard
                | PatternKind::Literal(_)
                | PatternKind::Range { .. }
                | PatternKind::Error => {}
            }
        }
        let mut out = Vec::new();
        walk(self.body(), pattern, &mut out);
        out
    }

    /// Returns `true` when `pattern` contains a by-value non-`Copy` binding.
    ///
    /// The caller has already checked the subpattern, so every inner binding
    /// has its local type and binding mode recorded.
    fn pattern_has_moving_binding(&self, pattern: HirPatternId) -> bool {
        match &self.body().pattern(pattern).kind {
            PatternKind::Binding { def, pattern, .. } => {
                let ty = self.local_type(*def);
                let mode = self
                    .results
                    .binding_mode(*def)
                    .unwrap_or(BindingMode::Value);
                if mode == BindingMode::Value && !self.is_copy(ty) {
                    return true;
                }
                pattern.is_some_and(|pattern| self.pattern_has_moving_binding(pattern))
            }
            PatternKind::Reference { pattern, .. } => self.pattern_has_moving_binding(*pattern),
            PatternKind::Variant { fields, .. } | PatternKind::Struct { fields, .. } => fields
                .iter()
                .any(|(_, pattern)| self.pattern_has_moving_binding(*pattern)),
            PatternKind::Tuple(elements) => elements
                .iter()
                .any(|pattern| self.pattern_has_moving_binding(*pattern)),
            PatternKind::Array { prefix, suffix, .. } => prefix
                .iter()
                .chain(suffix.iter())
                .any(|pattern| self.pattern_has_moving_binding(*pattern)),
            PatternKind::Or(alternatives) => alternatives
                .iter()
                .any(|alternative| self.pattern_has_moving_binding(*alternative)),
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::Error => false,
        }
    }
}

/// A source path that a successful pattern moves out of the scrutinee.
///
/// The move is applied only after an arm guard runs, and only to the matched
/// branch of an `if let`, because a failed guard or pattern leaves the source
/// untouched.
#[derive(Clone, Debug)]
pub(super) struct PatternMove {
    root: DefId,
    path: Vec<PathElem>,
}

fn extend_target(
    target: &Option<(DefId, Vec<PathElem>)>,
    element: PathElem,
) -> Option<(DefId, Vec<PathElem>)> {
    target.as_ref().map(|(root, path)| {
        let mut extended = path.clone();
        extended.push(element);
        (*root, extended)
    })
}

/// Projects the pattern's place into a child place, when the parent place is
/// known and the pattern does not match through a reference.
fn child_pattern_place(
    parent: Option<&ResolvedPlace>,
    known: bool,
    projection: PlaceProjection,
    ty: TyId,
) -> Option<ResolvedPlace> {
    if !known {
        return None;
    }
    let mut child = parent?.clone();
    child.projections.push(projection);
    child.ty = ty;
    Some(child)
}
