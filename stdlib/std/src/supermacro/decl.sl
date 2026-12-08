//! Typed views of the declarations a macro reads or rebuilds.
//!
//! A [`Node`] says what a declaration is and which tokens it covers. A view
//! casts the node to one kind and then reads the parts through the node's
//! accessors: a struct's fields, a function's parameters and return type, an
//! impl's self type and trait. A cast never reparses, so reading a declaration
//! costs no additional parse.
//!
//! [`Decl`] is the sum of the declaration views. A node of another kind, or a
//! lossy error node, becomes [`UnknownDecl`] instead of failing: a macro that
//! walks an item list can skip what it does not understand.

module supermacro::decl;

use core::result::Result;
use supermacro::raw::builder_attribute;
use supermacro::raw::builder_build;
use supermacro::raw::builder_error_rule;
use supermacro::raw::builder_error_span;
use supermacro::raw::builder_new;
use supermacro::raw::builder_push;
use supermacro::raw::builder_visibility;
use supermacro::raw::items_build;
use supermacro::raw::items_new;
use supermacro::raw::items_push;
use supermacro::raw::query_kind;
use supermacro::raw::query_message;
use supermacro::raw::query_resolve_type;
use supermacro::raw::query_span;
use supermacro::raw::query_ty;
use supermacro::raw::syntax_error_message;
use supermacro::raw::syntax_error_span;
use supermacro::raw::syntax_kind;
use supermacro::raw::syntax_span;
use supermacro::raw::token_empty;
use supermacro::cursor::Cursor;
use supermacro::expansion::Expansion;
use supermacro::ident::Ident;
use supermacro::mode::Items;
use supermacro::parse::Parse;
use supermacro::parse::ParseError;
use supermacro::quote::quote_join;
use supermacro::quote::quote_text;
use supermacro::ty::QueryError;
use supermacro::ty::Ty;
use supermacro::stream::TokenStream;
use supermacro::token::Token;
use supermacro::syntax::Node;
use supermacro::syntax::NodeView;

/// A refused cast, with the kind it expected and the kind it found.
public struct ViewError {
  expected: usize,
  found: usize,
}

impl Copy for ViewError {}

impl ViewError {
  /// Records the expected and found kind tags.
  public func of(expected: usize, found: usize) -> ViewError {
    ViewError { expected: expected, found: found }
  }

  /// Returns the kind tag the cast expected.
  public func expected(self: *ViewError) -> usize {
    (*self).expected
  }

  /// Returns the kind tag the node has.
  public func found(self: *ViewError) -> usize {
    (*self).found
  }
}

/// A node that is not one of the declaration views.
public struct UnknownDecl {
  node: Node,
}

impl Copy for UnknownDecl {}

impl NodeView for UnknownDecl {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl UnknownDecl {
  /// Wraps a node no view claims.
  public func of(node: Node) -> UnknownDecl {
    UnknownDecl { node: node }
  }

  /// Returns the wrapped node.
  public func node(self: *UnknownDecl) -> Node {
    (*self).node
  }

  /// Returns whether the wrapped node is a live node.
  @macro_helper
  public func valid(self: *UnknownDecl) -> bool {
    (*self).node.valid()
  }
}

/// A struct declaration.
public struct StructView {
  node: Node,
}

impl Copy for StructView {}

impl NodeView for StructView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl StructView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> StructView {
    StructView { node: node.cast(1) }
  }

  /// Starts a builder anchored at this declaration's name.
  @macro_helper
  public func builder(self: *StructView) -> StructBuilder {
    StructBuilder::of(Ident::from_token((*self).node.name()))
  }

  /// Returns the wrapped node.
  public func node(self: *StructView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *StructView) -> bool {
    (*self).node.valid()
  }
}

/// An enum declaration.
public struct EnumView {
  node: Node,
}

impl Copy for EnumView {}

impl NodeView for EnumView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl EnumView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> EnumView {
    EnumView { node: node.cast(2) }
  }

  /// Starts a builder anchored at this declaration's name.
  @macro_helper
  public func builder(self: *EnumView) -> EnumBuilder {
    EnumBuilder::of(Ident::from_token((*self).node.name()))
  }

  /// Returns the wrapped node.
  public func node(self: *EnumView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *EnumView) -> bool {
    (*self).node.valid()
  }
}

/// A union declaration.
public struct UnionView {
  node: Node,
}

impl Copy for UnionView {}

impl NodeView for UnionView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl UnionView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> UnionView {
    UnionView { node: node.cast(3) }
  }

  /// Starts a builder anchored at this declaration's name.
  @macro_helper
  public func builder(self: *UnionView) -> UnionBuilder {
    UnionBuilder::of(Ident::from_token((*self).node.name()))
  }

  /// Returns the wrapped node.
  public func node(self: *UnionView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *UnionView) -> bool {
    (*self).node.valid()
  }
}

/// A function declaration.
public struct FuncView {
  node: Node,
}

impl Copy for FuncView {}

impl NodeView for FuncView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl FuncView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> FuncView {
    FuncView { node: node.cast(4) }
  }

  /// Starts a builder anchored at this declaration's name.
  @macro_helper
  public func builder(self: *FuncView) -> FuncBuilder {
    FuncBuilder::of(Ident::from_token((*self).node.name()))
  }

  /// Returns the wrapped node.
  public func node(self: *FuncView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *FuncView) -> bool {
    (*self).node.valid()
  }
}

/// A trait declaration.
public struct TraitView {
  node: Node,
}

impl Copy for TraitView {}

impl NodeView for TraitView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl TraitView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> TraitView {
    TraitView { node: node.cast(5) }
  }

  /// Starts a builder anchored at this declaration's name.
  @macro_helper
  public func builder(self: *TraitView) -> TraitBuilder {
    TraitBuilder::of(Ident::from_token((*self).node.name()))
  }

  /// Returns the wrapped node.
  public func node(self: *TraitView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *TraitView) -> bool {
    (*self).node.valid()
  }
}

/// An impl block.
public struct ImplView {
  node: Node,
}

impl Copy for ImplView {}

impl NodeView for ImplView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl ImplView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> ImplView {
    ImplView { node: node.cast(6) }
  }

  /// Returns the wrapped node.
  public func node(self: *ImplView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *ImplView) -> bool {
    (*self).node.valid()
  }
}

/// A const declaration.
public struct ConstView {
  node: Node,
}

impl Copy for ConstView {}

impl NodeView for ConstView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl ConstView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> ConstView {
    ConstView { node: node.cast(7) }
  }

  /// Returns the wrapped node.
  public func node(self: *ConstView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *ConstView) -> bool {
    (*self).node.valid()
  }
}

/// A static declaration.
public struct StaticView {
  node: Node,
}

impl Copy for StaticView {}

impl NodeView for StaticView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl StaticView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> StaticView {
    StaticView { node: node.cast(8) }
  }

  /// Returns the wrapped node.
  public func node(self: *StaticView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *StaticView) -> bool {
    (*self).node.valid()
  }
}

/// A type alias declaration.
public struct TypeAliasView {
  node: Node,
}

impl Copy for TypeAliasView {}

impl NodeView for TypeAliasView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl TypeAliasView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> TypeAliasView {
    TypeAliasView { node: node.cast(9) }
  }

  /// Starts a builder anchored at this declaration's name.
  @macro_helper
  public func builder(self: *TypeAliasView) -> TypeAliasBuilder {
    TypeAliasBuilder::of(Ident::from_token((*self).node.name()))
  }

  /// Returns the wrapped node.
  public func node(self: *TypeAliasView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *TypeAliasView) -> bool {
    (*self).node.valid()
  }
}

/// A use declaration.
public struct UseView {
  node: Node,
}

impl Copy for UseView {}

impl NodeView for UseView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl UseView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> UseView {
    UseView { node: node.cast(10) }
  }

  /// Returns the wrapped node.
  public func node(self: *UseView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *UseView) -> bool {
    (*self).node.valid()
  }
}

/// A struct or union field, or a tuple field.
public struct FieldView {
  node: Node,
}

impl Copy for FieldView {}

impl NodeView for FieldView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl FieldView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> FieldView {
    FieldView { node: node.cast(11) }
  }

  /// Returns the wrapped node.
  public func node(self: *FieldView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *FieldView) -> bool {
    (*self).node.valid()
  }
}

/// An enum variant.
public struct VariantView {
  node: Node,
}

impl Copy for VariantView {}

impl NodeView for VariantView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl VariantView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> VariantView {
    VariantView { node: node.cast(12) }
  }

  /// Returns the wrapped node.
  public func node(self: *VariantView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *VariantView) -> bool {
    (*self).node.valid()
  }
}

/// A function parameter.
public struct ParamView {
  node: Node,
}

impl Copy for ParamView {}

impl NodeView for ParamView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl ParamView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> ParamView {
    ParamView { node: node.cast(13) }
  }

  /// Returns the wrapped node.
  public func node(self: *ParamView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *ParamView) -> bool {
    (*self).node.valid()
  }
}

/// A generic parameter.
public struct GenericParamView {
  node: Node,
}

impl Copy for GenericParamView {}

impl NodeView for GenericParamView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl GenericParamView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> GenericParamView {
    GenericParamView { node: node.cast(14) }
  }

  /// Returns the wrapped node.
  public func node(self: *GenericParamView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *GenericParamView) -> bool {
    (*self).node.valid()
  }
}

/// A where clause.
public struct WhereClauseView {
  node: Node,
}

impl Copy for WhereClauseView {}

impl NodeView for WhereClauseView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl WhereClauseView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> WhereClauseView {
    WhereClauseView { node: node.cast(15) }
  }

  /// Returns the wrapped node.
  public func node(self: *WhereClauseView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *WhereClauseView) -> bool {
    (*self).node.valid()
  }
}

/// An attribute.
public struct AttributeView {
  node: Node,
}

impl Copy for AttributeView {}

impl NodeView for AttributeView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl AttributeView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> AttributeView {
    AttributeView { node: node.cast(16) }
  }

  /// Returns the wrapped node.
  public func node(self: *AttributeView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *AttributeView) -> bool {
    (*self).node.valid()
  }
}

/// A path.
public struct PathView {
  node: Node,
}

impl Copy for PathView {}

impl NodeView for PathView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl PathView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> PathView {
    PathView { node: node.cast(17) }
  }

  /// Returns the wrapped node.
  public func node(self: *PathView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *PathView) -> bool {
    (*self).node.valid()
  }
}

/// An expression.
public struct ExprView {
  node: Node,
}

impl Copy for ExprView {}

impl NodeView for ExprView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl ExprView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> ExprView {
    ExprView { node: node.cast(18) }
  }

  /// Returns the wrapped node.
  public func node(self: *ExprView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *ExprView) -> bool {
    (*self).node.valid()
  }
}

/// A type.
public struct TyView {
  node: Node,
}

impl Copy for TyView {}

impl NodeView for TyView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl TyView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> TyView {
    TyView { node: node.cast(19) }
  }

  /// Returns the wrapped node.
  public func node(self: *TyView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *TyView) -> bool {
    (*self).node.valid()
  }

  /// Resolves the tokens this view covers as one type at the call site.
  ///
  /// The answer comes from the pass lowering the call, so aliases, imports, and
  /// generics resolve exactly as the same annotation would at that position.
  /// A name the compiler cannot resolve is an error value: the macro decides
  /// whether to report it, and the compiler does not emit a diagnostic behind
  /// its back.
  @macro_helper
  public func resolved(self: *TyView) -> Result<Ty, QueryError> {
    let answer = query_resolve_type((*self).node.tokens().handle());
    let kind = query_kind(answer);
    if kind == 0 {
      Result::Ok(Ty::from_handle(query_ty(answer)))
    } else {
      Result::Err(QueryError::of(kind, query_message(answer), query_span(answer)))
    }
  }
}

/// A pattern.
public struct PatternView {
  node: Node,
}

impl Copy for PatternView {}

impl NodeView for PatternView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl PatternView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> PatternView {
    PatternView { node: node.cast(20) }
  }

  /// Returns the wrapped node.
  public func node(self: *PatternView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *PatternView) -> bool {
    (*self).node.valid()
  }
}

/// A block.
public struct BlockView {
  node: Node,
}

impl Copy for BlockView {}

impl NodeView for BlockView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl BlockView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> BlockView {
    BlockView { node: node.cast(21) }
  }

  /// Returns the wrapped node.
  public func node(self: *BlockView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *BlockView) -> bool {
    (*self).node.valid()
  }
}

/// A statement.
public struct StmtView {
  node: Node,
}

impl Copy for StmtView {}

impl NodeView for StmtView {
  func node(self: *Self) -> Node {
    (*self).node
  }
}

impl StmtView {
  /// Casts a node, leaving an invalid node when the kind differs.
  @macro_helper
  public func cast(node: Node) -> StmtView {
    StmtView { node: node.cast(22) }
  }

  /// Returns the wrapped node.
  public func node(self: *StmtView) -> Node {
    (*self).node
  }

  /// Returns whether the cast succeeded.
  @macro_helper
  public func valid(self: *StmtView) -> bool {
    (*self).node.valid()
  }
}

/// A declaration of one of the supported kinds.
public enum Decl {
  /// A struct declaration.
  Struct(StructView),
  /// An enum declaration.
  Enum(EnumView),
  /// A union declaration.
  Union(UnionView),
  /// A function declaration.
  Func(FuncView),
  /// A trait declaration.
  Trait(TraitView),
  /// An impl block.
  Impl(ImplView),
  /// A const declaration.
  Const(ConstView),
  /// A static declaration.
  Static(StaticView),
  /// A type alias declaration.
  TypeAlias(TypeAliasView),
  /// A use declaration.
  Use(UseView),
  /// A node no declaration view claims.
  Unknown(UnknownDecl),
}

impl Copy for Decl {}

impl Decl {
  /// Parses one item lossily and view-casts it.
  ///
  /// This never fails: a trailing token, an empty stream, or a syntax error
  /// becomes `Decl::Unknown` with the error node.
  @macro_helper
  public func from_tokens(stream: TokenStream) -> Decl {
    Decl::parse(Node::decl_lossy(stream))
  }

  /// View-casts a node.
  @macro_helper
  public func parse(node: Node) -> Decl {
    let kind = node.kind();
    if kind.tag() == 1 {
      Decl::Struct(StructView::cast(node))
    } else if kind.tag() == 2 {
      Decl::Enum(EnumView::cast(node))
    } else if kind.tag() == 3 {
      Decl::Union(UnionView::cast(node))
    } else if kind.tag() == 4 {
      Decl::Func(FuncView::cast(node))
    } else if kind.tag() == 5 {
      Decl::Trait(TraitView::cast(node))
    } else if kind.tag() == 6 {
      Decl::Impl(ImplView::cast(node))
    } else if kind.tag() == 7 {
      Decl::Const(ConstView::cast(node))
    } else if kind.tag() == 8 {
      Decl::Static(StaticView::cast(node))
    } else if kind.tag() == 9 {
      Decl::TypeAlias(TypeAliasView::cast(node))
    } else if kind.tag() == 10 {
      Decl::Use(UseView::cast(node))
    } else {
      Decl::Unknown(UnknownDecl::of(node))
    }
  }

  /// Returns whether the node became a known declaration view.
  public func is_known(self: *Decl) -> bool {
    match (*self) {
      Decl::Unknown(_) => false,
      _ => true,
    }
  }

  /// Returns the node the declaration wraps.
  public func node(self: *Decl) -> Node {
    match (*self) {
      Decl::Struct(view) => view.node(),
      Decl::Enum(view) => view.node(),
      Decl::Union(view) => view.node(),
      Decl::Func(view) => view.node(),
      Decl::Trait(view) => view.node(),
      Decl::Impl(view) => view.node(),
      Decl::Const(view) => view.node(),
      Decl::Static(view) => view.node(),
      Decl::TypeAlias(view) => view.node(),
      Decl::Use(view) => view.node(),
      Decl::Unknown(view) => view.node(),
    }
  }

  /// Returns the stable kind tag.
  @macro_helper
  public func kind(self: *Decl) -> usize {
    (*self).node().kind().tag()
  }

  /// Returns the declaration's tokens.
  @macro_helper
  public func to_tokens(self: *Decl) -> TokenStream {
    (*self).node().tokens()
  }
}

/// Returns the declaration a node holds.
@macro_helper
public func decl_of(node: Node) -> Decl {
  Decl::parse(node)
}

/// Returns the error for a node that did not become the expected view.
///
/// An error node already carries the parser's own message and span; a node of
/// another kind reports the expectation at its own span. A valid view never
/// reaches this function, so a `Parse` implementation cannot succeed with an
/// invalid handle.
@macro_helper
internal func view_error(handle: usize, expected: *str) -> ParseError {
  if syntax_kind(handle) == 35 {
    ParseError::of(syntax_error_message(handle), syntax_error_span(handle))
  } else {
    ParseError::of(expected, syntax_span(handle))
  }
}

impl Parse for Decl {
  /// Parses one declaration with the language's item grammar.
  @macro_helper
  func parse(cursor: Cursor) -> Result<Decl, ParseError> {
    let node = Node::parse_cursor_lossy(1, &cursor);
    let decl = Decl::parse(node);
    if decl.is_known() {
      Result::Ok(decl)
    } else {
      Result::Err(view_error(node.handle(), "expected a declaration"))
    }
  }
}

impl Parse for ExprView {
  /// Parses one expression and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<ExprView, ParseError> {
    let node = Node::parse_cursor_lossy(4, &cursor);
    let view = ExprView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected an expression"))
    }
  }
}

impl Parse for TyView {
  /// Parses one type and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<TyView, ParseError> {
    let node = Node::parse_cursor_lossy(3, &cursor);
    let view = TyView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a type"))
    }
  }
}

impl Parse for PatternView {
  /// Parses one pattern and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<PatternView, ParseError> {
    let node = Node::parse_cursor_lossy(5, &cursor);
    let view = PatternView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a pattern"))
    }
  }
}

impl Parse for StmtView {
  /// Parses one statement and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<StmtView, ParseError> {
    let node = Node::parse_cursor_lossy(6, &cursor);
    let view = StmtView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a statement"))
    }
  }
}

impl Parse for BlockView {
  /// Parses one block and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<BlockView, ParseError> {
    let node = Node::parse_cursor_lossy(7, &cursor);
    let view = BlockView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a block"))
    }
  }
}

impl Parse for PathView {
  /// Parses one path and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<PathView, ParseError> {
    let node = Node::parse_cursor_lossy(8, &cursor);
    let view = PathView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a path"))
    }
  }
}

impl Parse for FieldView {
  /// Parses one named field and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<FieldView, ParseError> {
    let node = Node::parse_cursor_lossy(9, &cursor);
    let view = FieldView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a named field"))
    }
  }
}

impl Parse for VariantView {
  /// Parses one enum variant and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<VariantView, ParseError> {
    let node = Node::parse_cursor_lossy(10, &cursor);
    let view = VariantView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a variant"))
    }
  }
}

impl Parse for ParamView {
  /// Parses one function parameter and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<ParamView, ParseError> {
    let node = Node::parse_cursor_lossy(11, &cursor);
    let view = ParamView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a parameter"))
    }
  }
}

impl Parse for GenericParamView {
  /// Parses one generic parameter and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<GenericParamView, ParseError> {
    let node = Node::parse_cursor_lossy(12, &cursor);
    let view = GenericParamView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a generic parameter"))
    }
  }
}

impl Parse for WhereClauseView {
  /// Parses one `where` clause and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<WhereClauseView, ParseError> {
    let node = Node::parse_cursor_lossy(13, &cursor);
    let view = WhereClauseView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected a where clause"))
    }
  }
}

impl Parse for AttributeView {
  /// Parses one attribute and keeps its lossless node.
  @macro_helper
  func parse(cursor: Cursor) -> Result<AttributeView, ParseError> {
    let node = Node::parse_cursor_lossy(14, &cursor);
    let view = AttributeView::cast(node);
    if view.valid() {
      Result::Ok(view)
    } else {
      Result::Err(view_error(node.handle(), "expected an attribute"))
    }
  }
}

/// A written visibility.
public enum Visibility {
  /// Visible in the declaring module and its descendants.
  Private,
  /// Visible anywhere in the declaring package.
  Internal,
  /// Visible outside the package when the module is exposed.
  Public,
}

impl Copy for Visibility {}

impl Visibility {
  /// Reads the stable tag the compiler answered.
  public func of(tag: usize) -> Visibility {
    if tag == 2 {
      Visibility::Public
    } else if tag == 1 {
      Visibility::Internal
    } else {
      Visibility::Private
    }
  }

  /// Returns the stable tag the builder operation takes.
  public func tag(self: *Visibility) -> usize {
    match (*self) {
      Visibility::Private => 0,
      Visibility::Internal => 1,
      Visibility::Public => 2,
    }
  }
}

/// Why a builder refused its pieces.
public struct BuildError {
  rule: *str,
  span: usize,
}

impl Copy for BuildError {}

impl BuildError {
  /// Records a rule and the span of the offending piece.
  public func of(rule: *str, span: usize) -> BuildError {
    BuildError { rule: rule, span: span }
  }

  /// Returns the stable rule name.
  public func rule(self: *BuildError) -> *str {
    (*self).rule
  }

  /// Returns the span of the piece that broke the rule.
  public func span(self: *BuildError) -> usize {
    (*self).span
  }
}

/// One value a builder can append as a role-tagged piece.
///
/// A `TokenStream` is already a piece, and the typed values below carry the
/// role in their type. A builder method takes `P: Piece`, so the token form and
/// the typed form share one validation path.
public trait Piece {
  /// Returns the tokens the piece contributes.
  func tokens(self: *Self) -> TokenStream;
}

impl Piece for TokenStream {
  func tokens(self: *TokenStream) -> TokenStream {
    *self
  }
}

/// A named field, written as `name: Type`.
public struct Field {
  tokens: TokenStream,
}

impl Copy for Field {}

impl Field {
  /// Wraps a field written as `name: Type`.
  public func of(tokens: TokenStream) -> Field {
    Field { tokens: tokens }
  }

  /// Builds `name: Type` from a parsed name and type.
  @macro_helper
  public func new(name: Ident, ty: TyView) -> Field {
    let colon = quote_text(": ");
    Field { tokens: quote_join(name.to_stream(), quote_join(colon, ty.node().tokens())) }
  }

  /// Returns the field's tokens.
  public func tokens(self: *Field) -> TokenStream {
    (*self).tokens
  }
}

impl Piece for Field {
  func tokens(self: *Field) -> TokenStream {
    (*self).tokens
  }
}

/// A function parameter, written as `name: Type` or `self: Type`.
public struct Param {
  tokens: TokenStream,
}

impl Copy for Param {}

impl Param {
  /// Wraps a parameter written as `name: Type` or `self: Type`.
  public func of(tokens: TokenStream) -> Param {
    Param { tokens: tokens }
  }

  /// Builds `name: Type` from a parsed name and type.
  @macro_helper
  public func new(name: Ident, ty: TyView) -> Param {
    let colon = quote_text(": ");
    Param { tokens: quote_join(name.to_stream(), quote_join(colon, ty.node().tokens())) }
  }

  /// Builds `self: Type` from a parsed type.
  @macro_helper
  public func self_type(ty: TyView) -> Param {
    Param { tokens: quote_join(quote_text("self: "), ty.node().tokens()) }
  }

  /// Returns the parameter's tokens.
  public func tokens(self: *Param) -> TokenStream {
    (*self).tokens
  }
}

impl Piece for Param {
  func tokens(self: *Param) -> TokenStream {
    (*self).tokens
  }
}

/// An enum variant, written as `Name`, `Name(Types)`, or `Name { fields }`.
public struct Variant {
  tokens: TokenStream,
}

impl Copy for Variant {}

impl Variant {
  /// Wraps one variant.
  public func of(tokens: TokenStream) -> Variant {
    Variant { tokens: tokens }
  }

  /// Builds a unit variant with the parsed name.
  @macro_helper
  public func new(name: Ident) -> Variant {
    Variant { tokens: name.to_stream() }
  }

  /// Returns the variant's tokens.
  public func tokens(self: *Variant) -> TokenStream {
    (*self).tokens
  }
}

impl Piece for Variant {
  func tokens(self: *Variant) -> TokenStream {
    (*self).tokens
  }
}

/// A generic parameter, written as `T`, `T: Bound`, or `T: Bound = Default`.
public struct GenericParam {
  tokens: TokenStream,
}

impl Copy for GenericParam {}

impl GenericParam {
  /// Wraps one generic parameter.
  public func of(tokens: TokenStream) -> GenericParam {
    GenericParam { tokens: tokens }
  }

  /// Builds an unbounded parameter with the parsed name.
  @macro_helper
  public func new(name: Ident) -> GenericParam {
    GenericParam { tokens: name.to_stream() }
  }

  /// Builds `name: bounds` from a parsed name and bound tokens.
  @macro_helper
  public func bounded(name: Ident, bounds: TokenStream) -> GenericParam {
    let colon = quote_text(": ");
    GenericParam { tokens: quote_join(name.to_stream(), quote_join(colon, bounds)) }
  }

  /// Returns the parameter's tokens.
  public func tokens(self: *GenericParam) -> TokenStream {
    (*self).tokens
  }
}

impl Piece for GenericParam {
  func tokens(self: *GenericParam) -> TokenStream {
    (*self).tokens
  }
}

/// A where clause, written as `where Predicate, Predicate`.
public struct WhereClause {
  tokens: TokenStream,
}

impl Copy for WhereClause {}

impl WhereClause {
  /// Wraps a clause that already starts with `where`.
  public func of(tokens: TokenStream) -> WhereClause {
    WhereClause { tokens: tokens }
  }

  /// Builds `where predicates` from the predicate list.
  @macro_helper
  public func new(predicates: TokenStream) -> WhereClause {
    WhereClause { tokens: quote_join(quote_text("where "), predicates) }
  }

  /// Builds `where name: bounds` from a parsed name and bound tokens.
  @macro_helper
  public func bound(name: Ident, bounds: TokenStream) -> WhereClause {
    let predicate = quote_join(name.to_stream(), quote_join(quote_text(": "), bounds));
    WhereClause { tokens: quote_join(quote_text("where "), predicate) }
  }

  /// Returns the clause's tokens.
  public func tokens(self: *WhereClause) -> TokenStream {
    (*self).tokens
  }
}

impl Piece for WhereClause {
  func tokens(self: *WhereClause) -> TokenStream {
    (*self).tokens
  }
}

/// An attribute piece, which starts with `@`.
public struct AttributePiece {
  tokens: TokenStream,
}

impl Copy for AttributePiece {}

impl AttributePiece {
  /// Wraps one attribute's tokens.
  public func of(tokens: TokenStream) -> AttributePiece {
    AttributePiece { tokens: tokens }
  }

  /// Returns the attribute's tokens.
  public func tokens(self: *AttributePiece) -> TokenStream {
    (*self).tokens
  }
}

impl Piece for AttributePiece {
  func tokens(self: *AttributePiece) -> TokenStream {
    (*self).tokens
  }
}

/// One declaration item inside a trait or impl.
public struct ItemPiece {
  tokens: TokenStream,
}

impl Copy for ItemPiece {}

impl ItemPiece {
  /// Wraps one item's tokens.
  public func of(tokens: TokenStream) -> ItemPiece {
    ItemPiece { tokens: tokens }
  }

  /// Returns the item's tokens.
  public func tokens(self: *ItemPiece) -> TokenStream {
    (*self).tokens
  }
}

impl Piece for ItemPiece {
  func tokens(self: *ItemPiece) -> TokenStream {
    (*self).tokens
  }
}

/// The state every typed builder shares.
public struct BuilderCore {
  handle: usize,
}

impl Copy for BuilderCore {}

impl BuilderCore {
  /// Sets the written visibility.
  @macro_helper
  public func visibility(self: *BuilderCore, visibility: Visibility) -> bool {
    builder_visibility((*self).handle, visibility.tag())
  }

  /// Adds an attribute piece that starts with `@`.
  @macro_helper
  public func attribute<P: Piece>(self: *BuilderCore, pieces: P) -> bool {
    builder_attribute((*self).handle, pieces.tokens().handle())
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *BuilderCore) -> Result<Decl, BuildError> {
    let built = builder_build((*self).handle);
    if built != 0 {
      Result::Ok(Decl::parse(Node::from_handle(built)))
    } else {
      Result::Err(build_failure((*self).handle))
    }
  }
}

/// Reads the rule and span a failed build recorded.
@macro_helper
func build_failure(handle: usize) -> BuildError {
  BuildError::of(builder_error_rule(handle), builder_error_span(handle))
}

/// Builds a struct declaration.
public struct StructBuilder {
  core: BuilderCore,
}

impl Copy for StructBuilder {}

impl StructBuilder {
  /// Starts a struct builder whose name is `name`.
  @macro_helper
  public func new(name: Token) -> StructBuilder {
    StructBuilder { core: BuilderCore { handle: builder_new(1, name.handle()) } }
  }

  /// Starts a struct builder anchored at a parsed name.
  @macro_helper
  public func of(name: Ident) -> StructBuilder {
    StructBuilder::new(name.to_token())
  }

  /// Adds one field, written as `name: Type`.
  @macro_helper
  public func field<P: Piece>(self: *StructBuilder, field: P) -> bool {
    builder_push((*self).core.handle, 3, field.tokens().handle())
  }

  /// Adds one generic parameter.
  @macro_helper
  public func generic<P: Piece>(self: *StructBuilder, generic: P) -> bool {
    builder_push((*self).core.handle, 16, generic.tokens().handle())
  }

  /// Adds the where clause.
  @macro_helper
  public func where_clause<P: Piece>(self: *StructBuilder, clause: P) -> bool {
    builder_push((*self).core.handle, 17, clause.tokens().handle())
  }

  /// Sets the written visibility.
  @macro_helper
  public func visibility(self: *StructBuilder, visibility: Visibility) -> bool {
    (*self).core.visibility(visibility)
  }

  /// Adds an attribute piece that starts with `@`.
  @macro_helper
  public func attribute<P: Piece>(self: *StructBuilder, pieces: P) -> bool {
    (*self).core.attribute(pieces)
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *StructBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds an enum declaration.
public struct EnumBuilder {
  core: BuilderCore,
}

impl Copy for EnumBuilder {}

impl EnumBuilder {
  /// Starts an enum builder whose name is `name`.
  @macro_helper
  public func new(name: Token) -> EnumBuilder {
    EnumBuilder { core: BuilderCore { handle: builder_new(2, name.handle()) } }
  }

  /// Starts an enum builder anchored at a parsed name.
  @macro_helper
  public func of(name: Ident) -> EnumBuilder {
    EnumBuilder::new(name.to_token())
  }

  /// Adds one variant, written as `Name`, `Name(Types)`, or `Name { fields }`.
  @macro_helper
  public func variant<P: Piece>(self: *EnumBuilder, variant: P) -> bool {
    builder_push((*self).core.handle, 4, variant.tokens().handle())
  }

  /// Adds one generic parameter.
  @macro_helper
  public func generic<P: Piece>(self: *EnumBuilder, generic: P) -> bool {
    builder_push((*self).core.handle, 16, generic.tokens().handle())
  }

  /// Adds the where clause.
  @macro_helper
  public func where_clause<P: Piece>(self: *EnumBuilder, clause: P) -> bool {
    builder_push((*self).core.handle, 17, clause.tokens().handle())
  }

  /// Sets the written visibility.
  @macro_helper
  public func visibility(self: *EnumBuilder, visibility: Visibility) -> bool {
    (*self).core.visibility(visibility)
  }

  /// Adds an attribute piece that starts with `@`.
  @macro_helper
  public func attribute<P: Piece>(self: *EnumBuilder, pieces: P) -> bool {
    (*self).core.attribute(pieces)
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *EnumBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds a union declaration.
public struct UnionBuilder {
  core: BuilderCore,
}

impl Copy for UnionBuilder {}

impl UnionBuilder {
  /// Starts a union builder whose name is `name`.
  @macro_helper
  public func new(name: Token) -> UnionBuilder {
    UnionBuilder { core: BuilderCore { handle: builder_new(3, name.handle()) } }
  }

  /// Starts a union builder anchored at a parsed name.
  @macro_helper
  public func of(name: Ident) -> UnionBuilder {
    UnionBuilder::new(name.to_token())
  }

  /// Adds one field, written as `name: Type`.
  @macro_helper
  public func field<P: Piece>(self: *UnionBuilder, field: P) -> bool {
    builder_push((*self).core.handle, 3, field.tokens().handle())
  }

  /// Adds one generic parameter.
  @macro_helper
  public func generic<P: Piece>(self: *UnionBuilder, generic: P) -> bool {
    builder_push((*self).core.handle, 16, generic.tokens().handle())
  }

  /// Adds the where clause.
  @macro_helper
  public func where_clause<P: Piece>(self: *UnionBuilder, clause: P) -> bool {
    builder_push((*self).core.handle, 17, clause.tokens().handle())
  }

  /// Sets the written visibility.
  @macro_helper
  public func visibility(self: *UnionBuilder, visibility: Visibility) -> bool {
    (*self).core.visibility(visibility)
  }

  /// Adds an attribute piece that starts with `@`.
  @macro_helper
  public func attribute<P: Piece>(self: *UnionBuilder, pieces: P) -> bool {
    (*self).core.attribute(pieces)
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *UnionBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds a function declaration.
public struct FuncBuilder {
  core: BuilderCore,
}

impl Copy for FuncBuilder {}

impl FuncBuilder {
  /// Starts a function builder whose name is `name`.
  @macro_helper
  public func new(name: Token) -> FuncBuilder {
    FuncBuilder { core: BuilderCore { handle: builder_new(4, name.handle()) } }
  }

  /// Starts a function builder anchored at a parsed name.
  @macro_helper
  public func of(name: Ident) -> FuncBuilder {
    FuncBuilder::new(name.to_token())
  }

  /// Adds one parameter, written as `name: Type` or `self: Type`.
  @macro_helper
  public func param<P: Piece>(self: *FuncBuilder, param: P) -> bool {
    builder_push((*self).core.handle, 5, param.tokens().handle())
  }

  /// Adds one generic parameter.
  @macro_helper
  public func generic<P: Piece>(self: *FuncBuilder, generic: P) -> bool {
    builder_push((*self).core.handle, 16, generic.tokens().handle())
  }

  /// Adds the where clause.
  @macro_helper
  public func where_clause<P: Piece>(self: *FuncBuilder, clause: P) -> bool {
    builder_push((*self).core.handle, 17, clause.tokens().handle())
  }

  /// Sets the declared return type.
  @macro_helper
  public func return_type(self: *FuncBuilder, ty: TokenStream) -> bool {
    builder_push((*self).core.handle, 6, ty.handle())
  }

  /// Sets the body block.
  @macro_helper
  public func body(self: *FuncBuilder, body: TokenStream) -> bool {
    builder_push((*self).core.handle, 7, body.handle())
  }

  /// Sets the written visibility.
  @macro_helper
  public func visibility(self: *FuncBuilder, visibility: Visibility) -> bool {
    (*self).core.visibility(visibility)
  }

  /// Adds an attribute piece that starts with `@`.
  @macro_helper
  public func attribute<P: Piece>(self: *FuncBuilder, pieces: P) -> bool {
    (*self).core.attribute(pieces)
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *FuncBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds an impl block.
public struct ImplBuilder {
  core: BuilderCore,
}

impl Copy for ImplBuilder {}

impl ImplBuilder {
  /// Starts an impl builder anchored at `self_ty`.
  @macro_helper
  public func new(self_ty: TokenStream) -> ImplBuilder {
    let anchor = self_ty.at(0);
    ImplBuilder { core: BuilderCore { handle: builder_new(6, anchor.handle()) } }
  }

  /// Sets the implemented type.
  @macro_helper
  public func self_type(self: *ImplBuilder, ty: TokenStream) -> bool {
    builder_push((*self).core.handle, 1, ty.handle())
  }

  /// Sets the optional trait path.
  @macro_helper
  public func trait_path(self: *ImplBuilder, path: TokenStream) -> bool {
    builder_push((*self).core.handle, 2, path.handle())
  }

  /// Adds one generic parameter.
  @macro_helper
  public func generic<P: Piece>(self: *ImplBuilder, generic: P) -> bool {
    builder_push((*self).core.handle, 16, generic.tokens().handle())
  }

  /// Adds the where clause.
  @macro_helper
  public func where_clause<P: Piece>(self: *ImplBuilder, clause: P) -> bool {
    builder_push((*self).core.handle, 17, clause.tokens().handle())
  }

  /// Adds one item.
  @macro_helper
  public func item<P: Piece>(self: *ImplBuilder, item: P) -> bool {
    builder_push((*self).core.handle, 15, item.tokens().handle())
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *ImplBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds a trait declaration.
public struct TraitBuilder {
  core: BuilderCore,
}

impl Copy for TraitBuilder {}

impl TraitBuilder {
  /// Starts a trait builder whose name is `name`.
  @macro_helper
  public func new(name: Token) -> TraitBuilder {
    TraitBuilder { core: BuilderCore { handle: builder_new(5, name.handle()) } }
  }

  /// Starts a trait builder anchored at a parsed name.
  @macro_helper
  public func of(name: Ident) -> TraitBuilder {
    TraitBuilder::new(name.to_token())
  }

  /// Adds one supertrait path.
  @macro_helper
  public func supertrait(self: *TraitBuilder, path: TokenStream) -> bool {
    builder_push((*self).core.handle, 14, path.handle())
  }

  /// Adds one generic parameter.
  @macro_helper
  public func generic<P: Piece>(self: *TraitBuilder, generic: P) -> bool {
    builder_push((*self).core.handle, 16, generic.tokens().handle())
  }

  /// Adds the where clause.
  @macro_helper
  public func where_clause<P: Piece>(self: *TraitBuilder, clause: P) -> bool {
    builder_push((*self).core.handle, 17, clause.tokens().handle())
  }

  /// Adds one item.
  @macro_helper
  public func item<P: Piece>(self: *TraitBuilder, item: P) -> bool {
    builder_push((*self).core.handle, 15, item.tokens().handle())
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *TraitBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds a type alias declaration.
public struct TypeAliasBuilder {
  core: BuilderCore,
}

impl Copy for TypeAliasBuilder {}

impl TypeAliasBuilder {
  /// Starts a type alias builder whose name is `name`.
  @macro_helper
  public func new(name: Token) -> TypeAliasBuilder {
    TypeAliasBuilder { core: BuilderCore { handle: builder_new(9, name.handle()) } }
  }

  /// Starts a type alias builder anchored at a parsed name.
  @macro_helper
  public func of(name: Ident) -> TypeAliasBuilder {
    TypeAliasBuilder::new(name.to_token())
  }

  /// Adds one generic parameter.
  @macro_helper
  public func generic<P: Piece>(self: *TypeAliasBuilder, generic: P) -> bool {
    builder_push((*self).core.handle, 16, generic.tokens().handle())
  }

  /// Adds the where clause.
  @macro_helper
  public func where_clause<P: Piece>(self: *TypeAliasBuilder, clause: P) -> bool {
    builder_push((*self).core.handle, 17, clause.tokens().handle())
  }

  /// Sets the target type.
  @macro_helper
  public func target_type(self: *TypeAliasBuilder, ty: TokenStream) -> bool {
    builder_push((*self).core.handle, 8, ty.handle())
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *TypeAliasBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds a const declaration.
public struct ConstBuilder {
  core: BuilderCore,
}

impl Copy for ConstBuilder {}

impl ConstBuilder {
  /// Starts a const builder whose name is `name`.
  @macro_helper
  public func new(name: Token) -> ConstBuilder {
    ConstBuilder { core: BuilderCore { handle: builder_new(7, name.handle()) } }
  }

  /// Sets the declared type.
  @macro_helper
  public func type_syntax(self: *ConstBuilder, ty: TokenStream) -> bool {
    builder_push((*self).core.handle, 9, ty.handle())
  }

  /// Sets the initializer.
  @macro_helper
  public func value(self: *ConstBuilder, value: TokenStream) -> bool {
    builder_push((*self).core.handle, 10, value.handle())
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *ConstBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds a static declaration.
public struct StaticBuilder {
  core: BuilderCore,
}

impl Copy for StaticBuilder {}

impl StaticBuilder {
  /// Starts a static builder whose name is `name`.
  @macro_helper
  public func new(name: Token) -> StaticBuilder {
    StaticBuilder { core: BuilderCore { handle: builder_new(8, name.handle()) } }
  }

  /// Sets the declared type.
  @macro_helper
  public func type_syntax(self: *StaticBuilder, ty: TokenStream) -> bool {
    builder_push((*self).core.handle, 9, ty.handle())
  }

  /// Sets the initializer.
  @macro_helper
  public func value(self: *StaticBuilder, value: TokenStream) -> bool {
    builder_push((*self).core.handle, 10, value.handle())
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *StaticBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// Builds a use declaration.
public struct UseBuilder {
  core: BuilderCore,
}

impl Copy for UseBuilder {}

impl UseBuilder {
  /// Starts a use builder anchored at `path`.
  @macro_helper
  public func new(path: TokenStream) -> UseBuilder {
    let anchor = path.at(0);
    UseBuilder { core: BuilderCore { handle: builder_new(10, anchor.handle()) } }
  }

  /// Sets the imported path.
  @macro_helper
  public func path(self: *UseBuilder, path: TokenStream) -> bool {
    builder_push((*self).core.handle, 11, path.handle())
  }

  /// Sets the alias name.
  @macro_helper
  public func alias(self: *UseBuilder, name: TokenStream) -> bool {
    builder_push((*self).core.handle, 12, name.handle())
  }

  /// Makes the import a glob.
  @macro_helper
  public func glob(self: *UseBuilder) -> bool {
    builder_push((*self).core.handle, 13, TokenStream::from_handle(token_empty()).handle())
  }

  /// Builds the declaration, or reports the rule that refused it.
  @macro_helper
  public func build(self: *UseBuilder) -> Result<Decl, BuildError> {
    (*self).core.build()
  }
}

/// The field-piece name kept for source compatibility.
public struct FieldBuilder {
  piece: Field,
}

impl Copy for FieldBuilder {}

impl FieldBuilder {
  /// Wraps one field written as `name: Type`.
  public func of(tokens: TokenStream) -> FieldBuilder {
    FieldBuilder { piece: Field::of(tokens) }
  }

  /// Returns the field's tokens.
  public func tokens(self: *FieldBuilder) -> TokenStream {
    (*self).piece.tokens()
  }
}

impl Piece for FieldBuilder {
  func tokens(self: *FieldBuilder) -> TokenStream {
    (*self).piece.tokens()
  }
}

/// The variant-piece name kept for source compatibility.
public struct VariantBuilder {
  piece: Variant,
}

impl Copy for VariantBuilder {}

impl VariantBuilder {
  /// Wraps one variant.
  public func of(tokens: TokenStream) -> VariantBuilder {
    VariantBuilder { piece: Variant::of(tokens) }
  }

  /// Returns the variant's tokens.
  public func tokens(self: *VariantBuilder) -> TokenStream {
    (*self).piece.tokens()
  }
}

impl Piece for VariantBuilder {
  func tokens(self: *VariantBuilder) -> TokenStream {
    (*self).piece.tokens()
  }
}

/// The parameter-piece name kept for source compatibility.
public struct ParamBuilder {
  piece: Param,
}

impl Copy for ParamBuilder {}

impl ParamBuilder {
  /// Wraps one parameter written as `name: Type` or `self: Type`.
  public func of(tokens: TokenStream) -> ParamBuilder {
    ParamBuilder { piece: Param::of(tokens) }
  }

  /// Returns the parameter's tokens.
  public func tokens(self: *ParamBuilder) -> TokenStream {
    (*self).piece.tokens()
  }
}

impl Piece for ParamBuilder {
  func tokens(self: *ParamBuilder) -> TokenStream {
    (*self).piece.tokens()
  }
}

/// The attribute-piece name kept for source compatibility.
public struct AttributeBuilder {
  piece: AttributePiece,
}

impl Copy for AttributeBuilder {}

impl AttributeBuilder {
  /// Wraps one attribute's tokens.
  public func of(tokens: TokenStream) -> AttributeBuilder {
    AttributeBuilder { piece: AttributePiece::of(tokens) }
  }

  /// Returns the attribute's tokens.
  public func tokens(self: *AttributeBuilder) -> TokenStream {
    (*self).piece.tokens()
  }
}

impl Piece for AttributeBuilder {
  func tokens(self: *AttributeBuilder) -> TokenStream {
    (*self).piece.tokens()
  }
}

/// A list of built declarations.
public struct DeclList {
  handle: usize,
}

impl Copy for DeclList {}

impl DeclList {
  /// Creates an empty list.
  @macro_helper
  public func new() -> DeclList {
    DeclList { handle: items_new() }
  }

  /// Appends one declaration.
  @macro_helper
  public func push(self: *DeclList, item: Decl) -> bool {
    items_push((*self).handle, item.node().handle())
  }

  /// Returns the declarations as one stream.
  @macro_helper
  public func to_tokens(self: *DeclList) -> TokenStream {
    TokenStream::from_handle(items_build((*self).handle))
  }

  /// Wraps the declarations as an item expansion.
  ///
  /// This is the typed form of `Expansion::of(list.to_tokens())`; the order is
  /// preserved, and an empty list is a valid expansion.
  @macro_helper
  public func to_expansion(self: *DeclList) -> Expansion<Items> {
    Expansion::of((*self).to_tokens())
  }
}

/// Returns a new declaration list.
@macro_helper
public func items() -> DeclList {
  DeclList::new()
}
