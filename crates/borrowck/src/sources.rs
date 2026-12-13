//! Return sources: the parameters a body's result may borrow from.
//!
//! The may-hold analysis answers, for one body, which loans a value carries.
//! A caller needs the same answer one level up. When the declared result type
//! carries a reference that the signature does not spell -- a field of an
//! aggregate whose own region is elided -- the call site must know whether that
//! reference may point into an argument's storage. This module answers that
//! question from the callee's body: for every field of the returned value, the
//! parameter positions whose references may reach it.
//!
//! The analysis is the forward walk of [`crate::holds`] with parameter positions
//! in place of loans, and the same field paths: every parameter starts carrying
//! itself, a copy keeps what it copies, an aggregate records each field on its
//! own path, and a call takes the arguments its callee's summary names. A load
//! through a reference names no location, so it carries every parameter: the
//! pointee could hold a reference to anything the caller owns.
//!
//! Keeping the field paths is what makes `?` and `match` precise. A value that
//! came from a call carries its borrow only in the field that continues it, so
//! reading another field of the same value carries nothing.
//!
//! A source also names the path inside the parameter. Reading a parameter's
//! payload says which payload the reference comes from, so a caller keeps the
//! argument's own fields apart: a callee that returns `self.Ok` borrows from the
//! caller's `Ok` field and not from the `Err` field of the same value.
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
    Body, CallTarget, LocalId, Mir, Operand, Place, Projection, Rvalue, StatementKind,
    TerminatorKind,
};

/// One source of a borrow: the parameter position and the path inside it.
///
/// An empty path names the whole argument, which is the honest answer for a
/// load through a reference.
pub(crate) type Source = (u32, Vec<Projection>);

/// One field of a value and the parameter sources reachable through it.
///
/// An empty path names the whole value.
pub(crate) type Entries = Vec<(Vec<Projection>, Vec<Source>)>;

/// The parameter positions whose references may reach a body's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Sources {
    /// The fields that borrow, with their positions ascending. A result that
    /// borrows from no parameter keeps an empty list.
    Params(Entries),
    /// This program has no body for the function, so no summary answers.
    Unknown,
}

/// The return-source summary of every body in one program.
#[derive(Debug, Default)]
pub(crate) struct SourceTable(FxHashMap<DefId, Entries>);

impl SourceTable {
    /// Returns the fields of `def`'s result that borrow from a parameter.
    ///
    /// A function compiled in another unit has no body here, and a caller must
    /// then keep the union of every argument: the answer is
    /// [`Sources::Unknown`], never a guess.
    pub(crate) fn of(&self, def: DefId) -> Sources {
        match self.0.get(&def) {
            Some(entries) => Sources::Params(entries.clone()),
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
            let entries = summary(body, &table);
            let slot = table
                .0
                .get_mut(&body.owner)
                .expect("every body has a summary slot");
            if *slot != entries {
                *slot = entries;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    table
}

/// Returns the fields of one body's result that borrow from a parameter.
fn summary(body: &Body, table: &SourceTable) -> Entries {
    let exit = analyze_body(body, table);
    let mut entries: Entries = Vec::new();
    for (block_id, block) in body.blocks.iter_enumerated() {
        if !matches!(block.terminator.kind, TerminatorKind::Return) {
            continue;
        }
        let state = &exit[block_id.index() as usize];
        for (path, taint) in state.paths(Body::return_local()) {
            if taint.is_empty() {
                continue;
            }
            let mut sources: Vec<Source> = taint.iter().cloned().collect();
            sources.sort_unstable();
            match entries.iter_mut().find(|(existing, _)| *existing == *path) {
                Some((_, recorded)) => {
                    for source in sources {
                        if !recorded.contains(&source) {
                            recorded.push(source);
                        }
                    }
                    recorded.sort_unstable();
                }
                None => {
                    entries.push((path.clone(), sources));
                }
            }
        }
    }
    entries.retain(|(_, sources)| !sources.is_empty());
    entries
}

/// The parameter sources that may reach every path of every local.
#[derive(Clone, Default)]
struct Taint {
    locals: Vec<Vec<(Vec<Projection>, FxHashSet<Source>)>>,
}

impl Taint {
    fn empty(local_count: usize) -> Self {
        Self {
            locals: vec![Vec::new(); local_count],
        }
    }

    /// Seeds each argument local with its own position.
    fn seeded(body: &Body) -> Self {
        let mut state = Self::empty(body.locals.len());
        for index in 0..body.arg_count {
            let local = LocalId::from_usize(index + 1);
            state.locals[local.index() as usize].push((
                Vec::new(),
                FxHashSet::from_iter([(index as u32, Vec::new())]),
            ));
        }
        state
    }

    /// Unions `other` into this state, reporting whether anything grew.
    fn join(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (local, incoming) in other.locals.iter().enumerate() {
            for (path, positions) in incoming {
                let paths = &mut self.locals[local];
                match paths.iter_mut().find(|(existing, _)| existing == path) {
                    Some((_, recorded)) => {
                        for source in positions {
                            changed |= recorded.insert(source.clone());
                        }
                    }
                    None => {
                        paths.push((path.clone(), positions.clone()));
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// Returns the entries of one local, for a summary.
    fn paths(&self, local: LocalId) -> &[(Vec<Projection>, FxHashSet<Source>)] {
        &self.locals[local.index() as usize]
    }

    /// Returns the sources a read of `place` may reach.
    ///
    /// Paths overlap when one is a prefix of the other: reading a whole
    /// aggregate includes every field, and reading a field of a value written
    /// wholesale includes the whole. When the read reaches deeper than what the
    /// entry recorded, the extra steps extend the path inside the parameter, so
    /// reading a payload names that payload and not its siblings.
    fn at(&self, place: &Place) -> FxHashSet<Source> {
        let mut set = FxHashSet::default();
        let Some(local) = place.local_id() else {
            return set;
        };
        let access = crate::origins::union_normalized(&place.projections);
        for (path, sources) in self.paths(local) {
            let stored = crate::origins::union_normalized(path);
            if access.starts_with(stored) {
                let extra = &access[stored.len()..];
                for (position, from) in sources {
                    let mut full = from.clone();
                    full.extend_from_slice(extra);
                    set.insert((*position, full));
                }
            } else if stored.starts_with(access) {
                set.extend(sources.iter().cloned());
            }
        }
        set
    }

    /// Records `incoming` at `place`, dropping what the write replaces.
    fn assign(&mut self, place: &Place, incoming: Vec<(Vec<Projection>, FxHashSet<Source>)>) {
        let Some(local) = place.local_id() else {
            return;
        };
        let base = crate::origins::union_normalized(&place.projections).to_vec();
        let paths = &mut self.locals[local.index() as usize];
        paths.retain(|(path, _)| !path.starts_with(&base));
        for (path, positions) in incoming {
            if positions.is_empty() {
                continue;
            }
            let mut full = base.clone();
            full.extend(path);
            paths.push((full, positions));
        }
    }

    /// Drops what `place` carries and every recorded descendant.
    fn clear(&mut self, place: &Place) {
        let Some(local) = place.local_id() else {
            return;
        };
        let base = crate::origins::union_normalized(&place.projections);
        self.locals[local.index() as usize].retain(|(path, _)| !path.starts_with(base));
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
            state.clear(place);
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
    let incoming = rvalue_paths(rvalue, body, table, state);
    state.assign(place, incoming);
}

/// Returns the fields the value `rvalue` builds may carry.
fn rvalue_paths(
    rvalue: &Rvalue,
    body: &Body,
    table: &SourceTable,
    state: &Taint,
) -> Vec<(Vec<Projection>, FxHashSet<Source>)> {
    let mut entries: Vec<(Vec<Projection>, FxHashSet<Source>)> = Vec::new();
    let mut whole = FxHashSet::default();
    match rvalue {
        // A borrow of storage reached through a pointer names the pointee, and
        // the pointee belongs to whoever produced the pointer, not to every
        // parameter the frame holds.
        Rvalue::Ref { place, .. } | Rvalue::RawView { place, .. } => {
            whole = match first_deref(place) {
                Some(index) => state.at(&pointer_place(place, index)),
                None => extend_place(place, body, state),
            };
        }
        Rvalue::OwnedView { owner, .. } => whole = extend_place(owner, body, state),
        Rvalue::SliceRef { base, .. } | Rvalue::StrView { base, .. } => {
            whole = extend_place(base, body, state);
        }
        Rvalue::MakeTraitObject { source, .. }
        | Rvalue::MakeUnsized { source, .. }
        | Rvalue::CoerceUnsized { source, .. }
        | Rvalue::Cast {
            operand: source, ..
        }
        | Rvalue::Use(source) => whole = extend_operand(source, body, state),
        Rvalue::Call { target, args, .. } => {
            entries = call_paths(*target, args, table, state);
        }
        Rvalue::HostCall { args, .. } => {
            for argument in args {
                whole.extend(extend_operand(argument, body, state));
            }
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            whole.extend(extend_operand(callee, body, state));
            for argument in args {
                whole.extend(extend_operand(argument, body, state));
            }
        }
        Rvalue::DynamicCall { receiver, args, .. } => {
            whole.extend(extend_operand(receiver, body, state));
            for argument in args {
                whole.extend(extend_operand(argument, body, state));
            }
        }
        Rvalue::Aggregate { kind, fields } => {
            for (field, operand) in fields {
                let taint = extend_operand(operand, body, state);
                if !taint.is_empty() {
                    entries.push((
                        crate::origins::aggregate_field_projections(kind, *field),
                        taint,
                    ));
                }
            }
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for (index, element) in elements.iter().enumerate() {
                let taint = extend_operand(element, body, state);
                if !taint.is_empty() {
                    entries.push((vec![Projection::TupleField(index as u32)], taint));
                }
            }
        }
        Rvalue::Repeat { value, .. } => whole = extend_operand(value, body, state),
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
    if !whole.is_empty() {
        entries.push((Vec::new(), whole));
    }
    entries
}

/// Returns the fields a call's result may carry.
///
/// A callee whose summary is unknown, and a call the analysis cannot name (an
/// external function, a function pointer, a symbolic bound), keep every
/// argument: the callee may return any of them.
fn call_paths(
    target: CallTarget,
    args: &[Operand],
    table: &SourceTable,
    state: &Taint,
) -> Vec<(Vec<Projection>, FxHashSet<Source>)> {
    let selected = target
        .try_instance()
        .map(|instance| table.of(instance.def))
        .unwrap_or(Sources::Unknown);
    let mut entries: Vec<(Vec<Projection>, FxHashSet<Source>)> = Vec::new();
    match selected {
        Sources::Params(paths) => {
            for (path, sources) in paths {
                let mut taint = FxHashSet::default();
                for (position, from) in sources {
                    if let Some(argument) = args.get(position as usize)
                        && let Some(place) = argument.place()
                    {
                        taint.extend(state.at(&project_argument(&place, &from)));
                    }
                }
                if !taint.is_empty() {
                    entries.push((path, taint));
                }
            }
        }
        Sources::Unknown => {
            let mut taint = FxHashSet::default();
            for argument in args {
                if let Some(place) = argument.place() {
                    taint.extend(state.at(&place));
                }
            }
            if !taint.is_empty() {
                entries.push((Vec::new(), taint));
            }
        }
    }
    entries
}

/// Returns the place a summary names inside an argument.
fn project_argument(place: &Place, inside: &[Projection]) -> Place {
    if inside.is_empty() {
        return place.clone();
    }
    let mut projections = place.projections.clone();
    projections.extend_from_slice(inside);
    Place::with_root(place.root, projections)
}

/// Returns the index of the first dereference in `place`.
fn first_deref(place: &Place) -> Option<usize> {
    place
        .projections
        .iter()
        .position(|projection| matches!(projection, Projection::Deref | Projection::RawDeref))
}

/// Returns the place that holds the pointer `place` dereferences.
fn pointer_place(place: &Place, deref: usize) -> Place {
    let Some(local) = place.local_id() else {
        return place.clone();
    };
    Place::with_projections(local, place.projections[..deref].to_vec())
}

/// Returns the sources a read of `operand` may reach.
fn extend_operand(operand: &Operand, body: &Body, state: &Taint) -> FxHashSet<Source> {
    match operand.place() {
        Some(place) => extend_place(&place, body, state),
        None => FxHashSet::default(),
    }
}

/// Returns the sources a read of `place` may reach.
///
/// A load through a reference names no location: the pointee could hold a
/// reference to any parameter's storage, so it carries every parameter, and the
/// path inside the argument stays open.
fn extend_place(place: &Place, body: &Body, state: &Taint) -> FxHashSet<Source> {
    if place.is_deref() {
        return (0..body.arg_count as u32)
            .map(|position| (position, Vec::new()))
            .collect();
    }
    state.at(place)
}
