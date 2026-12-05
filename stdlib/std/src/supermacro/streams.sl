//! A growable list of streams for `quote!` repetition.
//!
//! A macro body cannot run the standard library's generic `Vec` methods: a
//! definition's unit carries the concrete bodies its code reaches, and `Vec`'s
//! methods reach the allocator's generic machinery, so the unit has no body to
//! call. The list therefore lives in the kernel, as a handle, and this wrapper
//! is the surface a body writes. Pushing and reading are kernel calls
//! (`@macro_helper`), so they run wherever the body runs.
//!
//! The handle is stable: pushing never moves the list, so `push` takes the
//! wrapper by reference and the body does not need a mutable binding.

module supermacro::streams;

use supermacro::raw::list_at;
use supermacro::raw::list_len;
use supermacro::raw::list_new;
use supermacro::raw::list_push;
use supermacro::stream::TokenStream;

/// A list of streams known to the compiler by an opaque handle.
public struct StreamList {
  handle: usize,
}

// A list is a handle, so copying one copies the number, not the entries.
impl Copy for StreamList {}

impl StreamList {
  /// Returns a new, empty list.
  @macro_helper
  public func new() -> StreamList {
    StreamList { handle: list_new() }
  }

  /// Appends `value` and returns the new length.
  @macro_helper
  public func push(self: *StreamList, value: TokenStream) -> usize {
    list_push((*self).handle, value.handle())
  }

  /// Returns how many streams the list holds.
  @macro_helper
  public func len(self: *StreamList) -> usize {
    list_len((*self).handle)
  }

  /// Returns the stream at `index`.
  ///
  /// An index at or past the end is refused at the boundary (`E2328`), so a
  /// body that walks the list with `len` cannot read past it by accident.
  @macro_helper
  public func at(self: *StreamList, index: usize) -> TokenStream {
    TokenStream::from_handle(list_at((*self).handle, index))
  }
}
