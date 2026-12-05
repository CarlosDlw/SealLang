//! Diagnostics as the boundary stores them.
//!
//! A diagnostic has a variable number of parts — labels, notes, helps, an
//! optional suggestion — and a const value cannot carry a list. The kernel
//! therefore owns the parts in its own table and the macro holds a handle, the
//! same way it holds a stream or a span.
//!
//! The tags below are the boundary contract with
//! `std::supermacro::diagnostic`: the standard library maps its enums to these
//! numbers and the kernel maps them back, so neither side decodes the other's
//! representation. Adding a severity appends a tag; it never renumbers one.

use seal_span::Span;

/// The tag of [`Severity::Error`].
pub const SEVERITY_ERROR: u64 = 0;
/// The tag of [`Severity::Warning`].
pub const SEVERITY_WARNING: u64 = 1;
/// The tag of [`Severity::Note`].
pub const SEVERITY_NOTE: u64 = 2;
/// The tag of [`Severity::Help`].
pub const SEVERITY_HELP: u64 = 3;

/// The tag of [`Applicability::MachineApplicable`].
pub const APPLICABILITY_MACHINE: u64 = 0;
/// The tag of [`Applicability::MaybeIncorrect`].
pub const APPLICABILITY_MAYBE: u64 = 1;
/// The tag of [`Applicability::HasPlaceholders`].
pub const APPLICABILITY_PLACEHOLDERS: u64 = 2;

/// How serious a macro-authored diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The invocation is invalid.
    Error,
    /// The invocation is valid but suspicious.
    Warning,
    /// Context for another diagnostic.
    Note,
    /// An action the author may take.
    Help,
}

impl Severity {
    /// Returns the tag this severity occupies at the boundary.
    pub const fn tag(self) -> u64 {
        match self {
            Self::Error => SEVERITY_ERROR,
            Self::Warning => SEVERITY_WARNING,
            Self::Note => SEVERITY_NOTE,
            Self::Help => SEVERITY_HELP,
        }
    }

    /// Returns the severity with this tag, or `None` for a forged number.
    pub const fn from_tag(tag: u64) -> Option<Self> {
        Some(match tag {
            SEVERITY_ERROR => Self::Error,
            SEVERITY_WARNING => Self::Warning,
            SEVERITY_NOTE => Self::Note,
            SEVERITY_HELP => Self::Help,
            _ => return None,
        })
    }

    /// Returns the name the compiler prints for this severity.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
            Self::Help => "help",
        }
    }

    /// Returns whether a diagnostic at this severity stops the build.
    pub const fn is_error(self) -> bool {
        matches!(self, Self::Error)
    }
}

/// How safe it is to apply a suggestion automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applicability {
    /// The replacement is guaranteed to build.
    MachineApplicable,
    /// The replacement is likely correct.
    MaybeIncorrect,
    /// The replacement contains placeholders.
    HasPlaceholders,
}

impl Applicability {
    /// Returns the tag this applicability occupies at the boundary.
    pub const fn tag(self) -> u64 {
        match self {
            Self::MachineApplicable => APPLICABILITY_MACHINE,
            Self::MaybeIncorrect => APPLICABILITY_MAYBE,
            Self::HasPlaceholders => APPLICABILITY_PLACEHOLDERS,
        }
    }

    /// Returns the applicability with this tag, or `None` for a forged number.
    pub const fn from_tag(tag: u64) -> Option<Self> {
        Some(match tag {
            APPLICABILITY_MACHINE => Self::MachineApplicable,
            APPLICABILITY_MAYBE => Self::MaybeIncorrect,
            APPLICABILITY_PLACEHOLDERS => Self::HasPlaceholders,
            _ => return None,
        })
    }
}

/// One message attached to a span.
///
/// `span` is `None` when the macro named no span: the driver then points the
/// label at the invocation, which is the only location the macro was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    /// The annotated span, or `None` for the invocation.
    pub span: Option<Span>,
    /// The text printed beside the span.
    pub message: String,
    /// Whether this label marks the diagnostic's own location.
    pub primary: bool,
}

/// One replacement a diagnostic offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// The span the replacement covers.
    pub span: Option<Span>,
    /// The text that replaces it.
    pub replacement: String,
    /// How safe it is to apply automatically.
    pub applicability: Applicability,
}

/// Everything one diagnostic carries, in the order the macro built it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticState {
    /// How serious the finding is.
    pub severity: Severity,
    /// The diagnostic's own message.
    pub message: String,
    /// Every label, the primary one first when the macro named it first.
    pub labels: Vec<Label>,
    /// Additional context, printed after the labels.
    pub notes: Vec<String>,
    /// Actions the author may take.
    pub helps: Vec<String>,
    /// One replacement, when the macro offers one.
    pub suggestion: Option<Suggestion>,
}

impl DiagnosticState {
    /// Creates a diagnostic with its primary label.
    ///
    /// The constructor is the invariant: a diagnostic always has at least one
    /// label, so no diagnostic can reach the renderer without a location.
    pub fn new(severity: Severity, span: Option<Span>, message: String) -> Self {
        Self {
            severity,
            message,
            labels: vec![Label {
                span,
                message: String::new(),
                primary: true,
            }],
            notes: Vec::new(),
            helps: Vec::new(),
            suggestion: None,
        }
    }

    /// Adds a label.
    pub fn label(&mut self, span: Option<Span>, message: String, primary: bool) {
        self.labels.push(Label {
            span,
            message,
            primary,
        });
    }

    /// Returns the span of the first primary label, for deduplication.
    pub fn primary_span(&self) -> Option<Span> {
        self.labels
            .iter()
            .find(|label| label.primary)
            .and_then(|label| label.span)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        APPLICABILITY_MACHINE, APPLICABILITY_MAYBE, APPLICABILITY_PLACEHOLDERS, Applicability,
        SEVERITY_ERROR, SEVERITY_HELP, SEVERITY_NOTE, SEVERITY_WARNING, Severity,
    };

    #[test]
    fn severity_tags_are_stable() {
        // The numbers are the boundary contract with `supermacro::diagnostic`.
        let severities = [
            (Severity::Error, 0),
            (Severity::Warning, 1),
            (Severity::Note, 2),
            (Severity::Help, 3),
        ];
        for (severity, tag) in severities {
            assert_eq!(severity.tag(), tag);
            assert_eq!(Severity::from_tag(tag), Some(severity));
        }
        assert_eq!(
            [
                SEVERITY_ERROR,
                SEVERITY_WARNING,
                SEVERITY_NOTE,
                SEVERITY_HELP
            ],
            [0, 1, 2, 3]
        );
        assert_eq!(Severity::from_tag(4), None);
    }

    #[test]
    fn applicability_tags_are_stable() {
        let values = [
            (Applicability::MachineApplicable, 0),
            (Applicability::MaybeIncorrect, 1),
            (Applicability::HasPlaceholders, 2),
        ];
        for (applicability, tag) in values {
            assert_eq!(applicability.tag(), tag);
            assert_eq!(Applicability::from_tag(tag), Some(applicability));
        }
        assert_eq!(
            [
                APPLICABILITY_MACHINE,
                APPLICABILITY_MAYBE,
                APPLICABILITY_PLACEHOLDERS
            ],
            [0, 1, 2]
        );
        assert_eq!(Applicability::from_tag(3), None);
    }

    #[test]
    fn only_an_error_stops_the_build() {
        assert!(Severity::Error.is_error());
        for severity in [Severity::Warning, Severity::Note, Severity::Help] {
            assert!(!severity.is_error());
        }
    }
}
