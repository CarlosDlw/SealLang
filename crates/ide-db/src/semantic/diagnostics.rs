//! Header diagnostics, located in the file that reported them.
//!
//! Lowering emits module-graph, duplicate-name, import, re-export, and cfg
//! diagnostics. Unlike the header facts, these values carry spans, so they are
//! a separate query: a diagnostic belongs to one revision's text. A body edit
//! that leaves them unchanged still backdates the query, but a header fact never
//! depends on this position-bearing value.
//!
//! Every diagnostic is attached to a file of the package and a range inside
//! that file. A diagnostic without a location falls back to the package's
//! primary file at offset zero, which is deterministic and keeps the entry
//! addressable.

use std::collections::BTreeMap;

use seal_diagnostics::Diagnostic as CompilerDiagnostic;
use seal_vfs::FileId;

use super::facts::SpanFiles;
use crate::{Diagnostic, compiler};

/// One diagnostic and the file it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocatedDiagnostic {
    /// The file the diagnostic points into.
    pub file: FileId,
    /// The editor-neutral diagnostic.
    pub diagnostic: Diagnostic,
}

/// The header diagnostics of one package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderDiagnostics {
    entries: Vec<LocatedDiagnostic>,
    complete: bool,
}

impl HeaderDiagnostics {
    /// Creates an empty result, used when a package cannot be lowered.
    pub(crate) fn empty(complete: bool) -> Self {
        Self {
            entries: Vec::new(),
            complete,
        }
    }

    /// Wraps diagnostics already located in one file.
    pub(crate) fn from_entries(entries: Vec<LocatedDiagnostic>, complete: bool) -> Self {
        Self { entries, complete }
    }

    /// Returns whether every file the project names had an input.
    ///
    /// The database method returns `None` instead of a partial result when this
    /// is `false`.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Returns every diagnostic in file and range order.
    pub fn entries(&self) -> &[LocatedDiagnostic] {
        &self.entries
    }

    /// Returns the diagnostics located in `file`, in range order.
    pub fn for_file(&self, file: FileId) -> impl Iterator<Item = &Diagnostic> + '_ {
        self.entries
            .iter()
            .filter(move |entry| entry.file == file)
            .map(|entry| &entry.diagnostic)
    }

    /// Returns whether the package produced no header diagnostic.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Converts the compiler diagnostics and locates each one.
pub(crate) fn locate(
    diagnostics: Vec<CompilerDiagnostic>,
    files: &SpanFiles,
    lengths: &BTreeMap<FileId, u32>,
) -> Vec<LocatedDiagnostic> {
    let mut entries: Vec<LocatedDiagnostic> = Vec::with_capacity(diagnostics.len());
    for diagnostic in &diagnostics {
        // A diagnostic without labels belongs to the package's primary file.
        // A labeled diagnostic whose file is not in the span map cannot be
        // placed in any editor file: dropping it is safer than clamping its
        // offsets onto the primary file and marking unrelated code.
        let file = match compiler::primary_span(diagnostic) {
            Some(span) => match files.try_get(span.file()) {
                Some(file) => file,
                None => continue,
            },
            None => files.primary(),
        };
        let text_len = lengths.get(&file).copied().unwrap_or(0);
        entries.push(LocatedDiagnostic {
            file,
            diagnostic: compiler::convert(diagnostic, text_len, |span| {
                let file = files.try_get(span)?;
                Some((file, lengths.get(&file).copied().unwrap_or(0)))
            }),
        });
    }
    entries.sort_by(|left, right| {
        left.file
            .cmp(&right.file)
            .then_with(|| {
                left.diagnostic
                    .range
                    .start
                    .cmp(&right.diagnostic.range.start)
            })
            .then_with(|| left.diagnostic.range.end.cmp(&right.diagnostic.range.end))
            .then_with(|| left.diagnostic.cmp(&right.diagnostic))
    });
    entries
}
