//! Lint names and levels.
//!
//! A lint is a stable, named policy attached to a warning. The name is part of
//! the command-line and JSON interface; it is not a diagnostic code. The
//! compiler owns the list so the driver and `seal lint` validate against one
//! source of truth.

/// Lint that reports uses of deprecated declarations.
pub const DEPRECATED: &str = "deprecated";

/// Lint that reports an import that binds nothing used by its file.
pub const UNUSED_IMPORT: &str = "unused_import";

/// Lint that reports a capture the template never uses.
pub const UNUSED_MACRO_CAPTURE: &str = "unused_macro_capture";

/// Lint that reports a rule a previous rule always wins.
pub const UNREACHABLE_MACRO_RULE: &str = "unreachable_macro_rule";

/// Lint that reports a helper attribute no derive group ever claimed.
pub const UNUSED_HELPER: &str = "unused_helper";

/// Every individual lint the compiler can emit.
pub const KNOWN_LINTS: [&str; 5] = [
    DEPRECATED,
    UNUSED_IMPORT,
    UNUSED_MACRO_CAPTURE,
    UNREACHABLE_MACRO_RULE,
    UNUSED_HELPER,
];

/// Long-form documentation for one lint.
#[derive(Clone, Copy, Debug)]
pub struct LintDocs {
    name: &'static str,
    title: &'static str,
    explanation: &'static str,
}

impl LintDocs {
    /// Returns the stable lint name.
    #[inline]
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// Returns the one-line title.
    #[inline]
    pub const fn title(self) -> &'static str {
        self.title
    }

    /// Returns the long-form explanation.
    #[inline]
    pub const fn explanation(self) -> &'static str {
        self.explanation
    }
}

/// Documentation for every registered lint, in `KNOWN_LINTS` order.
pub const ALL_LINTS: &[LintDocs] = &[
    LintDocs {
        name: DEPRECATED,
        title: "use of a deprecated declaration",
        explanation: "\
A declaration marked `#[deprecated]` still compiles, but it announces that a
later version removes it. The warning names the replacement when the attribute
carries one.\n\nCall the replacement the attribute names, or silence the lint at the one use
site that cannot move yet with `#[allow(deprecated)]`.",
    },
    LintDocs {
        name: UNUSED_IMPORT,
        title: "unused import",
        explanation: "\
A `use` declaration binds names into the file, and a binding that nothing in
the file spells is dead weight: it slows name resolution and hides a missing
use elsewhere.\n\nRemove the import, or narrow it to the names the file uses.",
    },
    LintDocs {
        name: UNUSED_MACRO_CAPTURE,
        title: "macro capture is never used",
        explanation: "\
A rule's matcher binds a capture that its template never splices. The call
accepts the token and discards it, which is almost always a leftover from an
earlier template shape. A name that starts with `_` states the discard on
purpose and is exempt.\n\nSplice the capture in the template, or rename it to `_name` so the intent is
visible, or remove `$name:kind` from the matcher.",
    },
    LintDocs {
        name: UNREACHABLE_MACRO_RULE,
        title: "macro rule can never match",
        explanation: "\
Rules are tried in order and the first match wins. A rule whose matcher a
previous rule always accepts can never run, because every call that reaches it
was already accepted earlier: `($a:expr) => 1; ($b:expr) => 2;` makes the second
rule dead.\n\nRemove the rule, or reorder it before the rule that wins, or narrow the earlier
matcher so both rules accept different input.",
    },
    LintDocs {
        name: UNUSED_HELPER,
        title: "declared helper attribute is never claimed",
        explanation: "\
A derive declares the helper attributes it reads with `helper(...)`. When no
target in the package writes one of them, the declaration promises metadata that
nothing provides, and the derive silently takes its default path on every type.
\n\nWrite the helper on a target of a derive group that declares it, or remove it
from the declaration so the macro's surface matches what the package uses.",
    },
];

/// Renders the `seal explain` output for a lint name.
pub fn explain_lint(name: &str) -> Option<String> {
    let entry = ALL_LINTS.iter().find(|entry| entry.name == name)?;
    Some(format!(
        "{name}: {}\n\n{}\n",
        entry.title(),
        entry.explanation()
    ))
}

/// Command-level group that selects every warning.
///
/// The group is not a lint in the diagnostic context: `--deny warnings` keeps
/// its existing meaning and denies every warning the compiler emits.
pub const ALL_WARNINGS: &str = "warnings";

/// How a lint is treated when it fires.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub enum LintLevel {
    /// Drop the diagnostic.
    Allow,
    /// Emit a warning.
    #[default]
    Warn,
    /// Emit an error.
    Deny,
}

/// Maps a command-line lint name to its stable static spelling.
#[inline]
pub fn known_lint(name: &str) -> Option<&'static str> {
    KNOWN_LINTS.iter().copied().find(|lint| *lint == name)
}

#[cfg(test)]
mod explain {
    use super::{ALL_LINTS, KNOWN_LINTS, explain_lint};

    #[test]
    fn lints_have_entries() {
        for lint in ["unused_macro_capture", "unreachable_macro_rule"] {
            let text = explain_lint(lint).unwrap_or_else(|| panic!("{lint} has no entry"));
            assert!(text.starts_with(lint), "the entry names the lint: {text}");
            assert!(
                text.len() > 120,
                "{lint} needs a real explanation, got {text}"
            );
        }
        assert!(explain_lint("missing").is_none());
    }

    #[test]
    fn every_known_lint_has_docs() {
        let documented: Vec<&str> = ALL_LINTS.iter().map(|entry| entry.name()).collect();
        assert_eq!(
            documented,
            KNOWN_LINTS.to_vec(),
            "the documentation table follows the registry"
        );
        for entry in ALL_LINTS {
            assert!(
                entry.explanation().contains('`'),
                "{} has no example",
                entry.name()
            );
            assert!(
                entry.explanation().contains("\n\n"),
                "{} separates the cause from the fix",
                entry.name()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{KNOWN_LINTS, LintLevel, known_lint};

    #[test]
    fn only_registered_lints_resolve() {
        assert_eq!(known_lint("deprecated"), Some("deprecated"));
        assert_eq!(known_lint("unused_import"), Some("unused_import"));
        assert_eq!(known_lint("warnings"), None);
        assert_eq!(known_lint("missing"), None);
    }

    #[test]
    fn known_lints_are_unique() {
        for (index, lint) in KNOWN_LINTS.iter().enumerate() {
            assert!(!KNOWN_LINTS[..index].contains(lint));
        }
    }

    #[test]
    fn the_default_level_is_warn() {
        assert_eq!(LintLevel::default(), LintLevel::Warn);
    }
}
