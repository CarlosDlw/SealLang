//! The syntax contexts a macro builds names with.
//!
//! A token carries a context: the set of scopes its name resolves against. A
//! captured token keeps the caller's context, so it resolves where the caller
//! wrote it; a token a template emits carries the macro's definition context, so
//! it resolves beside the macro and the caller cannot name it.
//!
//! Sometimes one token has to read both places. A macro that introduces a
//! temporary and stores a captured value in it wants a name visible to the
//! template *and* to the captured tokens, and a macro that rewrites a caller's
//! expression wants to keep the caller's names while removing its own temporary.
//! The operations here build exactly those contexts:
//!
//! - [`context_call_site`] is the context of the call's name token: the place
//!   the caller wrote.
//! - [`context_def_site`] is the context of the enclosing definition: the place
//!   the macro was written.
//! - [`context_fresh`] adds one new introduction scope over the definition site,
//!   so two invocations never share a temporary even when they nest.
//! - [`context_join`] unions two contexts of one definition-site family, which
//!   is how a name becomes visible to a template and a captured token at once.
//! - [`context_strip`] removes the current invocation's own scopes, leaving every
//!   foreign scope in place.
//!
//! The compiler enforces the boundaries, not the macro author. A context from a
//! finished session is `E2340`, joining two definition-site families is `E2342`,
//! and a handle the invocation did not create is `E2328`; all three are reported
//! at the call, and no operation returns a value that would make the caller
//! check for them.

module supermacro::context;

use supermacro::raw::context_call_site_raw;
use supermacro::raw::context_def_site_raw;
use supermacro::raw::context_fresh_raw;
use supermacro::raw::context_join_raw;
use supermacro::raw::context_scope_at_raw;
use supermacro::raw::context_scope_len_raw;
use supermacro::raw::context_site_at_raw;
use supermacro::raw::context_site_len_raw;
use supermacro::raw::context_strip_raw;
use supermacro::raw::context_token_raw;
use supermacro::raw::context_with_token_raw;
use supermacro::token::Token;

/// One syntax context, known to the compiler by an opaque handle.
///
/// The handle names an interned set of scopes. Two contexts are equal exactly
/// when their sets are, so comparing handles compares meaning: the compiler
/// interns a set once, whatever operations built it.
public struct Context {
  handle: usize,
}

// A context is a handle, so copying one copies the number, not the table entry.
impl Copy for Context {}

impl Context {
  /// Wraps the handle a kernel operation returned.
  public func from_handle(handle: usize) -> Context {
    Context { handle: handle }
  }

  /// Returns the handle the context is known by.
  public func handle(self: *Context) -> usize {
    (*self).handle
  }
}

/// Returns the context of the call's name token.
///
/// This is the caller's context: a name built with it resolves where the
/// invocation was written.
@macro_helper
public func context_call_site() -> Context {
  Context::from_handle(context_call_site_raw())
}

/// Returns the context of the enclosing definition.
///
/// A name built with it resolves beside the macro, so the code around the call
/// cannot spell it.
@macro_helper
public func context_def_site() -> Context {
  Context::from_handle(context_def_site_raw())
}

/// Returns a fresh context over the enclosing definition site.
///
/// The context keeps the definition site and adds one new introduction scope, so
/// it resolves beside the macro and is still private to this invocation. Two
/// calls to `fresh` never produce the same context, which is what keeps nested
/// invocations from capturing each other's temporaries.
@macro_helper
public func context_fresh() -> Context {
  Context::from_handle(context_fresh_raw())
}

/// Joins two contexts of one definition-site family.
///
/// The result carries every scope of both operands, so a name built with it
/// resolves against both the template's bindings and the captured tokens'. The
/// operands must name the same definition sites: joining across two macro
/// definitions would make one unqualified name reach two modules, so the
/// compiler refuses it with `E2342`.
@macro_helper
public func context_join(left: Context, right: Context) -> Context {
  Context::from_handle(context_join_raw(left.handle, right.handle))
}

/// Removes the current invocation's scopes from `context`.
///
/// The definition scope and marks of the invocation running now are removed;
/// every other scope survives. The result is a context that a caller's token
/// would resolve in, which is how a macro rewrites a captured expression without
/// its own temporaries leaking into the lookup.
@macro_helper
public func context_strip(context: Context) -> Context {
  Context::from_handle(context_strip_raw(context.handle))
}

/// Returns how many scopes a context carries.
@macro_helper
public func context_scope_len(context: Context) -> usize {
  context_scope_len_raw(context.handle)
}

/// Returns one scope handle of a context, in ascending order.
///
/// An index at or past the end is `E2328` at the call; the boundary
/// bounds-checks every access instead of wrapping around.
@macro_helper
public func context_scope_at(context: Context, index: usize) -> usize {
  context_scope_at_raw(context.handle, index)
}

/// Returns how many definition sites a context carries.
@macro_helper
public func context_site_len(context: Context) -> usize {
  context_site_len_raw(context.handle)
}

/// Returns one definition-site handle of a context, in scope order.
@macro_helper
public func context_site_at(context: Context, index: usize) -> usize {
  context_site_at_raw(context.handle, index)
}

/// Returns the context a token carries.
@macro_helper
public func token_context(token: Token) -> Context {
  Context::from_handle(context_token_raw(token.handle()))
}

/// Returns `token` with `context` in place of the context it carried.
///
/// The token's text and span are unchanged; only the scopes its name resolves
/// against change.
@macro_helper
public func token_with_context(token: Token, context: Context) -> Token {
  Token::from_handle(context_with_token_raw(token.handle(), context.handle()))
}
