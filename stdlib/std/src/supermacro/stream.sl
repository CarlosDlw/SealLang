//! The tokens a macro works with.
//!
//! A `TokenStream` is the compiler's own token sequence. The value carries an
//! opaque word: the kernel owns the tokens, so a macro passes a stream around
//! without copying it, and the compiler decides what the tokens are.
//!
//! The word is a public field because a macro body builds its values before the
//! program's own functions exist (`E2363`): a body wraps the word a host
//! operation returned, and hands the stream back inside an expansion. Every word
//! is validated at the boundary, so a stream a macro builds can never name an
//! object the compiler did not create (`E2328`).

module supermacro::stream;

/// A sequence of tokens known to the compiler by an opaque handle.
public struct TokenStream {
  /// The invocation-scoped handle the kernel returned for these tokens.
  public handle: usize,
}

// A stream is a handle: copying one copies the word, not the tokens.
impl Copy for TokenStream {}
