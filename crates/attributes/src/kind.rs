//! Typed attributes after registry validation.

use seal_span::Span;

/// A compiler-owned attribute with its arguments validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributeKind {
    /// The declaration is a test harness entry point.
    Test,
}

/// One validated attribute occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attribute {
    /// The typed attribute.
    pub kind: AttributeKind,
    /// The complete source range of the attribute.
    pub span: Span,
}
