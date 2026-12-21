//! The owning NUL-terminated C string.

module ffi;

use alloc::Allocator;
use alloc::Global;
use core::convert::AsRef;
use core::convert::From;
use core::convert::TryFrom;
use core::option::Option;
use core::result::Result;
use core::str::Utf8Error;
use core::str::from_utf8_checked;
use string::String;
use vec::TryReserveError;
use vec::Vec;

/// An owned NUL-terminated C string.
///
/// The buffer is a `Vec<u8, A>` whose length is at least one. Its last byte is
/// zero and no earlier byte is zero, so `as_ptr` can be passed to a C function
/// that expects a `const char *`. The field is private and there is no mutation
/// API; every safe constructor establishes and preserves that representation.
///
/// Dropping the value releases the buffer through `A`. `into_raw` leaks it on
/// purpose and `from_raw` is the only reclaim path; calling C `free` on the
/// pointer is undefined behavior because the block belongs to the Seal
/// allocator.
public struct CString<A = Global> {
  bytes: Vec<u8, A>,
}

impl CString {
  /// Creates a C string by copying `value` and appending the terminator.
  ///
  /// # Panics
  ///
  /// Panics when the allocator cannot provide the buffer. The panic reports the
  /// caller's source location. Use `try_new` for the total form.
  @track_caller
  public func new(value: *str) -> Result<CString, NulError> {
    match CString::try_new(value) {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => match error {
        CStringError::InteriorNul(nul) => Result::Err(nul),
        CStringError::Allocation(_) => panic("CString allocation failed"),
      },
    }
  }

  /// Fallible form of `new`.
  public func try_new(value: *str) -> Result<CString, CStringError> {
    CString::<Global>::try_new_in(value, Global {})
  }

  /// Creates a C string by copying `value` and appending the terminator.
  ///
  /// # Panics
  ///
  /// Panics when the allocator cannot provide the buffer. The panic reports the
  /// caller's source location. Use `try_from_bytes` for the total form.
  @track_caller
  public func from_bytes(value: *[u8]) -> Result<CString, NulError> {
    match CString::try_from_bytes(value) {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => match error {
        CStringError::InteriorNul(nul) => Result::Err(nul),
        CStringError::Allocation(_) => panic("CString allocation failed"),
      },
    }
  }

  /// Fallible form of `from_bytes`.
  public func try_from_bytes(value: *[u8]) -> Result<CString, CStringError> {
    CString::<Global>::try_from_bytes_in(value, Global {})
  }

  /// Copies the content of `value` into a new global `CString`.
  ///
  /// Returns the allocation failure instead of panicking. The content is
  /// already terminated by `CStr`'s invariant, so no interior zero is
  /// possible.
  public func from_c_str(value: *CStr) -> Result<CString, TryReserveError> {
    CString::<Global>::from_c_str_in(value, Global {})
  }

  /// Consumes the value and returns the pointer to its first content byte.
  ///
  /// The allocation is leaked on purpose; reclaim it with `from_raw`. The
  /// returned pointer is valid for `len() + 1` bytes and must never be passed
  /// to C `free`.
  ///
  /// # Panics
  ///
  /// Panics when the buffer cannot be shrunk to its exact length. The panic
  /// reports the caller's source location.
  @track_caller
  public func into_raw(self: CString) -> *raw mut u8 {
    let mut bytes = self.bytes;
    match bytes.try_shrink_to_fit() {
      Result::Ok(_) => {}
      Result::Err(_) => {
        panic("CString into_raw could not shrink the allocation");
      }
    }
    let parts = bytes.into_raw_parts();
    parts.0
  }

  /// Reclaims a pointer returned by `into_raw`.
  ///
  /// The buffer is rebuilt with the length recovered from the terminator, so
  /// the original capacity must be exactly `len() + 1`; `into_raw` guarantees
  /// that.
  ///
  /// # Safety
  ///
  /// `pointer` must be non-null and point to a Seal allocation produced by
  /// `CString::into_raw`, with the same allocator and untouched bytes. The
  /// pointer must not have been reclaimed or freed before.
  public unsafe func from_raw(pointer: *raw mut u8) -> CString {
    let length = unsafe { unbounded_len(pointer as *raw u8) };
    let bytes =
      unsafe { Vec::<u8>::from_raw_parts(pointer, length + 1, length + 1) };
    CString { bytes: bytes }
  }
}

impl<A: Allocator> CString<A> {
  /// Creates a C string through `allocator`.
  ///
  /// # Panics
  ///
  /// Panics when `allocator` cannot provide the buffer. The panic reports the
  /// caller's source location. Use `try_new_in` for the total form.
  @track_caller
  public func new_in(
    value: *str,
    allocator: A,
  ) -> Result<CString<A>, NulError> {
    match CString::<A>::try_new_in(value, allocator) {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => match error {
        CStringError::InteriorNul(nul) => Result::Err(nul),
        CStringError::Allocation(_) => panic("CString allocation failed"),
      },
    }
  }

  /// Fallible form of `new_in`.
  public func try_new_in(
    value: *str,
    allocator: A,
  ) -> Result<CString<A>, CStringError> {
    CString::<A>::try_copy(value.as_bytes(), allocator)
  }

  /// Creates a C string from arbitrary bytes through `allocator`.
  ///
  /// # Panics
  ///
  /// Panics when `allocator` cannot provide the buffer. The panic reports the
  /// caller's source location. Use `try_from_bytes_in` for the total form.
  @track_caller
  public func from_bytes_in(
    value: *[u8],
    allocator: A,
  ) -> Result<CString<A>, NulError> {
    match CString::<A>::try_from_bytes_in(value, allocator) {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => match error {
        CStringError::InteriorNul(nul) => Result::Err(nul),
        CStringError::Allocation(_) => panic("CString allocation failed"),
      },
    }
  }

  /// Fallible form of `from_bytes_in`.
  public func try_from_bytes_in(
    value: *[u8],
    allocator: A,
  ) -> Result<CString<A>, CStringError> {
    CString::<A>::try_copy(value, allocator)
  }

  /// Copies the content of `value` through `allocator`.
  ///
  /// Returns the allocation failure instead of panicking.
  public func from_c_str_in(
    value: *CStr,
    allocator: A,
  ) -> Result<CString<A>, TryReserveError> {
    match CString::<A>::try_terminated_copy(value.to_bytes(), allocator) {
      Result::Ok(bytes) => Result::Ok(CString { bytes: bytes }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Adopts an owned buffer that already ends in exactly one zero byte.
  ///
  /// Never allocates. On error the variant carries the buffer back, so the
  /// caller keeps the allocation.
  public func from_vec_with_nul(
    bytes: Vec<u8, A>,
  ) -> Result<CString<A>, FromVecWithNulError<A>> {
    let length = bytes.len();
    if length == 0 || bytes[length - 1] != 0 {
      return Result::Err(FromVecWithNulError::NotNulTerminated(bytes));
    }
    let interior = nul_position(bytes.as_slice(), length - 1);
    match interior {
      Option::Some(position) => {
        Result::Err(FromVecWithNulError::InteriorNul {
          position: position,
          bytes: bytes,
        })
      }
      Option::None => Result::Ok(CString { bytes: bytes }),
    }
  }

  /// Adopts an owned buffer without validating it.
  ///
  /// # Safety
  ///
  /// `bytes` must be non-empty, end in exactly one zero byte, and contain no
  /// zero byte before the final position.
  public unsafe func from_vec_with_nul_unchecked(
    bytes: Vec<u8, A>,
  ) -> CString<A> {
    CString { bytes: bytes }
  }

  /// Returns the content length, excluding the terminator.
  public func len(self: *CString<A>) -> usize {
    (*self).bytes.len() - 1
  }

  /// Returns `true` when the content is empty.
  public func is_empty(self: *CString<A>) -> bool {
    self.len() == 0
  }

  /// Returns the content bytes, excluding the terminator.
  ///
  /// The view borrows this `CString`, so the value cannot be moved or dropped
  /// while the view is used.
  public func as_bytes(self: *CString<A>) -> *[u8] {
    let length = (*self).bytes.len() - 1;
    let pointer = (*self).bytes.as_ptr() as *raw u8;
    // The pointer belongs to `self` and covers the initialized prefix.
    let raw: *raw [u8] = unsafe { pointer.with_len(length) };
    unsafe { owned_view(*self, raw) }
  }

  /// Returns the full bytes, including the terminator.
  ///
  /// The view borrows this `CString`.
  public func as_bytes_with_nul(self: *CString<A>) -> *[u8] {
    (*self).bytes.as_slice()
  }

  /// Returns a `CStr` view of the content and terminator.
  ///
  /// The view borrows this `CString`.
  public func as_c_str(self: *CString<A>) -> CStr {
    let length = (*self).bytes.len();
    let pointer = (*self).bytes.as_ptr() as *raw u8;
    // The pointer belongs to `self` and covers the content plus terminator.
    let raw: *raw [u8] = unsafe { pointer.with_len(length) };
    let bytes: *[u8] = unsafe { owned_view(*self, raw) };
    CStr { bytes: bytes }
  }

  /// Validates the content as UTF-8.
  public func to_str(self: *CString<A>) -> Result<*str, Utf8Error> {
    from_utf8_checked(self.as_bytes())
  }

  /// Returns the pointer to the first content byte.
  ///
  /// The terminator follows the last content byte; the pointer is valid for
  /// `len() + 1` bytes for as long as the value is alive and not moved.
  public func as_ptr(self: *CString<A>) -> *raw u8 {
    (*self).bytes.as_ptr()
  }

  /// Returns `as_ptr` typed for a `const char *` prototype.
  public func as_c_char_ptr(self: *CString<A>) -> *raw c_char {
    self.as_ptr() as *raw c_char
  }

  /// Consumes the value and returns the content without the terminator.
  public func into_bytes(self: CString<A>) -> Vec<u8, A> {
    let mut bytes = self.bytes;
    let length = bytes.len() - 1;
    bytes.truncate(length);
    bytes
  }

  /// Consumes the value and returns the full buffer.
  public func into_bytes_with_nul(self: CString<A>) -> Vec<u8, A> {
    self.bytes
  }

  /// Validates the content as UTF-8 and returns it as a `String`.
  ///
  /// On failure the error carries the original `CString`, so the allocation and
  /// the bytes are preserved.
  public func into_string(
    self: CString<A>,
  ) -> Result<String<A>, IntoStringError<A>> {
    let bytes = self.into_bytes();
    match String::<A>::from_utf8(bytes) {
      Result::Ok(text) => Result::Ok(text),
      Result::Err(error) => {
        let utf8_error = error.utf8_error();
        let mut bytes = error.into_bytes();
        bytes.push(0u8);
        Result::Err(IntoStringError {
          cstring: CString { bytes: bytes },
          utf8_error: utf8_error,
        })
      }
    }
  }

  /// Scans `source` for an interior zero and copies it through `allocator`.
  ///
  /// The scan happens before the allocation, so a rejected input allocates
  /// nothing.
  func try_copy(
    source: *[u8],
    allocator: A,
  ) -> Result<CString<A>, CStringError> {
    match nul_position(source, source.len()) {
      Option::Some(position) => {
        Result::Err(CStringError::InteriorNul(NulError {
          position: position,
        }))
      }
      Option::None => {
        match CString::<A>::try_terminated_copy(source, allocator) {
          Result::Ok(bytes) => Result::Ok(CString { bytes: bytes }),
          Result::Err(error) => Result::Err(CStringError::Allocation(error)),
        }
      }
    }
  }

  /// Copies `source` and appends the terminator into an exact-size buffer.
  func try_terminated_copy(
    source: *[u8],
    allocator: A,
  ) -> Result<Vec<u8, A>, TryReserveError> {
    let mut bytes =
      match Vec::<u8, A>::try_with_capacity_in(source.len() + 1, allocator) {
        Result::Ok(bytes) => bytes,
        Result::Err(error) => {
          return Result::Err(error);
        }
      };
    bytes.extend_from_slice(source);
    bytes.push(0u8);
    Result::Ok(bytes)
  }
}

impl<A: Allocator> AsRef<[u8]> for CString<A> {
  /// Returns the content bytes without the terminator as a shared slice view.
  func as_ref(self: *CString<A>) -> *[u8] {
    self.as_bytes()
  }
}

impl<A: Allocator> From<CString<A>> for Vec<u8, A> {
  /// Transfers the byte allocation without the terminator.
  func from(value: CString<A>) -> Vec<u8, A> {
    value.into_bytes()
  }
}

impl TryFrom<*str> for CString {
  type Error = CStringError;

  /// Copies `value` and appends the terminator, rejecting interior zero bytes.
  func try_from(value: *str) -> Result<CString, CStringError> {
    CString::try_new(value)
  }
}

impl TryFrom<*[u8]> for CString {
  type Error = CStringError;

  /// Copies arbitrary bytes and appends the terminator.
  func try_from(value: *[u8]) -> Result<CString, CStringError> {
    CString::try_from_bytes(value)
  }
}

impl<A: Allocator> TryFrom<Vec<u8, A>> for CString<A> {
  type Error = FromVecWithNulError<A>;

  /// Adopts an owned buffer that already ends in exactly one zero byte.
  func try_from(value: Vec<u8, A>) -> Result<CString<A>, FromVecWithNulError<A>> {
    CString::<A>::from_vec_with_nul(value)
  }
}

impl<A: Allocator> TryFrom<CString<A>> for String<A> {
  type Error = IntoStringError<A>;

  /// Validates UTF-8 and returns the original `CString` on failure.
  func try_from(value: CString<A>) -> Result<String<A>, IntoStringError<A>> {
    value.into_string()
  }
}

impl<A> From<IntoStringError<A>> for CString<A> {
  /// Recovers the original C string from a failed UTF-8 conversion.
  func from(value: IntoStringError<A>) -> CString<A> {
    value.into_cstring()
  }
}
