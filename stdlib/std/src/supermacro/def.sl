//! The definitions a macro asks the compiler about.
//!
//! A [`Def`] is a declaration the front end resolved at the call site: the
//! nominal type behind a resolved [`Ty`], a field of an aggregate, a variant of
//! an enum, or a method. It is not a syntax node. A view reads the tokens as
//! written; a definition is the semantic declaration the tokens name.
//!
//! The member questions are answered by the same tables the compiler uses, so a
//! field is in declaration order, a method is the function a call would reach,
//! and a trait default appears where the trait supplies it. A question that has
//! no answer is a [`QueryError`] value: a macro decides whether to report it, and
//! the compiler does not emit a diagnostic behind the macro's back.
//!
//! The accessors carry `@macro_helper`, because they dispatch into the kernel
//! and need an invocation to dispatch into.

module supermacro::def;

use core::option::Option;
use core::result::Result;
use supermacro::constant::Const;
use supermacro::decl::Visibility;
use supermacro::raw::query_const_of;
use supermacro::raw::query_def;
use supermacro::raw::query_def_attribute_count;
use supermacro::raw::query_def_declared_type;
use supermacro::raw::query_def_docs;
use supermacro::raw::query_def_fields;
use supermacro::raw::query_def_has_docs;
use supermacro::raw::query_def_name_span;
use supermacro::raw::query_def_span;
use supermacro::raw::query_def_visibility;
use supermacro::raw::query_def_kind;
use supermacro::raw::query_def_list;
use supermacro::raw::query_def_list_at;
use supermacro::raw::query_def_list_len;
use supermacro::raw::query_def_methods;
use supermacro::raw::query_def_name;
use supermacro::raw::query_def_named;
use supermacro::raw::query_def_type;
use supermacro::raw::query_def_variants;
use supermacro::raw::query_impls_of;
use supermacro::raw::query_kind;
use supermacro::raw::query_module_items;
use supermacro::raw::query_resolve_definition;
use supermacro::raw::query_message;
use supermacro::raw::query_span;
use supermacro::raw::query_ty;
use supermacro::stream::TokenStream;
use supermacro::ty::QueryError;
use supermacro::ty::Ty;

/// What a definition is.
///
/// The tags are stable, so a macro branches on `kind` and never parses a name.
/// A kind with no member question still has an identity: `Other` is what the
/// compiler answers for a definition it does not expose here.
public enum DefKind {
  /// A struct declaration.
  Struct,
  /// An enum declaration.
  Enum,
  /// A union declaration.
  Union,
  /// A function, including an inherent method, a trait method, and a host
  /// operation.
  Function,
  /// A trait declaration.
  Trait,
  /// An implementation block.
  Impl,
  /// A constant, including an associated constant.
  Const,
  /// A static, including an extern static.
  Static,
  /// A type alias, including an associated type.
  TypeAlias,
  /// A struct, union, or enum field.
  Field,
  /// An enum variant.
  Variant,
  /// An opaque type.
  Opaque,
  /// A closure definition.
  Closure,
  /// A definition the member questions do not expose.
  Other,
}

impl Copy for DefKind {}

impl DefKind {
  /// Reads the stable tag the compiler answered.
  public func of(tag: usize) -> DefKind {
    if tag == 1 {
      DefKind::Struct
    } else if tag == 2 {
      DefKind::Enum
    } else if tag == 3 {
      DefKind::Union
    } else if tag == 4 {
      DefKind::Function
    } else if tag == 5 {
      DefKind::Trait
    } else if tag == 6 {
      DefKind::Impl
    } else if tag == 7 {
      DefKind::Const
    } else if tag == 8 {
      DefKind::Static
    } else if tag == 9 {
      DefKind::TypeAlias
    } else if tag == 10 {
      DefKind::Field
    } else if tag == 11 {
      DefKind::Variant
    } else if tag == 12 {
      DefKind::Opaque
    } else if tag == 13 {
      DefKind::Closure
    } else {
      DefKind::Other
    }
  }

  /// Returns the stable tag.
  public func tag(self: *DefKind) -> usize {
    match (*self) {
      DefKind::Struct => 1,
      DefKind::Enum => 2,
      DefKind::Union => 3,
      DefKind::Function => 4,
      DefKind::Trait => 5,
      DefKind::Impl => 6,
      DefKind::Const => 7,
      DefKind::Static => 8,
      DefKind::TypeAlias => 9,
      DefKind::Field => 10,
      DefKind::Variant => 11,
      DefKind::Opaque => 12,
      DefKind::Closure => 13,
      DefKind::Other => 14,
    }
  }
}

/// A declaration the front end resolved.
///
/// The value holds an opaque handle into the invocation's table. The handle is
/// not part of the surface: a macro reaches the definition only through the
/// accessors here, which is what lets the representation change without touching
/// a macro.
public struct Def {
  handle: usize,
}

// A definition is a handle, so copying one copies the number.
impl Copy for Def {}

impl Def {
  /// Wraps the handle a kernel operation returned.
  ///
  /// The handle must come from this invocation. A handle from another expansion
  /// is stale, a number a macro made up is invalid, and both are reported at the
  /// boundary rather than read (`E2328`).
  public func from_handle(handle: usize) -> Def {
    Def { handle: handle }
  }

  /// Returns the handle the definition is known by.
  public func handle(self: *Def) -> usize {
    (*self).handle
  }

  /// Returns what the definition is.
  @macro_helper
  public func kind(self: *Def) -> DefKind {
    DefKind::of(query_def_kind((*self).handle))
  }

  /// Returns the declared name, or an empty string when it has none.
  ///
  /// A positional field has no source name: it reports an empty string and
  /// `has_name` is false.
  @macro_helper
  public func name(self: *Def) -> *str {
    query_def_name((*self).handle)
  }

  /// Returns whether the definition has a declared name.
  @macro_helper
  public func has_name(self: *Def) -> bool {
    query_def_named((*self).handle)
  }

  /// Returns the declared visibility.
  @macro_helper
  public func visibility(self: *Def) -> Visibility {
    Visibility::of(query_def_visibility((*self).handle))
  }

  /// Returns the span of the whole declaration.
  ///
  /// A generated definition carries the span of the tokens that produced it.
  /// The handle is used with `span_start`, `span_end`, and `span_file`, and can
  /// be attached to a diagnostic label or a suggestion.
  @macro_helper
  public func span(self: *Def) -> usize {
    query_span(query_def_span((*self).handle))
  }

  /// Returns the span of the declared name.
  @macro_helper
  public func name_span(self: *Def) -> usize {
    query_span(query_def_name_span((*self).handle))
  }

  /// Returns whether the declaration carries documentation.
  @macro_helper
  public func has_docs(self: *Def) -> bool {
    query_def_has_docs((*self).handle)
  }

  /// Returns the documentation text, or the empty string when there is none.
  @macro_helper
  public func docs(self: *Def) -> *str {
    query_def_docs((*self).handle)
  }

  /// Returns how many attributes the declaration carries.
  @macro_helper
  public func attribute_count(self: *Def) -> usize {
    query_def_attribute_count((*self).handle)
  }

  /// Resolves a written path to the declaration it names.
  ///
  /// The path is one declaration, without generic arguments: the question is
  /// about identity, not about an instantiation. An unqualified name is looked
  /// up where the call was written; a qualified path resolves its module first.
  /// A name that a type and a value both use answers with the type.
  @macro_helper
  public func resolve(path: TokenStream) -> Result<Def, QueryError> {
    def_answer(query_resolve_definition(path.handle()))
  }

  /// Returns the declaration's declared type.
  ///
  /// A function answers with its return type, a field with the type it was
  /// declared with, and a struct, union, or enum with the type naming it. A
  /// value item answers with the type its initializer is checked against, but
  /// only after that initializer has been lowered.
  @macro_helper
  public func declared_type(self: *Def) -> Result<Ty, QueryError> {
    type_answer(query_def_declared_type((*self).handle))
  }

  /// Returns the value of a constant, or the reason it is not available yet.
  ///
  /// A literal initializer is readable in a body query because value bodies are
  /// lowered before function bodies. An initializer that needs constant
  /// evaluation is a phase error, so the macro never receives an unevaluated
  /// tree as if it were a value. A definition that is not a constant is an
  /// invalid target.
  @macro_helper
  public func const_value(self: *Def) -> Result<Const, QueryError> {
    let answer = query_const_of((*self).handle);
    let kind = query_kind(answer);
    if kind == 20 {
      Result::Ok(Const::from_handle(answer))
    } else {
      Result::Err(QueryError::of(kind, query_message(answer), query_span(answer)))
    }
  }


  /// Returns the fields of a struct, union, or variant, in declaration order.
  ///
  /// A unit struct and a unit variant have no fields, which is an empty list. An
  /// enum has variants instead of fields, and a definition that declares no
  /// members is an error value.
  @macro_helper
  public func fields(self: *Def) -> Result<DefList, QueryError> {
    list_answer(query_def_fields((*self).handle))
  }

  /// Returns the variants of an enum, in declaration order.
  ///
  /// A definition that is not an enum is an error value.
  @macro_helper
  public func variants(self: *Def) -> Result<DefList, QueryError> {
    list_answer(query_def_variants((*self).handle))
  }

  /// Returns the methods a type or trait exposes, in declaration order.
  ///
  /// A type's list is its inherent declarations followed by the methods of every
  /// trait implementation, including a trait's default body where the
  /// implementation omits it. A trait's list is its own declarations. A
  /// definition that cannot have methods is an error value.
  @macro_helper
  public func methods(self: *Def) -> Result<DefList, QueryError> {
    list_answer(query_def_methods((*self).handle))
  }

  /// Returns a field's declared type, with its parameters still in place.
  ///
  /// A generic field prints its parameter, and a layout question about it has no
  /// answer until the parameter is instantiated. Only a field has a declared
  /// type here; any other definition is an error value.
  @macro_helper
  public func type_of(self: *Def) -> Result<Ty, QueryError> {
    let answer = query_def_type((*self).handle);
    let kind = query_kind(answer);
    if kind == 0 {
      Result::Ok(Ty::from_handle(query_ty(answer)))
    } else {
      Result::Err(QueryError::of(kind, query_message(answer), query_span(answer)))
    }
  }
}

/// A list of definitions, in declaration order.
public struct DefList {
  handle: usize,
}

// A list is a handle, so copying one copies the number.
impl Copy for DefList {}

impl DefList {
  /// Wraps the handle a kernel operation returned.
  public func from_handle(handle: usize) -> DefList {
    DefList { handle: handle }
  }

  /// Returns the handle the list is known by.
  public func handle(self: *DefList) -> usize {
    (*self).handle
  }

  /// Returns how many definitions the list holds.
  @macro_helper
  public func len(self: *DefList) -> usize {
    query_def_list_len((*self).handle)
  }

  /// Returns the definition at `index`, or nothing when the index is past the
  /// end.
  @macro_helper
  public func at(self: *DefList, index: usize) -> Option<Def> {
    if index < query_def_list_len((*self).handle) {
      Option::Some(Def::from_handle(query_def_list_at((*self).handle, index)))
    } else {
      Option::None
    }
  }
}

/// Returns a module's declarations, in declaration order.
///
/// The stream is a module path; an empty stream names the module of the call.
/// The list contains the module's own declarations: types, traits, values, and
/// macros. Imports are names of another module and are not items of this one.
@macro_helper
public func module_items(module_path: TokenStream) -> Result<DefList, QueryError> {
  list_answer(query_module_items(module_path.handle()))
}

/// Returns every implementation of the trait the tokens name.
///
/// The tokens are one trait name, without a qualifier and without arguments: the
/// question is about the trait's identity, not about one instantiation. The list
/// is in declaration order and is empty when no implementation exists. A name
/// that is not a trait and an unknown name are error values.
@macro_helper
public func impls_of(trait_path: TokenStream) -> Result<DefList, QueryError> {
  list_answer(query_impls_of(trait_path.handle()))
}

/// Reads one definition answer, or the reason there is none.
@macro_helper
func def_answer(answer: usize) -> Result<Def, QueryError> {
  let kind = query_kind(answer);
  if kind == 16 {
    Result::Ok(Def::from_handle(query_def(answer)))
  } else {
    Result::Err(QueryError::of(kind, query_message(answer), query_span(answer)))
  }
}

/// Reads one type answer, or the reason there is none.
@macro_helper
func type_answer(answer: usize) -> Result<Ty, QueryError> {
  let kind = query_kind(answer);
  if kind == 0 {
    Result::Ok(Ty::from_handle(query_ty(answer)))
  } else {
    Result::Err(QueryError::of(kind, query_message(answer), query_span(answer)))
  }
}

/// Reads a definition list answer, or the reason there is none.
@macro_helper
func list_answer(answer: usize) -> Result<DefList, QueryError> {
  let kind = query_kind(answer);
  if kind == 17 {
    Result::Ok(DefList::from_handle(query_def_list(answer)))
  } else {
    Result::Err(QueryError::of(kind, query_message(answer), query_span(answer)))
  }
}
