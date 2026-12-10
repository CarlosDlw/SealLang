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

use supermacro::cursor::Cursor;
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
use supermacro::raw::syntax_parse_cursor;
use supermacro::raw::syntax_parse_cursor_lossy;
use supermacro::raw::syntax_parse_lossy;
use supermacro::raw::syntax_span;
use supermacro::raw::syntax_text;
use supermacro::raw::syntax_tokens;
use supermacro::raw::syntax_valid;
use supermacro::raw::view_attribute_arguments;
use supermacro::raw::view_attribute_name;
use supermacro::raw::view_attributes;
use supermacro::raw::view_body;
use supermacro::raw::view_cast;
use supermacro::raw::view_detail;
use supermacro::raw::view_field_shape;
use supermacro::raw::view_fields;
use supermacro::raw::view_generics;
use supermacro::raw::view_items;
use supermacro::raw::view_name;
use supermacro::raw::view_params;
use supermacro::raw::view_path_segments;
use supermacro::raw::view_return_type;
use supermacro::raw::view_self_type;
use supermacro::raw::view_target_type;
use supermacro::raw::view_trait_path;
use supermacro::raw::view_type_syntax;
use supermacro::raw::view_value;
use supermacro::raw::view_variants;
use supermacro::raw::view_visibility;
use supermacro::stream::TokenStream;
use supermacro::token::Token;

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
  /// `7` block, `8` path, `9` field, `10` variant, `11` parameter, `12` generic
  /// parameter, `13` where clause, `14` attribute.
  @macro_helper
  public func parse(kind: usize, stream: TokenStream) -> Node {
    Node::from_handle(syntax_parse(kind, stream.handle()))
  }

  /// Parses one construct from `cursor` and advances past it.
  ///
  /// The kinds are the [`Node::parse`] tags. The cursor moves by the top-level
  /// tokens the construct consumed, so tokens after it stay for the caller. A
  /// parse that fails is refused with the parser's message and span, and the
  /// cursor keeps its position.
  @macro_helper
  public func parse_cursor(kind: usize, cursor: *Cursor) -> Node {
    Node::from_handle(syntax_parse_cursor(kind, cursor.handle()))
  }

  /// Parses one construct from `cursor`, keeping an error node on failure.
  ///
  /// A failed parse does not advance the cursor. The returned node is
  /// `NodeKind` tag `35` and carries the parser's message and span through
  /// `error_message` and `error_span`, which is what turns a parse failure into
  /// a `ParseError` value instead of an abort.
  @macro_helper
  public func parse_cursor_lossy(kind: usize, cursor: *Cursor) -> Node {
    Node::from_handle(syntax_parse_cursor_lossy(kind, cursor.handle()))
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

  /// Casts the node to the view named by `tag`.
  ///
  /// A node of another kind yields an invalid handle; `valid` reports it.
  @macro_helper
  public func cast(self: *Node, tag: usize) -> Node {
    Node::from_handle(view_cast((*self).handle, tag))
  }

  /// Returns the token holding the declaration's or member's name.
  @macro_helper
  public func name(self: *Node) -> Token {
    Token::from_handle(view_name((*self).handle))
  }

  /// Returns the written visibility: `0` private, `1` internal, `2` public.
  ///
  /// A declaration that wrote none reports `3`.
  @macro_helper
  public func visibility(self: *Node) -> usize {
    view_visibility((*self).handle)
  }

  /// Returns the node's attributes, in source order.
  @macro_helper
  public func attributes(self: *Node) -> NodeList {
    NodeList::from_handle(view_attributes((*self).handle))
  }

  /// Returns the node's generic parameters, in declaration order.
  ///
  /// Each entry is a parameter, so `name` reads its identifier. A declaration
  /// that wrote no parameter list yields an empty list.
  @macro_helper
  public func generics(self: *Node) -> NodeList {
    NodeList::from_handle(view_generics((*self).handle))
  }

  /// Returns a struct's, union's, or variant's fields, in declaration order.
  ///
  /// A named field and a positional one are both members, so a variant's
  /// payload reads the same way whichever shape it declares.
  @macro_helper
  public func fields(self: *Node) -> NodeList {
    NodeList::from_handle(view_fields((*self).handle))
  }

  /// Returns a variant's payload shape: `0` unit, `1` tuple, `2` named.
  @macro_helper
  public func field_shape(self: *Node) -> usize {
    view_field_shape((*self).handle)
  }

  /// Returns an enum's variants, in declaration order.
  @macro_helper
  public func variants(self: *Node) -> NodeList {
    NodeList::from_handle(view_variants((*self).handle))
  }

  /// Returns a function's parameters, in declaration order.
  @macro_helper
  public func params(self: *Node) -> NodeList {
    NodeList::from_handle(view_params((*self).handle))
  }

  /// Returns a function's declared return type, or an invalid handle.
  @macro_helper
  public func return_type(self: *Node) -> Node {
    Node::from_handle(view_return_type((*self).handle))
  }

  /// Returns a function's body block, or an invalid handle.
  @macro_helper
  public func body(self: *Node) -> Node {
    Node::from_handle(view_body((*self).handle))
  }

  /// Returns a trait's, impl's, or extern block's items, in source order.
  @macro_helper
  public func items(self: *Node) -> NodeList {
    NodeList::from_handle(view_items((*self).handle))
  }

  /// Returns an impl's self type.
  @macro_helper
  public func self_type(self: *Node) -> Node {
    Node::from_handle(view_self_type((*self).handle))
  }

  /// Returns an impl's trait path as a stream, or an empty stream.
  @macro_helper
  public func trait_path(self: *Node) -> TokenStream {
    TokenStream::from_handle(view_trait_path((*self).handle))
  }

  /// Returns a type alias's target type.
  @macro_helper
  public func target_type(self: *Node) -> Node {
    Node::from_handle(view_target_type((*self).handle))
  }

  /// Returns a const's or static's value expression.
  @macro_helper
  public func value(self: *Node) -> Node {
    Node::from_handle(view_value((*self).handle))
  }

  /// Returns a field's, parameter's, or const's type.
  @macro_helper
  public func type_syntax(self: *Node) -> Node {
    Node::from_handle(view_type_syntax((*self).handle))
  }

  /// Returns an attribute's name token.
  @macro_helper
  public func attribute_name(self: *Node) -> Token {
    Token::from_handle(view_attribute_name((*self).handle))
  }

  /// Returns an attribute's argument list as a stream, or an empty stream.
  @macro_helper
  public func attribute_arguments(self: *Node) -> TokenStream {
    TokenStream::from_handle(view_attribute_arguments((*self).handle))
  }

  /// Returns a path's segments, in source order.
  @macro_helper
  public func path_segments(self: *Node) -> NodeList {
    NodeList::from_handle(view_path_segments((*self).handle))
  }

  /// Returns the finer kind of an expression, type, or pattern node.
  @macro_helper
  public func view_detail(self: *Node) -> *str {
    view_detail((*self).handle)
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
