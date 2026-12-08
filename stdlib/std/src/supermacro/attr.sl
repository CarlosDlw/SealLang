//! The input an attribute or derive macro receives.
//!
//! An attribute macro is invoked as `@name(...)` on an item; a derive macro is
//! listed in `@derive(Name)` on a type. The compiler binds the parameter before
//! the body runs: the arguments are the stream the invocation wrote, and the
//! target is the annotated item, already parsed by the compiler. The target is a
//! [`Node`](supermacro::syntax::Node), so the macro reads the declaration through
//! the same views a derive uses instead of parsing the item a second time.
//!
//! The invoking attribute, the derive group, and the helper attributes the group
//! claims are removed from the target. Inert attributes, visibility,
//! documentation, and the declaration itself stay in the tree. The
//! representation is private: a body reads it through the accessors here.

module supermacro::attr;

use supermacro::decl::Decl;
use supermacro::decl::decl_of;
use supermacro::ident::Ident;
use supermacro::path::Path;
use supermacro::raw::derive_helpers;
use supermacro::raw::helper_arguments;
use supermacro::raw::helper_at;
use supermacro::raw::helper_len;
use supermacro::raw::helper_path;
use supermacro::raw::helper_span;
use supermacro::stream::TokenStream;
use supermacro::syntax::Node;

/// The item and arguments of one attribute invocation.
public struct AttributeInput {
  arguments: TokenStream,
  target: Node,
  span: usize,
  helpers: usize,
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

  /// Returns the annotated item as a typed declaration.
  ///
  /// The view casts the same node `target()` returns; it does not parse the
  /// item again. An item no declaration view claims becomes `Decl::Unknown`.
  @macro_helper
  public func decl(self: *AttributeInput) -> Decl {
    decl_of((*self).target)
  }

  /// Returns a span handle covering the invoking attribute.
  ///
  /// The handle is the one a diagnostic uses, so a refusal can point at the
  /// attribute rather than at the whole item. `span()` remains the short name.
  public func attribute_span(self: *AttributeInput) -> usize {
    (*self).span
  }

  /// Returns the short name for [`AttributeInput::attribute_span`].
  public func span(self: *AttributeInput) -> usize {
    (*self).span
  }

  /// Returns the helper attributes written on one member of the target.
  ///
  /// The list is empty when the position carries none. A member index the
  /// target does not have also yields an empty list.
  @macro_helper
  public func helpers(self: *AttributeInput, member: MemberRef) -> AttributeList {
    AttributeList {
      handle: derive_helpers((*self).helpers, member.kind, member.index),
    }
  }
}

/// The type and name of one derive invocation.
///
/// A derive runs once per name in the `@derive(...)` group, in written order.
/// The target is the item after the attribute pass, with the group and every
/// helper attribute the group claims removed.
public struct DeriveInput {
  target: Node,
  name: TokenStream,
  span: usize,
  helpers: usize,
}

// An input is a handle, so it is copied rather than moved into a call.
impl Copy for DeriveInput {}

impl DeriveInput {
  /// Returns the type the derive was written on.
  @macro_helper
  public func target(self: *DeriveInput) -> Node {
    (*self).target
  }

  /// Returns the name the group wrote for this derive.
  ///
  /// The name is the last segment of the path, so `@derive(core::Clone)` passes
  /// `Clone`. It is the name the derive is registered under, not a capture from
  /// the target.
  @macro_helper
  public func name(self: *DeriveInput) -> Ident {
    Ident::from_token((*self).name.at(0))
  }

  /// Returns the annotated type as a typed declaration.
  ///
  /// The view casts the same node `target()` returns; it does not parse the
  /// type again. A type no declaration view claims becomes `Decl::Unknown`.
  @macro_helper
  public func decl(self: *DeriveInput) -> Decl {
    decl_of((*self).target)
  }

  /// Returns a span handle covering the name in the derive group.
  ///
  /// `span()` remains the short name for this accessor.
  @macro_helper
  public func derive_span(self: *DeriveInput) -> usize {
    (*self).span
  }

  /// Returns the short name for [`DeriveInput::derive_span`].
  @macro_helper
  public func span(self: *DeriveInput) -> usize {
    (*self).span
  }

  /// Returns the helper attributes written on one member of the target.
  ///
  /// The list is empty when the position carries none. A member index the
  /// target does not have also yields an empty list, so a derive can ask for
  /// every position it knows without counting first.
  @macro_helper
  public func helpers(self: *DeriveInput, member: MemberRef) -> AttributeList {
    AttributeList {
      handle: derive_helpers((*self).helpers, member.kind, member.index),
    }
  }
}

/// One position of a derive target.
///
/// The position is a kind and an index, not a node: a helper belongs to the
/// field or variant that wrote it, and that identity has to survive the target
/// being rebuilt by a macro.
public struct MemberRef {
  kind: usize,
  index: usize,
}

// A reference is two numbers, so copying one copies the numbers.
impl Copy for MemberRef {}

impl MemberRef {
  /// Returns the reference to the annotated declaration itself.
  public func Target() -> MemberRef {
    MemberRef { kind: 0, index: 0 }
  }

  /// Returns the reference to the annotated type itself.
  public func Item() -> MemberRef {
    MemberRef { kind: 0, index: 0 }
  }

  /// Returns the reference to the field at `index`.
  public func Field(index: usize) -> MemberRef {
    MemberRef { kind: 1, index: index }
  }

  /// Returns the reference to the enum variant at `index`.
  public func Variant(index: usize) -> MemberRef {
    MemberRef { kind: 2, index: index }
  }
}

/// One helper attribute a derive group claimed.
///
/// The attribute is removed from the target, so this handle is the only way to
/// read what it said. Two derives of one group that declare the same helper see
/// the same attribute.
public struct Attribute {
  handle: usize,
}

// An attribute is a handle, so copying one copies the number.
impl Copy for Attribute {}

impl Attribute {
  /// Wraps the handle the compiler produced.
  @macro_helper
  public func from_handle(handle: usize) -> Attribute {
    Attribute { handle: handle }
  }

  /// Returns the helper's path.
  ///
  /// A helper is written as a path, so a group may claim a qualified name. The
  /// span covers the whole attribute, not only the path.
  @macro_helper
  public func path(self: *Attribute) -> Path {
    Path::of(
      TokenStream::from_handle(helper_path((*self).handle)),
      helper_span((*self).handle),
    )
  }

  /// Returns the helper's arguments, without the parentheses.
  ///
  /// `@rename_all(snake_case)` yields one token; `@skip` yields none.
  @macro_helper
  public func arguments(self: *Attribute) -> TokenStream {
    TokenStream::from_handle(helper_arguments((*self).handle))
  }

  /// Returns a span handle covering the helper attribute.
  @macro_helper
  public func span(self: *Attribute) -> usize {
    helper_span((*self).handle)
  }
}

/// The helper attributes one position of the target carries.
public struct AttributeList {
  handle: usize,
}

// A list is a handle, so copying one copies the number.
impl Copy for AttributeList {}

impl AttributeList {
  /// Returns how many helpers the position carries.
  @macro_helper
  public func len(self: *AttributeList) -> usize {
    helper_len((*self).handle)
  }

  /// Returns whether the position carries no helper.
  @macro_helper
  public func is_empty(self: *AttributeList) -> bool {
    helper_len((*self).handle) == 0
  }

  /// Returns the helper at `index`, in source order.
  @macro_helper
  public func at(self: *AttributeList, index: usize) -> Attribute {
    Attribute::from_handle(helper_at((*self).handle, index))
  }
}
