//! Typed attributes after registry validation.

use seal_ast::CfgExprId;
use seal_def::Deprecation;
use seal_span::Span;

/// A compiler-owned attribute with its arguments validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributeKind {
    /// The declaration is a test harness entry point.
    Test,
    /// The declaration is a benchmark harness entry point.
    Bench,
    /// The declaration is selected by a configuration condition.
    Cfg(CfgExprId),
    /// The declaration carries deprecation metadata.
    Deprecated(Deprecation),
    /// The declaration reports panics at its caller's source location.
    TrackCaller,
}

/// One validated attribute occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attribute {
    /// The typed attribute.
    pub kind: AttributeKind,
    /// The complete source range of the attribute.
    pub span: Span,
}
