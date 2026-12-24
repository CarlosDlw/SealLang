//! Forward may-hold analysis: which loans each place may carry.
//!
//! Loans are tracked per path, because a reference stored in `p.r` must stay
//! alive while `p.s` is written, and a reference field of an aggregate moves
//! with the aggregate. The transfer is flow sensitive: assigning a reference
//! replaces the loans of its path, copying a reference copies its loans, and
//! overwriting storage drops the loans it carried.
//!
//! Storage reached through a pointer is tracked separately, keyed by the
//! may-name storage location. A reference loaded from `*p` carries only the
//! loans this body may have stored into that location, not every loan in the
//! body. A pointer that names frame storage writes the local path table, so a
//! write through `&mut local` behaves like a direct local write. Storing a
//! reference to a local into storage outside the frame is rejected at the store
//! (`E5004`), so the pointer table only carries references whose target already
//! outlives the frame.

use std::collections::VecDeque;
use std::rc::Rc;

use seal_hash::FxHashSet;
use seal_hir::Hir;
use seal_mir::{
    Body, CallTarget, LocalId, Operand, Place, PlaceRoot, Projection, Rvalue, StatementKind,
};
use seal_ty::TyKind;

use crate::id::LoanId;
use crate::loan::Loan;
pub(crate) use crate::loan_set::LoanSet;
use crate::origins::{self, ConstLocals, OriginSet, OriginState, StorageField, StorageKey};
use crate::sources::{Entries, SourceTable};

/// The loans a local's paths carry.
///
/// The paths are shared behind an `Arc` so a state snapshot copies only the
/// per-local handles; a transfer clones the path table of the local it writes.
#[derive(Clone, Debug, Default)]
struct LocalHolds {
    /// Exact paths and the loans they carry, in insertion order.
    paths: Rc<Vec<(Vec<Projection>, LoanSet)>>,
}

/// The loans every place may hold.
#[derive(Clone, Debug)]
pub(crate) struct HoldState {
    locals: Rc<Vec<LocalHolds>>,
    /// Loans stored at a storage location reached through a pointer.
    pointees: Vec<(StorageKey, LoanSet)>,
    /// Loans stored at a location the checker cannot name. Loads from any
    /// pointer must include them, but this set stays empty unless an unknown
    /// destination actually receives a reference.
    wildcard: LoanSet,
}

/// The may-hold state before each statement and after each block.
pub(crate) struct Holds {
    /// `before[block][statement]` is the state before that statement.
    pub(crate) before: Vec<Vec<HoldState>>,
    /// `exit[block]` is the state after the block's last statement.
    pub(crate) exit: Vec<HoldState>,
}

impl HoldState {
    fn new(local_count: usize) -> Self {
        Self {
            locals: Rc::new(vec![LocalHolds::default(); local_count]),
            pointees: Vec::new(),
            wildcard: LoanSet::default(),
        }
    }

    /// Returns every loan any path of `local` may carry.
    pub(crate) fn local_loans(&self, local: LocalId) -> LoanSet {
        let mut set = LoanSet::default();
        for (_, loans) in self.locals[local.index() as usize].paths.iter() {
            set.union_with(loans);
        }
        set
    }

    /// Returns the loans a place may carry.
    ///
    /// Paths overlap when one is a prefix of the other: reading a whole
    /// aggregate includes references in its fields, and reading a field of a
    /// wholesale-assigned aggregate conservatively includes the aggregate's set.
    pub(crate) fn at(&self, place: &Place) -> LoanSet {
        let mut set = LoanSet::default();
        self.extend_at(place, &mut set);
        set
    }

    /// Adds the loans a place may carry into `set` without allocating a
    /// temporary set.
    pub(crate) fn extend_at(&self, place: &Place, set: &mut LoanSet) {
        let Some(local) = place.local_id() else {
            return;
        };
        let access = origins::union_normalized(&place.projections);
        for (path, loans) in self.locals[local.index() as usize].paths.iter() {
            if overlaps(path, access) {
                set.union_with(loans);
            }
        }
    }

    /// Returns the loans stored at the storage named by `keys`.
    ///
    /// Frame storage is read from the local path table. Storage outside the
    /// frame is read from the pointer table. An unknown source may name any
    /// recorded location, so it includes every local and pointer entry.
    fn loaded_loans(&self, keys: &OriginSet) -> LoanSet {
        let mut set = self.wildcard.clone();
        if keys.is_unknown() {
            for local in self.locals.iter() {
                for (_, loans) in local.paths.iter() {
                    set.union_with(loans);
                }
            }
            for (_, loans) in &self.pointees {
                set.union_with(loans);
            }
            return set;
        }
        for key in keys.keys() {
            if let StorageKey::Frame { local, fields } = key {
                let projections = fields
                    .iter()
                    .map(|field| match field {
                        StorageField::Field(field) => Projection::Field(*field),
                        StorageField::TupleField(index) => Projection::TupleField(*index),
                    })
                    .collect();
                self.extend_at(&Place::with_projections(*local, projections), &mut set);
            }
            for (stored, loans) in &self.pointees {
                if origins::key_overlap(key, stored) {
                    set.union_with(loans);
                }
            }
        }
        set
    }

    /// Records `loans` at one storage location.
    ///
    /// Writing a path replaces that storage and every recorded descendant.
    /// An ancestor entry is kept because it covers sibling paths that this
    /// write does not touch; keeping it is conservative and never drops a live
    /// loan.
    fn assign_pointee_key(&mut self, key: &StorageKey, loans: LoanSet) {
        self.pointees
            .retain(|(stored, _)| !origins::key_is_prefix(key, stored));
        if !loans.is_empty() {
            self.pointees.push((key.clone(), loans));
        }
    }

    /// Replaces the loans carried by a place, dropping overwritten descendants.
    ///
    /// An ancestor entry is kept: it conservatively covers the whole storage,
    /// and dropping it could let a live loan go unnoticed.
    fn assign(&mut self, place: &Place, loans: LoanSet) {
        if place.is_deref() {
            return;
        }
        let Some(local) = place.local_id() else {
            return;
        };
        // A union shares one storage region across all its fields, so a loan
        // of any field belongs to the union base.
        let projections = origins::union_normalized(&place.projections);
        let current = &self.locals[local.index() as usize].paths;
        if loans.is_empty() {
            if !current
                .iter()
                .any(|(path, _)| path.starts_with(projections))
            {
                return;
            }
        } else {
            let mut same = false;
            let mut differs = false;
            for (path, existing) in current.iter() {
                if path.starts_with(projections) {
                    if path.as_slice() == projections && *existing == loans {
                        same = true;
                    } else {
                        differs = true;
                    }
                }
            }
            if same && !differs {
                return;
            }
        }
        let projections = projections.to_vec();
        let locals = Rc::make_mut(&mut self.locals);
        let paths = Rc::make_mut(&mut locals[local.index() as usize].paths);
        paths.retain(|(path, _)| !path.starts_with(&projections));
        if !loans.is_empty() {
            paths.push((projections, loans));
        }
    }

    /// Drops the loans carried by a place and its descendants.
    fn clear(&mut self, place: &Place) {
        if place.is_deref() {
            return;
        }
        let Some(local) = place.local_id() else {
            return;
        };
        let projections = origins::union_normalized(&place.projections);
        let current = &self.locals[local.index() as usize].paths;
        if !current
            .iter()
            .any(|(path, _)| path.starts_with(projections))
        {
            return;
        }
        let locals = Rc::make_mut(&mut self.locals);
        let paths = Rc::make_mut(&mut locals[local.index() as usize].paths);
        paths.retain(|(path, _)| !path.starts_with(projections));
    }

    /// Unions `other` into this state.
    fn join(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (local, other_local) in other.locals.iter().enumerate() {
            if other_local.paths.is_empty() {
                continue;
            }
            let locals = Rc::make_mut(&mut self.locals);
            let paths = Rc::make_mut(&mut locals[local].paths);
            for (path, loans) in other_local.paths.iter() {
                match paths.iter_mut().find(|(existing, _)| existing == path) {
                    Some((_, existing)) => {
                        changed |= existing.union_with(loans);
                    }
                    None => {
                        paths.push((path.clone(), loans.clone()));
                        changed = true;
                    }
                }
            }
        }
        for (key, loans) in &other.pointees {
            match self
                .pointees
                .iter_mut()
                .find(|(existing, _)| existing == key)
            {
                Some((_, existing)) => {
                    changed |= existing.union_with(loans);
                }
                None => {
                    self.pointees.push((key.clone(), loans.clone()));
                    changed = true;
                }
            }
        }
        changed |= self.wildcard.union_with(&other.wildcard);
        changed
    }
}

/// Returns `true` when one path is a prefix of the other.
fn overlaps(left: &[Projection], right: &[Projection]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

/// Returns `place` extended with the result field `path`.
fn field_place(place: &Place, path: &[Projection]) -> Place {
    let Some(local) = place.local_id() else {
        return place.clone();
    };
    let mut projections = place.projections.clone();
    projections.extend(path.iter().cloned());
    Place::with_projections(local, projections)
}

/// Computes the may-hold sets.
///
/// A reference loaded from memory carries the loans recorded at its storage
/// location. A reference stored through a pointer records its loans there when
/// its target already lies outside the frame; a frame reference stored into
/// external storage is rejected at the store instead of being carried forward.
pub(crate) fn analyze(
    hir: &Hir,
    body: &Body,
    loans: &[Loan],
    loan_at: &[Vec<Option<LoanId>>],
    origins: &origins::Origins,
    const_locals: &ConstLocals,
    sources: &SourceTable,
) -> Holds {
    let local_count = body.locals.len();
    let facts = &Facts {
        loans,
        const_locals,
        sources,
    };
    let receiver_loans = callable_receiver_loans(body, loan_at);
    let destinations: Vec<Vec<DestinationInfo>> = body
        .blocks
        .iter()
        .map(|block| {
            block
                .statements
                .iter()
                .map(|statement| destination_info(hir, body, statement))
                .collect()
        })
        .collect();

    let mut in_states: Vec<Option<HoldState>> = vec![None; body.blocks.len()];
    in_states[body.entry.index() as usize] = Some(HoldState::new(local_count));
    let mut queue = VecDeque::from([body.entry]);

    while let Some(block) = queue.pop_front() {
        let mut state = in_states[block.index() as usize]
            .clone()
            .expect("a queued block has an incoming state");
        let data = body.block(block);
        for (position, statement) in data.statements.iter().enumerate() {
            transfer(
                statement,
                loan_at[block.index() as usize][position],
                receiver_loans[block.index() as usize][position],
                &destinations[block.index() as usize][position],
                facts,
                &origins.before[block.index() as usize][position],
                &mut state,
            );
        }

        for successor in data.terminator.kind.successors() {
            let slot = &mut in_states[successor.index() as usize];
            let changed = match slot {
                Some(existing) => existing.join(&state),
                None => {
                    *slot = Some(state.clone());
                    true
                }
            };
            if changed {
                queue.push_back(successor);
            }
        }
    }

    let mut before = Vec::with_capacity(body.blocks.len());
    let mut exit = Vec::with_capacity(body.blocks.len());
    for (block_id, block) in body.blocks.iter_enumerated() {
        let mut state = in_states[block_id.index() as usize]
            .clone()
            .unwrap_or_else(|| HoldState::new(local_count));
        let mut row = Vec::with_capacity(block.statements.len());
        for (position, statement) in block.statements.iter().enumerate() {
            row.push(state.clone());
            transfer(
                statement,
                loan_at[block_id.index() as usize][position],
                receiver_loans[block_id.index() as usize][position],
                &destinations[block_id.index() as usize][position],
                facts,
                &origins.before[block_id.index() as usize][position],
                &mut state,
            );
        }
        before.push(row);
        exit.push(state);
    }

    Holds { before, exit }
}

/// Returns the temporary receiver borrow of each callable call, if any.
///
/// Calling an `Fn` or `FnMut` closure borrows the closure storage for the call.
/// That borrow authorizes the call but is not carried by the result: the
/// closure's output cannot borrow its own environment storage. Recording the
/// loan per call lets the transfer discard it while keeping loans captured by
/// the closure value itself.
fn callable_receiver_loans(
    body: &Body,
    loan_at: &[Vec<Option<LoanId>>],
) -> Vec<Vec<Option<LoanId>>> {
    let mut reference_loans: Vec<Option<LoanId>> = vec![None; body.locals.len()];
    for (block_index, block) in body.blocks.iter().enumerate() {
        for (position, statement) in block.statements.iter().enumerate() {
            let StatementKind::Assign { place, rvalue } = &statement.kind else {
                continue;
            };
            if !matches!(rvalue, Rvalue::Ref { .. }) || !place.projections.is_empty() {
                continue;
            }
            let PlaceRoot::Local(local) = place.root else {
                continue;
            };
            reference_loans[local.index() as usize] = loan_at[block_index][position];
        }
    }
    let mut calls = Vec::with_capacity(body.blocks.len());
    for block in body.blocks.iter() {
        let mut row = Vec::with_capacity(block.statements.len());
        for statement in &block.statements {
            let receiver = match &statement.kind {
                StatementKind::Assign {
                    rvalue:
                        Rvalue::Call {
                            target: CallTarget::Closure { .. } | CallTarget::FnTrait { .. },
                            args,
                            ..
                        },
                    ..
                } => args
                    .first()
                    .and_then(Operand::place)
                    .filter(|place| place.projections.is_empty())
                    .and_then(|place| match place.root {
                        PlaceRoot::Local(local) => reference_loans[local.index() as usize],
                        PlaceRoot::Static(_) | PlaceRoot::Const(_) => None,
                    }),
                _ => None,
            };
            row.push(receiver);
        }
        calls.push(row);
    }
    calls
}

/// What an assignment destination can store, computed once per statement.
#[derive(Clone, Default)]
struct DestinationInfo {
    has_reference: bool,
    holds_pointer: bool,
    /// The written regions of the destination type.
    ///
    /// A destination with no written region keeps the conservative union rule;
    /// an annotated call result carries only the regions the callee's signature
    /// relates to its arguments.
    regions: Vec<seal_ty::RegionKind>,
    /// Whether the destination type can carry a loan at all.
    ///
    /// A type parameter is opaque: the value is moved into the destination, and
    /// no reference of the caller's storage travels with it. Treating it as a
    /// possible reference would keep the receiver of `clone` borrowed until the
    /// result's last use.
    carries_reference: bool,
    /// The arguments whose regions may reach a call's result.
    ///
    /// `None` for a call to a callee whose signature names no region, which
    /// keeps the union of every argument.
    call_sources: Option<Vec<usize>>,
    /// The callee whose body decides what a call's result continues.
    ///
    /// `None` for a call the analysis cannot name, such as a function pointer.
    call_owner: Option<seal_def::DefId>,
}

fn destination_info(hir: &Hir, body: &Body, statement: &seal_mir::Statement) -> DestinationInfo {
    let StatementKind::Assign { place, rvalue } = &statement.kind else {
        return DestinationInfo::default();
    };
    let ty = origins::place_ty(hir, body, place);
    let has_reference = hir.ty_ctxt().contains_reference(ty);
    let carries_reference = has_reference && !matches!(hir.ty_ctxt().kind(ty), TyKind::Param(_));
    let mut call_sources = None;
    let mut call_owner = None;
    if let seal_mir::Rvalue::Call { args, target, .. } = rvalue {
        call_sources = crate::regions::call_sources(hir, args, target);
        // The callee's body answers more precisely than its signature alone:
        // it names the fields of the result that continue an argument, so a
        // read of another field stays clean.
        call_owner = target.try_instance().map(|instance| instance.def);
    }
    DestinationInfo {
        has_reference,
        carries_reference,
        holds_pointer: has_reference || hir.ty_ctxt().contains_raw_pointer(ty),
        regions: hir.ty_ctxt().regions_of(ty),
        call_sources,
        call_owner,
    }
}

/// The body-wide inputs one statement's transfer reads.
struct Facts<'a> {
    /// The loan table of the body.
    loans: &'a [Loan],
    /// Locals holding a materialized constant value.
    const_locals: &'a ConstLocals,
    /// What each callee's result may continue.
    sources: &'a SourceTable,
}

fn transfer(
    statement: &seal_mir::Statement,
    loan: Option<LoanId>,
    receiver_loan: Option<LoanId>,
    destination: &DestinationInfo,
    facts: &Facts<'_>,
    origins_before: &OriginState,
    state: &mut HoldState,
) {
    let (loans, const_locals, sources) = (facts.loans, facts.const_locals, facts.sources);
    let (place, rvalue) = match &statement.kind {
        StatementKind::Assign { place, rvalue } => (place, rvalue),
        // Dropping a place ends every loan its value carried: the storage no
        // longer holds that reference.
        StatementKind::Drop { place, .. }
        | StatementKind::Forget { place }
        | StatementKind::DropRemaining { place, .. } => {
            if place.is_deref() {
                let keys = origins::keys_of(origins_before, place, const_locals);
                clear_deref(keys, state);
            } else {
                state.clear(place);
            }
            return;
        }
        // A drop-in-place reads only its pointer value, which carries no loan
        // rooted in the pointee storage.
        StatementKind::DropInPlace { .. } => return,
    };

    if place.is_deref() {
        let keys = origins::keys_of(origins_before, place, const_locals);
        let assigned = rvalue_loans(
            rvalue,
            loan,
            state,
            origins_before,
            const_locals,
            destination.holds_pointer,
        );
        store_deref(keys, assigned, loans, state);
        return;
    }

    match rvalue {
        Rvalue::Aggregate { kind, fields } => {
            // Record loans per field, not for the whole aggregate: a later write
            // to one field must drop only that field's loans. The path names
            // the variant when the literal builds one, because that is the path
            // a read of the payload uses.
            state.clear(place);
            if destination.has_reference {
                for (field, operand) in fields {
                    let loans = operand_loans(state, origins_before, const_locals, operand);
                    if !loans.is_empty() {
                        let target = origins::aggregate_field_place(place, kind, *field);
                        state.assign(&target, loans);
                    }
                }
            }
        }
        Rvalue::Tuple { elements, .. } => {
            // Like a struct literal, each tuple element owns its loans. Writing
            // one element later must not drop another element's loan.
            state.clear(place);
            if destination.has_reference {
                for (index, operand) in elements.iter().enumerate() {
                    let loans = operand_loans(state, origins_before, const_locals, operand);
                    if !loans.is_empty() {
                        state.assign(&place.clone().tuple_field(index as u32), loans);
                    }
                }
            }
        }
        // A callee whose body is in this unit decides where its result carries
        // a loan, field by field: a value that continues `other` in its success
        // field keeps no loan in its error field. A callee with no body here
        // falls back to its signature -- the regions the result names, or the
        // documented union of every argument.
        Rvalue::Call { args, .. }
            if loan.is_none()
                && (destination.call_owner.is_some() || !destination.regions.is_empty()) =>
        {
            let whole = |indices: &Vec<usize>| {
                vec![(
                    Vec::new(),
                    indices
                        .iter()
                        .map(|index| (*index as u32, Vec::new()))
                        .collect(),
                )]
            };
            let summarized: Option<&Entries> = destination
                .call_owner
                .and_then(|callee| sources.entries(callee));
            let fallback = destination.call_sources.as_ref().map(whole);
            let selected: Option<&Entries> = match summarized {
                Some(entries) => Some(entries),
                None => fallback.as_ref(),
            };
            match selected {
                Some(entries) => {
                    // The callee's result carries a borrow only in the fields
                    // its body returns it in, so each field continues its own
                    // arguments and a read of another field stays clean.
                    state.clear(place);
                    if destination.carries_reference {
                        for (path, sources) in entries {
                            let mut assigned = LoanSet::default();
                            for (position, from) in sources {
                                if let Some(argument) = args.get(*position as usize) {
                                    assigned.extend(argument_loans(
                                        state,
                                        origins_before,
                                        const_locals,
                                        argument,
                                        from,
                                    ));
                                }
                            }
                            if let Some(excluded) = receiver_loan {
                                assigned.remove(&excluded);
                            }
                            if !assigned.is_empty() {
                                state.assign(&field_place(place, path), assigned);
                            }
                        }
                    }
                }
                None => {
                    let mut assigned = LoanSet::default();
                    for argument in args {
                        assigned.extend(operand_loans(
                            state,
                            origins_before,
                            const_locals,
                            argument,
                        ));
                    }
                    if let Some(excluded) = receiver_loan {
                        assigned.remove(&excluded);
                    }
                    if destination.carries_reference {
                        state.assign(place, assigned);
                    } else {
                        state.clear(place);
                    }
                }
            }
        }
        _ => {
            let mut loans = rvalue_loans(
                rvalue,
                loan,
                state,
                origins_before,
                const_locals,
                destination.holds_pointer,
            );
            if let Some(excluded) = receiver_loan {
                loans.remove(&excluded);
            }
            if destination.carries_reference {
                state.assign(place, loans);
            } else {
                state.clear(place);
            }
        }
    }
}

/// Applies a write through a dereference to the storage the place names.
///
/// Frame storage updates the local path table, so a pointer to a local behaves
/// exactly like a direct local write. External storage records only loans whose
/// target already lies outside this frame; storing a frame reference there is
/// rejected by the checker and must not be carried forward.
fn store_deref(keys: OriginSet, assigned: LoanSet, loans: &[Loan], state: &mut HoldState) {
    if keys.is_unknown() {
        state.wildcard = external_only(assigned, loans);
        return;
    }
    let mut external = LoanSet::default();
    for id in &assigned {
        if loans[id.index() as usize].place.is_deref() {
            external.insert(id);
        }
    }
    for key in keys.keys() {
        if let StorageKey::Frame { local, fields } = key {
            state.assign(&place_for_frame(*local, fields), assigned.clone());
        } else {
            state.assign_pointee_key(key, external.clone());
        }
    }
}

/// Clears the storage a drop through a dereference ends.
fn clear_deref(keys: OriginSet, state: &mut HoldState) {
    if keys.is_unknown() {
        state.wildcard.clear();
        return;
    }
    for key in keys.keys() {
        if let StorageKey::Frame { local, fields } = key {
            state.clear(&place_for_frame(*local, fields));
        } else {
            state.assign_pointee_key(key, LoanSet::default());
        }
    }
}

fn external_only(loans: LoanSet, all: &[Loan]) -> LoanSet {
    loans
        .into_iter()
        .filter(|id| all[id.index() as usize].place.is_deref())
        .collect()
}

fn place_for_frame(local: LocalId, fields: &[StorageField]) -> Place {
    let projections = fields
        .iter()
        .map(|field| match field {
            StorageField::Field(field) => Projection::Field(*field),
            StorageField::TupleField(index) => Projection::TupleField(*index),
        })
        .collect();
    Place::with_projections(local, projections)
}

/// Returns the loans an operand may carry.
fn operand_loans(
    state: &HoldState,
    origins_before: &OriginState,
    const_locals: &ConstLocals,
    operand: &Operand,
) -> LoanSet {
    match operand.place() {
        Some(source) if source.is_deref() => {
            let keys = origins::keys_of(origins_before, &source, const_locals);
            state.loaded_loans(&keys)
        }
        Some(source) => state.at(&source),
        None => LoanSet::default(),
    }
}

/// Returns the loans an argument carries at `inside`.
///
/// A call summary names the field of the argument its result continues, so a
/// value that returns `self.Ok` borrows from the caller's `Ok` field and not
/// from its siblings. An empty path is the whole argument.
fn argument_loans(
    state: &HoldState,
    origins_before: &OriginState,
    const_locals: &ConstLocals,
    operand: &Operand,
    inside: &[Projection],
) -> LoanSet {
    if inside.is_empty() {
        return operand_loans(state, origins_before, const_locals, operand);
    }
    let Some(source) = operand.place() else {
        return LoanSet::default();
    };
    let mut projections = source.projections.clone();
    projections.extend_from_slice(inside);
    let projected = Place::with_root(source.root, projections);
    if projected.is_deref() && !projected.is_raw_deref() {
        let keys = origins::keys_of(origins_before, &projected, const_locals);
        return state.loaded_loans(&keys);
    }
    state.at(&projected)
}

/// Returns the loans an assignment stores, for escape checks outside this
/// module.
pub(crate) fn assigned_loans(
    rvalue: &Rvalue,
    loan: Option<LoanId>,
    state: &mut HoldState,
    origins_before: &OriginState,
    const_locals: &ConstLocals,
    destination_holds_pointer: bool,
) -> LoanSet {
    rvalue_loans(
        rvalue,
        loan,
        state,
        origins_before,
        const_locals,
        destination_holds_pointer,
    )
}

/// Returns the loans an assignment stores.
fn rvalue_loans(
    rvalue: &Rvalue,
    loan: Option<LoanId>,
    state: &mut HoldState,
    origins_before: &OriginState,
    const_locals: &ConstLocals,
    destination_holds_pointer: bool,
) -> LoanSet {
    match rvalue {
        Rvalue::Ref {
            place: borrowed, ..
        } => {
            let mut loans = LoanSet::default();
            if let Some(loan) = loan {
                loans.insert(loan);
            }
            // A reference to a local that itself carries loans (for example a
            // local holding an owned view) keeps those loans live: reading
            // through the new reference can reach the view and its owner.
            if !borrowed.is_deref() {
                loans.union_with(&state.at(borrowed));
            }
            loans
        }
        Rvalue::OwnedView { .. }
        | Rvalue::RawView { .. }
        | Rvalue::SliceRef { .. }
        | Rvalue::StrView { .. } => {
            let mut loans = LoanSet::default();
            if let Some(loan) = loan {
                loans.insert(loan);
            }
            loans
        }
        Rvalue::MakeTraitObject { source, .. }
        | Rvalue::MakeUnsized { source, .. }
        | Rvalue::CoerceUnsized { source, .. } => {
            operand_loans(state, origins_before, const_locals, source)
        }
        Rvalue::DynamicCall { receiver, args, .. } => {
            let mut loans = operand_loans(state, origins_before, const_locals, receiver);
            for arg in args {
                loans.extend(operand_loans(state, origins_before, const_locals, arg));
            }
            loans
        }
        Rvalue::Len { .. }
        | Rvalue::Discriminant(_)
        | Rvalue::CallerLocation { .. }
        | Rvalue::ModulePath { .. }
        | Rvalue::TypeInfo { .. } => LoanSet::default(),
        Rvalue::Cast { operand, .. } => {
            if destination_holds_pointer {
                operand_loans(state, origins_before, const_locals, operand)
            } else {
                LoanSet::default()
            }
        }
        Rvalue::Use(operand) => {
            let loans = operand_loans(state, origins_before, const_locals, operand);
            if let Some(source) = operand.place()
                && matches!(operand, Operand::Move(_))
            {
                state.clear(&source);
            }
            loans
        }
        Rvalue::Call { .. } if loan.is_some() => {
            // A canonical reference `Deref`/`DerefMut` call returns a view of
            // its receiver's pointee. Its loan is recorded by the call itself,
            // not inherited from the receiver slot.
            let mut loans = LoanSet::default();
            loans.extend(loan);
            loans
        }
        Rvalue::Call { args, .. } | Rvalue::HostCall { args, .. } => {
            let mut loans = LoanSet::default();
            for arg in args {
                loans.extend(operand_loans(state, origins_before, const_locals, arg));
            }
            loans
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            let mut loans = operand_loans(state, origins_before, const_locals, callee);
            for arg in args {
                loans.extend(operand_loans(state, origins_before, const_locals, arg));
            }
            loans
        }
        Rvalue::Aggregate { fields, .. } => {
            let mut loans = LoanSet::default();
            for (_, operand) in fields {
                loans.extend(operand_loans(state, origins_before, const_locals, operand));
            }
            loans
        }
        Rvalue::Tuple { elements, .. } => {
            let mut loans = LoanSet::default();
            for element in elements {
                loans.extend(operand_loans(state, origins_before, const_locals, element));
            }
            loans
        }
        Rvalue::Array { elements, .. } => {
            let mut loans = LoanSet::default();
            for element in elements {
                loans.extend(operand_loans(state, origins_before, const_locals, element));
            }
            loans
        }
        Rvalue::Repeat { value, .. } => operand_loans(state, origins_before, const_locals, value),
        Rvalue::Intrinsic { .. } | Rvalue::Binary { .. } | Rvalue::Unary { .. } => {
            LoanSet::default()
        }
    }
}

/// Returns the loans held in the return place, for escape checks.
pub(crate) fn return_loans(holds: &HoldState, return_local: LocalId) -> Vec<LoanId> {
    let mut seen: FxHashSet<LoanId> = FxHashSet::default();
    let mut result = Vec::new();
    for (_, loans) in holds.locals[return_local.index() as usize].paths.iter() {
        for loan in loans {
            if seen.insert(loan) {
                result.push(loan);
            }
        }
    }
    result
}
