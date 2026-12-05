//! The lossless syntax tree a macro reads.
//!
//! A token stream says which tokens an expansion produced, but not which
//! declaration, member, statement, expression, type, or pattern they belong to.
//! A [`Node`] is one such construct: the compiler already parsed it, and this
//! surface exposes the parse without a second parser. A node carries the exact
//! tokens it covers, so `text` reproduces a source-backed declaration byte for
//! byte, comments included, and prints a generated one canonically.
//!
//! Handles are opaque and belong to one invocation. A node from another
//! expansion is stale, a number a body made up is invalid, and both are refused
//! at the boundary (`E2328`) rather than read.
//!
//! Reading source text is the `source` capability. Everything else here is
//! `emit`, which a macro has by default.

module supermacro::syntax;

use supermacro::raw::syntax_children;
use supermacro::raw::syntax_decl;
use supermacro::raw::syntax_decl_lossy;
use supermacro::raw::syntax_detail;
use supermacro::raw::syntax_error_message;
use supermacro::raw::syntax_error_span;
use supermacro::raw::syntax_kind;
use supermacro::raw::syntax_list_at;
use supermacro::raw::syntax_list_len;
use supermacro::raw::syntax_parent;
use supermacro::raw::syntax_parse;
use supermacro::raw::syntax_parse_lossy;
use supermacro::raw::syntax_span;
use supermacro::raw::syntax_text;
use supermacro::raw::syntax_tokens;
use supermacro::raw::syntax_valid;
use supermacro::stream::TokenStream;

/// The stable tag of a node kind.
///
/// The numbers are the compiler's contract and are append-only: a new construct
/// takes the next tag and never renumbers an existing one. A tag a later
/// compiler adds is preserved here, so a body can compare it without failing.
public struct NodeKind {
  tag: usize,
}

// A kind is a number, so copying one copies the number.
impl Copy for NodeKind {}

impl NodeKind {
  /// Wraps the stable tag a node reports.
  public func of(tag: usize) -> NodeKind {
    NodeKind { tag: tag }
  }

  /// Returns the stable tag.
  public func tag(self: *NodeKind) -> usize {
    (*self).tag
  }

  /// Returns whether the kind names a declaration.
  public func is_declaration(self: *NodeKind) -> bool {
    let tag = (*self).tag;
    tag == 1
      || tag == 2
      || tag == 3
      || tag == 4
      || tag == 5
      || tag == 6
      || tag == 7
      || tag == 8
      || tag == 9
      || tag == 10
      || tag == 11
      || tag == 12
      || tag == 13
      || tag == 14
      || tag == 15
      || tag == 16
      || tag == 17
      || tag == 18
      || tag == 19
      || tag == 20
      || tag == 35
      || tag == 37
  }
}

/// One node of a lossless syntax tree.
public struct Node {
  handle: usize,
}

// A node is a handle, so copying one copies the number, not the tree.
impl Copy for Node {}

impl Node {
  /// Wraps the handle an operation returned.
  public func from_handle(handle: usize) -> Node {
    Node { handle: handle }
  }

  /// Returns the handle the node is known by.
  public func handle(self: *Node) -> usize {
    (*self).handle
  }

  /// Parses one item and returns its root.
  ///
  /// A trailing token, an empty stream, or a syntax error is refused at the
  /// boundary with the parser's message and span.
  @macro_helper
  public func decl(stream: TokenStream) -> Node {
    Node::from_handle(syntax_decl(stream.handle()))
  }

  /// Parses one item, keeping an error node when it does not parse.
  @macro_helper
  public func decl_lossy(stream: TokenStream) -> Node {
    Node::from_handle(syntax_decl_lossy(stream.handle()))
  }

  /// Parses `stream` as one construct of the grammar named by `kind`.
  ///
  /// `1` item, `2` items, `3` type, `4` expression, `5` pattern, `6` statement,
  /// `7` block, `8` path.
  @macro_helper
  public func parse(kind: usize, stream: TokenStream) -> Node {
    Node::from_handle(syntax_parse(kind, stream.handle()))
  }

  /// Parses a construct, keeping an error node when it does not parse.
  @macro_helper
  public func parse_lossy(kind: usize, stream: TokenStream) -> Node {
    Node::from_handle(syntax_parse_lossy(kind, stream.handle()))
  }

  /// Returns the node's kind.
  @macro_helper
  public func kind(self: *Node) -> NodeKind {
    NodeKind::of(syntax_kind((*self).handle))
  }

  /// Returns the finer kind of an expression, type, or pattern.
  ///
  /// A declaration or member has no detail, and the result is empty for it.
  @macro_helper
  public func detail(self: *Node) -> *str {
    syntax_detail((*self).handle)
  }

  /// Returns a span covering the node's tokens.
  @macro_helper
  public func span(self: *Node) -> usize {
    syntax_span((*self).handle)
  }

  /// Returns the node's source text, or its canonical spelling.
  ///
  /// Reading source text is the `source` capability.
  @macro_helper
  public func text(self: *Node) -> *str {
    syntax_text((*self).handle)
  }

  /// Returns the tokens the node covers.
  @macro_helper
  public func tokens(self: *Node) -> TokenStream {
    TokenStream::from_handle(syntax_tokens((*self).handle))
  }

  /// Returns the node's children, in source order.
  @macro_helper
  public func children(self: *Node) -> NodeList {
    NodeList::from_handle(syntax_children((*self).handle))
  }

  /// Returns the node that contains this one.
  ///
  /// A root has no parent; the result is an invalid handle, which `valid`
  /// reports as `false`.
  @macro_helper
  public func parent(self: *Node) -> Node {
    Node::from_handle(syntax_parent((*self).handle))
  }

  /// Returns whether the handle names a live node.
  @macro_helper
  public func valid(self: *Node) -> bool {
    syntax_valid((*self).handle)
  }

  /// Returns the span of the first parse failure in a lossy tree.
  @macro_helper
  public func error_span(self: *Node) -> usize {
    syntax_error_span((*self).handle)
  }

  /// Returns the parser's message from a lossy tree.
  @macro_helper
  public func error_message(self: *Node) -> *str {
    syntax_error_message((*self).handle)
  }
}

/// A list of nodes, in source order.
public struct NodeList {
  handle: usize,
}

// A list is a handle, so copying one copies the number, not the entries.
impl Copy for NodeList {}

impl NodeList {
  /// Wraps the handle an operation returned.
  public func from_handle(handle: usize) -> NodeList {
    NodeList { handle: handle }
  }

  /// Returns how many nodes the list holds.
  @macro_helper
  public func len(self: *NodeList) -> usize {
    syntax_list_len((*self).handle)
  }

  /// Returns the node at `index`.
  ///
  /// An index at or past the end is refused at the boundary (`E2328`).
  @macro_helper
  public func at(self: *NodeList, index: usize) -> Node {
    Node::from_handle(syntax_list_at((*self).handle, index))
  }
}

/// A type whose value is a syntax node.
///
/// The views implement this so a macro can accept any node and still read the
/// common surface: its tokens, its text, and its children.
public trait NodeView {
  /// Returns the node the value wraps.
  func node(self: *Self) -> Node;
}
