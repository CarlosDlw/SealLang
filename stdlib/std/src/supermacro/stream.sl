//! The tokens a macro works with.
//!
//! A `TokenStream` is the compiler's own token sequence. The value holds an
//! opaque handle: the kernel owns the tokens, so a macro passes a stream around
//! without copying it, and the compiler decides what the tokens are. The handle
//! is not part of the surface — a macro reaches it only through the constructors
//! and accessors here, which is what lets the representation change without
//! touching a macro.

module supermacro::stream;

/// A sequence of tokens known to the compiler by an opaque handle.
public struct TokenStream {
  handle: usize,
}

// A stream is a handle, so copying one copies the number, not the tokens.
impl Copy for TokenStream {}

impl TokenStream {
  /// Wraps the handle a kernel operation returned.
  ///
  /// The handle must come from the invocation or from an operation the
  /// invocation ran in this same expansion. A handle from another expansion is
  /// stale, a number a macro made up is invalid, and both are reported at the
  /// boundary rather than read (`E2328`).
  public func from_handle(handle: usize) -> TokenStream {
    TokenStream { handle: handle }
  }

  /// Returns the handle the stream is known by.
  ///
  /// The only meaningful use is handing the stream back to the compiler, either
  /// in an [`Expansion`](supermacro::expansion::Expansion) or to another kernel
  /// operation that takes a stream.
  public func handle(self: *TokenStream) -> usize {
    (*self).handle
  }
}
