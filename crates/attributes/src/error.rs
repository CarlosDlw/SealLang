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
    /// A structured attribute argument is invalid.
    ///
    /// The span points at the offending argument, not at the whole attribute,
    /// so a declaration with several bad arguments gets one diagnostic per
    /// argument at the exact token that is wrong.
    Structured {
        /// The argument problem.
        detail: StructuredProblem,
        /// The offending argument's span.
        span: Span,
    },
}

impl ArgumentError {
    /// Returns the span of the offending argument, when the error has one.
    pub fn span(&self) -> Option<Span> {
        match self {
            ArgumentError::Structured { span, .. } => Some(*span),
            _ => None,
        }
    }
}

/// A problem in an argument of `@supermacro`, `@derive`, or `@host`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructuredProblem {
    /// An argument has the wrong shape.
    WrongShape {
        /// A short description of the accepted shape.
        expected: &'static str,
    },
    /// A positional argument was written where a named one is required.
    ExpectedNamedArgument,
    /// The argument name is not part of the attribute's grammar.
    UnknownArgument {
        /// The written name.
        name: Symbol,
    },
    /// The argument name is written twice.
    DuplicateArgument {
        /// The repeated name.
        name: Symbol,
    },
    /// A capability name is not in the table.
    UnknownCapability {
        /// The written name.
        name: Symbol,
    },
    /// A capability is declared twice.
    DuplicateCapability {
        /// The repeated name.
        name: Symbol,
    },
    /// A budget entry is zero.
    ZeroBudget {
        /// The entry name.
        key: &'static str,
    },
    /// A budget entry is above its ceiling.
    BudgetAboveCeiling {
        /// The entry name.
        key: &'static str,
        /// The largest accepted value.
        max: u64,
    },
    /// A budget entry is not a known key.
    UnknownBudgetKey {
        /// The written key.
        name: Symbol,
    },
    /// The invocation form is not `bang`, `attribute`, or `derive`.
    UnknownForm {
        /// The written name.
        name: Symbol,
    },
    /// `helper(...)` needs a form other than `bang`.
    HelperWithoutForm,
    /// A helper name is declared twice.
    DuplicateHelper {
        /// The repeated name.
        name: Symbol,
    },
    /// A helper name is a built-in attribute, which always wins.
    BuiltinHelper {
        /// The written name.
        name: Symbol,
    },
    /// A helper argument is neither a name nor `@name`.
    HelperShape,
    /// The API version is not a positive integer.
    InvalidApi,
    /// The API version does not fit the supported range.
    ApiOutOfRange {
        /// The written value.
        value: u128,
    },
    /// The host operation name is not `namespace.op`.
    HostName {
        /// The written value.
        value: Symbol,
    },
    /// `@derive` was written with no path.
    EmptyDerive,
    /// A derive argument is not a path.
    DerivePath,
    /// A signature kind is not in the table.
    UnknownSignatureKind {
        /// The written name.
        name: Symbol,
    },
    /// A signature parameter is declared twice.
    DuplicateSignatureParameter {
        /// The repeated name.
        name: Symbol,
    },
    /// The `signature` argument is not a signature list.
    SignatureShape,
    /// `signature(...)` was written for a form that has no call site.
    SignatureOnDerive,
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
