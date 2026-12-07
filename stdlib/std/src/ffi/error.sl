//! Errors reported while constructing C strings.

module ffi;

use alloc::Global;
use core::str::Utf8Error;
use vec::TryReserveError;
use vec::Vec;

/// The position of an interior zero byte rejected while constructing a
/// `CString`.
///
/// The copying constructors borrow their input, so the rejected bytes are still
/// owned by the caller and only the offset is reported.
public struct NulError {
  position: usize,
}

impl NulError {
  /// Returns the byte offset of the first interior zero.
  public func position(self: NulError) -> usize {
    self.position
  }
}

/// Why a byte slice is not a valid C string representation.
public enum FromBytesWithNulError {
  /// The slice is empty or its last byte is not zero.
  NotNulTerminated,
  /// A zero byte appears before the final position, at this offset.
  InteriorNul(usize),
}

/// Why an owned buffer is not a valid C string representation.
///
/// Both variants return the rejected buffer, so the caller keeps the
/// allocation and can repair or reuse it.
public enum FromVecWithNulError<A = Global> {
  /// The buffer is empty or its last byte is not zero.
  NotNulTerminated(Vec<u8, A>),
  /// A zero byte appears before the final position.
  InteriorNul {
    position: usize,
    bytes: Vec<u8, A>,
  },
}

impl<A> FromVecWithNulError<A> {
  /// Returns the rejected buffer.
  public func into_bytes(self: FromVecWithNulError<A>) -> Vec<u8, A> {
    match self {
      FromVecWithNulError::NotNulTerminated(bytes) => bytes,
      FromVecWithNulError::InteriorNul { position, bytes } => {
        let _ = position;
        bytes
      }
    }
  }
}

/// The error returned by `CString::into_string`.
///
/// Carries the original `CString` and the UTF-8 validation error, so neither
/// the bytes nor the allocation are lost.
public struct IntoStringError<A = Global> {
  cstring: CString<A>,
  utf8_error: Utf8Error,
}

impl<A> IntoStringError<A> {
  /// Returns the UTF-8 validation error.
  public func utf8_error(self: *IntoStringError<A>) -> Utf8Error {
    (*self).utf8_error
  }

  /// Returns the original `CString`.
  public func into_cstring(self: IntoStringError<A>) -> CString<A> {
    self.cstring
  }
}

/// Why a `CString` could not be constructed.
public enum CStringError {
  /// The input contains an interior zero byte.
  InteriorNul(NulError),
  /// The allocator could not provide the buffer.
  Allocation(TryReserveError),
}
