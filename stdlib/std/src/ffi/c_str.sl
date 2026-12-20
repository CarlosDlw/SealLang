//! The borrowed view of a NUL-terminated C string.

module ffi;

use alloc::Allocator;
use core::convert::AsRef;
use core::option::Option;
use core::result::Result;
use core::str::Utf8Error;
use core::str::from_utf8_checked;
use core::str::from_utf8_unchecked;
use string::String;
use vec::TryReserveError;

/// A borrowed view of a C string.
///
/// The slice always contains the content followed by exactly one zero byte, so
/// `len` is the slice length minus one. The terminator is part of the stored
/// view: `to_bytes` excludes it, `to_bytes_with_nul` includes it, and `as_ptr`
/// points at the first content byte.
///
/// # Borrowing
///
/// `from_bytes_with_nul`, `from_bytes_until_nul`, and `CString::as_c_str`
/// return a `CStr` whose borrow points at the input slice or at the owning
/// `CString`; the compiler keeps that owner alive for as long as the view is
/// used. `from_ptr` cannot observe the allocation behind a raw pointer, so it
/// carries a synthetic borrow and the caller is responsible for the pointer's
/// lifetime.
///
/// # Copying
///
/// `CStr` is `Copy` because it is a borrowed, read-only view.
public struct CStr {
  bytes: *[u8],
}

impl Copy for CStr {}

impl CStr {
  /// Returns the content length, excluding the terminator.
  public func len(self: *CStr) -> usize {
    (*self).bytes.len() - 1
  }

  /// Returns `true` when the content is empty.
  public func is_empty(self: *CStr) -> bool {
    self.len() == 0
  }

  /// Returns the content bytes, excluding the terminator.
  public func to_bytes(self: *CStr) -> *[u8] {
    let length = self.len();
    &(*self).bytes[0..length]
  }

  /// Returns the full bytes, including the terminator.
  public func to_bytes_with_nul(self: *CStr) -> *[u8] {
    &(*self).bytes[..]
  }

  /// Validates the content as UTF-8.
  public func to_str(self: *CStr) -> Result<*str, Utf8Error> {
    from_utf8_checked(self.to_bytes())
  }

  /// Converts the content to a new `String`, replacing every invalid UTF-8
  /// sequence with U+FFFD.
  ///
  /// Returns the allocation failure instead of panicking. The replacing
  /// conversion never loses input: an incomplete sequence at the end produces
  /// one replacement character.
  public func to_string_lossy(self: *CStr) -> Result<String, TryReserveError> {
    append_lossy(self.to_bytes(), String::new())
  }

  /// Fallible form of `to_string_lossy` that allocates through `allocator`.
  public func to_string_lossy_in<A: Allocator>(
    self: *CStr,
    allocator: A,
  ) -> Result<String<A>, TryReserveError> {
    append_lossy(self.to_bytes(), String::<A>::new_in(allocator))
  }

  /// Returns the pointer to the first content byte.
  ///
  /// The terminator follows the last content byte, so the pointer is valid for
  /// `len() + 1` bytes for as long as the view is usable.
  public func as_ptr(self: *CStr) -> *raw u8 {
    ((*self).bytes as *raw [u8]).data()
  }

  /// Returns `as_ptr` typed for a `const char *` prototype.
  public func as_c_char_ptr(self: *CStr) -> *raw c_char {
    self.as_ptr() as *raw c_char
  }

  /// Creates a view of a NUL-terminated byte sequence.
  ///
  /// # Safety
  ///
  /// `pointer` must be non-null, aligned for `u8`, and point to a readable
  /// sequence of bytes whose first zero byte terminates it.
  ///
  /// # Panics
  ///
  /// Panics when `pointer` is null. The panic reports the caller's source
  /// location.
  @track_caller
  public unsafe func from_ptr(pointer: *raw u8) -> CStr {
    if pointer.is_null() {
      panic("CStr::from_ptr received a null pointer");
    }
    let length = unsafe { unbounded_len(pointer) };
    let bytes: *[u8] =
      unsafe { raw_view(unsafe { pointer.with_len(length + 1) }) };
    CStr { bytes: bytes }
  }

  /// Creates a view of a NUL-terminated byte sequence, reading at most `limit`
  /// bytes.
  ///
  /// Returns `Option::None` when no zero byte is found before `limit` or when
  /// `pointer` is null. The bound makes this the constructor for untrusted
  /// buffers.
  ///
  /// # Safety
  ///
  /// When `pointer` is non-null, it must be aligned for `u8` and readable for
  /// `limit` bytes.
  public unsafe func from_ptr_with_limit(
    pointer: *raw u8,
    limit: usize,
  ) -> Option<CStr> {
    let length = unsafe { terminated_len(pointer, limit) };
    match length {
      Option::Some(found) => {
        let bytes: *[u8] =
          unsafe { raw_view(unsafe { pointer.with_len(found + 1) }) };
        Option::Some(CStr { bytes: bytes })
      }
      Option::None => Option::None,
    }
  }

  /// Creates a view from a byte slice that already ends in exactly one zero
  /// byte.
  ///
  /// The returned view borrows `bytes`. Returns the reason the slice is not a
  /// valid representation, distinguishing a missing terminator from an interior
  /// zero.
  public func from_bytes_with_nul(
    bytes: *[u8],
  ) -> Result<CStr, FromBytesWithNulError> {
    match validate_with_nul(bytes) {
      Result::Ok(_) => Result::Ok(CStr { bytes: bytes }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Creates a view from a byte slice without validating it.
  ///
  /// # Safety
  ///
  /// `bytes` must be non-empty, end in exactly one zero byte, and contain no
  /// zero byte before the final position.
  public unsafe func from_bytes_with_nul_unchecked(bytes: *[u8]) -> CStr {
    CStr { bytes: bytes }
  }

  /// Creates a view from the prefix of `bytes` up to and including the first
  /// zero byte.
  ///
  /// Returns `Option::None` when `bytes` has no zero byte. The returned view
  /// borrows `bytes`.
  public func from_bytes_until_nul(bytes: *[u8]) -> Option<CStr> {
    let length = bytes.len();
    match nul_position(bytes, length) {
      Option::Some(position) => {
        Option::Some(CStr { bytes: &bytes[0..position + 1] })
      }
      Option::None => Option::None,
    }
  }
}

/// Appends `bytes` to `output`, replacing each invalid UTF-8 sequence with
/// U+FFFD.
///
/// Shared by the global and allocator-generic lossy conversions.
func append_lossy<A: Allocator>(
  bytes: *[u8],
  output: String<A>,
) -> Result<String<A>, TryReserveError> {
  let mut output = output;
  let length = bytes.len();
  let mut offset = 0usize;
  while offset < length {
    let rest = &bytes[offset..length];
    match from_utf8_checked(rest) {
      Result::Ok(text) => {
        match output.try_push_str(text) {
          Result::Ok(_) => {}
          Result::Err(failure) => {
            return Result::Err(failure);
          }
        }
        offset = length;
      }
      Result::Err(error) => {
        let valid = error.valid_up_to();
        let prefix = &rest[0..valid];
        // `prefix` is valid UTF-8: it ends at the first invalid byte.
        let text = unsafe { from_utf8_unchecked(prefix) };
        match output.try_push_str(text) {
          Result::Ok(_) => {}
          Result::Err(failure) => {
            return Result::Err(failure);
          }
        }
        match output.try_push('\u{fffd}') {
          Result::Ok(_) => {}
          Result::Err(failure) => {
            return Result::Err(failure);
          }
        }
        let skip = match error.error_len() {
          Option::Some(size) => size,
          Option::None => rest.len() - valid,
        };
        offset = offset + valid + skip;
      }
    }
  }
  Result::Ok(output)
}

impl AsRef<[u8]> for CStr {
  /// Returns the content bytes without the terminator as a shared slice view.
  func as_ref(self: *CStr) -> *[u8] {
    self.to_bytes()
  }
}
