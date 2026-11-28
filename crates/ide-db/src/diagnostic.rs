use seal_vfs::TextRange;

/// The severity of a diagnostic, in editor vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// The program is invalid.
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

/// One diagnostic attached to a file, independent of the wire protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// How severe the problem is.
    pub severity: Severity,
    /// The stable compiler code, when the diagnostic has one.
    pub code: Option<String>,
    /// The primary message.
    pub message: String,
    /// The range the diagnostic points at.
    pub range: TextRange,
}
