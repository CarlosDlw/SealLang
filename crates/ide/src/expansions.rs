//! The expansions a file's macro calls produced, as the editor offers them.
//!
//! A generated document has no path, so an editor cannot open it and cannot ask
//! for a position inside it. What the editor can do is act on the call that
//! produced the document: the call is written in a real file, at a real
//! position, and it is the thing the author edits. This module turns the
//! expansion table into those call sites, so a surface can offer, for each
//! call, the document the call produced and the text the macro printed.

use std::sync::Arc;

use seal_ide_db::ExpansionFile;
use seal_vfs::{FileId, PositionEncoding, TextRange, Vfs};

/// One expansion produced by a call in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionTarget {
    /// The generated document the expansion was printed into.
    pub file: FileId,
    /// The displayed name of the document.
    pub name: String,
    /// The text of the document: the printed expansion.
    pub text: Arc<str>,
    /// The range of the call that produced it, in the file that holds the call.
    pub call_site: TextRange,
}

/// Formats a position in a real file as `path:line:column`.
///
/// The line and the column are one-based, as an editor shows them, and the
/// column counts bytes, so a reader can open the file at the position the note
/// names. A generated file has no path and answers `None`.
pub(crate) fn site_text(vfs: &Vfs, file: FileId, range: TextRange) -> Option<String> {
    let path = vfs.path(file)?;
    let index = vfs.line_index(file)?;
    let (line, column) = index.position(range.start, PositionEncoding::Utf8);
    Some(format!("{}:{}:{}", path.as_str(), line + 1, column + 1))
}

/// Returns the displayed name of an expansion document.
///
/// The compiler names a generated file after the position that produced it in
/// its own file space, which names no file the editor can open. The editor name
/// is built from the call the author can see instead:
/// `<expansion of src/main.sl:25:1>`. A call that is itself generated keeps the
/// compiler's name, because it names no real position either.
pub(crate) fn name(vfs: &Vfs, expansion: &ExpansionFile) -> String {
    let Some(call) = expansion.call_site else {
        return expansion.name.clone();
    };
    match site_text(vfs, call.file, call.range) {
        Some(site) => format!("<expansion of {site}>"),
        None => expansion.name.clone(),
    }
}

/// One call on the way from a real file to a generated document.
///
/// A document produced by a macro that a macro produced is reached through two
/// calls, so an address is a list of steps and not one position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpansionStep {
    /// The byte offset of the call in the document that holds it.
    pub offset: u32,
    /// Which expansion of that call to follow.
    pub index: u32,
}

/// The calls that produced one generated document, outermost first.
///
/// The first step is a call in `caller`, which is a real file; every later step
/// is a call in the document the previous step produced. A surface that has to
/// name the document to a client uses this as its address, because the caller
/// and the offsets are the only parts of the document a client can resolve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionPath {
    /// The real file that holds the outermost call.
    pub caller: FileId,
    /// The calls to follow, outermost first. Never empty.
    pub steps: Vec<ExpansionStep>,
}

/// Returns the calls that produced `file`, outermost first.
///
/// A real file has no path and answers `None`. The walk is bounded by the
/// nesting depth, so a cyclic provenance table cannot loop forever.
pub(crate) fn path_of(expansions: &[ExpansionFile], file: FileId) -> Option<ExpansionPath> {
    const MAX_DEPTH: usize = 64;
    let mut steps = Vec::new();
    let mut current = file;
    for _ in 0..MAX_DEPTH {
        let expansion = expansions.iter().find(|entry| entry.file == current)?;
        let call = expansion.call_site?;
        let index = expansions
            .iter()
            .filter(|entry| {
                entry
                    .call_site
                    .is_some_and(|site| site.file == call.file && site.range == call.range)
            })
            .position(|entry| entry.file == current)?;
        steps.push(ExpansionStep {
            offset: call.range.start,
            index: u32::try_from(index).ok()?,
        });
        if !call.file.is_synthetic() {
            steps.reverse();
            return Some(ExpansionPath {
                caller: call.file,
                steps,
            });
        }
        current = call.file;
    }
    None
}

/// Returns the expansions whose call lies directly in `file`, in the order the
/// lowering produced them.
///
/// A call written inside a generated document does not answer here: its call
/// site lies in that document, not in `file`, so only the outermost calls of
/// the code the author wrote are offered.
pub(crate) fn targets(
    expansions: &[ExpansionFile],
    vfs: &Vfs,
    file: FileId,
) -> Vec<ExpansionTarget> {
    let mut targets = Vec::new();
    for expansion in expansions {
        let Some(call) = expansion.call_site else {
            continue;
        };
        if call.file != file {
            continue;
        }
        targets.push(ExpansionTarget {
            file: expansion.file,
            name: name(vfs, expansion),
            text: Arc::clone(&expansion.text),
            call_site: call.range,
        });
    }
    targets
}

/// Returns the expansion at `offset` in `file`, when it is the `index`th
/// expansion of that call.
///
/// A call site covers both ends: a caret just after the invocation still names
/// the invocation. `index` orders the expansions of one call as the lowering
/// produced them, which is how a surface that offers every expansion of one
/// call tells them apart.
pub(crate) fn at(
    expansions: &[ExpansionFile],
    vfs: &Vfs,
    file: FileId,
    offset: u32,
    index: usize,
) -> Option<ExpansionTarget> {
    targets(expansions, vfs, file)
        .into_iter()
        .filter(|target| target.call_site.start <= offset && offset <= target.call_site.end)
        .nth(index)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_ide_db::{ExpansionFile, GeneratedFrom, ModulePath};
    use seal_span::{FileName, SourceMap};
    use seal_vfs::{Change, ChangeBatch, FileId, TextRange, VfsPath};

    use super::{ExpansionStep, at, path_of, targets};

    /// The caller file: line 1 holds the first call, line 2 the second.
    const SOURCE: &str = "@first\n@second\n";

    fn caller(text: &str) -> (Arc<seal_vfs::Vfs>, FileId) {
        let vfs = seal_vfs::Vfs::new();
        let path = VfsPath::parse("/ws/lib.sl").expect("the path parses");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(text),
            version: 1,
        });
        let change = vfs.apply(&batch);
        let file = change.vfs.file_id(&path).expect("the file is registered");
        (change.vfs, file)
    }

    /// Returns a span-space file id, which these tests never look up.
    fn span_file() -> seal_span::FileId {
        SourceMap::new()
            .add_file(FileName::virtual_name("test"), String::new())
            .expect("the file is registered")
    }

    /// Builds one expansion: the document it printed, the call that produced
    /// it, and its text.
    fn expansion(
        document: FileId,
        caller: FileId,
        call: TextRange,
        name: &str,
        text: &str,
    ) -> ExpansionFile {
        ExpansionFile {
            file: document,
            span_file: span_file(),
            package: 0,
            module: ModulePath::root(),
            name: name.to_owned(),
            text: Arc::from(text),
            call_site: Some(GeneratedFrom {
                file: caller,
                range: call,
            }),
            template: None,
            tokens: Vec::new(),
        }
    }

    #[test]
    fn only_the_calls_of_the_named_file_are_offered() {
        let (vfs, caller) = caller(SOURCE);
        let expansions = [
            expansion(
                FileId::synthetic(0),
                caller,
                TextRange::new(0, 6),
                "first",
                "one",
            ),
            expansion(
                FileId::synthetic(1),
                FileId::synthetic(9),
                TextRange::new(30, 40),
                "other",
                "two",
            ),
        ];
        let found = targets(&expansions, &vfs, caller);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text.as_ref(), "one");
        assert_eq!(found[0].call_site, TextRange::new(0, 6));
        assert_eq!(
            found[0].name, "<expansion of /ws/lib.sl:1:1>",
            "the name is the call site the editor can open"
        );
    }

    #[test]
    fn a_position_outside_every_call_answers_none() {
        let (vfs, caller) = caller(SOURCE);
        let expansions = [expansion(
            FileId::synthetic(0),
            caller,
            TextRange::new(8, 15),
            "only",
            "text",
        )];
        assert!(at(&expansions, &vfs, caller, 0, 0).is_none());
        assert!(at(&expansions, &vfs, caller, 100, 0).is_none());
    }

    #[test]
    fn a_caret_on_either_end_names_the_call() {
        let (vfs, caller) = caller(SOURCE);
        let expansions = [expansion(
            FileId::synthetic(0),
            caller,
            TextRange::new(8, 15),
            "only",
            "text",
        )];
        for offset in [8, 11, 15] {
            assert!(
                at(&expansions, &vfs, caller, offset, 0).is_some(),
                "offset {offset} is inside the call"
            );
        }
    }

    #[test]
    fn the_index_selects_between_the_expansions_of_one_call() {
        let (vfs, caller) = caller(SOURCE);
        let expansions = [
            expansion(
                FileId::synthetic(0),
                caller,
                TextRange::new(0, 6),
                "first",
                "one",
            ),
            expansion(
                FileId::synthetic(1),
                caller,
                TextRange::new(0, 6),
                "second",
                "two",
            ),
        ];
        assert_eq!(
            at(&expansions, &vfs, caller, 2, 0)
                .expect("first")
                .text
                .as_ref(),
            "one"
        );
        assert_eq!(
            at(&expansions, &vfs, caller, 2, 1)
                .expect("second")
                .text
                .as_ref(),
            "two"
        );
        assert!(at(&expansions, &vfs, caller, 2, 2).is_none());
    }

    #[test]
    fn the_path_of_a_document_is_the_call_that_produced_it() {
        let (_vfs, caller) = caller(SOURCE);
        let expansions = [expansion(
            FileId::synthetic(0),
            caller,
            TextRange::new(8, 15),
            "only",
            "text",
        )];
        let path = path_of(&expansions, FileId::synthetic(0)).expect("the document has a path");
        assert_eq!(path.caller, caller);
        assert_eq!(
            path.steps,
            vec![ExpansionStep {
                offset: 8,
                index: 0
            }]
        );
        assert!(
            path_of(&expansions, caller).is_none(),
            "a real file has no path"
        );
        assert!(
            path_of(&expansions, FileId::synthetic(99)).is_none(),
            "a document this revision does not have has no path"
        );
    }

    #[test]
    fn a_nested_document_names_every_call_outermost_first() {
        let (_vfs, caller) = caller(SOURCE);
        // The outer call is at 0..6 in the real file and produced the document
        // whose id is synthetic(0); the inner call is at 4..9 inside that
        // document and produced synthetic(1).
        let outer = expansion(
            FileId::synthetic(0),
            caller,
            TextRange::new(0, 6),
            "outer",
            "text",
        );
        let inner = expansion(
            FileId::synthetic(1),
            outer.file,
            TextRange::new(4, 9),
            "inner",
            "nested",
        );
        let expansions = [outer, inner];
        let path = path_of(&expansions, FileId::synthetic(1)).expect("the document has a path");
        assert_eq!(path.caller, caller);
        assert_eq!(
            path.steps,
            vec![
                ExpansionStep {
                    offset: 0,
                    index: 0
                },
                ExpansionStep {
                    offset: 4,
                    index: 0
                },
            ],
            "the outermost call comes first"
        );
    }

    #[test]
    fn the_step_index_counts_the_expansions_of_one_call() {
        let (_vfs, caller) = caller(SOURCE);
        // Two documents of one call share the call range, so the step names
        // which of them by position.
        let expansions = [
            expansion(
                FileId::synthetic(0),
                caller,
                TextRange::new(0, 6),
                "first",
                "one",
            ),
            expansion(
                FileId::synthetic(1),
                caller,
                TextRange::new(0, 6),
                "second",
                "two",
            ),
        ];
        let first = path_of(&expansions, FileId::synthetic(0)).expect("the first document");
        assert_eq!(first.steps[0].index, 0);
        let second = path_of(&expansions, FileId::synthetic(1)).expect("the second document");
        assert_eq!(second.steps[0].index, 1);
    }

    #[test]
    fn a_document_whose_call_is_generated_keeps_the_compiler_name() {
        let (vfs, caller) = caller(SOURCE);
        let nested = expansion(
            FileId::synthetic(1),
            FileId::synthetic(0),
            TextRange::new(0, 4),
            "<expansion of file3:4:5>",
            "nested",
        );
        let outer = expansion(
            FileId::synthetic(0),
            caller,
            TextRange::new(0, 6),
            "outer",
            "text",
        );
        let expansions = [nested, outer];
        let found = targets(&expansions, &vfs, caller);
        assert_eq!(found.len(), 1, "a generated call names no real file");
        assert_eq!(found[0].name, "<expansion of /ws/lib.sl:1:1>");
    }
}
