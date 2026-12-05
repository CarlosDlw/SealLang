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

use supermacro::stream::TokenStream;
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
    if kind.tag() == 6 {
      Decl::Struct(StructView::cast(node))
    } else if kind.tag() == 10 {
      Decl::Enum(EnumView::cast(node))
    } else if kind.tag() == 7 {
      Decl::Union(UnionView::cast(node))
    } else if kind.tag() == 3 {
      Decl::Func(FuncView::cast(node))
    } else if kind.tag() == 12 {
      Decl::Trait(TraitView::cast(node))
    } else if kind.tag() == 11 {
      Decl::Impl(ImplView::cast(node))
    } else if kind.tag() == 4 {
      Decl::Const(ConstView::cast(node))
    } else if kind.tag() == 5 {
      Decl::Static(StaticView::cast(node))
    } else if kind.tag() == 9 {
      Decl::TypeAlias(TypeAliasView::cast(node))
    } else if kind.tag() == 2 {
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
