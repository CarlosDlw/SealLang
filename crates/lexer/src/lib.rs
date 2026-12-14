//! The Seal lexer.
//!
//! Seal source is tokenized in one pass. The lexer is context-free: the same
//! text always produces the same tokens, independent of the parser or the
//! target. It produces [`Lexed`], which keeps significant tokens and comments
//! (trivia) separately, and reports every lexical error through
//! [`seal_diagnostics`] with a stable code in the `E00xx` range.
//!
//! # Guarantees
//!
//! - The token stream always ends with [`TokenKind::Eof`] and tokens never
//!   overlap or cross the file boundary.
//! - A malformed literal becomes [`TokenKind::Error`] covering the whole lexeme,
//!   so the parser can recover at a known boundary; lexing continues afterwards.
//! - The lexer never panics on user input and always makes progress. Internal
//!   invariant violations are reported as an ICE, not a silent loop.
//! - Comments are preserved as trivia, including nested block comments and the
//!   four doc-comment styles; newlines inside block comments set
//!   [`Token::preceded_by_newline`] on the next token.
//! - No global state: interning and diagnostics come from the caller, so two
//!   files can be lexed concurrently.
//! - A number directly after `.` is a tuple index. This one-token lookbehind
//!   keeps `pair.0.1` as two indices instead of a single float.
//!
//! # Literals
//!
//! Numeric bases (`0b`, `0o`, `0x`), separators between digits, decimal
//! exponents, and the numeric type suffixes from the README are supported. A
//! float needs an integer part (`1.`, `1.5`, `1e3`), so a leading dot stays a
//! separate token and `1..2` is not a float. See the `number` module for the
//! exact grammar. Strings support the usual escapes
//! plus `\xNN` (up to 0x7F) and `\u{...}`, and a trailing backslash continues a
//! line. A byte literal `b'x'` is one byte: `\xNN` covers `0x00..=0xFF`, raw
//! source text must be ASCII, and `\u{...}` is rejected. Source text is rejected
//! if it contains bidirectional formatting
//! characters, raw control characters, non-ASCII whitespace, a bare carriage
//! return, or a byte order mark past the start of the file.

#![warn(missing_docs)]

mod comment;
mod cursor;
pub mod docs;
mod keyword;
mod number;
mod scan;
mod string;
mod token;

#[cfg(test)]
mod tests;

use seal_diagnostics::DiagCtxt;
use seal_span::SourceFile;
use seal_symbol::Interner;

pub use token::{Lexed, NumericBase, NumericSuffix, Token, TokenKind, Trivia, TriviaKind};

/// Returns the keyword token for `text`, if it is reserved.
///
/// The lexer's keyword table is the single definition of reserved spellings.
/// Phases that build a name from text, such as an identifier template, use this
/// to reject a spelling the parser would never accept as an identifier.
pub fn keyword_token(text: &str) -> Option<TokenKind> {
    keyword::lookup(text)
}

/// Returns the fixed token whose source spelling is exactly `text`.
///
/// This is the inverse of [`TokenKind::spelling`]: a payload-free kind has one
/// spelling, and that spelling names exactly one kind. A kind that carries a
/// value — an identifier, a literal, a backtick template — has no fixed
/// spelling and is never returned here.
///
/// The table exists because a phase that stores a token must be able to name it
/// by text: a persistent cache writes the spelling and reads the kind back, so
/// the two tables live in one crate, next to the enum they describe.
pub fn token_from_spelling(text: &str) -> Option<TokenKind> {
    if let Some(keyword) = keyword::lookup(text) {
        return Some(keyword);
    }
    Some(match text {
        "(" => TokenKind::LParen,
        ")" => TokenKind::RParen,
        "{" => TokenKind::LBrace,
        "}" => TokenKind::RBrace,
        "[" => TokenKind::LBracket,
        "]" => TokenKind::RBracket,
        "," => TokenKind::Comma,
        ";" => TokenKind::Semicolon,
        ":" => TokenKind::Colon,
        "::" => TokenKind::ColonColon,
        "." => TokenKind::Dot,
        ".." => TokenKind::DotDot,
        "..=" => TokenKind::DotDotEq,
        "..." => TokenKind::DotDotDot,
        "@" => TokenKind::At,
        "->" => TokenKind::Arrow,
        "=>" => TokenKind::FatArrow,
        "+" => TokenKind::Plus,
        "-" => TokenKind::Minus,
        "*" => TokenKind::Star,
        "/" => TokenKind::Slash,
        "%" => TokenKind::Percent,
        "++" => TokenKind::PlusPlus,
        "--" => TokenKind::MinusMinus,
        "=" => TokenKind::Eq,
        "==" => TokenKind::EqEq,
        "!=" => TokenKind::NotEq,
        "<" => TokenKind::Lt,
        ">" => TokenKind::Gt,
        "<=" => TokenKind::LtEq,
        ">=" => TokenKind::GtEq,
        "&&" => TokenKind::AndAnd,
        "||" => TokenKind::OrOr,
        "!" => TokenKind::Bang,
        "?" => TokenKind::Question,
        "&" => TokenKind::Amp,
        "|" => TokenKind::Pipe,
        "^" => TokenKind::Caret,
        "~" => TokenKind::Tilde,
        "<<" => TokenKind::Shl,
        ">>" => TokenKind::Shr,
        "$" => TokenKind::Dollar,
        "#" => TokenKind::Hash,
        "+=" => TokenKind::PlusEq,
        "-=" => TokenKind::MinusEq,
        "*=" => TokenKind::StarEq,
        "/=" => TokenKind::SlashEq,
        "%=" => TokenKind::PercentEq,
        "&=" => TokenKind::AmpEq,
        "|=" => TokenKind::PipeEq,
        "^=" => TokenKind::CaretEq,
        "<<=" => TokenKind::ShlEq,
        ">>=" => TokenKind::ShrEq,
        _ => return None,
    })
}

/// Lexes `file`, reporting errors through `dcx` and interning names and string
/// contents in `interner`.
///
/// The result is produced even when errors were reported; callers check
/// `dcx.abort_if_errors()` before depending on the tokens semantically.
pub fn lex(file: &SourceFile, dcx: &DiagCtxt, interner: &Interner) -> Lexed {
    scan::Scanner::new(file, dcx, interner).run()
}
