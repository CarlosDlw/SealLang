//! Token trees: the flat token stream with explicit, matched groups.
//!
//! The lexer produces a flat stream in which a `(` is just another token. Macro
//! matching needs groups instead: a group is one token tree, its delimiters are
//! transparent to matching, and an unbalanced group is impossible. This module
//! builds that tree from a token slice and flattens it back.
//!
//! The tree is constructed only from a stream the parser would accept, so an
//! unbalanced group indicates a bug in the caller; it is still reported as a
//! typed error rather than a panic, and the error is an internal `E2200` because
//! no user input reaches this path with a mismatched delimiter.

use seal_ast::{Delimiter, TokenTree};
use seal_error_codes as codes;
use seal_error_codes::ErrorCode;
use seal_lexer::{Token, TokenKind};
use seal_span::Span;

/// The deepest group nesting a token tree may have.
///
/// The bound protects the recursive constructor and printer. A macro body nested
/// deeper than this is not writable by hand and is rejected instead of risking
/// the process stack.
pub const MAX_TREE_DEPTH: usize = 256;

/// A malformed token tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    /// A group was closed by the wrong delimiter.
    MismatchedCloser {
        /// The closer's span.
        span: Span,
        /// The delimiter that was opened.
        opened: Delimiter,
        /// The delimiter that was written instead.
        found: Delimiter,
    },
    /// A group never closed.
    Unclosed {
        /// The opener's span.
        span: Span,
        /// The delimiter that was opened.
        opened: Delimiter,
    },
    /// A closer appeared with no group open.
    UnexpectedCloser {
        /// The closer's span.
        span: Span,
    },
    /// The tree is nested too deeply.
    TooDeep {
        /// The token at the limit.
        span: Span,
    },
}

impl TreeError {
    /// Returns the diagnostic code.
    pub fn code(&self) -> ErrorCode {
        codes::E2200
    }

    /// Returns the primary span.
    pub fn span(&self) -> Span {
        match self {
            Self::MismatchedCloser { span, .. }
            | Self::Unclosed { span, .. }
            | Self::UnexpectedCloser { span }
            | Self::TooDeep { span } => *span,
        }
    }

    /// Returns the message.
    pub fn message(&self) -> String {
        match self {
            Self::MismatchedCloser { opened, found, .. } => format!(
                "this `{}` closes a group opened with `{}`",
                found.close(),
                opened.open()
            ),
            Self::Unclosed { opened, .. } => {
                format!("this `{}` group is never closed", opened.open())
            }
            Self::UnexpectedCloser { .. } => "this delimiter closes no group".to_owned(),
            Self::TooDeep { .. } => {
                format!("token trees are nested more than {MAX_TREE_DEPTH} groups deep")
            }
        }
    }
}

/// Returns the token kind that opens `delimiter`.
pub fn open_kind(delimiter: Delimiter) -> TokenKind {
    match delimiter {
        Delimiter::Paren => TokenKind::LParen,
        Delimiter::Bracket => TokenKind::LBracket,
        Delimiter::Brace => TokenKind::LBrace,
    }
}

/// Returns the token kind that closes `delimiter`.
pub fn close_kind(delimiter: Delimiter) -> TokenKind {
    match delimiter {
        Delimiter::Paren => TokenKind::RParen,
        Delimiter::Bracket => TokenKind::RBracket,
        Delimiter::Brace => TokenKind::RBrace,
    }
}

/// Returns the delimiter a token opens, if it opens one.
pub fn delimiter_of_open(kind: TokenKind) -> Option<Delimiter> {
    Some(match kind {
        TokenKind::LParen => Delimiter::Paren,
        TokenKind::LBracket => Delimiter::Bracket,
        TokenKind::LBrace => Delimiter::Brace,
        _ => return None,
    })
}

/// Returns the delimiter a token closes, if it closes one.
pub fn delimiter_of_close(kind: TokenKind) -> Option<Delimiter> {
    Some(match kind {
        TokenKind::RParen => Delimiter::Paren,
        TokenKind::RBracket => Delimiter::Bracket,
        TokenKind::RBrace => Delimiter::Brace,
        _ => return None,
    })
}

/// Builds a token tree from a flat stream.
///
/// A trailing [`TokenKind::Eof`] is ignored: it belongs to a file, not to a
/// token tree.
pub fn build(tokens: &[Token]) -> Result<Vec<TokenTree>, TreeError> {
    let mut index = 0;
    let (trees, closer) = build_level(tokens, &mut index, None, 0)?;
    debug_assert!(closer.is_none(), "a top-level build cannot return a closer");
    Ok(trees)
}

/// Builds one level, stopping at the expected closer.
fn build_level(
    tokens: &[Token],
    index: &mut usize,
    expected: Option<Delimiter>,
    depth: usize,
) -> Result<(Vec<TokenTree>, Option<Token>), TreeError> {
    if depth > MAX_TREE_DEPTH {
        let span = tokens
            .get(*index)
            .map_or(Span::default(), |token| token.span);
        return Err(TreeError::TooDeep { span });
    }
    let mut trees = Vec::new();
    while let Some(&token) = tokens.get(*index) {
        match token.kind {
            TokenKind::Eof => break,
            kind if delimiter_of_open(kind).is_some() => {
                let delimiter = delimiter_of_open(kind).unwrap_or(Delimiter::Paren);
                let open = token;
                *index += 1;
                let (inner, close) = build_level(tokens, index, Some(delimiter), depth + 1)?;
                let Some(close) = close else {
                    return Err(TreeError::Unclosed {
                        span: open.span,
                        opened: delimiter,
                    });
                };
                trees.push(TokenTree::Group {
                    delimiter,
                    open,
                    close,
                    tokens: inner,
                });
            }
            kind if delimiter_of_close(kind).is_some() => {
                let found = delimiter_of_close(kind).unwrap_or(Delimiter::Paren);
                match expected {
                    Some(opened) if opened == found => {
                        *index += 1;
                        return Ok((trees, Some(token)));
                    }
                    Some(opened) => {
                        return Err(TreeError::MismatchedCloser {
                            span: token.span,
                            opened,
                            found,
                        });
                    }
                    None => return Err(TreeError::UnexpectedCloser { span: token.span }),
                }
            }
            _ => {
                trees.push(TokenTree::Token(token));
                *index += 1;
            }
        }
    }
    if expected.is_some() {
        // The caller reports the unclosed group with the opener's span; reaching
        // here means the file ended first.
        return Ok((trees, None));
    }
    Ok((trees, None))
}

/// Flattens a tree back to a token stream, keeping both delimiters.
pub fn flatten(trees: &[TokenTree]) -> Vec<Token> {
    let mut tokens = Vec::new();
    flatten_into(trees, &mut tokens);
    tokens
}

/// Appends the flattened form of `trees` to `tokens`.
pub fn flatten_into(trees: &[TokenTree], tokens: &mut Vec<Token>) {
    for tree in trees {
        match tree {
            TokenTree::Token(token) => tokens.push(*token),
            TokenTree::Group {
                open,
                close,
                tokens: inner,
                ..
            } => {
                tokens.push(*open);
                flatten_into(inner, tokens);
                tokens.push(*close);
            }
        }
    }
}

/// Counts every token in a tree, delimiters included.
pub fn token_count(trees: &[TokenTree]) -> usize {
    trees
        .iter()
        .map(|tree| match tree {
            TokenTree::Token(_) => 1,
            TokenTree::Group { tokens, .. } => 2 + token_count(tokens),
        })
        .sum()
}

/// Computes, for every opening delimiter, the index of its closing delimiter.
///
/// The result has one entry per token; openers map to their closer, closers map
/// to their opener, and every other token maps to `None`. A malformed stream
/// yields `None` for the unmatched delimiter instead of panicking.
pub fn matching_delimiters(tokens: &[Token]) -> Vec<Option<usize>> {
    let mut matching = vec![None; tokens.len()];
    let mut stack: Vec<(usize, Delimiter)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if let Some(delimiter) = delimiter_of_open(token.kind) {
            stack.push((index, delimiter));
        } else if let Some(delimiter) = delimiter_of_close(token.kind) {
            if let Some((open, opened)) = stack.pop()
                && opened == delimiter
            {
                matching[open] = Some(index);
                matching[index] = Some(open);
            }
        }
    }
    matching
}
