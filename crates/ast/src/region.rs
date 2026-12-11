//! Region names as written in a signature.
//!
//! The node records the spelling, the exact span, and the syntax context the
//! name was written with. Resolution belongs to HIR: a name may be a parameter of
//! the item, of an enclosing impl or trait, or `'static`.

use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};

/// A region written in the source, such as `'a`, `'_`, or `'static`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    /// The name exactly as written, without the leading `'`.
    pub name: Symbol,
    /// The span from the `'` through the last character of the name.
    pub span: Span,
    /// The syntax context the name was written in.
    ///
    /// A name a macro emitted carries the expansion's context, so a template's
    /// `'a` cannot capture a caller's `'a`, exactly as for a type parameter.
    pub ctx: SyntaxContextId,
}

impl Region {
    /// Creates a region written in the root context.
    pub const fn new(name: Symbol, span: Span) -> Self {
        Self {
            name,
            span,
            ctx: SyntaxContextId::ROOT,
        }
    }
}

/// One outlives predicate, written `'longer: 'shorter`.
///
/// The predicate promises that every loan of `'longer` is a loan of `'shorter`,
/// so a value that borrows for `'longer` may be used where `'shorter` is
/// promised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionOutlives {
    /// The region that must be the longer one.
    pub longer: Region,
    /// The region the longer one must satisfy.
    pub shorter: Region,
    /// The span from the longer region through the shorter one.
    pub span: Span,
}
