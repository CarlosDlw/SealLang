//! The input an attribute macro receives.
//!
//! An attribute macro is invoked as `@name(...)` on an item. The compiler binds
//! its parameter before the body runs: the argument group is the stream the
//! macro reads, and the target is the item the attribute annotated, already
//! parsed by the compiler. The target is a [`Node`](supermacro::syntax::Node), so
//! the macro reads the declaration through the same views a derive uses instead
//! of parsing the item a second time.
//!
//! The invoking attribute is removed from the target. Inert attributes,
//! visibility, documentation, and the declaration itself stay in the tree. The
//! representation is private: a body reads it through the accessors here.

module supermacro::attr;

use supermacro::stream::TokenStream;
use supermacro::syntax::Node;

/// The item and arguments of one attribute invocation.
public struct AttributeInput {
  arguments: TokenStream,
  target: Node,
  span: usize,
}

// An input is a handle, so it is copied rather than moved into a call.
impl Copy for AttributeInput {}

impl AttributeInput {
  /// Returns the argument group the invocation wrote.
  ///
  /// The stream is the group's content, without the parentheses: `@name(a, b)`
  /// yields three tokens, and `@name` or `@name()` yields none. The tokens keep
  /// the spans the caller wrote.
  public func arguments(self: *AttributeInput) -> TokenStream {
    (*self).arguments
  }

  /// Returns the annotated item as a parsed node.
  ///
  /// The invoking attribute is absent. Every other attribute, the visibility,
  /// the documentation, and the declaration are the ones the caller wrote.
  public func target(self: *AttributeInput) -> Node {
    (*self).target
  }

  /// Returns a span handle covering the invoking attribute.
  ///
  /// The handle is the one a diagnostic uses, so a refusal can point at the
  /// attribute rather than at the whole item.
  public func span(self: *AttributeInput) -> usize {
    (*self).span
  }
}
