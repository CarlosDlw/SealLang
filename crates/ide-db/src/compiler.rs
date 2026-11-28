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
pub(crate) fn parse_text(text: &Arc<str>, symbols: Arc<Interner>) -> Arc<Parse> {
    let text_len = text.len() as u32;
    let map = Arc::new(SourceMap::new());
    let name = FileName::virtual_name("input.sl");
    let Ok(file) = map.add_file(name, text.as_ref().to_owned()) else {
        return Arc::new(Parse {
            ast: seal_ast::Ast::default(),
            diagnostics: Vec::new(),
            symbols,
            text_len,
        });
    };
    let Some(source) = map.file(file) else {
        return Arc::new(Parse {
            ast: seal_ast::Ast::default(),
            diagnostics: Vec::new(),
            symbols,
            text_len,
        });
    };
    let recorder = Recording::default();
    let dcx = DiagCtxt::new(Box::new(recorder.clone()), Arc::clone(&map));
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
    })
}

#[derive(Clone, Default)]
struct Recording(Arc<Mutex<Vec<CompilerDiagnostic>>>);

impl Recording {
    fn take(&self) -> Vec<CompilerDiagnostic> {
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

fn convert(diagnostic: &CompilerDiagnostic, text_len: u32) -> Diagnostic {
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

fn primary_range(diagnostic: &CompilerDiagnostic, text_len: u32) -> TextRange {
    let labels = diagnostic.labels();
    let label = labels
        .iter()
        .find(|label| label.style == seal_diagnostics::LabelStyle::Primary)
        .or_else(|| labels.first());
    match label {
        Some(label) => {
            TextRange::new(label.span.lo().to_u32(), label.span.hi().to_u32()).clamp(text_len)
        }
        None => TextRange::empty(0),
    }
}
