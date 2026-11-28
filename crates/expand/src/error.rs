//! Typed expansion errors.
//!
//! Every failure the engine can produce is a value with a stable code, a span,
//! and the context a user needs to fix the definition or the call. The engine
//! never panics on tokens, spans, or counts derived from user input: an invalid
//! rule is diagnosed, and a call that cannot expand reports why.

use seal_ast::CaptureKind;
use seal_error_codes::{self as codes, ErrorCode};
use seal_span::Span;

use crate::limits::LimitKind;

/// One rule's progress when no rule matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleAttempt {
    /// The rule's index in the definition, zero-based.
    pub rule: usize,
    /// How many input tokens the rule consumed before failing.
    pub progress: usize,
    /// What the rule expected at that position.
    pub expected: String,
    /// A short explanation of the failure.
    pub reason: String,
    /// The span of the rule's matcher.
    pub span: Span,
}

/// Everything that can go wrong while defining or expanding a macro.
#[derive(Clone, Debug, PartialEq)]
pub enum ExpandError {
    /// A definition is structurally malformed (`E2200`).
    MalformedDefinition {
        /// Where the malformed piece is.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// A kind spelling is not part of the fixed set (`E2201`).
    UnknownKind {
        /// Where the kind is written.
        span: Span,
        /// The rejected spelling.
        name: String,
    },
    /// A capture has no boundary in its matcher (`E2202`).
    UnboundedCapture {
        /// The capture that cannot end.
        span: Span,
        /// Why the boundary is missing.
        message: String,
    },
    /// A repetition is malformed (`E2203`).
    BadRepetition {
        /// The repetition or its separator.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// One capture name is bound twice in a rule (`E2204`).
    DuplicateCapture {
        /// The second binding.
        span: Span,
        /// The capture name.
        name: String,
        /// The first binding.
        previous: Span,
    },
    /// A depth is invalid (`E2205`).
    Depth {
        /// The construct with the invalid depth.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// A template does not parse in its output grammar (`E2206`).
    TemplateParse {
        /// The start of the template.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// A hole is in a position its kind cannot fill (`E2207`).
    HolePosition {
        /// The hole.
        span: Span,
        /// The capture kind.
        kind: CaptureKind,
    },
    /// A template uses a capture the rule does not bind (`E2208`).
    UnknownCapture {
        /// The use in the template.
        span: Span,
        /// The unknown name.
        name: String,
    },
    /// An identifier template cannot produce a valid identifier (`E2209`).
    IdentTemplate {
        /// The template token.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// Two rules normalize to the same matcher (`E2210`).
    DuplicateRule {
        /// The later rule.
        span: Span,
        /// The earlier rule.
        previous: Span,
    },
    /// No rule matched the call (`E2222`).
    NoRule {
        /// The call site.
        span: Span,
        /// The rules that made the most progress, ordered.
        attempts: Vec<RuleAttempt>,
    },
    /// A `tt` splice produced tokens that do not parse (`E2223`).
    SpliceParse {
        /// The hole that supplied the tokens.
        span: Span,
        /// The parser's message.
        message: String,
    },
    /// A budget was exhausted (`E2224`, `E2225`, `E2226`).
    Budget {
        /// The call or definition that exhausted it.
        span: Span,
        /// Which limit was reached.
        kind: LimitKind,
        /// The chain of calls, outermost first.
        chain: Vec<String>,
    },
    /// Two captures drive one repetition with different lengths (`E2228`).
    RepetitionLength {
        /// The template repetition.
        span: Span,
        /// The first capture.
        left: String,
        /// Its count.
        left_count: usize,
        /// The second capture.
        right: String,
        /// Its count.
        right_count: usize,
    },
    /// A macro body cannot see an item at its definition site (`E2240`).
    Hygiene {
        /// The body path.
        span: Span,
        /// What could not be resolved.
        message: String,
    },
    /// `#` is used without a name (`E2241`).
    HashMisuse {
        /// The `#` token.
        span: Span,
        /// What is wrong.
        message: String,
    },
}

impl ExpandError {
    /// Returns the stable diagnostic code.
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::MalformedDefinition { .. } => codes::E2200,
            Self::UnknownKind { .. } => codes::E2201,
            Self::UnboundedCapture { .. } => codes::E2202,
            Self::BadRepetition { .. } => codes::E2203,
            Self::DuplicateCapture { .. } => codes::E2204,
            Self::Depth { .. } => codes::E2205,
            Self::TemplateParse { .. } => codes::E2206,
            Self::HolePosition { .. } => codes::E2207,
            Self::UnknownCapture { .. } => codes::E2208,
            Self::IdentTemplate { .. } => codes::E2209,
            Self::DuplicateRule { .. } => codes::E2210,
            Self::NoRule { .. } => codes::E2222,
            Self::SpliceParse { .. } => codes::E2223,
            Self::Budget { kind, .. } => match kind {
                LimitKind::ExpansionDepth => codes::E2224,
                LimitKind::Rounds => codes::E2226,
                _ => codes::E2225,
            },
            Self::RepetitionLength { .. } => codes::E2228,
            Self::Hygiene { .. } => codes::E2240,
            Self::HashMisuse { .. } => codes::E2241,
        }
    }

    /// Returns the primary span.
    pub fn span(&self) -> Span {
        match self {
            Self::MalformedDefinition { span, .. }
            | Self::UnknownKind { span, .. }
            | Self::UnboundedCapture { span, .. }
            | Self::BadRepetition { span, .. }
            | Self::DuplicateCapture { span, .. }
            | Self::Depth { span, .. }
            | Self::TemplateParse { span, .. }
            | Self::HolePosition { span, .. }
            | Self::UnknownCapture { span, .. }
            | Self::IdentTemplate { span, .. }
            | Self::DuplicateRule { span, .. }
            | Self::NoRule { span, .. }
            | Self::SpliceParse { span, .. }
            | Self::Budget { span, .. }
            | Self::RepetitionLength { span, .. }
            | Self::Hygiene { span, .. }
            | Self::HashMisuse { span, .. } => *span,
        }
    }

    /// Returns the message a diagnostic shows.
    pub fn message(&self) -> String {
        match self {
            Self::MalformedDefinition { message, .. }
            | Self::UnboundedCapture { message, .. }
            | Self::BadRepetition { message, .. }
            | Self::Depth { message, .. }
            | Self::TemplateParse { message, .. }
            | Self::IdentTemplate { message, .. }
            | Self::SpliceParse { message, .. }
            | Self::Hygiene { message, .. }
            | Self::HashMisuse { message, .. } => message.clone(),
            Self::UnknownKind { name, .. } => {
                format!("`{name}` is not a macro or capture kind")
            }
            Self::DuplicateCapture { name, .. } => {
                format!("the capture `{name}` is bound twice in one rule")
            }
            Self::HolePosition { kind, .. } => {
                format!("a `{}` hole cannot be used here", kind.as_str())
            }
            Self::UnknownCapture { name, .. } => {
                format!("the template uses `{name}`, which this rule does not capture")
            }
            Self::DuplicateRule { .. } => {
                "this rule has the same matcher as an earlier rule".to_owned()
            }
            Self::NoRule { .. } => "no rule of this macro matches the call".to_owned(),
            Self::Budget { kind, .. } => {
                format!("macro expansion exceeded the {} limit", kind.as_str())
            }
            Self::RepetitionLength {
                left,
                left_count,
                right,
                right_count,
                ..
            } => format!(
                "`{left}` repeats {left_count} times but `{right}` repeats {right_count} times"
            ),
        }
    }

    /// Returns the secondary span, when the error points at a second place.
    pub fn secondary(&self) -> Option<Span> {
        match self {
            Self::DuplicateCapture { previous, .. } | Self::DuplicateRule { previous, .. } => {
                Some(*previous)
            }
            _ => None,
        }
    }
}
