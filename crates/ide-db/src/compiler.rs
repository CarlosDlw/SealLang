//! The bridge between the IDE and the compiler front end.
//!
//! Every compiler-specific detail of parsing lives here: the per-file source
//! map, the diagnostic context, and the conversion from compiler diagnostics to
//! editor-neutral values. The source map is created for one file, so its
//! offsets are file-relative even before the compiler retires the global
//! position space.

use std::io;
use std::sync::{Arc, Mutex};

use seal_diagnostics::{
    Applicability as CompilerApplicability, DEPRECATED, DiagCtxt, Diagnostic as CompilerDiagnostic,
    Emitter, LabelStyle, Level, UNUSED_IMPORT,
};
use seal_lexer::Lexed;
use seal_span::{FileName, SourceMap};
use seal_symbol::Interner;
use seal_vfs::{FileId, TextRange};

use crate::{
    Applicability, Diagnostic, DiagnosticTag, Expansion, Parse, RelatedDiagnostic, Severity,
    Suggestion, SuggestionEdit,
};

/// Parses `text`, using `symbols` as the process-wide symbol table.
///
/// The tree is built under `span_file`, which is the file's VFS id in the span
/// space. Every span the parser produces carries it, so a later package
/// lowering can tell the files apart and a diagnostic resolves back to the file
/// the editor knows.
pub(crate) fn parse_text(
    file: FileId,
    span_file: seal_span::FileId,
    text: &Arc<str>,
    symbols: Arc<Interner>,
) -> Arc<Parse> {
    seal_cancel::checkpoint();
    let text_len = text.len() as u32;
    let Ok(source) = seal_span::SourceFile::with_shared_id(
        FileName::virtual_name("input.sl"),
        Arc::clone(text),
        span_file,
    ) else {
        return Arc::new(Parse {
            ast: Arc::new(seal_ast::Ast::default()),
            lexed: Arc::new(Lexed::default()),
            diagnostics: Vec::new(),
            symbols,
            text_len,
            fingerprint: seal_hash::stable_hash_of(text.as_ref()).as_u128(),
            span_file,
        });
    };
    let fingerprint = source.content_hash().as_u128();
    let recorder = Recording::default();
    let dcx = DiagCtxt::new(Box::new(recorder.clone()), Arc::new(SourceMap::new()));
    let lexed = Arc::new(seal_lexer::lex(&source, &dcx, &symbols));
    let ast = seal_parser::parse(&lexed, &dcx, &symbols);
    let diagnostics = recorder
        .take()
        .iter()
        .map(|diagnostic| {
            convert(diagnostic, text_len, |label| {
                (label == span_file).then_some((file, text_len))
            })
        })
        .collect();
    Arc::new(Parse {
        ast: Arc::new(ast),
        lexed,
        diagnostics,
        symbols,
        text_len,
        fingerprint,
        span_file,
    })
}

/// Collects the diagnostics a computation emits.
///
/// Each computation builds its own recorder and drains it at the end, so
/// diagnostics never leak from one query into another and a cached value owns
/// exactly the diagnostics of the phase that produced it.
#[derive(Clone, Default)]
pub(crate) struct Recording(Arc<Mutex<Vec<CompilerDiagnostic>>>);

impl Recording {
    /// Removes and returns every recorded diagnostic.
    pub(crate) fn take(&self) -> Vec<CompilerDiagnostic> {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *guard)
    }
}

impl Emitter for Recording {
    fn emit(&mut self, diagnostic: &CompilerDiagnostic, _map: &SourceMap) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(diagnostic.clone());
        Ok(())
    }
}

/// Converts a compiler diagnostic into the editor-neutral value.
///
/// `primary_len` locates the diagnostic in its file; `locate` maps every other
/// span to the file and text length it belongs to. A label in another file
/// remains a related location, and every range is clamped to its own file, so
/// an editor never receives an offset past the text it will apply it to.
///
/// The primary label's text is kept separate from the message: the compiler
/// states the problem in the message and the detail in the label, and a
/// consumer that has room for only one string joins them at its own boundary.
pub(crate) fn convert(
    diagnostic: &CompilerDiagnostic,
    primary_len: u32,
    locate: impl Fn(seal_span::FileId) -> Option<(FileId, u32)>,
) -> Diagnostic {
    let severity = match diagnostic.level() {
        Level::Bug | Level::Fatal | Level::Error => Severity::Error,
        Level::Warning => Severity::Warning,
        Level::Note => Severity::Information,
        Level::Help => Severity::Hint,
    };
    let labels = diagnostic.labels();
    let primary_index = labels
        .iter()
        .position(|label| label.style == LabelStyle::Primary)
        .unwrap_or(0);
    let label = labels
        .get(primary_index)
        .map(|label| label.message.trim().to_owned())
        .unwrap_or_default();
    let range = labels
        .get(primary_index)
        .map(|label| {
            TextRange::new(label.span.lo().to_u32(), label.span.hi().to_u32()).clamp(primary_len)
        })
        .unwrap_or_default();
    let related = labels
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != primary_index)
        .filter_map(|(_, label)| {
            let (file, len) = locate(label.span.file())?;
            Some(RelatedDiagnostic {
                file,
                range: TextRange::new(label.span.lo().to_u32(), label.span.hi().to_u32())
                    .clamp(len),
                message: label.message.clone(),
            })
        })
        .collect();
    let suggestions = diagnostic
        .suggestions()
        .iter()
        .filter_map(|suggestion| {
            let mut edits = Vec::with_capacity(suggestion.replacements.len());
            for (span, text) in &suggestion.replacements {
                let (file, len) = locate(span.file())?;
                edits.push(SuggestionEdit {
                    file,
                    range: TextRange::new(span.lo().to_u32(), span.hi().to_u32()).clamp(len),
                    text: text.clone(),
                });
            }
            Some(Suggestion {
                message: suggestion.message.clone(),
                applicability: match suggestion.applicability {
                    CompilerApplicability::MachineApplicable => Applicability::MachineApplicable,
                    CompilerApplicability::MaybeIncorrect => Applicability::MaybeIncorrect,
                    CompilerApplicability::HasPlaceholders => Applicability::HasPlaceholders,
                },
                edits,
            })
        })
        .collect();
    let expansion = diagnostic.expansion().and_then(|expansion| {
        let (file, len) = locate(expansion.call_site.file())?;
        Some(Expansion {
            rule: expansion.rule,
            mark: expansion.mark,
            parent: expansion.parent,
            call_site: RelatedDiagnostic {
                file,
                range: TextRange::new(
                    expansion.call_site.lo().to_u32(),
                    expansion.call_site.hi().to_u32(),
                )
                .clamp(len),
                message: "the expansion starts here".to_owned(),
            },
        })
    });
    let mut tags = Vec::new();
    match diagnostic.lint() {
        Some(DEPRECATED) => tags.push(DiagnosticTag::Deprecated),
        Some(UNUSED_IMPORT) => tags.push(DiagnosticTag::Unnecessary),
        _ => {}
    }
    Diagnostic {
        severity,
        code: diagnostic.code().map(|code| code.to_string()),
        lint: diagnostic.lint().map(str::to_owned),
        message: diagnostic.message().to_owned(),
        label,
        range,
        related,
        notes: diagnostic.notes().to_vec(),
        helps: diagnostic.helps().to_vec(),
        suggestions,
        tags,
        expansion,
    }
}

/// Returns the span of the diagnostic's primary label.
///
/// A diagnostic without a primary label still has a file: the first label is
/// the best location it carries. A diagnostic with no labels at all has no
/// location, and the caller picks the file it belongs to.
pub(crate) fn primary_span(diagnostic: &CompilerDiagnostic) -> Option<seal_span::Span> {
    let labels = diagnostic.labels();
    labels
        .iter()
        .find(|label| label.style == seal_diagnostics::LabelStyle::Primary)
        .or_else(|| labels.first())
        .map(|label| label.span)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_diagnostics::{
        Applicability as CompilerApplicability, DiagCode, Diagnostic as CompilerDiagnostic,
        ExpansionInfo, LabelStyle, Level, Suggestion as CompilerSuggestion, UNUSED_IMPORT,
    };
    use seal_index::Idx;
    use seal_span::{FileName, SourceMap};
    use seal_vfs::{Change, ChangeBatch, FileId, VfsPath};

    use super::{Recording, convert, parse_text};
    use crate::{Applicability, DiagnosticTag};

    fn assert_lex_parse_parity(text: &str) {
        let symbols = Arc::new(seal_symbol::Interner::new());
        let shared: Arc<str> = Arc::from(text);
        let span_file = seal_span::FileId::from_usize(0);
        let parse = parse_text(
            FileId::synthetic(0),
            span_file,
            &shared,
            Arc::clone(&symbols),
        );
        let source = seal_span::SourceFile::with_shared_id(
            FileName::virtual_name("input.sl"),
            Arc::clone(&shared),
            span_file,
        )
        .expect("the source is valid");
        let recorder = Recording::default();
        let dcx = seal_diagnostics::DiagCtxt::new(Box::new(recorder), Arc::new(SourceMap::new()));
        let fresh = seal_lexer::lex(&source, &dcx, &symbols);
        assert_eq!(parse.lexed.tokens, fresh.tokens, "tokens match a fresh lex");
        assert_eq!(
            parse.lexed.trivia, fresh.trivia,
            "trivia matches a fresh lex"
        );
        assert_eq!(parse.text_len, text.len() as u32);
        assert!(
            parse
                .lexed
                .tokens
                .iter()
                .all(|token| token.span.file() == span_file),
            "every token keeps the file's span identity"
        );
    }

    #[test]
    fn reused_lexed_stream_matches_a_fresh_lex_for_fixtures() {
        for text in [
            include_str!("../../../examples/0001_main.sl"),
            include_str!("../../../examples/017_enums.sl"),
            include_str!("../../../examples/019_match.sl"),
            include_str!("../../../examples/029_generic_enums.sl"),
            include_str!("../../../examples/stdlib/tests/attributes.sl"),
            "",
            "func broken(\n",
        ] {
            assert_lex_parse_parity(text);
        }
    }

    #[test]
    fn synthetic_span_identities_parse_without_changing_lengths() {
        let symbols = Arc::new(seal_symbol::Interner::new());
        let text: Arc<str> = Arc::from("func f() -> i32 { 1 }\n");
        let span_file = seal_span::FileId::from_usize(97);
        let parse = parse_text(FileId::synthetic(4), span_file, &text, symbols);
        assert_eq!(parse.text_len, text.len() as u32);
        assert_eq!(parse.ast.program().items().len(), 1);
        assert!(parse.diagnostics.is_empty(), "{:?}", parse.diagnostics);
        assert!(
            parse
                .lexed
                .tokens
                .iter()
                .all(|token| token.span.file() == span_file)
        );
    }

    #[test]
    fn conversion_keeps_labels_notes_helps_suggestions_and_tags() {
        let vfs = seal_vfs::Vfs::new();
        let paths = [
            VfsPath::parse("/ws/first.sl").expect("path"),
            VfsPath::parse("/ws/second.sl").expect("path"),
        ];
        let mut batch = ChangeBatch::new();
        for path in &paths {
            batch.push(Change::SetOverlay {
                path: path.clone(),
                text: Arc::from("0123456789"),
                version: 1,
            });
        }
        let change = vfs.apply(&batch);
        let files: Vec<FileId> = paths
            .iter()
            .map(|path| change.vfs.file_id(path).expect("the file is registered"))
            .collect();

        let map = SourceMap::new();
        let first = map
            .add_file(FileName::virtual_name("first"), "0123456789".to_owned())
            .expect("the first file registers");
        let second = map
            .add_file(FileName::virtual_name("second"), "0123456789".to_owned())
            .expect("the second file registers");
        let primary = map.span(second, 0..5).expect("primary span");
        let secondary = map.span(first, 3..8).expect("secondary span");
        let replacement = map.span(first, 0..10).expect("replacement span");
        let call_site = map.span(first, 1..2).expect("call site");
        let diagnostic = CompilerDiagnostic::new(Level::Warning, "the import is unused")
            .with_code(DiagCode::new("E2083"))
            .with_lint(UNUSED_IMPORT)
            .with_label(primary, "this import is unused", LabelStyle::Primary)
            .with_label(secondary, "first defined here", LabelStyle::Secondary)
            .with_note("a note")
            .with_help("a help")
            .with_suggestion(CompilerSuggestion {
                message: "remove the import".to_owned(),
                applicability: CompilerApplicability::MachineApplicable,
                replacements: vec![(replacement, String::new())],
            })
            .with_expansion(ExpansionInfo {
                rule: 1,
                mark: 2,
                parent: None,
                call_site,
            });
        let converted = convert(&diagnostic, 3, |span| Some((files[span.as_usize()], 10)));
        assert_eq!(converted.code.as_deref(), Some("E2083"));
        assert_eq!(converted.lint.as_deref(), Some(UNUSED_IMPORT));
        assert_eq!(converted.message, "the import is unused");
        assert_eq!(
            converted.label, "this import is unused",
            "the primary label keeps the detail the message alone omits"
        );
        assert_eq!(converted.range.end, 3, "the primary range is clamped");
        assert_eq!(converted.related.len(), 1);
        assert_eq!(converted.related[0].file, files[0]);
        assert_eq!(converted.related[0].range.start, 3);
        assert_eq!(converted.notes, ["a note"]);
        assert_eq!(converted.helps, ["a help"]);
        assert_eq!(converted.tags, [DiagnosticTag::Unnecessary]);
        assert_eq!(converted.suggestions.len(), 1);
        assert_eq!(
            converted.suggestions[0].applicability,
            Applicability::MachineApplicable
        );
        assert_eq!(converted.suggestions[0].edits[0].file, files[0]);
        assert_eq!(converted.suggestions[0].edits[0].range.end, 10);
        let expansion = converted.expansion.expect("the expansion is kept");
        assert_eq!(expansion.rule, 1);
        assert_eq!(expansion.call_site.file, files[0]);
    }
}
