//! What a call passes to its macro.
//!
//! A bang macro takes exactly one parameter, and the compiler binds it to the
//! call's tokens before the body runs. The value is the invocation: the group the
//! call was written with, flattened into one stream. A call written as `name!(a,
//! b)` therefore binds a stream of three tokens, and `name!()` binds an empty
//! one; the macro's own declaration decides what the tokens must mean.
//!
//! The tokens keep the spans the caller wrote, so a diagnostic about one of them
//! points at the caller's source, and a name the macro keeps resolves where the
//! caller wrote it. The representation is private: a body reads the stream
//! through [`tokens`](Invocation::tokens).

module supermacro::invocation;

use supermacro::stream::TokenStream;

/// The tokens of one call, in the order the caller wrote them.
public struct Invocation {
  stream: TokenStream,
}

// An invocation is a handle, so it is copied rather than moved into a call.
impl Copy for Invocation {}

impl Invocation {
  /// Returns the tokens the call passed.
  ///
  /// The stream is the whole argument group, delimiters removed: a call with no
  /// arguments yields an empty stream, and a call with commas yields the names
  /// and the commas between them.
  public func tokens(self: *Invocation) -> TokenStream {
    (*self).stream
  }
}
