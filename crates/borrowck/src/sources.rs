//! Return sources: the parameters a body's result may borrow from.
//!
//! The may-hold analysis answers, for one body, which loans a value carries.
//! A caller needs the same answer one level up. When the declared result type
//! carries a reference that the signature does not spell -- a field of an
//! aggregate whose own region is elided -- the call site must know whether that
//! reference may point into an argument's storage. This module answers that
//! question from the callee's body: the set of parameter positions whose
//! references may reach the returned value.
//!
//! The analysis is the forward walk of [`crate::holds`] with parameter positions
//! in place of loans. Every parameter starts carrying itself, a copy keeps what
//! it copies, an aggregate unions its operands, and a call takes the arguments
//! its callee's summary names. A load through a reference names no location, so
//! it carries every parameter: the pointee could hold a reference to anything
//! the caller owns.
//!
//! Summaries are a fixed point. A body's answer depends on the bodies it calls,
//! so the pass starts with every body borrowing nothing and repeats until no
//! summary grows. Recursion therefore converges instead of recursing.
//!
//! A position counts from the first parameter, with a method receiver at zero,
//! which is the order of a call's arguments and of a body's argument locals.

use seal_def::DefId;
use seal_hash::{FxHashMap, FxHashSet};
use seal_index::Idx;
use seal_mir::{
    Body, CallTarget, LocalId, Mir, Operand, Place, Rvalue, StatementKind, TerminatorKind,
};

/// The parameter positions whose references may reach a body's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Sources {
    /// The positions, ascending. A result that borrows from no parameter keeps
    /// an empty list.
    Params(Vec<u32>),
    /// This program has no body for the function, so no summary answers.
    Unknown,
}

/// The return-source summary of every body in one program.
#[derive(Debug, Default)]
pub(crate) struct SourceTable(FxHashMap<DefId, Vec<u32>>);

impl SourceTable {
    /// Returns the parameters whose references may reach `def`'s result.
    ///
    /// A function compiled in another unit has no body here, and a caller must
    /// then keep the union of every argument: the answer is
    /// [`Sources::Unknown`], never a guess.
    pub(crate) fn of(&self, def: DefId) -> Sources {
        match self.0.get(&def) {
            Some(params) => Sources::Params(params.clone()),
            None => Sources::Unknown,
        }
    }
}

/// Summarizes every body of `mir`, resolving calls between them.
pub(crate) fn analyze(mir: &Mir) -> SourceTable {
    let mut table = SourceTable::default();
    for body in mir.bodies() {
        table.0.insert(body.owner, Vec::new());
    }
    loop {
        let mut changed = false;
        for body in mir.bodies() {
            let params = summary(body, &table);
            let slot = table
                .0
                .get_mut(&body.owner)
                .expect("every body has a summary slot");
            if *slot != params {
                *slot = params;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    table
}

/// Returns the parameters whose references may reach one body's result.
fn summary(body: &Body, table: &SourceTable) -> Vec<u32> {
    let exit = analyze_body(body, table);
    let mut params: Vec<u32> = Vec::new();
    for (block_id, block) in body.blocks.iter_enumerated() {
        if !matches!(block.terminator.kind, TerminatorKind::Return) {
            continue;
        }
        for position in
            &exit[block_id.index() as usize].locals[Body::return_local().index() as usize]
        {
            if !params.contains(position) {
                params.push(*position);
            }
        }
    }
    params.sort_unstable();
    params
}

/// The parameter positions that may reach every local at one program point.
#[derive(Clone, Default)]
struct Taint {
    locals: Vec<FxHashSet<u32>>,
}

impl Taint {
    fn empty(local_count: usize) -> Self {
        Self {
            locals: vec![FxHashSet::default(); local_count],
        }
    }

    /// Seeds each argument local with its own position.
    fn seeded(body: &Body) -> Self {
        let mut state = Self::empty(body.locals.len());
        for index in 0..body.arg_count {
            let local = LocalId::from_usize(index + 1);
            state.locals[local.index() as usize].insert(index as u32);
        }
        state
    }

    /// Unions `other` into this state, reporting whether anything grew.
    fn join(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (local, incoming) in other.locals.iter().enumerate() {
            for position in incoming {
                changed |= self.locals[local].insert(*position);
            }
        }
        changed
    }

    fn at(&self, local: LocalId) -> &FxHashSet<u32> {
        &self.locals[local.index() as usize]
    }
}

/// Returns the taint after each block, the state a terminator reads.
fn analyze_body(body: &Body, table: &SourceTable) -> Vec<Taint> {
    let mut entry: Vec<Option<Taint>> = vec![None; body.blocks.len()];
    entry[body.entry.index() as usize] = Some(Taint::seeded(body));
    let mut queue = std::collections::VecDeque::from([body.entry]);

    while let Some(block_id) = queue.pop_front() {
        let mut state = entry[block_id.index() as usize]
            .clone()
            .expect("a queued block has an incoming state");
        let block = body.block(block_id);
        for statement in &block.statements {
            transfer(statement, body, table, &mut state);
        }
        for successor in block.terminator.kind.successors() {
            let slot = &mut entry[successor.index() as usize];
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

    let mut exit = Vec::with_capacity(body.blocks.len());
    for (block_id, block) in body.blocks.iter_enumerated() {
        let mut state = entry[block_id.index() as usize]
            .clone()
            .unwrap_or_else(|| Taint::empty(body.locals.len()));
        for statement in &block.statements {
            transfer(statement, body, table, &mut state);
        }
        exit.push(state);
    }
    exit
}

/// Applies one statement to the taint state.
fn transfer(statement: &seal_mir::Statement, body: &Body, table: &SourceTable, state: &mut Taint) {
    let (place, rvalue) = match &statement.kind {
        StatementKind::Assign { place, rvalue } => (place, rvalue),
        // A value that is dropped no longer reaches the result through its
        // storage.
        StatementKind::Drop { place, .. }
        | StatementKind::Forget { place }
        | StatementKind::DropRemaining { place, .. } => {
            if !place.is_deref()
                && place.projections.is_empty()
                && let Some(local) = place.local_id()
            {
                state.locals[local.index() as usize].clear();
            }
            return;
        }
        // A drop-in-place reads only the pointer value.
        StatementKind::DropInPlace { .. } => return,
    };

    // A write through a reference reaches storage the analysis does not name. A
    // later load through that reference carries every parameter, so nothing
    // needs recording here.
    if place.is_deref() {
        return;
    }
    let Some(local) = place.local_id() else {
        return;
    };
    let incoming = rvalue_taint(rvalue, body, table, state);
    let slot = &mut state.locals[local.index() as usize];
    if place.projections.is_empty() {
        // A write to the whole local replaces what it carried.
        *slot = incoming;
    } else {
        // A write to one field cannot be removed from the local as a whole, so
        // the field's positions join the ones the other fields still carry.
        slot.extend(incoming);
    }
}

/// Returns the parameter positions the value `rvalue` builds may reach.
fn rvalue_taint(
    rvalue: &Rvalue,
    body: &Body,
    table: &SourceTable,
    state: &Taint,
) -> FxHashSet<u32> {
    let mut taint = FxHashSet::default();
    match rvalue {
        Rvalue::Ref { place, .. } | Rvalue::RawView { place, .. } => {
            extend_place(place, body, state, &mut taint);
        }
        Rvalue::OwnedView { owner, .. } => extend_place(owner, body, state, &mut taint),
        Rvalue::SliceRef { base, .. } | Rvalue::StrView { base, .. } => {
            extend_place(base, body, state, &mut taint);
        }
        Rvalue::MakeTraitObject { source, .. }
        | Rvalue::MakeUnsized { source, .. }
        | Rvalue::CoerceUnsized { source, .. }
        | Rvalue::Cast {
            operand: source, ..
        }
        | Rvalue::Use(source) => extend_operand(source, body, state, &mut taint),
        Rvalue::Call { target, args, .. } => {
            extend_call(*target, args, body, table, state, &mut taint);
        }
        Rvalue::HostCall { args, .. } => {
            for argument in args {
                extend_operand(argument, body, state, &mut taint);
            }
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            extend_operand(callee, body, state, &mut taint);
            for argument in args {
                extend_operand(argument, body, state, &mut taint);
            }
        }
        Rvalue::DynamicCall { receiver, args, .. } => {
            extend_operand(receiver, body, state, &mut taint);
            for argument in args {
                extend_operand(argument, body, state, &mut taint);
            }
        }
        Rvalue::Aggregate { fields, .. } => {
            for (_, operand) in fields {
                extend_operand(operand, body, state, &mut taint);
            }
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for element in elements {
                extend_operand(element, body, state, &mut taint);
            }
        }
        Rvalue::Repeat { value, .. } => extend_operand(value, body, state, &mut taint),
        // A length, a discriminant, a constant, a module path, or an arithmetic
        // result holds a value, never a reference.
        Rvalue::Len { .. }
        | Rvalue::Discriminant(_)
        | Rvalue::CallerLocation { .. }
        | Rvalue::ModulePath { .. }
        | Rvalue::TypeInfo { .. }
        | Rvalue::Intrinsic { .. }
        | Rvalue::Binary { .. }
        | Rvalue::Unary { .. } => {}
    }
    taint
}

/// Adds the positions a call's result may reach.
///
/// A callee whose summary is unknown, and a call the analysis cannot name (an
/// external function, a function pointer, a symbolic bound), keep every
/// argument: the callee may return any of them.
fn extend_call(
    target: CallTarget,
    args: &[Operand],
    body: &Body,
    table: &SourceTable,
    state: &Taint,
    taint: &mut FxHashSet<u32>,
) {
    let selected = target
        .try_instance()
        .map(|instance| table.of(instance.def))
        .unwrap_or(Sources::Unknown);
    match selected {
        Sources::Params(params) => {
            for position in params {
                if let Some(argument) = args.get(position as usize) {
                    extend_operand(argument, body, state, taint);
                }
            }
        }
        Sources::Unknown => {
            for argument in args {
                extend_operand(argument, body, state, taint);
            }
        }
    }
}

/// Adds the positions a read of `operand` may reach.
fn extend_operand(operand: &Operand, body: &Body, state: &Taint, taint: &mut FxHashSet<u32>) {
    if let Some(place) = operand.place() {
        extend_place(&place, body, state, taint);
    }
}

/// Adds the positions a read of `place` may reach.
///
/// A load through a reference names no location: the pointee could hold a
/// reference to any parameter's storage, so it carries every parameter.
fn extend_place(place: &Place, body: &Body, state: &Taint, taint: &mut FxHashSet<u32>) {
    if place.is_deref() {
        taint.extend(0..body.arg_count as u32);
        return;
    }
    if let Some(local) = place.local_id() {
        taint.extend(state.at(local).iter().copied());
    }
}
