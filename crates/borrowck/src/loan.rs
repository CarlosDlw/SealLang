//! Loans: a borrow of a place for a region.

use std::cell::Cell;

use seal_mir::Place;
use seal_span::Span;
use seal_ty::RefKind;

use crate::holds::LoanSet;
use crate::id::LoanId;
use crate::origins::OriginSet;

/// How a loan came into existence.
///
/// The conflict rules do not depend on the cause, but the diagnostic does: a
/// `raw_view` or `owned_view` creates a checked loan over a place that the
/// pointer itself does not borrow, so naming the operation is what makes the
/// conflict understandable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoanCause {
    /// `&place` or `&mut place`.
    Borrow,
    /// `unsafe raw_view(pointer)`.
    RawView,
    /// `unsafe owned_view(owner, pointer)`.
    OwnedView,
    /// A slice view constructed from a slice pointer.
    SliceView,
    /// A string view constructed from a byte pointer.
    StrView,
    /// A view returned by `Deref` or `DerefMut`.
    Protocol,
}

impl LoanCause {
    /// Returns whether the cause is a view rather than a source borrow.
    pub(crate) const fn is_view(self) -> bool {
        !matches!(self, Self::Borrow)
    }

    /// Returns whether the view was created by `raw_view`.
    pub(crate) const fn is_raw_view(self) -> bool {
        matches!(self, Self::RawView)
    }

    /// Returns the indefinite article that agrees with `description`.
    pub(crate) const fn article(self) -> &'static str {
        match self {
            Self::OwnedView => "an",
            _ => "a",
        }
    }

    /// Returns the noun a diagnostic uses for the loan.
    pub(crate) const fn description(self) -> &'static str {
        match self {
            Self::Borrow => "borrow",
            Self::RawView => "raw view",
            Self::OwnedView => "owned view",
            Self::SliceView => "slice view",
            Self::StrView => "string view",
            Self::Protocol => "dereference borrow",
        }
    }
}

/// One `&place` or `&mut place` expression.
///
/// The kind selects the conflict rules in [`crate::check`]: a shared loan
/// conflicts with writes and moves of its place, while an exclusive loan
/// conflicts with every other loan and with reads.
#[derive(Clone, Debug)]
pub(crate) struct Loan {
    /// The borrowed place.
    pub(crate) place: Place,
    /// The operation that created the loan.
    pub(crate) cause: LoanCause,
    /// The source range of the borrow, used as a secondary label.
    pub(crate) span: Span,
    /// Whether the borrow is shared or exclusive.
    pub(crate) kind: RefKind,
    /// The storage the borrowed place may name, resolved when the loan is
    /// created.
    pub(crate) keys: OriginSet,
    /// The loans that authorized the borrowed place, when it was reached
    /// through a reference.
    ///
    /// A reborrow is derived from those loans, so using it does not conflict
    /// with them; using the parent loan conflicts with the reborrow.
    pub(crate) parents: Vec<LoanId>,
    /// The last program point where the loan is active, used to explain a
    /// conflict.
    pub(crate) last_use: Option<Span>,
    /// Whether a conflict at this loan's creation was already reported.
    ///
    /// Accessing storage through a rejected reference, or conflicting with it
    /// again, would only repeat the cause the user already saw. The checker
    /// records the rejection here and suppresses those derived diagnostics.
    pub(crate) reported: Cell<bool>,
}

/// Adds every loan that transitively authorized `ids`.
///
/// A reborrow records the loans that authorized it, and those in turn record
/// theirs, so excluding a reborrow from a conflict has to exclude the whole
/// chain behind it.
pub(crate) fn expand_parents(loans: &[Loan], ids: &mut LoanSet) {
    let mut stack: Vec<LoanId> = ids.iter().copied().collect();
    while let Some(id) = stack.pop() {
        for parent in &loans[id.index() as usize].parents {
            if ids.insert(*parent) {
                stack.push(*parent);
            }
        }
    }
}
