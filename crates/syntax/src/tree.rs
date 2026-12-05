//! The lossless tree over one fragment.
//!
//! A [`Tree`] owns the fragment's tokens and a node for every construct the AST
//! exposes. Each node carries a token range into the fragment's own vector; the
//! ranges are exact even when every token has the same source span, which is
//! what a macro expansion produces.
//!
//! The tree is built by parsing the fragment's tokens once more with synthetic
//! spans that equal the token indices. The grammar does not read span values,
//! so the second parse produces the same nodes in the same order; the synthetic
//! spans then give every node its exact token range without threading a recorder
//! through two hundred declaration, expression, type, and pattern sites. The
//! real tokens are the ones the tree prints and the spans it reports.

use std::io;
use std::sync::{Arc, Mutex};

use seal_ast::{ExtentKey, Extents, TokenRange};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_lexer::Token;
use seal_parser::{FragmentError, FragmentKind, parse_fragment};
use seal_span::{FileName, SourceMap, Span};
use seal_symbol::Interner;

use crate::kind::NodeKind;
use crate::walk;

/// One node in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(u32);

impl NodeId {
    /// Creates a node id from its index.
    #[inline]
    pub const fn from_u32(index: u32) -> Self {
        Self(index)
    }

    /// Returns the index.
    #[inline]
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// Everything the tree knows about one node.
#[derive(Clone, Debug)]
pub struct NodeData {
    /// What the node is.
    pub kind: NodeKind,
    /// The finer form of an expression, type, or pattern.
    pub detail: Option<seal_symbol::Symbol>,
    /// The tokens the node covers.
    pub range: TokenRange,
    /// The source range of those tokens.
    pub span: Span,
    /// The node that contains this one, if any.
    pub parent: Option<NodeId>,
    /// The node's children, in source order.
    pub children: Vec<NodeId>,
    /// The token holding the declaration's or member's name.
    pub name: Option<TokenRange>,
    /// The written visibility: `0` private, `1` internal, `2` public.
    pub visibility: Option<u8>,
    /// A variant's payload shape: `0` unit, `1` tuple, `2` named.
    pub shape: Option<u8>,
    /// An attribute's argument list.
    pub arguments: Option<TokenRange>,
}

impl NodeData {
    /// Returns whether the node covers no token.
    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }
}

/// The first parse failure, kept so an error node can report it.
#[derive(Clone, Debug)]
pub struct ErrorInfo {
    /// Where the parser stopped.
    pub span: Span,
    /// The parser's message.
    pub message: String,
}

/// A lossless tree over one fragment.
#[derive(Clone, Debug)]
pub struct Tree {
    nodes: Vec<NodeData>,
    roots: Vec<NodeId>,
    tokens: Vec<Token>,
    extents: Extents,
    error: Option<ErrorInfo>,
}

impl Tree {
    /// Parses `tokens` as `kind` and builds the tree.
    ///
    /// Returns the parser's first failure as a value. The token ranges are not
    /// available for invalid input; [`Tree::build_lossy`] keeps a tree with one
    /// error node instead.
    pub fn build(
        kind: FragmentKind,
        tokens: &[Token],
        interner: &Interner,
    ) -> Result<Self, FragmentError> {
        let (fragment, error) = parse_shadow(kind, tokens, interner);
        if let Some(error) = error {
            return Err(FragmentError {
                span: error.span,
                message: error.message,
            });
        }
        Ok(Self::from_fragment(&fragment, tokens, interner))
    }

    /// Parses `tokens` as `kind` and keeps whatever the parser produced.
    ///
    /// A failure yields a tree whose only node is an error covering the whole
    /// fragment; the caller can read the message through [`Tree::error`].
    pub fn build_lossy(kind: FragmentKind, tokens: &[Token], interner: &Interner) -> Self {
        let (fragment, error) = parse_shadow(kind, tokens, interner);
        if let Some(error) = error {
            return Self::error_tree(tokens, error);
        }
        Self::from_fragment(&fragment, tokens, interner)
    }

    /// Returns the fragment's roots, in source order.
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    /// Returns the tokens the tree owns.
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// Returns the node with this id.
    pub fn node(&self, id: NodeId) -> Option<&NodeData> {
        self.nodes.get(id.index() as usize)
    }

    /// Returns the children of `id`, in source order.
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.node(id).map_or(&[], |node| node.children.as_slice())
    }

    /// Returns the kind of `id`.
    pub fn kind(&self, id: NodeId) -> Option<NodeKind> {
        self.node(id).map(|node| node.kind)
    }

    /// Returns the detail of `id`, when it is an expression, type, or pattern.
    pub fn detail(&self, id: NodeId) -> Option<seal_symbol::Symbol> {
        self.node(id).and_then(|node| node.detail)
    }

    /// Returns the token range of `id`.
    pub fn range(&self, id: NodeId) -> Option<TokenRange> {
        self.node(id).map(|node| node.range)
    }

    /// Returns the source span of `id`.
    pub fn span(&self, id: NodeId) -> Option<Span> {
        self.node(id).map(|node| node.span)
    }

    /// Returns the tokens `id` covers.
    pub fn tokens_of(&self, id: NodeId) -> Option<&[Token]> {
        let range = self.range(id)?;
        let lo = range.lo() as usize;
        let hi = range.hi() as usize;
        self.tokens.get(lo..hi)
    }

    /// Returns the tokens inside `range`.
    pub fn tokens_of_range(&self, range: TokenRange) -> Option<&[Token]> {
        self.tokens.get(range.lo() as usize..range.hi() as usize)
    }

    /// Returns the recorded extents, keyed by AST node.
    pub fn extents(&self) -> &Extents {
        &self.extents
    }

    /// Returns the extent of one AST node, when the tree recorded it.
    pub fn extent(&self, key: ExtentKey) -> Option<TokenRange> {
        self.extents.get(key)
    }

    /// Returns the first parse failure, when the tree is lossy.
    pub fn error(&self) -> Option<&ErrorInfo> {
        self.error.as_ref()
    }

    /// Returns whether the tree holds no node.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Builds a tree from a parsed fragment and the real tokens.
    fn from_fragment(
        fragment: &seal_parser::Fragment,
        tokens: &[Token],
        interner: &Interner,
    ) -> Self {
        let (raw, extents) = walk::collect(&fragment.root, &fragment.ast, tokens, interner);
        let mut order: Vec<usize> = (0..raw.len()).collect();
        order.sort_by(|&left, &right| {
            let left = raw[left].range;
            let right = raw[right].range;
            left.lo()
                .cmp(&right.lo())
                .then(right.hi().cmp(&left.hi()))
                .then(left.cmp(&right))
        });

        let mut nodes: Vec<NodeData> = raw
            .iter()
            .map(|node| NodeData {
                kind: node.kind,
                detail: node.detail,
                range: node.range,
                span: span_of(tokens, node.range),
                parent: None,
                children: Vec::new(),
                name: node.name,
                visibility: node.visibility,
                shape: node.shape,
                arguments: node.arguments,
            })
            .collect();

        let mut stack: Vec<usize> = Vec::new();
        for index in order {
            let range = nodes[index].range;
            while let Some(&top) = stack.last() {
                let outer = nodes[top].range;
                let contains = outer.contains_range(range);
                if contains {
                    break;
                }
                stack.pop();
            }
            if let Some(&parent) = stack.last() {
                nodes[index].parent = Some(NodeId::from_u32(parent as u32));
            }
            stack.push(index);
        }

        for index in 0..nodes.len() {
            if let Some(parent) = nodes[index].parent {
                nodes[parent.index() as usize]
                    .children
                    .push(NodeId::from_u32(index as u32));
            }
        }

        let roots: Vec<NodeId> = (0..nodes.len())
            .filter(|index| nodes[*index].parent.is_none())
            .map(|index| NodeId::from_u32(index as u32))
            .collect();

        Self {
            nodes,
            roots,
            tokens: tokens.to_vec(),
            extents,
            error: None,
        }
    }

    fn error_tree(tokens: &[Token], error: ErrorInfo) -> Self {
        let range = TokenRange::new(0, tokens.len() as u32);
        let span = span_of(tokens, range);
        Self {
            nodes: vec![NodeData {
                kind: NodeKind::Error,
                detail: None,
                range,
                span,
                parent: None,
                children: Vec::new(),
                name: None,
                visibility: None,
                shape: None,
                arguments: None,
            }],
            roots: vec![NodeId::from_u32(0)],
            tokens: tokens.to_vec(),
            extents: Extents::new(),
            error: Some(error),
        }
    }
}

/// Returns the source span covering a token range.
fn span_of(tokens: &[Token], range: TokenRange) -> Span {
    let lo = range.lo() as usize;
    let hi = range.hi() as usize;
    match (tokens.get(lo), tokens.get(hi.saturating_sub(1))) {
        (Some(first), Some(last)) => first.span.cover(last.span),
        _ => Span::default(),
    }
}

/// Captures the first diagnostic of a silent parse.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Option<Diagnostic>>>);

impl Emitter for Capture {
    fn emit(&mut self, diagnostic: &Diagnostic, _source_map: &SourceMap) -> io::Result<()> {
        let mut slot = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if slot.is_none() {
            *slot = Some(diagnostic.clone());
        }
        Ok(())
    }
}

/// Parses a fragment whose token spans are the token indices.
///
/// The grammar reads kinds, not span values, so the AST has the same shape as
/// the one the fragment's real parse produced. The synthetic file exists only
/// to give `Span` valid bounds; nothing reads its text.
fn parse_shadow(
    kind: FragmentKind,
    tokens: &[Token],
    interner: &Interner,
) -> (seal_parser::Fragment, Option<ErrorInfo>) {
    let map = Arc::new(SourceMap::new());
    let text = "x".repeat(tokens.len() + 1);
    let file = map
        .add_file(FileName::virtual_name("<fragment>"), text)
        .expect("a synthetic fragment file registers");
    let synthetic: Vec<Token> = tokens
        .iter()
        .enumerate()
        .map(|(index, token)| {
            let lo = index as u32;
            let span = map
                .span(file, lo..lo + 1)
                .expect("a synthetic token span is inside the file");
            Token {
                kind: token.kind,
                span,
                preceded_by_newline: token.preceded_by_newline,
                ctx: token.ctx,
            }
        })
        .collect();

    let capture = Capture::default();
    let dcx = DiagCtxt::new(Box::new(capture.clone()), Arc::clone(&map));
    let fragment = parse_fragment(kind, &synthetic, &dcx, interner);
    let diagnostic = capture
        .0
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let error = diagnostic.map(|diagnostic| {
        let index = diagnostic
            .labels()
            .first()
            .map_or(0, |label| label.span.lo().to_u32() as usize);
        let span = tokens
            .get(index)
            .map_or_else(Span::default, |token| token.span);
        ErrorInfo {
            span,
            message: diagnostic.message().to_owned(),
        }
    });
    (fragment, error)
}
