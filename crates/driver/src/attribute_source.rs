//! Rebuilding an attribute or derive invocation's source tokens.
//!
//! The front end records spans because it owns the syntax tree, not the source
//! text. The driver owns the source map, so this module turns those spans back
//! into token trees: the annotated item without the consumed attributes, the
//! argument group, the derive's name, and the helper attributes the group
//! claimed. Comments are trivia and are not part of a token stream; a macro reads
//! them through the syntax node when it needs them.
//!
//! The reconstruction is deliberately span-based. It never re-parses the item to
//! decide what to hand the macro, so inert attributes, modifiers, and trivia keep
//! the positions the caller wrote.

use seal_ast::{Delimiter, TokenTree};
use seal_hir::{AttributeInvocation, DeriveInvocation, HelperMember, HelperMemberKind};
use seal_lexer::{Token, TokenKind};
use seal_session::Session;
use seal_span::Span;

/// The tokens and spans one item invocation passes to its macro.
pub(crate) struct InvocationSource {
    /// The item, with the consumed attributes removed.
    pub(crate) target: Vec<TokenTree>,
    /// The derive's name, or nothing for an attribute.
    pub(crate) name: Vec<TokenTree>,
    /// The argument group's contents, without the parentheses.
    pub(crate) arguments: Vec<TokenTree>,
    /// The helper attributes the derive group claimed, by position.
    pub(crate) helpers: Vec<(HelperMemberKind, HelperSource)>,
    /// The span the macro reads as the invocation's own.
    pub(crate) span: Span,
}

/// One helper attribute, as source tokens.
pub(crate) struct HelperSource {
    /// The attribute's path tokens.
    pub(crate) path: Vec<TokenTree>,
    /// The argument group's contents, without the parentheses.
    pub(crate) arguments: Vec<TokenTree>,
    /// The span from `@` through the end of the attribute.
    pub(crate) span: Span,
}

/// Returns the source tokens of one attribute invocation.
///
/// `None` means the source map no longer has the file, which is an internal
/// invariant: the invocation came from a parsed file in this session.
pub(crate) fn attribute(
    session: &Session,
    invocation: AttributeInvocation,
) -> Option<InvocationSource> {
    let lexed = lex(session, invocation.target)?;
    let mut removed = vec![invocation.attribute];
    removed.extend(invocation.derive_group);
    removed.extend(invocation.helpers.iter().map(|helper| helper.span));
    let target = trees_in(
        &lexed,
        prefix_range(session, invocation.target, invocation.item, &lexed),
        &removed,
    )?;
    let arguments = invocation
        .arguments
        .and_then(|span| trees_in(&lexed, span, &[]))
        .and_then(argument_contents)
        .unwrap_or_default();
    let helpers = invocation
        .helpers
        .iter()
        .map(|helper| helper_source(&lexed, helper).map(|source| (helper.member, source)))
        .collect::<Option<Vec<_>>>()?;
    Some(InvocationSource {
        target,
        name: Vec::new(),
        arguments,
        helpers,
        span: invocation.attribute,
    })
}

/// Returns the source tokens of one derive invocation.
pub(crate) fn derive(session: &Session, invocation: DeriveInvocation) -> Option<InvocationSource> {
    let lexed = lex(session, invocation.target)?;
    let removed: Vec<Span> = std::iter::once(invocation.group)
        .chain(invocation.helpers.iter().map(|helper| helper.span))
        .collect();
    let target = trees_in(
        &lexed,
        prefix_range(session, invocation.target, invocation.item, &lexed),
        &removed,
    )?;
    let name = trees_in(&lexed, invocation.name, &[])?;
    let helpers = invocation
        .helpers
        .iter()
        .map(|helper| helper_source(&lexed, helper).map(|source| (helper.member, source)))
        .collect::<Option<Vec<_>>>()?;
    Some(InvocationSource {
        target,
        name,
        arguments: Vec::new(),
        helpers,
        span: invocation.name,
    })
}

/// Returns the source tokens of one helper attribute.
fn helper_source(tokens: &[Token], helper: &HelperMember) -> Option<HelperSource> {
    let path = trees_in(tokens, helper.name, &[])?;
    let arguments = helper
        .arguments
        .and_then(|span| trees_in(tokens, span, &[]))
        .and_then(argument_contents)
        .unwrap_or_default();
    Some(HelperSource {
        path,
        arguments,
        span: helper.span,
    })
}

/// Lexes the file the invocation belongs to.
fn lex(session: &Session, target: Span) -> Option<Vec<Token>> {
    let file = session.source_map().file(target.file())?;
    let lexed = seal_lexer::lex(&file, session.diag(), session.interner());
    Some(lexed.tokens)
}

/// Returns the annotated item's range, extended over its written prefix.
///
/// `target` already covers the documentation, which is trivia and is therefore
/// not part of the token stream. The prefix tokens are recovered by walking back
/// from the declaration keyword until the previous declaration ends, which at
/// file scope is its closing brace or semicolon.
fn prefix_range(session: &Session, target: Span, item: Span, tokens: &[Token]) -> Span {
    let item_start = item.lo().to_u32();
    let at = tokens.partition_point(|token| token.span.lo().to_u32() < item_start);
    let prefix = prefix_start(tokens, at);
    let lo = tokens
        .get(prefix)
        .map_or(target.lo().to_u32(), |token| token.span.lo().to_u32())
        .min(target.lo().to_u32());
    session
        .source_map()
        .span(target.file(), lo..target.hi().to_u32())
        .unwrap_or(target)
}

/// Returns the index where the prefix before `start` begins.
///
/// The walk skips balanced brackets and stops at the end of the previous
/// declaration, so an attribute argument's braces never make the prefix escape
/// into the item above it.
fn prefix_start(tokens: &[Token], start: usize) -> usize {
    let mut index = start;
    let mut stack: Vec<TokenKind> = Vec::new();
    while index > 0 {
        let kind = tokens[index - 1].kind;
        match kind {
            TokenKind::RBrace if stack.is_empty() => break,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                stack.push(kind);
                index -= 1;
            }
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                if stack.pop().is_none() {
                    break;
                }
                index -= 1;
            }
            TokenKind::Comma | TokenKind::Semicolon if stack.is_empty() => break,
            _ => index -= 1,
        }
    }
    index
}

/// Returns the token trees whose spans lie inside `range`, excluding `removed`.
fn trees_in(tokens: &[Token], range: Span, removed: &[Span]) -> Option<Vec<TokenTree>> {
    let inside: Vec<Token> = tokens
        .iter()
        .copied()
        .filter(|token| token.kind != TokenKind::Eof)
        .filter(|token| range.contains_span(token.span))
        .filter(|token| {
            !removed
                .iter()
                .any(|removed| removed.contains_span(token.span))
        })
        .collect();
    let mut position = 0;
    let trees = parse_trees(&inside, &mut position, None)?;
    (position == inside.len()).then_some(trees)
}

/// Parses one level of token trees, stopping at `close` when it is present.
fn parse_trees(
    tokens: &[Token],
    position: &mut usize,
    close: Option<TokenKind>,
) -> Option<Vec<TokenTree>> {
    let mut trees = Vec::new();
    while let Some(token) = tokens.get(*position).copied() {
        if close == Some(token.kind) {
            *position += 1;
            return Some(trees);
        }
        let Some((delimiter, close_kind)) = opening(token.kind) else {
            if matches!(
                token.kind,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace
            ) {
                return None;
            }
            trees.push(TokenTree::Token(token));
            *position += 1;
            continue;
        };
        let open = token;
        *position += 1;
        let content = parse_trees(tokens, position, Some(close_kind))?;
        let close = tokens.get(position.saturating_sub(1)).copied()?;
        trees.push(TokenTree::Group {
            delimiter,
            open,
            close,
            tokens: content,
        });
    }
    close.is_none().then_some(trees)
}

/// Returns the delimiter and closing kind of an opening token.
fn opening(kind: TokenKind) -> Option<(Delimiter, TokenKind)> {
    match kind {
        TokenKind::LParen => Some((Delimiter::Paren, TokenKind::RParen)),
        TokenKind::LBracket => Some((Delimiter::Bracket, TokenKind::RBracket)),
        TokenKind::LBrace => Some((Delimiter::Brace, TokenKind::RBrace)),
        _ => None,
    }
}

/// Returns the contents of the argument group.
///
/// An attribute with no arguments has no group. A written group contributes its
/// inner trees, never its delimiters: the macro reads `@name(a, b)` as the same
/// stream a bang call reads from `name!(a, b)`.
fn argument_contents(trees: Vec<TokenTree>) -> Option<Vec<TokenTree>> {
    let [TokenTree::Group { tokens, .. }] = trees.as_slice() else {
        return None;
    };
    Some(tokens.clone())
}
