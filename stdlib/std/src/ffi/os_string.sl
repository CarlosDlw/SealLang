//! The owning operating-system string.
//!
//! `OsString<A = Global>` owns a `Vec<u8, A>` in the platform's lossless
//! encoding: raw bytes on Unix and canonical WTF-8 on Windows. Safe
//! constructors validate the Windows form; every mutation that could join two
//! valid values into a non-canonical surrogate pair checks the result before
//! committing it.

module ffi;

use alloc::Allocator;
use alloc::Global;
use core::clone::Clone;
use core::cmp::Eq;
use core::cmp::PartialEq;
use core::convert::AsRef;
use core::convert::From;
use core::convert::TryFrom;
use core::default::Default;
use core::error::Error;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::fmt::Spec;
use core::fmt::ValueKind;
use core::hash::Hash;
use core::hash::Hasher;
use core::result::Result;
use core::str::Utf8Error;
use core::str::from_utf8_checked;
use string::String;
use sys::is_valid_os_bytes;
use vec::TryReserveError;
use vec::Vec;

/// Why an OS string could not be built.
public enum OsStringError {
  /// The bytes are not valid for the platform encoding (Windows only).
  InvalidEncoding,
  /// The allocator could not provide the buffer.
  Allocation(TryReserveError),
}

/// Why an `OsString` could not be converted into a `String`.
///
/// The error carries the original `OsString`, so neither the bytes nor the
/// allocation are lost.
public struct OsIntoStringError<A = Global> {
  os_string: OsString<A>,
  utf8_error: Utf8Error,
}

impl<A> OsIntoStringError<A> {
  /// Returns the UTF-8 validation error.
  public func utf8_error(self: *OsIntoStringError<A>) -> Utf8Error {
    (*self).utf8_error
  }

  /// Returns the original `OsString`.
  public func into_os_string(self: OsIntoStringError<A>) -> OsString<A> {
    self.os_string
  }
}

/// An owned operating-system string.
///
/// Moving an `OsString` moves its allocation, length, capacity, and allocator
/// state; it does not copy the bytes. The default allocator is `Global`, so
/// `OsString` means `OsString<Global>`.
public struct OsString<A = Global> {
  bytes: Vec<u8, A>,
}

impl OsString {
  /// Creates an empty OS string on the global heap without allocating.
  public func new() -> OsString {
    OsString { bytes: Vec::<u8>::new() }
  }

  /// Creates an empty OS string with space for `capacity` bytes.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the global heap cannot satisfy the
  /// request. Use `try_with_capacity` for the fallible form.
  @track_caller
  public func with_capacity(capacity: usize) -> OsString {
    match OsString::try_with_capacity(capacity) {
      Result::Ok(value) => value,
      Result::Err(_) => panic("OsString capacity allocation failed"),
    }
  }

  /// Creates an empty OS string with space for `capacity` bytes, or returns
  /// the allocation failure.
  public func try_with_capacity(
    capacity: usize,
  ) -> Result<OsString, TryReserveError> {
    match Vec::<u8>::try_with_capacity(capacity) {
      Result::Ok(bytes) => Result::Ok(OsString { bytes: bytes }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Copies the UTF-8 bytes of `value` into a new global OS string.
  public func from_str(value: *str) -> Result<OsString, TryReserveError> {
    OsString::from_str_in(value, Global {})
  }

  /// Copies the native bytes of `value` into a new global OS string.
  ///
  /// Returns `InvalidEncoding` before allocating when the bytes do not have
  /// the platform's valid representation.
  public func from_bytes(value: *[u8]) -> Result<OsString, OsStringError> {
    OsString::from_bytes_in(value, Global {})
  }

  /// Consumes a byte vector that already has a valid representation.
  public func from_vec(bytes: Vec<u8>) -> Result<OsString, OsStringError> {
    if is_valid_os_bytes(bytes.as_slice()) {
      Result::Ok(OsString { bytes: bytes })
    } else {
      Result::Err(OsStringError::InvalidEncoding)
    }
  }

  /// Copies an `OsStr` into a new global OS string.
  public func from_os_str(value: *OsStr) -> Result<OsString, TryReserveError> {
    OsString::from_os_str_in(value, Global {})
  }
}

impl<A: Allocator> OsString<A> {
  /// Creates an empty OS string through `allocator` without allocating.
  public func new_in(allocator: A) -> OsString<A> {
    OsString { bytes: Vec::<u8, A>::new_in(allocator) }
  }

  /// Creates an empty OS string with space for `capacity` bytes through
  /// `allocator`.
  public func try_with_capacity_in(
    capacity: usize,
    allocator: A,
  ) -> Result<OsString<A>, TryReserveError> {
    match Vec::<u8, A>::try_with_capacity_in(capacity, allocator) {
      Result::Ok(bytes) => Result::Ok(OsString { bytes: bytes }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Copies the UTF-8 bytes of `value` through `allocator`.
  public func from_str_in(
    value: *str,
    allocator: A,
  ) -> Result<OsString<A>, TryReserveError> {
    OsString::copy_bytes(value.as_bytes(), allocator)
  }

  /// Copies the native bytes of `value` through `allocator`.
  ///
  /// Validation happens before the allocation, so rejected bytes allocate
  /// nothing.
  public func from_bytes_in(
    value: *[u8],
    allocator: A,
  ) -> Result<OsString<A>, OsStringError> {
    if !is_valid_os_bytes(value) {
      return Result::Err(OsStringError::InvalidEncoding);
    }
    match OsString::copy_bytes(value, allocator) {
      Result::Ok(value) => Result::Ok(value),
      Result::Err(error) => Result::Err(OsStringError::Allocation(error)),
    }
  }

  /// Copies the bytes of `value` through `allocator`.
  public func from_os_str_in(
    value: *OsStr,
    allocator: A,
  ) -> Result<OsString<A>, TryReserveError> {
    OsString::copy_bytes(value.as_bytes(), allocator)
  }

  /// Consumes a vector that already has a valid representation.
  public func from_vec_in(bytes: Vec<u8, A>) -> Result<OsString<A>, OsStringError> {
    if is_valid_os_bytes(bytes.as_slice()) {
      Result::Ok(OsString { bytes: bytes })
    } else {
      Result::Err(OsStringError::InvalidEncoding)
    }
  }

  /// Returns the byte length.
  public func len(self: *OsString<A>) -> usize {
    (*self).bytes.len()
  }

  /// Reports whether the OS string has no bytes.
  public func is_empty(self: *OsString<A>) -> bool {
    self.len() == 0
  }

  /// Returns the native bytes.
  public func as_bytes(self: *OsString<A>) -> *[u8] {
    (*self).bytes.as_slice()
  }

  /// Returns a borrowed `OsStr` view of the content.
  ///
  /// The view borrows this `OsString`; the value cannot move or drop while the
  /// view is used.
  public func as_os_str(self: *OsString<A>) -> OsStr {
    OsStr { bytes: (*self).bytes.as_slice() }
  }

  /// Validates the bytes as UTF-8 and returns the text view.
  public func to_str(self: *OsString<A>) -> Result<*str, Utf8Error> {
    from_utf8_checked(self.as_bytes())
  }

  /// Converts to text, replacing each invalid sequence with U+FFFD.
  ///
  /// The returned string uses the global allocator.
  public func to_string_lossy(self: *OsString<A>) -> Result<String, TryReserveError> {
    append_lossy(self.as_bytes(), String::new())
  }

  /// Converts to text through `allocator`, replacing invalid sequences with
  /// U+FFFD.
  public func to_string_lossy_in<B: Allocator>(
    self: *OsString<A>,
    allocator: B,
  ) -> Result<String<B>, TryReserveError> {
    append_lossy(self.as_bytes(), String::<B>::new_in(allocator))
  }

  /// Consumes the value and returns its raw buffer.
  public func into_bytes(self: OsString<A>) -> Vec<u8, A> {
    self.bytes
  }

  /// Validates the bytes as UTF-8 and converts them into a `String`.
  ///
  /// On failure the error carries the original `OsString`.
  public func into_string(
    self: OsString<A>,
  ) -> Result<String<A>, OsIntoStringError<A>> {
    let bytes = self.bytes;
    match String::<A>::from_utf8(bytes) {
      Result::Ok(text) => Result::Ok(text),
      Result::Err(error) => {
        let utf8_error = error.utf8_error();
        let bytes = error.into_bytes();
        Result::Err(OsIntoStringError {
          os_string: OsString { bytes: bytes },
          utf8_error: utf8_error,
        })
      }
    }
  }

  /// Appends the UTF-8 bytes of `value`.
  ///
  /// Appending UTF-8 cannot create a non-canonical surrogate pair, so only the
  /// allocation can fail.
  public func push(
    self: *mut OsString<A>,
    value: *str,
  ) -> Result<(), TryReserveError> {
    let bytes = value.as_bytes();
    match (*self).bytes.try_reserve(bytes.len()) {
      Result::Ok(_) => {
        (*self).bytes.extend_from_slice(bytes);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Appends the bytes of `value`, validating the combined representation.
  ///
  /// On Windows, joining a high-surrogate sequence with a low-surrogate
  /// sequence would produce a non-canonical pair; the operation returns
  /// `InvalidEncoding` and leaves the value unchanged. A failed allocation
  /// also leaves the value unchanged.
  public func push_os_str(
    self: *mut OsString<A>,
    value: *OsStr,
  ) -> Result<(), OsStringError> {
    let source = value.as_bytes();
    if !is_valid_os_bytes(source) {
      return Result::Err(OsStringError::InvalidEncoding);
    }
    let original = (*self).bytes.len();
    match (*self).bytes.try_reserve(source.len()) {
      Result::Ok(_) => {}
      Result::Err(error) => {
        return Result::Err(OsStringError::Allocation(error));
      }
    }
    (*self).bytes.extend_from_slice(source);
    if !is_valid_os_bytes((*self).bytes.as_slice()) {
      (*self).bytes.truncate(original);
      return Result::Err(OsStringError::InvalidEncoding);
    }
    Result::Ok(())
  }

  /// Appends native bytes after validating both the input and the result.
  public func push_bytes(
    self: *mut OsString<A>,
    bytes: *[u8],
  ) -> Result<(), OsStringError> {
    if !is_valid_os_bytes(bytes) {
      return Result::Err(OsStringError::InvalidEncoding);
    }
    let original = (*self).bytes.len();
    match (*self).bytes.try_reserve(bytes.len()) {
      Result::Ok(_) => {}
      Result::Err(error) => {
        return Result::Err(OsStringError::Allocation(error));
      }
    }
    (*self).bytes.extend_from_slice(bytes);
    if !is_valid_os_bytes((*self).bytes.as_slice()) {
      (*self).bytes.truncate(original);
      return Result::Err(OsStringError::InvalidEncoding);
    }
    Result::Ok(())
  }

  /// Removes every byte while keeping the allocation.
  public func clear(self: *mut OsString<A>) {
    (*self).bytes.clear();
  }

  /// Appends bytes that the caller already proved keep the representation
  /// valid. Only allocation can fail.
  ///
  /// The path module builds joins from valid paths and an ASCII separator
  /// byte, or from a single valid path, so the invariant holds.
  internal func append_valid_bytes(
    self: *mut OsString<A>,
    bytes: *[u8],
  ) -> Result<(), TryReserveError> {
    match (*self).bytes.try_reserve(bytes.len()) {
      Result::Ok(_) => {
        (*self).bytes.extend_from_slice(bytes);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Truncates to a prefix that the caller proved is a valid path prefix.
  internal func truncate_valid(self: *mut OsString<A>, length: usize) {
    (*self).bytes.truncate(length);
  }

  func copy_bytes(
    source: *[u8],
    allocator: A,
  ) -> Result<OsString<A>, TryReserveError> {
    match Vec::<u8, A>::try_with_capacity_in(source.len(), allocator) {
      Result::Ok(bytes) => {
        let mut bytes = bytes;
        bytes.extend_from_slice(source);
        Result::Ok(OsString { bytes: bytes })
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl Default for OsString {
  /// Creates an empty OS string.
  func default() -> OsString {
    OsString::new()
  }
}

impl<A: Allocator + Clone> Clone for OsString<A> {
  /// Copies the bytes into an independent allocation.
  func clone(self: *OsString<A>) -> OsString<A> {
    OsString { bytes: (*self).bytes.clone() }
  }
}

impl<A: Allocator> PartialEq for OsString<A> {
  /// Compares the native byte sequences.
  func eq(self: *OsString<A>, other: *OsString<A>) -> bool {
    let left = self.as_os_str();
    let right = other.as_os_str();
    left.eq(&right)
  }
}

impl<A: Allocator> Eq for OsString<A> {}

impl<A: Allocator> Hash for OsString<A> {
  /// Feeds the bytes and a terminator, matching `OsStr`.
  func hash<H: Hasher>(self: *OsString<A>, state: *mut H) {
    let view = self.as_os_str();
    view.hash(state)
  }
}

impl<A: Allocator> Format<Human> for OsString<A> {
  func fmt(self: *OsString<A>, f: *mut Formatter) -> Result<(), FmtError> {
    write_lossy_text(self.as_bytes(), f, false)
  }

  func supports(self: *OsString<A>, spec: Spec) -> bool {
    os_supports(spec)
  }

  func kind(self: *OsString<A>) -> ValueKind {
    ValueKind::Text
  }
}

impl<A: Allocator> Format<Developer> for OsString<A> {
  func fmt(self: *OsString<A>, f: *mut Formatter) -> Result<(), FmtError> {
    write_lossy_text(self.as_bytes(), f, true)
  }

  func supports(self: *OsString<A>, spec: Spec) -> bool {
    os_supports(spec)
  }

  func kind(self: *OsString<A>) -> ValueKind {
    ValueKind::Text
  }
}

impl<A: Allocator> AsRef<[u8]> for OsString<A> {
  /// Returns the native bytes as a shared slice view.
  func as_ref(self: *OsString<A>) -> *[u8] {
    self.as_bytes()
  }
}

impl<A: Allocator> From<OsString<A>> for Vec<u8, A> {
  /// Transfers the OS string's byte allocation without copying.
  func from(value: OsString<A>) -> Vec<u8, A> {
    value.into_bytes()
  }
}

impl<A> From<OsIntoStringError<A>> for OsString<A> {
  /// Recovers the original OS string from a failed UTF-8 conversion.
  func from(value: OsIntoStringError<A>) -> OsString<A> {
    value.into_os_string()
  }
}

impl Format<Human> for OsStringError {
  func fmt(self: *OsStringError, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      OsStringError::InvalidEncoding => {
        f.text("bytes are not valid for the platform OS string encoding")
      }
      OsStringError::Allocation(error) => write_reserve_human(error, f),
    }
  }
}

impl Format<Developer> for OsStringError {
  func fmt(self: *OsStringError, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      OsStringError::InvalidEncoding => f.text("OsStringError::InvalidEncoding"),
      OsStringError::Allocation(error) => {
        f.text("OsStringError::Allocation(")?;
        write_reserve_developer(error, f)?;
        f.text(")")
      }
    }
  }
}

impl<'a> Error<'a> for OsStringError {}

impl<A> Format<Human> for OsIntoStringError<A> {
  func fmt(self: *OsIntoStringError<A>, f: *mut Formatter) -> Result<(), FmtError> {
    let error = (*self).utf8_error;
    write_utf8_human(error, f)
  }
}

impl<A> Format<Developer> for OsIntoStringError<A> {
  func fmt(self: *OsIntoStringError<A>, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("OsIntoStringError { ")?;
    let error = (*self).utf8_error;
    write_utf8_details(error, f)?;
    f.text(" }")
  }
}

impl<'a, A> Error<'a> for OsIntoStringError<A> {}

impl TryFrom<*str> for OsString {
  type Error = TryReserveError;

  /// Copies the UTF-8 bytes of `value`, or reports the allocation failure.
  func try_from(value: *str) -> Result<OsString, TryReserveError> {
    OsString::from_str(value)
  }
}

impl TryFrom<*[u8]> for OsString {
  type Error = OsStringError;

  /// Copies native bytes after validating the platform encoding.
  func try_from(value: *[u8]) -> Result<OsString, OsStringError> {
    OsString::from_bytes(value)
  }
}

impl<A: Allocator> TryFrom<Vec<u8, A>> for OsString<A> {
  type Error = OsStringError;

  /// Adopts an owned buffer that already has a valid representation.
  func try_from(value: Vec<u8, A>) -> Result<OsString<A>, OsStringError> {
    OsString::<A>::from_vec_in(value)
  }
}

impl<A: Allocator> TryFrom<OsString<A>> for String<A> {
  type Error = OsIntoStringError<A>;

  /// Validates UTF-8 and returns the original `OsString` on failure.
  func try_from(value: OsString<A>) -> Result<String<A>, OsIntoStringError<A>> {
    value.into_string()
  }
}
