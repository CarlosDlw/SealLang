//! Declaration attributes.
//!
//! An attribute is metadata written before a declaration, as in `@test` or
//! `@derive(Copy, Clone)`. The syntax is generic: this module records names,
//! argument shapes, and exact spans, while later phases decide which attributes
//! exist and what their arguments mean.

use seal_span::Span;
use seal_symbol::Symbol;

use crate::expr::Literal;
use crate::id::CfgExprId;

/// One attribute written in a declaration prefix.
#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    /// The attribute name, without the leading `@`.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The parenthesized argument list, or `None` when no parentheses were
    /// written.
    pub args: Option<AttributeArgs>,
    /// The span from `@` through the end of the attribute.
    pub span: Span,
}

/// A parenthesized attribute argument list.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeArgs {
    /// The arguments in source order, including named arguments.
    pub args: Vec<AttributeArg>,
    /// The span from `(` through `)`.
    pub span: Span,
}

/// One argument in an attribute argument list.
#[derive(Clone, Debug, PartialEq)]
pub enum AttributeArg {
    /// A value without a name.
    Positional(AttributeValue),
    /// A `name: value` argument.
    Named {
        /// The argument name.
        name: Symbol,
        /// The span of the argument name.
        name_span: Span,
        /// The argument value.
        value: AttributeValue,
    },
}

/// One attribute argument value.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeValue {
    /// What kind of value was written.
    pub kind: AttributeValueKind,
    /// The exact source range of the value.
    pub span: Span,
}

/// The value forms accepted by the attribute grammar.
#[derive(Clone, Debug, PartialEq)]
pub enum AttributeValueKind {
    /// A string, integer, or boolean literal.
    Literal(Literal),
    /// A path such as `Copy` or `core::cmp::Eq`.
    Path(AttributePath),
    /// A configuration condition parsed by the `cfg` grammar.
    Cfg(CfgExprId),
}

impl Attribute {
    /// Returns the configuration condition written as the first argument.
    ///
    /// Only `@cfg(...)` uses this form. The parser records the condition as a
    /// normal positional argument so validation and lowering share the regular
    /// attribute path.
    pub fn cfg_expression(&self) -> Option<CfgExprId> {
        let args = self.args.as_ref()?;
        let [AttributeArg::Positional(value)] = args.args.as_slice() else {
            return None;
        };
        match value.kind {
            AttributeValueKind::Cfg(expression) => Some(expression),
            _ => None,
        }
    }
}

/// A path used as an attribute argument value.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributePath {
    /// The path segments in source order.
    pub segments: Vec<AttributePathSegment>,
    /// The span from the first segment through the last.
    pub span: Span,
}

/// One segment of an attribute argument path.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributePathSegment {
    /// The segment name.
    pub name: Symbol,
    /// The span of the segment name.
    pub name_span: Span,
}
