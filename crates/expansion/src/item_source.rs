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
//!
//! # One lex per file
//!
//! A rebuild starts from the tokens of the whole file, because the item's prefix —
//! its modifiers, the position of its documentation, the attributes it kept — is
//! recovered by walking back from the declaration. Lexing is a pure function of a
//! file's text, and a build registers that text once, so [`Lexed`] keeps the
//! tokens of every file this build has already lexed for this purpose. A drain of
//! two hundred derives over one file therefore lexes it once.

use std::sync::{Arc, Mutex};

use seal_ast::{Delimiter, TokenTree};
use seal_hash::FxHashMap;
use seal_hir::{AttributeInvocation, DeriveInvocation, HelperMember, HelperMemberKind};
use seal_lexer::{Token, TokenKind};
use seal_span::{FileId, Span};

use crate::context::EngineContext;

/// The tokens and spans one item invocation passes to its macro.
pub struct InvocationSource {
    /// The item, with the consumed attributes removed.
    pub target: Vec<TokenTree>,
    /// The derive's name, or nothing for an attribute.
    pub name: Vec<TokenTree>,
    /// The argument group's contents, without the parentheses.
    pub arguments: Vec<TokenTree>,
    /// The helper attributes the derive group claimed, by position.
    pub helpers: Vec<(HelperMemberKind, HelperSource)>,
    /// The span the macro reads as the invocation's own.
    pub span: Span,
}

/// One helper attribute, as source tokens.
pub struct HelperSource {
    /// The attribute's path tokens.
    pub path: Vec<TokenTree>,
    /// The argument group's contents, without the parentheses.
    pub arguments: Vec<TokenTree>,
    /// The span from `@` through the end of the attribute.
    pub span: Span,
}

/// The tokens of every file this build has already lexed for one item rebuild.
///
/// The tokens of a file never change within a build: a source map registers a
/// file's text once, and an edit registers another file. The table is shared by
/// every thread that rebuilds an item, so a batch of invocations over one file
/// lexes it once even when the workers run in parallel.
#[derive(Debug, Default)]
pub struct Lexed {
    /// The tokens of each file, by id.
    files: Mutex<FxHashMap<FileId, Arc<[Token]>>>,
}

impl Lexed {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the tokens of the file `target` belongs to.
    ///
    /// `None` means the source map no longer has the file, which is an internal
    /// invariant: the invocation came from a parsed file in this session.
    pub fn tokens(&self, engine: &EngineContext<'_>, target: Span) -> Option<Arc<[Token]>> {
        let id = target.file();
        if let Some(tokens) = self
            .files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&id)
        {
            return Some(Arc::clone(tokens));
        }
        let file = engine.source_map().file(id)?;
        let lexed = seal_lexer::lex(&file, engine.diag(), engine.interner());
        let tokens: Arc<[Token]> = lexed.tokens.into();
        // Two workers may lex the same file at the same time; whichever arrives
        // first is kept, and both produce the same tokens, so the second insert
        // costs a clone and changes nothing.
        self.files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, Arc::clone(&tokens));
        Some(tokens)
    }

    /// Returns how many files have been lexed, for tests and reports.
    pub fn len(&self) -> usize {
        self.files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Returns `true` when no file has been lexed.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Returns the source tokens of one attribute invocation.
///
/// `None` means the source map no longer has the file, which is an internal
/// invariant: the invocation came from a parsed file in this session.
pub fn attribute(
    engine: &EngineContext<'_>,
    invocation: AttributeInvocation,
    lexed: &Lexed,
) -> Option<InvocationSource> {
    let lexed = lexed.tokens(engine, invocation.target)?;
    let mut removed = vec![invocation.attribute];
    removed.extend(invocation.derive_group);
    removed.extend(invocation.helpers.iter().map(|helper| helper.span));
    let target = trees_in(
        &lexed,
        prefix_range(engine, invocation.target, invocation.item, &lexed),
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
pub fn derive(
    engine: &EngineContext<'_>,
    invocation: DeriveInvocation,
    lexed: &Lexed,
) -> Option<InvocationSource> {
    let lexed = lexed.tokens(engine, invocation.target)?;
    let removed: Vec<Span> = std::iter::once(invocation.group)
        .chain(invocation.helpers.iter().map(|helper| helper.span))
        .collect();
    let target = trees_in(
        &lexed,
        prefix_range(engine, invocation.target, invocation.item, &lexed),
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

/// Returns the annotated item's range, extended over its written prefix.
///
/// `target` already covers the documentation, which is trivia and is therefore
/// not part of the token stream. The prefix tokens are recovered by walking back
/// from the declaration keyword until the previous declaration ends, which at
/// file scope is its closing brace or semicolon.
fn prefix_range(engine: &EngineContext<'_>, target: Span, item: Span, tokens: &[Token]) -> Span {
    let item_start = item.lo().to_u32();
    let at = tokens.partition_point(|token| token.span.lo().to_u32() < item_start);
    let prefix = prefix_start(tokens, at);
    let lo = tokens
        .get(prefix)
        .map_or(target.lo().to_u32(), |token| token.span.lo().to_u32())
        .min(target.lo().to_u32());
    engine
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_diagnostics::SilentEmitter;
    use seal_session::{Options, Session};
    use seal_span::FileName;

    use crate::EngineContext;
    use crate::item_source::Lexed;

    /// Builds a session with one file holding `source`.
    fn session(source: &str) -> Session {
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("a default session is valid");
        session
            .source_map()
            .add_file(FileName::real("items.sl"), source.to_owned())
            .expect("a file");
        session
    }

    #[test]
    fn one_file_is_lexed_once_however_many_items_are_rebuilt() {
        let session = session("struct A; struct B;");
        let context = EngineContext::from_session(&session);
        let map = session.source_map();
        let file = map.files().pop().expect("the registered file").0;
        let lexed = Lexed::new();
        let first = lexed
            .tokens(&context, map.span(file, 0..1).expect("a span"))
            .expect("tokens");
        let second = lexed
            .tokens(&context, map.span(file, 9..10).expect("a span"))
            .expect("tokens");
        assert!(
            Arc::ptr_eq(&first, &second),
            "a second rebuild of the same file reuses the first lex"
        );
        assert_eq!(lexed.len(), 1);
        assert!(
            first
                .iter()
                .any(|token| token.kind == seal_lexer::TokenKind::Struct)
        );
    }

    #[test]
    fn two_files_are_lexed_separately() {
        let session = session("struct A;");
        session
            .source_map()
            .add_file(FileName::real("other.sl"), "struct B;".to_owned())
            .expect("a second file");
        let context = EngineContext::from_session(&session);
        let map = session.source_map();
        let files = map.files();
        let lexed = Lexed::new();
        for (file, _) in &files {
            lexed
                .tokens(&context, map.span(*file, 0..1).expect("a span"))
                .expect("tokens");
        }
        assert_eq!(lexed.len(), files.len());
    }
}
