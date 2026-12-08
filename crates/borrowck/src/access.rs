//! Reading the uses and definitions out of statements.

use seal_hash::FxHashSet;
use seal_mir::{Body, LocalId, Operand, Rvalue, Statement, StatementKind, TerminatorKind};

/// A set of locals.
pub(crate) type LocalSet = FxHashSet<LocalId>;

/// Adds every local a statement reads.
///
/// Writing through a dereference also reads the reference, and borrowing a
/// place reads it: both need the base local to be initialized even though no
/// value is moved. Writing a field does not read the base local as a value.
pub(crate) fn statement_uses(statement: &Statement, uses: &mut LocalSet) {
    match &statement.kind {
        StatementKind::Assign { place, rvalue } => {
            if place.is_deref()
                && let Some(local) = place.local_id()
            {
                uses.insert(local);
            }
            rvalue_uses(rvalue, uses);
        }
        // A drop reads the storage its destructor runs on, and a forget
        // consumes the storage without reading it; both need the base local to
        // be live at the statement even though no value is copied out of it.
        StatementKind::Drop { place, .. } | StatementKind::Forget { place } => {
            if let Some(local) = place.local_id() {
                uses.insert(local);
            }
        }
        StatementKind::DropInPlace { pointer, .. } => operand_uses(pointer, uses),
        StatementKind::DropRemaining { place, from } => {
            if let Some(local) = place.local_id() {
                uses.insert(local);
            }
            operand_uses(from, uses);
        }
    }
}

/// Returns the local a statement assigns, when it defines the whole local.
///
/// A field write leaves the other fields and the local itself live, so it is
/// not a definition for liveness.
pub(crate) fn statement_def(statement: &Statement) -> Option<LocalId> {
    let StatementKind::Assign { place, .. } = &statement.kind else {
        return None;
    };
    if place.is_deref() || !place.is_whole() {
        return None;
    }
    place.local_id()
}

/// Adds the locals a value expression reads.
pub(crate) fn rvalue_uses(rvalue: &Rvalue, uses: &mut LocalSet) {
    match rvalue {
        Rvalue::Use(operand) | Rvalue::Cast { operand, .. } => operand_uses(operand, uses),
        Rvalue::Discriminant(place) => place_uses(place, uses),
        Rvalue::Ref { place, .. } => {
            if let Some(local) = place.local_id() {
                uses.insert(local);
            }
        }
        Rvalue::OwnedView { owner, source, .. } => {
            place_uses(owner, uses);
            operand_uses(source, uses);
        }
        Rvalue::RawView { source, place, .. } => {
            place_uses(place, uses);
            operand_uses(source, uses);
        }
        Rvalue::MakeTraitObject { source, .. }
        | Rvalue::MakeUnsized { source, .. }
        | Rvalue::CoerceUnsized { source, .. } => operand_uses(source, uses),
        Rvalue::DynamicCall { receiver, args, .. } => {
            operand_uses(receiver, uses);
            for arg in args {
                operand_uses(arg, uses);
            }
        }
        Rvalue::SliceRef {
            base, start, end, ..
        }
        | Rvalue::StrView {
            base, start, end, ..
        } => {
            place_uses(base, uses);
            for operand in start.iter().chain(end.iter()) {
                operand_uses(operand, uses);
            }
        }
        Rvalue::Len { slice } => operand_uses(slice, uses),
        Rvalue::CallerLocation { .. } | Rvalue::ModulePath { .. } => {}
        Rvalue::TypeInfo { arg, .. } => {
            if let Some(arg) = arg {
                operand_uses(arg, uses);
            }
        }
        Rvalue::Binary { lhs, rhs, .. } => {
            operand_uses(lhs, uses);
            operand_uses(rhs, uses);
        }
        Rvalue::Unary { operand, .. } => operand_uses(operand, uses),
        Rvalue::Call { args, .. } | Rvalue::HostCall { args, .. } => {
            for arg in args {
                operand_uses(arg, uses);
            }
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            operand_uses(callee, uses);
            for arg in args {
                operand_uses(arg, uses);
            }
        }
        Rvalue::Intrinsic { receiver, args, .. } => {
            match receiver {
                seal_mir::IntrinsicReceiver::Place(place) => place_uses(place, uses),
                seal_mir::IntrinsicReceiver::Value(operand) => operand_uses(operand, uses),
            }
            for arg in args {
                operand_uses(arg, uses);
            }
        }
        Rvalue::Aggregate { fields, .. } => {
            for (_, operand) in fields {
                operand_uses(operand, uses);
            }
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for element in elements {
                operand_uses(element, uses);
            }
        }
        Rvalue::Repeat { value, .. } => operand_uses(value, uses),
    }
}

/// Adds the local an operand reads.
pub(crate) fn operand_uses(operand: &Operand, uses: &mut LocalSet) {
    if let Some(place) = operand.place() {
        place_uses(&place, uses);
    }
}

/// Adds the root local and every local used to compute an index projection.
fn place_uses(place: &seal_mir::Place, uses: &mut LocalSet) {
    if let Some(local) = place.local_id() {
        uses.insert(local);
    }
    for projection in &place.projections {
        if let seal_mir::Projection::Index { local, .. } = projection {
            uses.insert(*local);
        }
    }
}

/// Adds the locals a terminator reads.
pub(crate) fn terminator_uses(kind: &TerminatorKind, uses: &mut LocalSet) {
    match kind {
        TerminatorKind::SwitchInt { discriminant, .. } => operand_uses(discriminant, uses),
        TerminatorKind::PanicValue { message } => operand_uses(message, uses),
        TerminatorKind::Exit { code } => operand_uses(code, uses),
        TerminatorKind::Return => {
            uses.insert(Body::return_local());
        }
        TerminatorKind::Goto(_) | TerminatorKind::Panic { .. } | TerminatorKind::Unreachable => {}
    }
}
