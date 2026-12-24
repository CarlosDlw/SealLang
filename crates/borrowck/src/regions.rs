//! Region contracts: what a return type promises about the loans it carries.
//!
//! The borrow checker already knows, for every place, which loans its value may
//! carry. A written region names one of those sets, so a declared result region
//! is a promise that the returned value carries only loans of the regions the
//! result names. This module checks that promise in the callee, and answers,
//! for a call site, which arguments may feed the result.
//!
//! An unannotated signature is not checked and keeps the conservative union
//! rule: the result may borrow from any input. That is what keeps every existing
//! program compiling with exactly its previous meaning.

use std::collections::VecDeque;

use seal_hir::Hir;
use seal_mir::{
    AggregateKind, Body, CallTarget, Operand, Place, Rvalue, StatementKind, TerminatorKind,
};
use seal_span::Span;
use seal_ty::{RegionKind, RegionParamId, TyCtxt, TyId, TyKind};

use crate::report::Reporter;

/// Returns the argument positions whose regions may reach the result.
///
/// `None` means the callee has no written result region, so the caller keeps the
/// conservative union over every argument. `Some([])` means the result promises
/// program lifetime only. For an annotated callee, an argument is a source when
/// its declared parameter type mentions a region the result names, which is the
/// same relation the callee's contract proves.
pub(crate) fn call_sources(hir: &Hir, args: &[Operand], target: &CallTarget) -> Option<Vec<usize>> {
    let definition = match target {
        CallTarget::Direct { instance, .. } | CallTarget::TraitMethod { instance, .. } => {
            instance.def
        }
        _ => return None,
    };
    let signature = hir.declared_signature(definition)?;
    let ret = signature.ret?;
    let tcx = hir.ty_ctxt();
    let regions = tcx.regions_of(ret);
    let named: Vec<RegionParamId> = regions
        .iter()
        .copied()
        .filter_map(RegionKind::param)
        .collect();
    if named.is_empty() {
        // A reference carries a region even when the source elides it, and the
        // erased region is not in `regions_of`. A return type that mentions one
        // therefore keeps the conservative union rule. A return type that
        // mentions none cannot carry a loan, so its result has no source: a
        // value-returning call such as `clone` must not keep its receiver
        // borrowed until the result's last use.
        return mentions_reference(tcx, ret).then(Vec::new);
    }
    let mut sources = Vec::new();
    for (index, parameter) in signature.params.iter().enumerate() {
        if index >= args.len() {
            break;
        }
        let feeds = tcx
            .regions_of(*parameter)
            .into_iter()
            .filter_map(RegionKind::param)
            .any(|region| named.contains(&region));
        if feeds {
            sources.push(index);
        }
    }
    Some(sources)
}

/// Reports whether `ty` mentions a reference anywhere.
///
/// The walk follows the same shape as [`TyCtxt::collect_regions`], so a type
/// that walk would visit is a type this one inspects. A projection and a trait
/// object are treated as mentioning one, because their concrete shape is not
/// known here and the conservative answer is the safe one.
fn mentions_reference(tcx: &TyCtxt, ty: TyId) -> bool {
    match tcx.kind(ty) {
        TyKind::Ref { .. } => true,
        TyKind::RawPtr { pointee, .. } => mentions_reference(tcx, pointee),
        TyKind::Array { element, .. } | TyKind::Slice { element } => {
            mentions_reference(tcx, element)
        }
        TyKind::Tuple(tuple) => tcx
            .tuple_elements(tuple)
            .into_iter()
            .any(|element| mentions_reference(tcx, element)),
        TyKind::Adt { args, .. } => {
            tcx.substs_args(args)
                .into_iter()
                .any(|argument| match argument {
                    seal_ty::GenericArg::Type(ty) => mentions_reference(tcx, ty),
                    seal_ty::GenericArg::Const(_) => false,
                })
        }
        TyKind::Dyn { .. } | TyKind::Projection { .. } => true,
        _ => false,
    }
}

/// Checks that every region the returned value carries is admissible.
pub(crate) fn check_contract(
    hir: &Hir,
    body: &Body,
    holds: &crate::holds::Holds,
    loans: &[crate::loan::Loan],
    reporter: &Reporter<'_>,
) {
    let Some(signature) = hir.declared_signature(body.owner) else {
        return;
    };
    // Outlives bounds are checked at every call, including one whose own
    // result carries no region.
    check_call_bounds(hir, body, holds, loans, reporter);
    let tcx = hir.ty_ctxt();
    let promised: Vec<RegionKind> = signature
        .ret
        .map(|ret| tcx.regions_of(ret))
        .unwrap_or_default();
    let named: Vec<RegionParamId> = promised
        .iter()
        .filter_map(|region| region.param())
        .collect();
    let static_only = !promised.is_empty() && named.is_empty();
    let outlives: Vec<(RegionParamId, RegionParamId)> = hir
        .generics(body.owner)
        .map(|generics| generics.outlives)
        .unwrap_or_default();
    let signature_span = hir.definitions().get(body.owner).name_span;
    if !needs_region_dataflow(hir, body, &promised) {
        return;
    }

    let mut entry: Vec<Option<Vec<Vec<RegionKind>>>> = vec![None; body.blocks.len()];
    let first: Vec<Vec<RegionKind>> = body
        .locals
        .iter()
        .map(|declaration| carried_regions(tcx, declaration.ty))
        .collect();
    entry[body.entry.index() as usize] = Some(first);
    let mut queue = VecDeque::from([body.entry]);
    let mut reported: Vec<(usize, usize)> = Vec::new();

    while let Some(block_id) = queue.pop_front() {
        let mut state = entry[block_id.index() as usize]
            .clone()
            .expect("a queued block has an incoming state");
        let block = body.block(block_id);
        for statement in &block.statements {
            let StatementKind::Assign { place, rvalue } = &statement.kind else {
                continue;
            };
            check_aggregate(
                hir,
                body,
                rvalue,
                place,
                &state,
                &outlives,
                reporter,
                statement.span,
            );
            check_field_write(
                hir,
                body,
                place,
                rvalue,
                &state,
                &outlives,
                reporter,
                statement.span,
            );
            let Some(local) = place.local_id() else {
                continue;
            };
            let carried = value_regions(hir, body, rvalue, place, &state);
            let slot = &mut state[local.index() as usize];
            if place.projections.is_empty() {
                *slot = carried;
            } else if place.projections.iter().all(is_storage_field) {
                // A write into one field replaces that field's regions. The
                // analysis tracks a local as a whole, so the field's regions
                // join what the other fields still carry: an over-approximation
                // the contract check rejects soundly, never accepts wrongly.
                for region in carried {
                    if !slot.contains(&region) {
                        slot.push(region);
                    }
                }
            }
        }
        if !promised.is_empty() && matches!(block.terminator.kind, TerminatorKind::Return) {
            let carried = &state[Body::return_local().index() as usize];
            let mut seen: Vec<RegionKind> = Vec::new();
            for region in carried {
                if seen.contains(region) || admissible(*region, &named, &outlives) {
                    continue;
                }
                seen.push(*region);
                let key = (block_id.index() as usize, region_index(*region));
                if reported.contains(&key) {
                    continue;
                }
                reported.push(key);
                let span = block.terminator.span;
                if static_only {
                    reporter.return_static_shorter(*region, span, signature_span);
                } else {
                    reporter.return_region_mismatch(*region, &named, span, signature_span);
                }
            }
        }
        for successor in block.terminator.kind.successors() {
            let incoming = &mut entry[successor.index() as usize];
            let changed = match incoming {
                Some(existing) => {
                    let mut changed = false;
                    for (local, regions) in state.iter().enumerate() {
                        for region in regions {
                            if !existing[local].contains(region) {
                                existing[local].push(*region);
                                changed = true;
                            }
                        }
                    }
                    changed
                }
                None => {
                    *incoming = Some(state.clone());
                    true
                }
            };
            if changed {
                queue.push_back(successor);
            }
        }
    }
}

/// Checks every outlives bound of an annotated callee against the arguments.
///
/// The bound `'longer: 'shorter` promises that the loans passed for the longer
/// region are also loans of the shorter one. An argument that feeds only the
/// longer region breaks that promise at this call.
fn check_call_bounds(
    hir: &Hir,
    body: &Body,
    holds: &crate::holds::Holds,
    loans: &[crate::loan::Loan],
    reporter: &Reporter<'_>,
) {
    let tcx = hir.ty_ctxt();
    for (block_id, block) in body.blocks.iter_enumerated() {
        let index = block_id.index() as usize;
        for (position, statement) in block.statements.iter().enumerate() {
            let StatementKind::Assign {
                rvalue: Rvalue::Call { args, target, .. },
                ..
            } = &statement.kind
            else {
                continue;
            };
            let definition = match target {
                CallTarget::Direct { instance, .. } | CallTarget::TraitMethod { instance, .. } => {
                    instance.def
                }
                _ => continue,
            };
            let Some(generics) = hir.generics(definition) else {
                continue;
            };
            if generics.outlives.is_empty() {
                continue;
            }
            let Some(signature) = hir.declared_signature(definition) else {
                continue;
            };
            let state = &holds.before[index][position];
            // The owners an argument borrows from, through the loans it carries.
            let roots = |region: RegionParamId| -> Vec<seal_mir::LocalId> {
                let mut roots: Vec<seal_mir::LocalId> = Vec::new();
                for (argument_index, parameter) in signature.params.iter().enumerate() {
                    if argument_index >= args.len() {
                        break;
                    }
                    if !tcx
                        .regions_of(*parameter)
                        .into_iter()
                        .filter_map(RegionKind::param)
                        .any(|candidate| candidate == region)
                    {
                        continue;
                    }
                    let Some(argument) = args.get(argument_index) else {
                        continue;
                    };
                    let Some(place) = argument.place() else {
                        continue;
                    };
                    for id in state.at(&place) {
                        if let Some(root) = loans[id.index() as usize].place.local_id()
                            && !roots.contains(&root)
                        {
                            roots.push(root);
                        }
                    }
                }
                roots
            };
            let signature_span = hir.definitions().get(definition).name_span;
            for (longer, shorter) in &generics.outlives {
                let longer_roots = roots(*longer);
                let shorter_roots = roots(*shorter);
                if longer_roots.iter().all(|root| shorter_roots.contains(root)) {
                    continue;
                }
                reporter.call_outlives_violation(*longer, *shorter, statement.span, signature_span);
            }
        }
    }
}

/// Checks every initializer of an aggregate against the field's contract.
///
/// The instance's region list is written on the destination type, so each
/// field's declared type names the region its value must carry. The check reads
/// the region the initializer actually carries: a borrow of this frame, a
/// parameter's region, or program lifetime. A mismatch is `E5020`, because the
/// value would promise one owner while borrowing another.
#[allow(clippy::too_many_arguments)]
fn check_aggregate(
    hir: &Hir,
    body: &Body,
    rvalue: &Rvalue,
    destination: &Place,
    state: &[Vec<RegionKind>],
    outlives: &[(RegionParamId, RegionParamId)],
    reporter: &Reporter<'_>,
    span: Span,
) {
    let Rvalue::Aggregate { kind, fields } = rvalue else {
        return;
    };
    let tcx = hir.ty_ctxt();
    let destination_ty = crate::origins::place_ty(hir, body, destination);
    let TyKind::Adt { adt, args, regions } = tcx.kind(destination_ty) else {
        return;
    };
    if tcx.region_list_len(regions) == 0 {
        return;
    }
    let variant = match kind {
        AggregateKind::Variant { variant, .. } => Some(*variant),
        AggregateKind::Struct { .. } | AggregateKind::Union { .. } => None,
    };
    let adt_span = hir.definitions().get(tcx.adt(adt).def).name_span;
    for (field, operand) in fields {
        let field_ty = match variant {
            Some(variant) => tcx.variant_field_ty_with_regions(adt, args, regions, variant, *field),
            None => tcx.field_ty_with_regions(adt, args, regions, *field),
        };
        let Some(field_ty) = field_ty else {
            continue;
        };
        let declared = tcx.regions_of(field_ty);
        let named: Vec<RegionParamId> = declared
            .iter()
            .copied()
            .filter_map(RegionKind::param)
            .collect();
        let static_declared = declared.iter().any(|region| region.is_static());
        if named.is_empty() && !static_declared {
            continue;
        }
        let field_name = reporter
            .interner()
            .resolve(hir.definitions().get(*field).name)
            .to_owned();
        let promised = match declared.as_slice() {
            [region] => region_text(reporter.interner(), *region),
            regions => regions
                .iter()
                .map(|region| region_text(reporter.interner(), *region))
                .collect::<Vec<_>>()
                .join(" or "),
        };
        for region in operand_regions(hir, body, operand, state) {
            if admissible(region, &named, outlives) {
                continue;
            }
            reporter.field_region_mismatch(
                &field_name,
                region,
                &promised,
                !named.is_empty(),
                "initialized here",
                span,
                adt_span,
            );
            break;
        }
    }
}

/// Returns whether a value in this body can be checked against a region
/// contract at all.
///
/// Without a promised return region, the only contract diagnostics come from
/// aggregate initializers and field writes whose declared type names a region.
/// A body with none of those cannot report anything in the region dataflow, so
/// skipping it avoids building per-local region vectors for every statement.
fn needs_region_dataflow(hir: &Hir, body: &Body, promised: &[RegionKind]) -> bool {
    if !promised.is_empty() {
        return true;
    }
    let tcx = hir.ty_ctxt();
    for block in body.blocks.iter() {
        for statement in &block.statements {
            let StatementKind::Assign { place, rvalue } = &statement.kind else {
                continue;
            };
            if let Rvalue::Aggregate { .. } = rvalue {
                let destination_ty = crate::origins::place_ty(hir, body, place);
                if let TyKind::Adt { regions, .. } = tcx.kind(destination_ty)
                    && tcx.region_list_len(regions) > 0
                {
                    return true;
                }
            }
            if !place.projections.is_empty() {
                let declared = tcx.regions_of(crate::origins::place_ty(hir, body, place));
                if declared
                    .iter()
                    .any(|region| region.param().is_some() || region.is_static())
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns whether a projection names storage inside the value itself.
fn is_storage_field(projection: &seal_mir::Projection) -> bool {
    !matches!(
        projection,
        seal_mir::Projection::Deref
            | seal_mir::Projection::RawDeref
            | seal_mir::Projection::Index { .. }
    )
}

/// Checks a write into one field against the field's contract.
///
/// Construction is not the only way a field receives a value: an assignment
/// writes one too, and the field's type keeps promising the same region. A value
/// from another region is `E5020` here for the same reason it is at
/// construction: the aggregate would claim one owner while borrowing another.
#[allow(clippy::too_many_arguments)]
fn check_field_write(
    hir: &Hir,
    body: &Body,
    place: &Place,
    rvalue: &Rvalue,
    state: &[Vec<RegionKind>],
    outlives: &[(RegionParamId, RegionParamId)],
    reporter: &Reporter<'_>,
    span: Span,
) {
    if place.projections.is_empty() {
        return;
    }
    let tcx = hir.ty_ctxt();
    let declared = tcx.regions_of(crate::origins::place_ty(hir, body, place));
    let named: Vec<RegionParamId> = declared
        .iter()
        .copied()
        .filter_map(RegionKind::param)
        .collect();
    let static_declared = declared.iter().any(|region| region.is_static());
    if named.is_empty() && !static_declared {
        return;
    }
    let (field_name, field_span) = field_label(hir, reporter, place);
    let promised = promise_text(reporter, &declared);
    for region in value_regions(hir, body, rvalue, place, state) {
        if admissible(region, &named, outlives) {
            continue;
        }
        reporter.field_region_mismatch(
            &field_name,
            region,
            &promised,
            !named.is_empty(),
            "assigned here",
            span,
            field_span,
        );
        break;
    }
}

/// Returns the name and span of the field `place` writes.
fn field_label(hir: &Hir, reporter: &Reporter<'_>, place: &Place) -> (String, Span) {
    let interner = reporter.interner();
    let last = place.projections.last();
    let field = match last {
        Some(seal_mir::Projection::Field(field))
        | Some(seal_mir::Projection::UnionField(field)) => Some(*field),
        Some(seal_mir::Projection::VariantField { field, .. }) => Some(*field),
        Some(seal_mir::Projection::TupleField(index)) => {
            return (format!("#{index}"), Span::default());
        }
        Some(_) | None => None,
    };
    let Some(field) = field else {
        return ("field".to_owned(), Span::default());
    };
    let data = hir.definitions().get(field);
    (interner.resolve(data.name).to_owned(), data.name_span)
}

/// Returns the source spelling of a field's declared region list.
fn promise_text(reporter: &Reporter<'_>, declared: &[RegionKind]) -> String {
    declared
        .iter()
        .map(|region| region_text(reporter.interner(), *region))
        .collect::<Vec<_>>()
        .join(" or ")
}

/// Returns the regions the value one operand reads may carry.
///
/// A projected place is exact: the construction and every field write proved
/// that the field carries the region its type names, so the type answers
/// directly. A whole local keeps the regions the dataflow recorded, which is the
/// only answer when its type writes no contract. A literal or a constant has
/// program lifetime, so it carries `'static`.
fn operand_regions(
    hir: &Hir,
    body: &Body,
    operand: &Operand,
    state: &[Vec<RegionKind>],
) -> Vec<RegionKind> {
    let Some(place) = operand.place() else {
        return vec![RegionKind::Static];
    };
    let ty = crate::origins::place_ty(hir, body, &place);
    if !place.projections.is_empty() {
        let regions = hir.ty_ctxt().regions_of(ty);
        if !regions.is_empty() {
            return regions;
        }
    }
    if let Some(local) = place.local_id() {
        let carried = &state[local.index() as usize];
        if !carried.is_empty() {
            return carried.clone();
        }
    }
    carried_regions(hir.ty_ctxt(), ty)
}

/// A stable index for a region, used to report one diagnostic per region.
fn region_index(region: RegionKind) -> usize {
    match region {
        RegionKind::Static => usize::MAX,
        RegionKind::Param(id) => id.index as usize,
        RegionKind::Infer(vid) => vid.index() as usize,
        RegionKind::Erased => usize::MAX - 1,
    }
}

/// Returns whether a returned region satisfies the declared contract.
fn admissible(
    region: RegionKind,
    named: &[RegionParamId],
    outlives: &[(RegionParamId, RegionParamId)],
) -> bool {
    match region {
        // Program lifetime is shorter than nothing: it satisfies every promise.
        RegionKind::Static => true,
        RegionKind::Param(id) => {
            named.contains(&id)
                || outlives
                    .iter()
                    .any(|(longer, shorter)| *longer == id && named.contains(shorter))
        }
        // An inferred region borrows from this frame, and an erased one comes
        // from a parameter the signature does not name.
        RegionKind::Infer(_) | RegionKind::Erased => false,
    }
}

/// Returns the regions the value stored by `rvalue` may carry.
fn value_regions(
    hir: &Hir,
    body: &Body,
    rvalue: &Rvalue,
    destination: &Place,
    state: &[Vec<RegionKind>],
) -> Vec<RegionKind> {
    let tcx = hir.ty_ctxt();
    let mut regions = Vec::new();
    match rvalue {
        Rvalue::Use(operand) => {
            regions = operand_regions(hir, body, operand, state);
        }
        Rvalue::Ref { .. } => {
            // A borrow of a place carries the region its reference type names,
            // which lowering allocated as a fresh inferred region.
            regions = carried_regions(tcx, crate::origins::place_ty(hir, body, destination));
        }
        Rvalue::Call { args, target, .. } => {
            let selected = call_sources(hir, args, target);
            match selected {
                Some(indices) => {
                    for index in indices {
                        if let Some(argument) = args.get(index) {
                            push_operand_regions(hir, body, argument, state, &mut regions);
                        }
                    }
                }
                None => {
                    for argument in args {
                        push_operand_regions(hir, body, argument, state, &mut regions);
                    }
                }
            }
        }
        Rvalue::HostCall { args, .. } => {
            for argument in args {
                push_operand_regions(hir, body, argument, state, &mut regions);
            }
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            push_operand_regions(hir, body, callee, state, &mut regions);
            for argument in args {
                push_operand_regions(hir, body, argument, state, &mut regions);
            }
        }
        Rvalue::DynamicCall { receiver, args, .. } => {
            push_operand_regions(hir, body, receiver, state, &mut regions);
            for argument in args {
                push_operand_regions(hir, body, argument, state, &mut regions);
            }
        }
        Rvalue::Cast { operand, .. } => {
            push_operand_regions(hir, body, operand, state, &mut regions);
        }
        Rvalue::Aggregate { fields, .. } => {
            // A value whose type names regions carries exactly those regions:
            // the aggregate check proved every initializer belongs to one of
            // them. A type that writes no contract keeps the union of the
            // initializers, which is what the checker assumed before regions
            // could be written.
            let declared = tcx.regions_of(crate::origins::place_ty(hir, body, destination));
            if declared.is_empty() {
                for (_, operand) in fields {
                    push_operand_regions(hir, body, operand, state, &mut regions);
                }
            } else {
                regions = declared;
            }
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for element in elements {
                push_operand_regions(hir, body, element, state, &mut regions);
            }
        }
        Rvalue::Repeat { value, .. } => {
            push_operand_regions(hir, body, value, state, &mut regions);
        }
        Rvalue::MakeTraitObject { source, .. }
        | Rvalue::MakeUnsized { source, .. }
        | Rvalue::CoerceUnsized { source, .. } => {
            push_operand_regions(hir, body, source, state, &mut regions);
        }
        _ => {
            regions = carried_regions(tcx, crate::origins::place_ty(hir, body, destination));
        }
    }
    regions
}

/// Returns the regions a value of `ty` carries, including an unnamed one.
///
/// A reference written without a region carries a region the signature does not
/// name, which is exactly what a contract violation looks like; erasure alone
/// would hide it. A type with no reference carries nothing.
fn carried_regions(tcx: &seal_ty::TyCtxt, ty: seal_ty::TyId) -> Vec<RegionKind> {
    let mut regions = tcx.regions_of(ty);
    // A function pointer holds no loan: the regions inside it describe a call
    // that has not happened yet, so a stored pointer neither borrows nor
    // keeps anything. A reference type with no written region still borrows,
    // and the contract names it as an erased region so a result may not
    // pretend a parameter the signature does not name.
    let describes_a_loan = !matches!(tcx.kind(ty), TyKind::FnPtr(_) | TyKind::FnSig(_));
    if regions.is_empty() && describes_a_loan && tcx.contains_reference(ty) {
        regions.push(RegionKind::Erased);
    }
    regions
}

fn push_operand_regions(
    hir: &Hir,
    body: &Body,
    operand: &Operand,
    state: &[Vec<RegionKind>],
    regions: &mut Vec<RegionKind>,
) {
    for region in operand_regions(hir, body, operand, state) {
        if !regions.contains(&region) {
            regions.push(region);
        }
    }
}

/// Returns the source spelling of a region with its leading `'`.
pub(crate) fn region_text(interner: &seal_symbol::Interner, region: RegionKind) -> String {
    match region {
        RegionKind::Static => "'static".to_owned(),
        RegionKind::Param(id) => format!("'{}", interner.resolve(id.name)),
        RegionKind::Infer(_) => "'_".to_owned(),
        RegionKind::Erased => "an inferred region".to_owned(),
    }
}
