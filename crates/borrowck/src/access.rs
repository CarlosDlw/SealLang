//! Reading the uses and definitions out of statements.

use seal_hash::FxHashSet;
use seal_mir::{Operand, Place, Rvalue, Statement, StatementKind, TerminatorKind};

/// A set of live storage paths.
///
/// A loan is live while a path that may carry it is live. Tracking places
/// instead of whole locals lets a borrow stored in one field end at that
/// field's last use, even when the aggregate is read later through a sibling.
pub(crate) type PlaceSet = FxHashSet<Place>;

/// Adds a place to a live set.
///
/// The dataflow fixpoint keeps every path that is live: removing an ancestor
/// when a descendant is added would make the transfer function non-monotone,
/// and a back edge could then make the set oscillate forever. Callers that
/// present the result compact it with [`minimize`] after convergence.
pub(crate) fn add_place(places: &mut PlaceSet, place: Place) {
    places.insert(place);
}

/// Drops every place covered by a shorter live path.
///
/// This is the compact view used after the fixpoint: a live ancestor reaches
/// the whole subtree, so the descendants add nothing. It must not run inside
/// the fixpoint, where removing entries would break monotonicity.
pub(crate) fn minimize(places: &mut PlaceSet) {
    let snapshot: Vec<Place> = places.iter().cloned().collect();
    places.retain(|place| {
        !snapshot
            .iter()
            .any(|other| other != place && is_prefix(other, place))
    });
}

/// Removes a place and every path below it from a live set.
pub(crate) fn kill_place(places: &mut PlaceSet, place: &Place) {
    places.retain(|live| !is_prefix(place, live));
}

/// Returns `true` when `prefix` names the same storage as `place` or one of
/// its ancestors.
fn is_prefix(prefix: &Place, place: &Place) -> bool {
    prefix.root == place.root && place.projections.starts_with(&prefix.projections)
}

/// Adds every place a statement reads.
///
/// Writing through a dereference also reads the reference, and borrowing a
/// place reads it: both need the base local to be initialized even though no
/// value is moved. Writing a field does not read the base local as a value.
pub(crate) fn statement_uses(statement: &Statement, uses: &mut PlaceSet) {
    match &statement.kind {
        StatementKind::Assign { place, rvalue } => {
            if place.is_deref() {
                add_place(uses, place.clone());
            }
            rvalue_uses(rvalue, uses);
        }
        // A drop reads the storage its destructor runs on, and a forget
        // consumes the storage without reading it; both need the base local to
        // be live at the statement even though no value is copied out of it.
        StatementKind::Drop { place, .. } | StatementKind::Forget { place } => {
            add_place(uses, place.clone());
        }
        StatementKind::DropInPlace { pointer, .. } => operand_uses(pointer, uses),
        StatementKind::DropRemaining { place, from } => {
            add_place(uses, place.clone());
            operand_uses(from, uses);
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

/// Adds the places a value expression reads.
pub(crate) fn rvalue_uses(rvalue: &Rvalue, uses: &mut PlaceSet) {
    match rvalue {
        Rvalue::Use(operand) | Rvalue::Cast { operand, .. } => operand_uses(operand, uses),
        Rvalue::Discriminant(place) => place_uses(place, uses),
        Rvalue::Ref { place, .. } => add_place(uses, place.clone()),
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

/// Adds the place an operand reads.
pub(crate) fn operand_uses(operand: &Operand, uses: &mut PlaceSet) {
    if let Some(place) = operand.place() {
        place_uses(&place, uses);
    }
}

/// Adds the place and every local used to compute an index projection.
fn place_uses(place: &Place, uses: &mut PlaceSet) {
    add_place(uses, place.clone());
    for projection in &place.projections {
        if let seal_mir::Projection::Index { local, .. } = projection {
            uses.insert(Place::local(*local));
        }
    }
}

/// Adds the places a terminator reads.
pub(crate) fn terminator_uses(kind: &TerminatorKind, uses: &mut PlaceSet) {
    match kind {
        TerminatorKind::SwitchInt { discriminant, .. } => operand_uses(discriminant, uses),
        TerminatorKind::PanicValue { message } => operand_uses(message, uses),
        TerminatorKind::IndexOutOfBounds { length } => operand_uses(length, uses),
        TerminatorKind::Exit { code } => operand_uses(code, uses),
        TerminatorKind::Return => {
            add_place(uses, Place::local(seal_mir::Body::return_local()));
        }
        TerminatorKind::Goto(_) | TerminatorKind::Panic { .. } | TerminatorKind::Unreachable => {}
    }
}
