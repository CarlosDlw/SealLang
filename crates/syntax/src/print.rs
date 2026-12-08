//! Printing a tree node.
//!
//! A node whose tokens all come from one file, in increasing non-overlapping
//! spans, prints as the exact source slice. That is what makes
//! `print(parse(text)) == text` true for a declaration, comments included.
//!
//! Every other node prints canonically from its token kinds. A macro expansion
//! shares one span across all of its tokens, so a source slice would repeat the
//! template text; the canonical form is built from the tokens the expansion
//! actually produced and is deterministic for the same tokens.

use seal_lexer::{NumericBase, Token, TokenKind};
use seal_span::SourceMap;
use seal_symbol::Interner;

use crate::tree::{NodeId, Tree};

/// Returns the text of one node.
pub fn text(tree: &Tree, id: NodeId, sources: &SourceMap, interner: &Interner) -> String {
    let Some(tokens) = tree.tokens_of(id) else {
        return String::new();
    };
    if tokens.is_empty() {
        return String::new();
    }
    if let Some(slice) = source_slice(tokens, sources) {
        return slice;
    }
    canonical(tokens, interner)
}

/// Returns the node's source slice, when every token is in one file.
fn source_slice(tokens: &[Token], sources: &SourceMap) -> Option<String> {
    let first = tokens.first()?;
    let file = first.span.file();
    let mut end = first.span.lo();
    for token in tokens {
        if token.span.file() != file || token.span.lo() < end {
            return None;
        }
        end = token.span.hi();
    }
    let file = sources.file(file)?;
    let text = file.text();
    let lo = first.span.lo().to_usize();
    let hi = tokens.last()?.span.hi().to_usize();
    if hi > text.len() || lo > hi {
        return None;
    }
    text.get(lo..hi).map(str::to_owned)
}

/// Prints tokens with the canonical spacing.
pub fn canonical(tokens: &[Token], interner: &Interner) -> String {
    let mut out = String::new();
    let mut previous: Option<&Token> = None;
    for token in tokens {
        let spelling = spelling(token, interner);
        if spelling.is_empty() {
            continue;
        }
        if let Some(previous) = previous
            && needs_space(previous.kind, token.kind)
        {
            out.push(' ');
        }
        out.push_str(&spelling);
        previous = Some(token);
    }
    out
}

/// Returns whether a space belongs between two token kinds.
fn needs_space(previous: TokenKind, next: TokenKind) -> bool {
    if next == TokenKind::RBrace {
        return previous != TokenKind::LBrace;
    }
    if matches!(
        next,
        TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::Comma
            | TokenKind::Semicolon
            | TokenKind::Colon
            | TokenKind::ColonColon
            | TokenKind::Dot
            | TokenKind::Question
    ) {
        return false;
    }
    if matches!(
        previous,
        TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::Dot
            | TokenKind::ColonColon
            | TokenKind::At
            | TokenKind::Hash
            | TokenKind::Dollar
    ) {
        return false;
    }
    if matches!(next, TokenKind::LParen)
        && matches!(previous, TokenKind::Ident(_) | TokenKind::Bang)
    {
        return false;
    }
    true
}

/// Returns the canonical spelling of one token.
fn spelling(token: &Token, interner: &Interner) -> String {
    match &token.kind {
        TokenKind::Eof => String::new(),
        TokenKind::Ident(symbol) => interner.resolve(*symbol).to_owned(),
        TokenKind::Int {
            value,
            base,
            suffix,
        } => {
            let digits = match base {
                NumericBase::Binary => format!("0b{value:b}"),
                NumericBase::Octal => format!("0o{value:o}"),
                NumericBase::Decimal => format!("{value}"),
                NumericBase::Hexadecimal => format!("0x{value:x}"),
            };
            match suffix {
                Some(suffix) => format!("{digits}{}", suffix.as_str()),
                None => digits,
            }
        }
        TokenKind::Float { value, suffix } => match suffix {
            Some(suffix) => format!("{value}{}", suffix.as_str()),
            None => format!("{value}"),
        },
        TokenKind::Str(symbol) => format!("\"{}\"", escape(interner.resolve(*symbol))),
        TokenKind::CStr(symbol) => format!("c\"{}\"", escape(interner.resolve(*symbol))),
        TokenKind::Char(value) => format!("'{}'", escape_char(*value)),
        TokenKind::Byte(value) => format!("b'{}'", escape_byte(*value)),
        other => other.spelling().unwrap_or("").to_owned(),
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn escape_byte(byte: u8) -> String {
    match byte {
        b'\'' => "\\'".to_owned(),
        b'\\' => "\\\\".to_owned(),
        b'\n' => "\\n".to_owned(),
        b'\r' => "\\r".to_owned(),
        b'\t' => "\\t".to_owned(),
        0 => "\\0".to_owned(),
        0x20..=0x7E => char::from(byte).to_string(),
        other => format!("\\x{other:02X}"),
    }
}

fn escape_char(character: char) -> String {
    match character {
        '\'' => "\\'".to_owned(),
        '\\' => "\\\\".to_owned(),
        '\n' => "\\n".to_owned(),
        '\r' => "\\r".to_owned(),
        '\t' => "\\t".to_owned(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{escape_byte, needs_space};
    use seal_lexer::{NumericSuffix, TokenKind};

    #[test]
    fn punctuation_is_printed_without_inner_spaces() {
        assert!(!needs_space(
            TokenKind::Ident(seal_symbol::Symbol::EMPTY),
            TokenKind::Comma
        ));
        assert!(!needs_space(
            TokenKind::LParen,
            TokenKind::Ident(seal_symbol::Symbol::EMPTY)
        ));
        assert!(!needs_space(
            TokenKind::ColonColon,
            TokenKind::Ident(seal_symbol::Symbol::EMPTY)
        ));
        assert!(!needs_space(
            TokenKind::Ident(seal_symbol::Symbol::EMPTY),
            TokenKind::ColonColon
        ));
        assert!(needs_space(
            TokenKind::Ident(seal_symbol::Symbol::EMPTY),
            TokenKind::LBrace
        ));
        assert!(needs_space(
            TokenKind::Struct,
            TokenKind::Ident(seal_symbol::Symbol::EMPTY)
        ));
    }

    #[test]
    fn byte_literals_are_printed_canonically() {
        assert_eq!(escape_byte(b'a'), "a");
        assert_eq!(escape_byte(b'\''), "\\'");
        assert_eq!(escape_byte(b'\\'), "\\\\");
        assert_eq!(escape_byte(b'\n'), "\\n");
        assert_eq!(escape_byte(0), "\\0");
        assert_eq!(escape_byte(0x7F), "\\x7F");
        assert_eq!(escape_byte(0x80), "\\x80");
        assert_eq!(escape_byte(0xFF), "\\xFF");
    }

    #[test]
    fn numeric_suffixes_are_kept() {
        assert_eq!(NumericSuffix::I32.as_str(), "i32");
        assert_eq!(NumericSuffix::Usize.as_str(), "usize");
    }
}
