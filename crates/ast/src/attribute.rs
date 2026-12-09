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
    /// A nested call such as `capabilities(query, source)`.
    ///
    /// The grammar is generic: any plain name may take a parenthesized
    /// argument list, and the registry decides which names are meaningful.
    /// Keeping the arguments structured, rather than as a string that the
    /// consumer parses later, is what lets validation point at the argument
    /// that is wrong.
    Call(AttributeCall),
    /// A bare `@name` value such as the `@rename_all` in
    /// `helper(@rename_all, skip)`.
    ///
    /// This form names an item that the consuming attribute refers to, not a
    /// path in the type namespace, so it keeps its own node and span.
    Attribute(AttributeName),
    /// A call-site signature list, as written in
    /// `@supermacro(signature(message: format, args: expr*))`.
    ///
    /// The entries are not ordinary values: an entry pairs a parameter name
    /// with the kind of value the caller writes and, optionally, a cardinality
    /// marker. That shape is the only reason the attribute grammar needs a
    /// second value node; the meaning of a kind stays with the registry.
    Signature(AttributeSignature),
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

/// A nested call used as an attribute argument value.
///
/// The call's arguments use the same grammar as the attribute's own argument
/// list, so a named argument, a path, an `@name`, and a further call are all
/// accepted at any depth.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeCall {
    /// The plain name before `(`.
    pub name: Symbol,
    /// The span of the name.
    pub name_span: Span,
    /// The arguments in source order.
    pub args: Vec<AttributeArg>,
    /// The span from the name through the closing `)`.
    pub span: Span,
}

/// A bare `@name` used as an attribute argument value.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeName {
    /// The name after `@`.
    pub name: Symbol,
    /// The span of the name, without the `@`.
    pub name_span: Span,
    /// The span from `@` through the name.
    pub span: Span,
}

impl AttributeValue {
    /// Returns the nested call written as this value, if any.
    pub fn call(&self) -> Option<&AttributeCall> {
        match &self.kind {
            AttributeValueKind::Call(call) => Some(call),
            _ => None,
        }
    }

    /// Returns the `@name` written as this value, if any.
    pub fn attribute_name(&self) -> Option<&AttributeName> {
        match &self.kind {
            AttributeValueKind::Attribute(name) => Some(name),
            _ => None,
        }
    }

    /// Returns the path written as this value, if any.
    pub fn path(&self) -> Option<&AttributePath> {
        match &self.kind {
            AttributeValueKind::Path(path) => Some(path),
            _ => None,
        }
    }

    /// Returns the signature list written as this value, if any.
    pub fn signature(&self) -> Option<&AttributeSignature> {
        match &self.kind {
            AttributeValueKind::Signature(signature) => Some(signature),
            _ => None,
        }
    }
}

/// A call-site signature list used as an attribute argument value.
///
/// The list is parsed only where the grammar calls for it (`signature(...)`
/// inside `@supermacro`) because the cardinality markers are not attribute
/// values. Every entry keeps its own spans, so a malformed entry is reported
/// where it was written. The node keeps the syntax alone: the kind is a written
/// name, and which kinds exist is the registry's decision.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeSignature {
    /// The entries in source order.
    pub entries: Vec<AttributeSignatureEntry>,
    /// The span from the `signature` name through the closing `)`.
    pub span: Span,
}

/// One `name: kind` entry of a signature list.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeSignatureEntry {
    /// The parameter name written by the macro's author.
    pub name: Symbol,
    /// The span of the parameter name.
    pub name_span: Span,
    /// The kind name as written, resolved to its meaning by the registry.
    pub kind: Symbol,
    /// The span of the kind name.
    pub kind_span: Span,
    /// The cardinality marker written after the kind.
    pub marker: SignatureMarker,
    /// The span from the name through the marker.
    pub span: Span,
}

/// How many times one signature entry may be written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SignatureMarker {
    /// Exactly one.
    #[default]
    Required,
    /// Zero or more, separated by commas, written as `*`.
    Repetition,
    /// Zero or one, written as `?`.
    Optional,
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
