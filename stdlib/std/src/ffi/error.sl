//! Errors reported while constructing C strings.

module ffi;

use alloc::Global;
use core::convert::From;
use core::error::Error;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::option::Option;
use core::result::Result;
use core::str::Utf8Error;
use vec::TryReserveError;
use vec::Vec;

/// Writes the human message for an allocation failure.
func write_reserve_human(error: *TryReserveError, f: *mut Formatter) -> Result<(), FmtError> {
  f.text(match error {
    TryReserveError::CapacityOverflow => "the requested capacity is too large",
    TryReserveError::AllocationFailed => "the allocator could not provide memory",
  })
}

/// Writes the developer name for an allocation failure.
func write_reserve_developer(error: *TryReserveError, f: *mut Formatter) -> Result<(), FmtError> {
  f.text(match error {
    TryReserveError::CapacityOverflow => "TryReserveError::CapacityOverflow",
    TryReserveError::AllocationFailed => "TryReserveError::AllocationFailed",
  })
}

/// Writes the human message for an invalid UTF-8 sequence.
func write_utf8_human(error: Utf8Error, f: *mut Formatter) -> Result<(), FmtError> {
  f.text("invalid UTF-8 at byte ")?;
  f.integer(error.valid_up_to() as i128, 64)
}

/// Writes the developer fields for an invalid UTF-8 sequence.
func write_utf8_details(error: Utf8Error, f: *mut Formatter) -> Result<(), FmtError> {
  f.text("valid_up_to: ")?;
  f.integer(error.valid_up_to() as i128, 64)?;
  f.text(", error_len: ")?;
  match error.error_len() {
    Option::Some(length) => {
      f.text("Some(")?;
      f.integer(length as i128, 64)?;
      f.text(")")?;
    }
    Option::None => {
      f.text("None")?;
    }
  }
  Result::Ok(())
}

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

impl Format<Human> for NulError {
  func fmt(self: *NulError, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("interior zero byte at position ")?;
    f.integer((*self).position as i128, 64)
  }
}

impl Format<Developer> for NulError {
  func fmt(self: *NulError, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("NulError { position: ")?;
    f.integer((*self).position as i128, 64)?;
    f.text(" }")
  }
}

impl<'a> Error<'a> for NulError {}

impl Format<Human> for FromBytesWithNulError {
  func fmt(self: *FromBytesWithNulError, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      FromBytesWithNulError::NotNulTerminated => f.text("buffer is not NUL-terminated"),
      FromBytesWithNulError::InteriorNul(offset) => {
        f.text("interior zero byte at position ")?;
        f.integer(offset as i128, 64)
      }
    }
  }
}

impl Format<Developer> for FromBytesWithNulError {
  func fmt(self: *FromBytesWithNulError, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      FromBytesWithNulError::NotNulTerminated => {
        f.text("FromBytesWithNulError::NotNulTerminated")
      }
      FromBytesWithNulError::InteriorNul(offset) => {
        f.text("FromBytesWithNulError::InteriorNul(")?;
        f.integer(offset as i128, 64)?;
        f.text(")")
      }
    }
  }
}

impl<'a> Error<'a> for FromBytesWithNulError {}

impl<A> Format<Human> for FromVecWithNulError<A> {
  func fmt(self: *FromVecWithNulError<A>, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      FromVecWithNulError::NotNulTerminated(bytes) => {
        let _ = bytes;
        f.text("buffer is not NUL-terminated")
      }
      FromVecWithNulError::InteriorNul { position, bytes } => {
        let _ = bytes;
        f.text("interior zero byte at position ")?;
        f.integer(position as i128, 64)
      }
    }
  }
}

impl<A> Format<Developer> for FromVecWithNulError<A> {
  func fmt(self: *FromVecWithNulError<A>, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      FromVecWithNulError::NotNulTerminated(bytes) => {
        let _ = bytes;
        f.text("FromVecWithNulError::NotNulTerminated")
      }
      FromVecWithNulError::InteriorNul { position, bytes } => {
        let _ = bytes;
        f.text("FromVecWithNulError::InteriorNul { position: ")?;
        f.integer(position as i128, 64)?;
        f.text(" }")
      }
    }
  }
}

impl<'a, A> Error<'a> for FromVecWithNulError<A> {}

impl<A> Format<Human> for IntoStringError<A> {
  func fmt(self: *IntoStringError<A>, f: *mut Formatter) -> Result<(), FmtError> {
    let error = (*self).utf8_error;
    write_utf8_human(error, f)
  }
}

impl<A> Format<Developer> for IntoStringError<A> {
  func fmt(self: *IntoStringError<A>, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("IntoStringError { ")?;
    let error = (*self).utf8_error;
    write_utf8_details(error, f)?;
    f.text(" }")
  }
}

impl<'a, A> Error<'a> for IntoStringError<A> {}

impl<A> From<FromVecWithNulError<A>> for Vec<u8, A> {
  /// Recovers the rejected buffer without copying.
  func from(value: FromVecWithNulError<A>) -> Vec<u8, A> {
    value.into_bytes()
  }
}

impl Format<Human> for CStringError {
  func fmt(self: *CStringError, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      CStringError::InteriorNul(nul) => {
        f.text("interior zero byte at position ")?;
        f.integer((*nul).position as i128, 64)
      }
      CStringError::Allocation(error) => write_reserve_human(error, f),
    }
  }
}

impl Format<Developer> for CStringError {
  func fmt(self: *CStringError, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      CStringError::InteriorNul(nul) => {
        f.text("CStringError::InteriorNul(NulError { position: ")?;
        f.integer((*nul).position as i128, 64)?;
        f.text(" })")
      }
      CStringError::Allocation(error) => {
        f.text("CStringError::Allocation(")?;
        write_reserve_developer(error, f)?;
        f.text(")")
      }
    }
  }
}

impl<'a> Error<'a> for CStringError {}
