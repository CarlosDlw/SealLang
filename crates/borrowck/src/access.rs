//! Reading the uses and definitions out of statements.

use seal_mir::{Operand, Place, Rvalue, Statement, StatementKind, TerminatorKind};

/// Calls `visit` for every place a statement reads.
///
/// Writing through a dereference also reads the reference, and borrowing a
/// place reads it: both need the base local to be initialized even though no
/// value is moved. Writing a field does not read the base local as a value.
pub(crate) fn statement_uses(statement: &Statement, visit: &mut dyn FnMut(&Place)) {
    match &statement.kind {
        StatementKind::Assign { place, rvalue } => {
            if place.is_deref() {
                visit(place);
            }
            rvalue_uses(rvalue, visit);
        }
        // A drop reads the storage its destructor runs on, and a forget
        // consumes the storage without reading it; both need the base local to
        // be live at the statement even though no value is copied out of it.
        StatementKind::Drop { place, .. } | StatementKind::Forget { place } => visit(place),
        StatementKind::DropInPlace { pointer, .. } => operand_uses(pointer, visit),
        StatementKind::DropRemaining { place, from } => {
            visit(place);
            operand_uses(from, visit);
        }
    }
}

/// Returns the place a statement assigns, when the assignment can end a live
/// path.
///
/// Assigning a whole local or one field overwrites exactly that storage. A
/// write through a dereference targets storage outside the frame, so it is not
/// a definition for frame liveness.
pub(crate) fn statement_def(statement: &Statement) -> Option<Place> {
    let StatementKind::Assign { place, .. } = &statement.kind else {
        return None;
    };
    (!place.is_deref()).then(|| place.clone())
}

/// Calls `visit` for the places a value expression reads.
pub(crate) fn rvalue_uses(rvalue: &Rvalue, visit: &mut dyn FnMut(&Place)) {
    match rvalue {
        Rvalue::Use(operand) | Rvalue::Cast { operand, .. } => operand_uses(operand, visit),
        Rvalue::Discriminant(place) => place_uses(place, visit),
        Rvalue::Ref { place, .. } => visit(place),
        Rvalue::OwnedView { owner, source, .. } => {
            place_uses(owner, visit);
            operand_uses(source, visit);
        }
        Rvalue::RawView { source, place, .. } => {
            place_uses(place, visit);
            operand_uses(source, visit);
        }
        Rvalue::MakeTraitObject { source, .. }
        | Rvalue::MakeUnsized { source, .. }
        | Rvalue::CoerceUnsized { source, .. } => operand_uses(source, visit),
        Rvalue::DynamicCall { receiver, args, .. } => {
            operand_uses(receiver, visit);
            for arg in args {
                operand_uses(arg, visit);
            }
        }
        Rvalue::SliceRef {
            base, start, end, ..
        }
        | Rvalue::StrView {
            base, start, end, ..
        } => {
            place_uses(base, visit);
            for operand in start.iter().chain(end.iter()) {
                operand_uses(operand, visit);
            }
        }
        Rvalue::Len { slice } => operand_uses(slice, visit),
        Rvalue::CallerLocation { .. } | Rvalue::ModulePath { .. } => {}
        Rvalue::TypeInfo { arg, .. } => {
            if let Some(arg) = arg {
                operand_uses(arg, visit);
            }
        }
        Rvalue::Binary { lhs, rhs, .. } => {
            operand_uses(lhs, visit);
            operand_uses(rhs, visit);
        }
        Rvalue::Unary { operand, .. } => operand_uses(operand, visit),
        Rvalue::Call { args, .. } | Rvalue::HostCall { args, .. } => {
            for arg in args {
                operand_uses(arg, visit);
            }
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            operand_uses(callee, visit);
            for arg in args {
                operand_uses(arg, visit);
            }
        }
        Rvalue::Intrinsic { receiver, args, .. } => {
            match receiver {
                seal_mir::IntrinsicReceiver::Place(place) => place_uses(place, visit),
                seal_mir::IntrinsicReceiver::Value(operand) => operand_uses(operand, visit),
            }
            for arg in args {
                operand_uses(arg, visit);
            }
        }
        Rvalue::Aggregate { fields, .. } => {
            for (_, operand) in fields {
                operand_uses(operand, visit);
            }
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for element in elements {
                operand_uses(element, visit);
            }
        }
        Rvalue::Repeat { value, .. } => operand_uses(value, visit),
    }
}

/// Calls `visit` for the place an operand reads.
pub(crate) fn operand_uses(operand: &Operand, visit: &mut dyn FnMut(&Place)) {
    if let Some(place) = operand.place() {
        place_uses(&place, visit);
    }
}

/// Calls `visit` for the place and every local used to compute an index
/// projection.
fn place_uses(place: &Place, visit: &mut dyn FnMut(&Place)) {
    visit(place);
    for projection in &place.projections {
        if let seal_mir::Projection::Index { local, .. } = projection {
            visit(&Place::local(*local));
        }
    }
}

/// Calls `visit` for the places a terminator reads.
pub(crate) fn terminator_uses(kind: &TerminatorKind, visit: &mut dyn FnMut(&Place)) {
    match kind {
        TerminatorKind::SwitchInt { discriminant, .. } => operand_uses(discriminant, visit),
        TerminatorKind::PanicValue { message } => operand_uses(message, visit),
        TerminatorKind::IndexOutOfBounds { length } => operand_uses(length, visit),
        TerminatorKind::Exit { code } => operand_uses(code, visit),
        TerminatorKind::Return => {
            visit(&Place::local(seal_mir::Body::return_local()));
        }
        TerminatorKind::Goto(_) | TerminatorKind::Panic { .. } | TerminatorKind::Unreachable => {}
    }
}
