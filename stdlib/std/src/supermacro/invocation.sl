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
//! caller wrote it.
//!
//! The stream is a public field because a macro body forwards it with a literal:
//! the body runs before the program's functions exist, so it cannot call an
//! accessor (`E2363`). The compiler fills the field when it binds the parameter,
//! and every handle it holds is validated at the boundary (`E2328`).

module supermacro::invocation;

use supermacro::stream::TokenStream;

/// The tokens of one call, in the order the caller wrote them.
public struct Invocation {
  /// The whole argument group, delimiters removed.
  public stream: TokenStream,
}

// An invocation is a handle, so it is copied rather than moved into a call.
impl Copy for Invocation {}
