//! Lexical module metadata for `seal module`.
//!
//! The compiler owns semantic resolution. These queries intentionally work on
//! the token stream instead: `seal module` must still explain a project that
//! has type errors, and it must never invent a second parser. Comments and
//! strings are skipped by the lexer, so a `module` word in a comment or string
//! cannot become a declaration.

use std::path::Path;
use std::sync::Arc;

use seal_diagnostics::{DiagCtxt, SilentEmitter};
use seal_lexer::{Lexed, Token, TokenKind, lex};
use seal_span::{FileName, SourceMap};
use seal_symbol::Interner;

/// One import written by a source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Import {
    /// The absolute path as written, without a trailing alias.
    pub(crate) path: String,
    /// Whether the import also re-exports the name.
    pub(crate) public: bool,
}

/// One public declaration in a module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublicItem {
    /// The declaration kind, such as `func` or `struct`.
    pub(crate) kind: String,
    /// The declared name.
    pub(crate) name: String,
}

/// The module facts extracted from one source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scan {
    /// The declared module path, or `root` when the file has no declaration.
    pub(crate) module: String,
    /// The byte span of the declared module path.
    pub(crate) module_span: Option<(usize, usize)>,
    /// Absolute imports in source order.
    pub(crate) imports: Vec<Import>,
    /// The byte span of each import path, parallel to `imports`.
    pub(crate) import_spans: Vec<(usize, usize)>,
    /// Public declarations in source order.
    pub(crate) public_items: Vec<PublicItem>,
}

/// Scans one source file. A missing or unreadable file is reported by the
/// caller; malformed source still returns the tokens the lexer recovered.
pub(crate) fn scan(path: &Path) -> Result<Scan, String> {
    let source = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    scan_text(&source)
}

/// Scans source text that has already been read.
pub(crate) fn scan_text(source: &str) -> Result<Scan, String> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let map = Arc::new(SourceMap::new());
    let id = map
        .add_file(FileName::real("<module-scan>"), source.to_owned())
        .map_err(|error| format!("cannot register source: {error}"))?;
    let file = map
        .file(id)
        .ok_or_else(|| "the registered source disappeared".to_owned())?;
    let dcx = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::clone(&map));
    let interner = Interner::new();
    let lexed = lex(&file, &dcx, &interner);
    Ok(scan_lexed(source, &lexed))
}

fn scan_lexed(source: &str, lexed: &Lexed) -> Scan {
    let mut scan = Scan {
        module: "root".to_owned(),
        module_span: None,
        imports: Vec::new(),
        import_spans: Vec::new(),
        public_items: Vec::new(),
    };
    let tokens = &lexed.tokens;
    let text = |index: usize| -> Option<&str> {
        let token = tokens.get(index)?;
        if token.kind == TokenKind::Eof {
            return None;
        }
        source.get(token.span.lo().to_usize()..token.span.hi().to_usize())
    };
    let mut index = 0;
    while index < tokens.len() {
        if text(index) == Some("module") {
            if let Some((span, next)) = read_path(tokens, source, index + 1) {
                if let Some(path) = source.get(span.0..span.1) {
                    scan.module = normalize_path(path);
                    scan.module_span = Some(span);
                }
                index = next;
                continue;
            }
        }
        if text(index) == Some("use") {
            let public = index > 0 && text(index - 1) == Some("public");
            if let Some((span, next)) = read_import(tokens, source, index + 1) {
                if let Some(path) = source.get(span.0..span.1) {
                    scan.imports.push(Import {
                        path: normalize_import(path),
                        public,
                    });
                    scan.import_spans.push(span);
                }
                index = next;
                continue;
            }
        }
        if text(index) == Some("public") {
            let after = index + 1;
            if let Some(kind) = text(after).filter(|kind| {
                matches!(
                    *kind,
                    "func" | "struct" | "enum" | "trait" | "type" | "const" | "static" | "union"
                )
            }) {
                if let Some(name) = text(after + 1) {
                    scan.public_items.push(PublicItem {
                        kind: kind.to_owned(),
                        name: name.to_owned(),
                    });
                }
            }
        }
        index += 1;
    }
    scan
}

/// Reads a module path after `module`, stopping at the semicolon.
fn read_path(tokens: &[Token], source: &str, start: usize) -> Option<((usize, usize), usize)> {
    let mut first = None;
    let mut last = None;
    let mut index = start;
    while index < tokens.len() {
        let token = tokens[index];
        source.get(token.span.lo().to_usize()..token.span.hi().to_usize())?;
        match token.kind {
            TokenKind::Eof | TokenKind::Semicolon => break,
            TokenKind::Ident(_) | TokenKind::ColonColon => {
                first.get_or_insert(token.span.lo().to_usize());
                last = Some(token.span.hi().to_usize());
            }
            _ => break,
        }
        index += 1;
    }
    Some(((first?, last?), index))
}

/// Reads an import path after `use`, stopping at the semicolon or alias.
///
/// Groups and globs are kept as written; this scanner only needs their path
/// text for display and prefix resolution.
fn read_import(tokens: &[Token], source: &str, start: usize) -> Option<((usize, usize), usize)> {
    let mut first = None;
    let mut last = None;
    let mut depth = 0usize;
    let mut index = start;
    while index < tokens.len() {
        let token = tokens[index];
        let text = source.get(token.span.lo().to_usize()..token.span.hi().to_usize())?;
        match token.kind {
            TokenKind::Eof => break,
            TokenKind::Semicolon if depth == 0 => break,
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => depth = depth.saturating_sub(1),
            TokenKind::As if depth == 0 => break,
            _ => {}
        }
        if text != "use" {
            first.get_or_insert(token.span.lo().to_usize());
            last = Some(token.span.hi().to_usize());
        }
        index += 1;
    }
    Some(((first?, last?), index))
}

fn normalize_path(path: &str) -> String {
    path.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn normalize_import(path: &str) -> String {
    let path = path.trim();
    let path = path.strip_prefix("root::").map_or(path, |rest| rest);
    path.replace([' ', '\n', '\t'], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_strings_are_not_modules_or_imports() {
        let scan = scan_text(
            "// module fake;\nconst MESSAGE: *u8 = \"use fake::thing;\";\nmodule app::math;\nuse root::app::math;\n",
        )
        .expect("scan");
        assert_eq!(scan.module, "app::math");
        assert_eq!(scan.imports[0].path, "app::math");
        assert!(!scan.imports[0].public);
    }

    #[test]
    fn public_items_and_reexports_are_recorded() {
        let scan = scan_text(
            "module app;\npublic use root::math::double;\npublic func answer() -> i32 { 42 }\n",
        )
        .expect("scan");
        assert!(scan.imports[0].public);
        assert_eq!(scan.public_items[0].kind, "func");
        assert_eq!(scan.public_items[0].name, "answer");
    }
}
