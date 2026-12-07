//! Private byte scans shared by `CStr` and `CString`.

module ffi;

use core::option::Option;
use core::result::Result;

/// Returns the offset of the first zero byte at or after `pointer`.
///
/// The scan has no upper bound: it relies on the caller's promise that a zero
/// byte exists in the readable sequence.
///
/// # Safety
///
/// `pointer` must be non-null, aligned for `u8`, and readable up to and
/// including the first zero byte.
func unbounded_len(pointer: *raw u8) -> usize {
  let mut index = 0usize;
  unsafe {
    while pointer.add(index).read() != 0 {
      index += 1;
    }
  }
  index
}

/// Returns the offset of the first zero byte before `limit`, or `None`.
///
/// A null pointer returns `None` without reading. A zero byte at index
/// `limit - 1` is found; one at `limit` is outside the range.
///
/// # Safety
///
/// When `pointer` is non-null, it must be aligned for `u8` and readable for
/// `limit` bytes.
func terminated_len(pointer: *raw u8, limit: usize) -> Option<usize> {
  if pointer.is_null() {
    return Option::None;
  }
  let mut index = 0usize;
  unsafe {
    while index < limit {
      if pointer.add(index).read() == 0 {
        return Option::Some(index);
      }
      index += 1;
    }
  }
  Option::None
}

/// Returns the index of the first zero byte in `bytes` below `limit`.
///
/// `limit` is clamped to the slice length, so a caller may pass the full length
/// without checking it first.
func nul_position(bytes: *[u8], limit: usize) -> Option<usize> {
  let mut end = limit;
  if end > bytes.len() {
    end = bytes.len();
  }
  let mut index = 0usize;
  while index < end {
    if bytes[index] == 0 {
      return Option::Some(index);
    }
    index += 1;
  }
  Option::None
}

/// Validates the representation of a C string and returns its content length.
///
/// A valid representation is non-empty, ends in exactly one zero byte, and has
/// no zero byte before the final position.
func validate_with_nul(bytes: *[u8]) -> Result<usize, FromBytesWithNulError> {
  let length = bytes.len();
  if length == 0 || bytes[length - 1] != 0 {
    return Result::Err(FromBytesWithNulError::NotNulTerminated);
  }
  match nul_position(bytes, length - 1) {
    Option::Some(position) => {
      Result::Err(FromBytesWithNulError::InteriorNul(position))
    }
    Option::None => Result::Ok(length - 1),
  }
}
