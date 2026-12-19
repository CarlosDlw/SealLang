use std::sync::Arc;

use seal_ast::Ast;
use seal_lexer::Lexed;
use seal_symbol::{Interner, Symbol};

use crate::Diagnostic;

/// The result of parsing one file.
///
/// The value owns the tree, its diagnostics, and the symbol table that gives
/// the tree's identifiers their text. It is immutable and shared: every syntax
/// feature reads the same value, and a new revision produces a new one while
/// old readers keep theirs.
pub struct Parse {
    /// The resilient syntax tree. Missing constructs are error nodes, so the
    /// tree is complete for every valid id.
    ///
    /// The tree is shared so a lowering pass can hold it without borrowing the
    /// parse value or cloning the nodes.
    pub ast: Arc<Ast>,
    /// The token stream of the parsed text, shared with every feature that
    /// needs trivia or literal spans instead of lexing the file again.
    pub lexed: Arc<Lexed>,
    /// Diagnostics produced while lexing and parsing.
    pub diagnostics: Vec<Diagnostic>,
    /// The process-wide symbol table used by the tree and the diagnostics.
    pub symbols: Arc<Interner>,
    /// The length of the parsed text in bytes.
    pub text_len: u32,
    /// Stable content fingerprint of the parsed text.
    ///
    /// Syntax views key their cache entries by this fingerprint, so an edit to
    /// another file keeps them reusable and an edit to this file cannot match
    /// an outdated entry.
    pub fingerprint: u128,
    /// The span-space identity of the parsed file.
    ///
    /// It equals the file's VFS id, so every span in [`Parse::ast`] names the
    /// file the editor knows. A package lowering uses it to separate the
    /// files' diagnostics.
    pub span_file: seal_span::FileId,
}

impl Parse {
    /// Returns the text of a symbol from this parse's symbol table.
    pub fn symbol_name(&self, symbol: Symbol) -> &'static str {
        self.symbols.resolve(symbol)
    }

    /// Returns `true` when parsing produced no errors.
    pub fn is_clean(&self) -> bool {
        !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == crate::Severity::Error)
    }
}

impl std::fmt::Debug for Parse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parse")
            .field("items", &self.ast.program().items().len())
            .field("tokens", &self.lexed.tokens.len())
            .field("diagnostics", &self.diagnostics.len())
            .field("text_len", &self.text_len)
            .field("span_file", &self.span_file)
            .finish()
    }
}
