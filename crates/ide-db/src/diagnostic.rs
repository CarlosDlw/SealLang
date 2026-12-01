use seal_vfs::{FileId, TextRange};

/// The severity of a diagnostic, in editor vocabulary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// The program is invalid.
    #[default]
    Error,
    /// The program is valid but suspicious.
    Warning,
    /// Context for the user.
    Information,
    /// A suggested action.
    Hint,
}

impl Severity {
    /// Returns the lowercase name used in logs and test snapshots.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Information => "information",
            Self::Hint => "hint",
        }
    }
}

/// A source location attached to a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RelatedDiagnostic {
    /// The file the label points into.
    pub file: FileId,
    /// The range the label covers in that file.
    pub range: TextRange,
    /// The label text.
    pub message: String,
}

/// How safe it is to apply a suggestion automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Applicability {
    /// The suggestion is guaranteed to preserve the program's meaning.
    MachineApplicable,
    /// The suggestion is likely correct but not guaranteed.
    MaybeIncorrect,
    /// The suggestion contains placeholders and needs editing.
    HasPlaceholders,
}

/// One file replacement in a suggestion.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SuggestionEdit {
    /// The file to edit.
    pub file: FileId,
    /// The range to replace.
    pub range: TextRange,
    /// The replacement text.
    pub text: String,
}

/// A source fix offered for a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Suggestion {
    /// The explanation shown to the user.
    pub message: String,
    /// How safe it is to apply automatically.
    pub applicability: Applicability,
    /// Replacements, grouped here so one fix may edit several files.
    pub edits: Vec<SuggestionEdit>,
}

/// A tag that changes how an editor renders a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticTag {
    /// The diagnostic points at a deprecated item.
    Deprecated,
    /// The diagnostic points at code that can be removed.
    Unnecessary,
}

/// The macro expansion a diagnostic was reported inside.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Expansion {
    /// The matched rule's zero-based index.
    pub rule: usize,
    /// The mark the expansion allocated.
    pub mark: u32,
    /// The parent expansion, when nested.
    pub parent: Option<u32>,
    /// The call that started the expansion.
    pub call_site: RelatedDiagnostic,
}

/// One diagnostic attached to a file, independent of the wire protocol.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Diagnostic {
    /// How severe the problem is.
    pub severity: Severity,
    /// The stable compiler code, when the diagnostic has one.
    pub code: Option<String>,
    /// The lint that owns the diagnostic, when it belongs to one.
    pub lint: Option<String>,
    /// The primary message.
    pub message: String,
    /// The primary label's text, which the compiler places at `range`.
    ///
    /// The message states the problem and the label carries its detail, such as
    /// the expected and found types of a mismatch. Both are kept, so a consumer
    /// that can show only one string decides how to join them.
    pub label: String,
    /// The range the diagnostic points at.
    pub range: TextRange,
    /// Every label other than the primary one, in compiler order.
    pub related: Vec<RelatedDiagnostic>,
    /// Additional notes, in compiler order.
    pub notes: Vec<String>,
    /// Suggested actions, in compiler order.
    pub helps: Vec<String>,
    /// Structured fixes; an editor may project these into quick fixes.
    pub suggestions: Vec<Suggestion>,
    /// Editor tags derived from the lint.
    pub tags: Vec<DiagnosticTag>,
    /// The expansion trace, when the diagnostic came from a macro.
    pub expansion: Option<Expansion>,
}
