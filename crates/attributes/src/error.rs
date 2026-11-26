//! Structured attribute errors, independent of the diagnostics context.

use seal_span::Span;
use seal_symbol::Symbol;

use crate::spec::{AttributeTarget, ValueKind};

/// Why an attribute argument list is invalid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgumentError {
    /// A word-only attribute was written with parentheses.
    UnexpectedArguments {
        /// The expected number of arguments.
        expected: usize,
        /// The number of arguments found.
        found: usize,
    },
    /// A named argument was written where only positional arguments are allowed.
    UnexpectedNamedArgument {
        /// The argument name.
        name: Symbol,
    },
    /// A positional argument was written where only named arguments are allowed.
    UnexpectedPositionalArgument,
    /// A named argument is not part of the attribute contract.
    UnknownNamedArgument {
        /// The argument name.
        name: Symbol,
    },
    /// A named argument is repeated.
    DuplicateNamedArgument {
        /// The argument name.
        name: Symbol,
    },
    /// A required named argument is missing.
    MissingNamedArgument {
        /// The argument key.
        name: &'static str,
    },
    /// A value does not have the declared kind.
    WrongValueKind {
        /// The accepted kind.
        expected: ValueKind,
        /// A short description of the value that was written.
        found: &'static str,
    },
    /// A syntactically valid value violates an attribute-specific rule.
    InvalidValue {
        /// The value problem.
        detail: ValueProblem,
    },
}

/// A semantic problem in a string-valued attribute argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueProblem {
    /// The value is an empty string.
    Empty {
        /// The argument name.
        name: &'static str,
    },
    /// The value is longer than the attribute permits.
    TooLong {
        /// The argument name.
        name: &'static str,
        /// The maximum accepted length in bytes.
        max: usize,
    },
    /// The value contains a control character.
    ControlCharacter {
        /// The argument name.
        name: &'static str,
    },
    /// The value is not a semantic version.
    InvalidVersion {
        /// The argument name.
        name: &'static str,
        /// The written value.
        value: Symbol,
    },
}

/// Why an attribute occurrence was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttributeError {
    /// The attribute name is not registered.
    Unknown {
        /// The written name.
        name: Symbol,
        /// The attribute span.
        span: Span,
    },
    /// The attribute is not valid on this declaration target.
    WrongTarget {
        /// The written name.
        name: Symbol,
        /// The declaration target.
        target: AttributeTarget,
        /// The targets the attribute accepts.
        allowed: &'static [AttributeTarget],
        /// The attribute span.
        span: Span,
    },
    /// The attribute is written twice.
    Duplicate {
        /// The attribute name.
        name: Symbol,
        /// The first occurrence.
        first: Span,
        /// The duplicate occurrence.
        second: Span,
    },
    /// The argument list does not match the attribute contract.
    InvalidArguments {
        /// The attribute name.
        name: Symbol,
        /// The attribute span.
        span: Span,
        /// The argument error.
        detail: ArgumentError,
    },
}
