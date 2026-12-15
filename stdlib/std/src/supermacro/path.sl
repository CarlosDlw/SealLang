//! One path a macro parsed.
//!
//! A `Path` is the token sequence the compiler's parser accepted, so a macro can
//! put the path back into an expansion unchanged and print it the way the caller
//! wrote it. The segments are not split here: the token stream is the path, and
//! the span covers exactly those tokens.

module supermacro::path;

use supermacro::stream::TokenStream;

/// One path, with the tokens it was parsed from.
public struct Path {
  tokens: TokenStream,
  span: usize,
}

// A path is a stream handle and a span handle, so copying one copies numbers.
impl Copy for Path {}

impl Path {
  /// Wraps the tokens a path parse consumed and the span it covered.
  public func of(tokens: TokenStream, span: usize) -> Path {
    Path { tokens: tokens, span: span }
  }

  /// Returns the path's tokens, in source order.
  public func tokens(self: *Path) -> TokenStream {
    (*self).tokens
  }

  /// Returns a span handle covering the whole path.
  public func span(self: *Path) -> usize {
    (*self).span
  }

  /// Renders the path as source text that lexes back to the same tokens.
  ///
  /// The path has no surrounding layout: the printed stream's trailing line
  /// break is not part of the spelling, so a caller can compare the result
  /// with a name directly.
  @macro_helper
  public func text(self: *Path) -> *str {
    (*self).tokens.to_text().trim()
  }
}
