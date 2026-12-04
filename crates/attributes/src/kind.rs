//! Typed attributes after registry validation.

use seal_ast::{AttributePath, CfgExprId};
use seal_def::Deprecation;
use seal_span::Span;
use seal_symbol::Symbol;

use crate::supermacro::SupermacroSpec;

/// A compiler-owned attribute with its arguments validated.
#[derive(Clone, Debug, PartialEq)]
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
    /// The declaration is a compile-time macro with this contract.
    Supermacro(SupermacroSpec),
    /// The declaration is a host operation with this stable operation name.
    Host(Symbol),
    /// The declaration may call host operations and is only callable from a
    /// macro body or another helper.
    MacroHelper,
    /// The declaration asks for these derives, in source order.
    Derive(Vec<AttributePath>),
}

/// One validated attribute occurrence.
#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    /// The typed attribute.
    pub kind: AttributeKind,
    /// The complete source range of the attribute.
    pub span: Span,
}
