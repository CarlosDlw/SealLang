//! The types a macro asks the compiler about.
//!
//! A [`Ty`] is a type the front end resolved at the call site: the answer to
//! asking what a written annotation means, after aliases, imports, and
//! generics. It is not a syntax tree node. A [`TyView`](supermacro::decl::TyView)
//! reads the tokens as written; `resolved` turns those tokens into the type the
//! compiler will check.
//!
//! Every question here is answered by the pass that is lowering the call, so a
//! name resolves exactly as the same annotation would at that position. A
//! question that has no answer is a [`QueryError`] value: a macro decides
//! whether to report it, and the compiler does not emit a diagnostic behind the
//! macro's back.
//!
//! The accessors carry `@macro_helper`, because they dispatch into the kernel
//! and need an invocation to dispatch into.

module supermacro::ty;

use core::option::Option;
use core::result::Result;
use supermacro::def::Def;
use supermacro::raw::query_align;
use supermacro::raw::query_bool;
use supermacro::raw::query_expression_type;
use supermacro::raw::query_def;
use supermacro::raw::query_implements;
use supermacro::raw::query_kind;
use supermacro::raw::query_message;
use supermacro::raw::query_size;
use supermacro::raw::query_span;
use supermacro::raw::query_ty;
use supermacro::raw::query_ty_def;
use supermacro::raw::query_ty_layout;
use supermacro::raw::query_ty_name;
use supermacro::raw::query_ty_source;
use supermacro::raw::query_type_is_copy;
use supermacro::raw::query_type_is_sized;
use supermacro::raw::query_type_needs_drop;
use supermacro::stream::TokenStream;

/// A type the front end resolved.
///
/// The value holds an opaque handle into the invocation's table. The handle is
/// not part of the surface: a macro reaches the type only through the accessors
/// here, which is what lets the representation change without touching a macro.
public struct Ty {
  handle: usize,
}

// A type is a handle, so copying one copies the number, not the type.
impl Copy for Ty {}

impl Ty {
  /// Wraps the handle a kernel operation returned.
  ///
  /// The handle must come from this invocation. A handle from another expansion
  /// is stale, a number a macro made up is invalid, and both are reported at the
  /// boundary rather than read (`E2328`).
  public func from_handle(handle: usize) -> Ty {
    Ty { handle: handle }
  }

  /// Returns the handle the type is known by.
  public func handle(self: *Ty) -> usize {
    (*self).handle
  }

  /// Returns the type's name, in source syntax.
  ///
  /// The name is canonical: aliases are expanded and arguments are substituted,
  /// so it names the type the compiler will check rather than the spelling the
  /// caller happened to use.
  @macro_helper
  public func name(self: *Ty) -> *str {
    query_ty_name((*self).handle)
  }

  /// Returns the tokens that write this type.
  ///
  /// The tokens carry the call's context, so a macro that splices them writes a
  /// name that resolves where the annotation did. This is how a macro rewrites
  /// an annotation without rebuilding it from string pieces.
  @macro_helper
  public func to_stream(self: *Ty) -> TokenStream {
    TokenStream::from_handle(query_ty_source((*self).handle))
  }

  /// Returns the type's size and alignment, or nothing when it has no layout.
  ///
  /// A type whose layout depends on an unresolved parameter has no answer at
  /// this phase, and neither does a recursive aggregate. Both are `None`: the
  /// macro asked for a number that does not exist yet.
  @macro_helper
  public func layout(self: *Ty) -> Option<Layout> {
    let answer = query_ty_layout((*self).handle);
    if query_kind(answer) == 1 {
      Option::Some(Layout::of(query_size(answer), query_align(answer)))
    } else {
      Option::None
    }
  }

  /// Returns the definition the type names, when it is nominal.
  ///
  /// A struct, enum, union, opaque type, trait object, and associated-type
  /// projection each name a definition. A primitive, a reference, a tuple, an
  /// array, and an inference variable do not, so the answer is `None` rather
  /// than an invented definition.
  @macro_helper
  public func def(self: *Ty) -> Option<Def> {
    let answer = query_ty_def((*self).handle);
    if query_kind(answer) == 16 {
      Option::Some(Def::from_handle(query_def(answer)))
    } else {
      Option::None
    }
  }

  /// Returns whether the type implements the trait the tokens name.
  ///
  /// The tokens form one trait name, resolved at the call site with this type as
  /// `Self`; explicit arguments and defaults are the ones a bound would use. The
  /// answer is the compiler's own proof, so a conditional implementation, a
  /// blanket implementation, and a supertrait are all considered. A proof that
  /// is ambiguous or depends on itself is a [`QueryError`], never a silent
  /// `false`.
  @macro_helper
  public func implements(self: *Ty, trait_path: TokenStream) -> Result<bool, QueryError> {
    bool_answer(query_implements((*self).handle, trait_path.handle()))
  }

  /// Returns whether the type satisfies `Copy`.
  ///
  /// The answer is the compiler's own rule: a primitive is `Copy`, an aggregate
  /// is `Copy` when every field is, and a parameter is `Copy` only when its
  /// bounds prove it. A proof that cannot be made here is an error value, not a
  /// silent `false`.
  @macro_helper
  public func is_copy(self: *Ty) -> Result<bool, QueryError> {
    bool_answer(query_type_is_copy((*self).handle))
  }

  /// Returns whether a value of the type needs drop glue.
  @macro_helper
  public func needs_drop(self: *Ty) -> Result<bool, QueryError> {
    bool_answer(query_type_needs_drop((*self).handle))
  }

  /// Returns whether the type has a statically known size.
  ///
  /// A slice and a trait object are unsized; a parameter is sized only when its
  /// declaration requires it. The answer is a property of the type, so it does
  /// not wait for a later phase.
  @macro_helper
  public func is_sized(self: *Ty) -> Result<bool, QueryError> {
    bool_answer(query_type_is_sized((*self).handle))
  }
}

/// Returns the inferred type of an expression, or the reason it is not
/// available at this phase.
///
/// Type checking runs after the body containing the call is expanded, so a
/// well-formed expression is a phase error today and a malformed one is a
/// syntax error. The answer is never an inference guess.
@macro_helper
public func type_of(expression: TokenStream) -> Result<Ty, QueryError> {
  ty_answer(query_expression_type(expression.handle()))
}

/// Reads one type answer, or the reason there is none.
@macro_helper
func ty_answer(answer: usize) -> Result<Ty, QueryError> {
  let kind = query_kind(answer);
  if kind == 0 {
    Result::Ok(Ty::from_handle(query_ty(answer)))
  } else {
    Result::Err(QueryError::of(kind, query_message(answer), query_span(answer)))
  }
}

/// Reads a boolean answer, or the reason there is none.
@macro_helper
func bool_answer(answer: usize) -> Result<bool, QueryError> {
  let kind = query_kind(answer);
  if kind == 18 {
    Result::Ok(query_bool(answer))
  } else {
    Result::Err(QueryError::of(kind, query_message(answer), query_span(answer)))
  }
}

/// The size and alignment of a type, in bytes.
public struct Layout {
  size: usize,
  align: usize,
}

// A layout is two numbers, so it is copied rather than moved.
impl Copy for Layout {}

impl Layout {
  /// Creates a layout from a size and an alignment.
  public func of(size: usize, align: usize) -> Layout {
    Layout { size: size, align: align }
  }

  /// Returns the size in bytes, padding included.
  public func size(self: *Layout) -> usize {
    (*self).size
  }

  /// Returns the alignment in bytes, always a power of two.
  public func align(self: *Layout) -> usize {
    (*self).align
  }
}

/// Why a type question has no answer.
///
/// The kinds are stable numbers, so a macro branches on `kind` and never parses
/// the message. The message is the compiler's own explanation, ready to be shown
/// as written.
public struct QueryError {
  kind: usize,
  message: *str,
  span: usize,
}

// An error is a kind, a message, and a span, so it is copied rather than moved.
impl Copy for QueryError {}

impl QueryError {
  /// Creates an error from the answer's parts.
  public func of(kind: usize, message: *str, span: usize) -> QueryError {
    QueryError { kind: kind, message: message, span: span }
  }

  /// Returns the stable refusal kind.
  public func kind(self: *QueryError) -> usize {
    (*self).kind
  }

  /// Returns the compiler's explanation.
  public func message(self: *QueryError) -> *str {
    (*self).message
  }

  /// Returns the span the refusal points at.
  public func span(self: *QueryError) -> usize {
    (*self).span
  }
}
