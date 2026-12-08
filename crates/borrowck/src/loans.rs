//! Collecting the loans of a body.

use std::cell::Cell;

use seal_hir::{Hir, Protocol};
use seal_index::Idx;
use seal_mir::{Body, CallTarget, Operand, Place, Rvalue, StatementKind};
use seal_ty::{RefKind, TyKind};

use crate::holds::Holds;
use crate::id::LoanId;
use crate::loan::{Loan, LoanCause};
use crate::origins::{self, OriginSet, Origins};

/// Collects every `&place` or `&mut place` and its position in the body.
///
/// The returned table is indexed by block and statement, matching how the
/// dataflow passes replay the body.
pub(crate) fn collect(hir: &Hir, body: &Body) -> (Vec<Loan>, Vec<Vec<Option<LoanId>>>) {
    let mut loans = Vec::new();
    let mut positions = Vec::with_capacity(body.blocks.len());

    for block in body.blocks.iter() {
        let mut row = vec![None; block.statements.len()];
        for (position, statement) in block.statements.iter().enumerate() {
            let StatementKind::Assign { rvalue, .. } = &statement.kind else {
                continue;
            };
            let (place, kind, cause) = match rvalue {
                Rvalue::Ref { place, kind } => (place.clone(), *kind, LoanCause::Borrow),
                Rvalue::OwnedView {
                    owner,
                    kind: view_kind,
                    ..
                } => (owner.clone(), *view_kind, LoanCause::OwnedView),
                Rvalue::RawView { place, kind, .. } => (place.clone(), *kind, LoanCause::RawView),
                Rvalue::SliceRef { base, kind, .. } => {
                    let place = if matches!(
                        hir.ty_ctxt().kind(origins::place_ty(hir, body, base)),
                        TyKind::Ref { .. }
                    ) {
                        base.clone().deref()
                    } else {
                        base.clone()
                    };
                    (place, *kind, LoanCause::SliceView)
                }
                Rvalue::StrView { base, .. } => {
                    let place = if matches!(
                        hir.ty_ctxt().kind(origins::place_ty(hir, body, base)),
                        TyKind::Ref { .. }
                    ) {
                        base.clone().deref()
                    } else {
                        base.clone()
                    };
                    (place, seal_ty::RefKind::Shared, LoanCause::StrView)
                }
                Rvalue::Call { target, args, .. } => {
                    let Some((place, kind)) = reference_protocol_view(hir, body, *target, args)
                    else {
                        continue;
                    };
                    (place, kind, LoanCause::Protocol)
                }
                _ => continue,
            };
            let id = LoanId::from_usize(loans.len());
            loans.push(Loan {
                place,
                cause,
                span: statement.span,
                kind,
                keys: OriginSet::default(),
                parents: Vec::new(),
                last_use: None,
                reported: Cell::new(false),
            });
            row[position] = Some(id);
        }
        positions.push(row);
    }

    (loans, positions)
}

/// Fills in each loan's storage keys and authorizing loans.
///
/// Keys are resolved with the origin state before the borrow statement, and
/// parents with the may-hold state at the same point. Together they decide
/// which live loans a later access conflicts with.
pub(crate) fn resolve(
    body: &Body,
    loans: &mut [Loan],
    loan_at: &[Vec<Option<LoanId>>],
    origins: &Origins,
    holds: &Holds,
    const_locals: &origins::ConstLocals,
) {
    for (block_index, block) in body.blocks.iter().enumerate() {
        for (position, statement) in block.statements.iter().enumerate() {
            let Some(id) = loan_at[block_index][position] else {
                continue;
            };
            let StatementKind::Assign { .. } = &statement.kind else {
                continue;
            };
            let loan = &loans[id.index() as usize];
            let place = loan.place.clone();
            let loan = &mut loans[id.index() as usize];
            loan.keys =
                origins::keys_of(&origins.before[block_index][position], &place, const_locals);
            let mut parents: Vec<LoanId> = origins::first_deref_base(&place)
                .map(|base| {
                    holds.before[block_index][position]
                        .at(&base)
                        .into_iter()
                        .collect()
                })
                .unwrap_or_default();
            parents.sort_by_key(|parent| parent.index());
            parents.dedup();
            loan.parents = parents;
        }
    }
}

/// Returns the pointee loan carried by a call to a canonical reference
/// `Deref` or `DerefMut` implementation.
///
/// The reference implementations return a reference to the pointee of their
/// receiver value. The ordinary call-result rule copies the receiver's loan,
/// which names the receiver slot rather than that pointee. A caller can copy a
/// checked pointer before the call, so only a loan on the pointee keeps every
/// alias from writing or reading through the returned view.
fn reference_protocol_view(
    hir: &Hir,
    body: &Body,
    target: CallTarget,
    args: &[Operand],
) -> Option<(Place, RefKind)> {
    let CallTarget::Direct { instance, .. } = target else {
        return None;
    };
    let defs = hir.protocol_defs();
    let (deref, deref_mut) = (
        defs.trait_def(Protocol::Deref),
        defs.trait_def(Protocol::DerefMut),
    );
    let kind = hir.trait_impls().into_iter().find_map(|implementation| {
        if !implementation
            .methods
            .iter()
            .any(|(_, function)| *function == instance.def)
            || !matches!(
                hir.ty_ctxt().kind(implementation.trait_ref.self_ty),
                TyKind::Ref { .. }
            )
        {
            return None;
        }
        match implementation.trait_ref.trait_def {
            trait_def if trait_def == deref => Some(RefKind::Shared),
            trait_def if trait_def == deref_mut => Some(RefKind::Exclusive),
            _ => None,
        }
    })?;
    let receiver = args.first()?.place()?.clone();
    let TyKind::Ref { pointee, .. } = hir.ty_ctxt().kind(origins::place_ty(hir, body, &receiver))
    else {
        return None;
    };
    if !matches!(hir.ty_ctxt().kind(pointee), TyKind::Ref { .. }) {
        return None;
    }
    Some((receiver.deref().deref(), kind))
}
