//! The bridge between the IDE and the compiler front end.
//!
//! Every compiler-specific detail of parsing lives here: the per-file source
//! map, the diagnostic context, and the conversion from compiler diagnostics to
//! editor-neutral values. The source map is created for one file, so its
//! offsets are file-relative even before the compiler retires the global
//! position space.

use std::io;
use std::sync::{Arc, Mutex};

use seal_diagnostics::{DiagCtxt, Diagnostic as CompilerDiagnostic, Emitter, Level};
use seal_span::{FileName, SourceMap};
use seal_symbol::Interner;
use seal_vfs::TextRange;

use crate::{Diagnostic, Parse, Severity};

/// Parses `text`, using `symbols` as the process-wide symbol table.
///
/// The tree is built under `span_file`, which is the file's VFS id in the span
/// space. Every span the parser produces carries it, so a later package
/// lowering can tell the files apart and a diagnostic resolves back to the file
/// the editor knows.
pub(crate) fn parse_text(
    span_file: seal_span::FileId,
    text: &Arc<str>,
    symbols: Arc<Interner>,
) -> Arc<Parse> {
    let text_len = text.len() as u32;
    let Ok(source) = seal_span::SourceFile::with_id(
        FileName::virtual_name("input.sl"),
        text.as_ref().to_owned(),
        span_file,
    ) else {
        return Arc::new(Parse {
            ast: seal_ast::Ast::default(),
            diagnostics: Vec::new(),
            symbols,
            text_len,
            span_file,
        });
    };
    let recorder = Recording::default();
    let dcx = DiagCtxt::new(Box::new(recorder.clone()), Arc::new(SourceMap::new()));
    let lexed = seal_lexer::lex(&source, &dcx, &symbols);
    let ast = seal_parser::parse(&lexed, &dcx, &symbols);
    let diagnostics = recorder
        .take()
        .iter()
        .map(|diagnostic| convert(diagnostic, text_len))
        .collect();
    Arc::new(Parse {
        ast,
        diagnostics,
        symbols,
        text_len,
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
pub(crate) fn convert(diagnostic: &CompilerDiagnostic, text_len: u32) -> Diagnostic {
    let severity = match diagnostic.level() {
        Level::Bug | Level::Fatal | Level::Error => Severity::Error,
        Level::Warning => Severity::Warning,
        Level::Note => Severity::Information,
        Level::Help => Severity::Hint,
    };
    let range = primary_range(diagnostic, text_len);
    Diagnostic {
        severity,
        code: diagnostic.code().map(|code| code.to_string()),
        message: diagnostic.message().to_owned(),
        range,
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

/// Returns the range of the diagnostic's primary label, clamped to the file.
pub(crate) fn primary_range(diagnostic: &CompilerDiagnostic, text_len: u32) -> TextRange {
    match primary_span(diagnostic) {
        Some(span) => TextRange::new(span.lo().to_u32(), span.hi().to_u32()).clamp(text_len),
        None => TextRange::empty(0),
    }
}
