//! One lexed view of a file, shared by the syntax features.
//!
//! The parse owns the token stream of the revision, so every feature reuses the
//! same [`Lexed`] instead of lexing the text again. The input file name is
//! virtual: the tokens carry the VFS file id in their span space, which is what
//! every conversion back to an editor offset relies on.

use std::sync::Arc;

use seal_diagnostics::{DiagCtxt, SilentEmitter};
use seal_ide_db::{Db, RootDatabase, span_file};
use seal_lexer::Lexed;
use seal_span::{FileName, SourceFile, SourceMap};
use seal_vfs::FileId;

/// Returns the lexed stream of `file`, reusing the parse when it exists.
///
/// Returns `None` only when the source cannot be addressed (it is larger than
/// the span space). A file with lexical errors still returns its tokens, because
/// folding and selection must answer on broken input.
pub(crate) fn lex(db: &RootDatabase, file: FileId, text: &str) -> Option<Arc<Lexed>> {
    if let Some(parse) = db.parse(file) {
        return Some(Arc::clone(&parse.lexed));
    }
    let source = SourceFile::with_id(
        FileName::virtual_name("input.sl"),
        text.to_owned(),
        span_file(file),
    )
    .ok()?;
    let dcx = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::new(SourceMap::new()));
    Some(Arc::new(seal_lexer::lex(&source, &dcx, db.symbols())))
}
