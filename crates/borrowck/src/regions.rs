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
use seal_mir::{Body, CallTarget, Operand, Place, Rvalue, StatementKind, TerminatorKind};
use seal_ty::{RegionKind, RegionParamId};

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
        return (!regions.is_empty()).then(Vec::new);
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
    let Some(ret) = signature.ret else {
        return;
    };
    let tcx = hir.ty_ctxt();
    let allowed = tcx.regions_of(ret);
    if allowed.is_empty() {
        return;
    }
    let named: Vec<RegionParamId> = allowed.iter().filter_map(|region| region.param()).collect();
    let static_only = named.is_empty();
    let outlives: Vec<(RegionParamId, RegionParamId)> = hir
        .generics(body.owner)
        .map(|generics| generics.outlives)
        .unwrap_or_default();
    let signature_span = hir.definitions().get(body.owner).name_span;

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
            let Some(local) = place.local_id() else {
                continue;
            };
            let carried = value_regions(hir, body, rvalue, place, &state);
            state[local.index() as usize] = carried;
        }
        if matches!(block.terminator.kind, TerminatorKind::Return) {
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
            let Some(signature) = hir.declared_signature(definition) else {
                continue;
            };
            let Some(generics) = hir.generics(definition) else {
                continue;
            };
            if generics.outlives.is_empty() {
                continue;
            }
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
            if let Some(source) = operand.place()
                && let Some(local) = source.local_id()
            {
                let mut carried = state[local.index() as usize].clone();
                regions.append(&mut carried);
            }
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
            for (_, operand) in fields {
                push_operand_regions(hir, body, operand, state, &mut regions);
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
    if regions.is_empty() && tcx.contains_reference(ty) {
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
    let Some(place) = operand.place() else {
        return;
    };
    let carried = if let Some(local) = place.local_id() {
        state[local.index() as usize].clone()
    } else {
        Vec::new()
    };
    for region in carried {
        if !regions.contains(&region) {
            regions.push(region);
        }
    }
    if regions.is_empty() {
        for region in carried_regions(hir.ty_ctxt(), crate::origins::place_ty(hir, body, &place)) {
            if !regions.contains(&region) {
                regions.push(region);
            }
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
