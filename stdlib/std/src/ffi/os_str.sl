//! The borrowed view of an operating-system string.
//!
//! On Unix the stored bytes are the exact bytes the operating system uses. On
//! Windows they are canonical WTF-8: UTF-8 with unpaired UTF-16 surrogates
//! encoded as three-byte sequences. A safe constructor validates the Windows
//! form; the Unix form accepts every byte sequence. A zero byte is allowed in
//! memory and is rejected only by filesystem calls.

module ffi;

use alloc::Allocator;
use alloc::Global;
use core::cmp::Eq;
use core::cmp::PartialEq;
use core::convert::AsRef;
use core::convert::From;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::fmt::Sign;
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

/// A borrowed view of an operating-system string.
///
/// The view copies the slice descriptor, not the bytes. Its lifetime is tied
/// to the slice, `OsString`, or `String` it was made from, so the owner cannot
/// move or drop while the view is used.
///
/// # Representation
///
/// `as_bytes` exposes the exact bytes of the platform encoding: raw bytes on
/// Unix and canonical WTF-8 on Windows. Use `from_bytes` for a checked view
/// and `from_bytes_unchecked` only when the encoding is already known to be
/// valid.
public struct OsStr {
  bytes: *[u8],
}

impl Copy for OsStr {}

impl OsStr {
  /// Creates a view of a Seal string.
  ///
  /// UTF-8 is valid OS string data on every supported target, so this
  /// constructor never fails.
  public func from_str(value: *str) -> OsStr {
    OsStr { bytes: value.as_bytes() }
  }

  /// Creates a validated view of native bytes.
  ///
  /// On Unix every byte sequence is accepted. On Windows malformed WTF-8 and
  /// non-canonical surrogate pairs are rejected with
  /// `OsStringError::InvalidEncoding`.
  public func from_bytes(bytes: *[u8]) -> Result<OsStr, OsStringError> {
    if is_valid_os_bytes(bytes) {
      Result::Ok(OsStr { bytes: bytes })
    } else {
      Result::Err(OsStringError::InvalidEncoding)
    }
  }

  /// Creates a view without validating the platform encoding.
  ///
  /// # Safety
  ///
  /// On Windows, `bytes` must be canonical WTF-8. On Unix every byte sequence
  /// satisfies the representation contract.
  public unsafe func from_bytes_unchecked(bytes: *[u8]) -> OsStr {
    OsStr { bytes: bytes }
  }

  /// Returns the byte length of the OS string.
  public func len(self: *OsStr) -> usize {
    (*self).bytes.len()
  }

  /// Reports whether the OS string has no bytes.
  public func is_empty(self: *OsStr) -> bool {
    self.len() == 0
  }

  /// Returns the native bytes.
  ///
  /// The view borrows the underlying slice; its bytes must be interpreted with
  /// the platform encoding rules unless they came from a validated path.
  public func as_bytes(self: *OsStr) -> *[u8] {
    &(*self).bytes[..]
  }

  /// Validates the bytes as UTF-8 and returns the text view.
  ///
  /// On Unix an OS string can carry bytes that are not UTF-8. On Windows an
  /// encoded unpaired surrogate is not UTF-8 either, so both report
  /// `Utf8Error`.
  public func to_str(self: *OsStr) -> Result<*str, Utf8Error> {
    from_utf8_checked(self.as_bytes())
  }

  /// Converts to text, replacing each invalid sequence with U+FFFD.
  ///
  /// The original bytes are unchanged. Returns the allocation failure instead
  /// of panicking.
  public func to_string_lossy(self: *OsStr) -> Result<String, TryReserveError> {
    append_lossy(self.as_bytes(), String::new())
  }

  /// Fallible form of `to_string_lossy` through `allocator`.
  public func to_string_lossy_in<A: Allocator>(
    self: *OsStr,
    allocator: A,
  ) -> Result<String<A>, TryReserveError> {
    append_lossy(self.as_bytes(), String::<A>::new_in(allocator))
  }

  /// Returns a sub-view of the bytes.
  ///
  /// The caller must pass a range that lies on a sequence boundary. The path
  /// module uses this only for boundaries at ASCII separators and prefix ends,
  /// so the result always has the same valid representation as `self`.
  internal func slice_view(self: *OsStr, start: usize, end: usize) -> OsStr {
    OsStr { bytes: &(*self).bytes[start..end] }
  }

  /// Copies the bytes into a new global `OsString`.
  public func to_os_string(self: *OsStr) -> Result<OsString, TryReserveError> {
    self.to_os_string_in(Global {})
  }

  /// Copies the bytes into a new `OsString` through `allocator`.
  public func to_os_string_in<A: Allocator>(
    self: *OsStr,
    allocator: A,
  ) -> Result<OsString<A>, TryReserveError> {
    let source = self.as_bytes();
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

/// Creates a view from bytes the caller already knows are valid for the
/// platform encoding.
///
/// The path module builds slices only at ASCII separators, root boundaries,
/// and prefix ends, so every call satisfies the representation invariant.
internal func os_str_from_valid_bytes(bytes: *[u8]) -> OsStr {
  OsStr { bytes: bytes }
}

impl PartialEq for OsStr {
  /// Compares the native byte sequences.
  func eq(self: *OsStr, other: *OsStr) -> bool {
    let left = self.as_bytes();
    let right = other.as_bytes();
    if left.len() != right.len() {
      return false;
    }
    let mut index = 0usize;
    while index < left.len() {
      if left[index] != right[index] {
        return false;
      }
      index += 1;
    }
    true
  }
}

impl Eq for OsStr {}

impl Hash for OsStr {
  /// Feeds the bytes and a terminator, matching `String` and `*str`.
  func hash<H: Hasher>(self: *OsStr, state: *mut H) {
    (*state).write(self.as_bytes());
    (*state).write_u8(0xffu8);
  }
}

func os_supports(spec: Spec) -> bool {
  if spec.zero || spec.alternate {
    return false;
  }
  match spec.sign {
    Sign::Default => true,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

func write_lossy_text(bytes: *[u8], f: *mut Formatter, developer: bool) -> Result<(), FmtError> {
  match append_lossy(bytes, String::new()) {
    Result::Ok(text) => {
      let view = text.as_str();
      if developer {
        f.debug_text(view)
      } else {
        f.text(view)
      }
    }
    Result::Err(_) => Result::Err(FmtError::WriteFailed),
  }
}

impl Format<Human> for OsStr {
  func fmt(self: *OsStr, f: *mut Formatter) -> Result<(), FmtError> {
    write_lossy_text(self.as_bytes(), f, false)
  }

  func supports(self: *OsStr, spec: Spec) -> bool {
    os_supports(spec)
  }

  func kind(self: *OsStr) -> ValueKind {
    ValueKind::Text
  }
}

impl Format<Developer> for OsStr {
  func fmt(self: *OsStr, f: *mut Formatter) -> Result<(), FmtError> {
    write_lossy_text(self.as_bytes(), f, true)
  }

  func supports(self: *OsStr, spec: Spec) -> bool {
    os_supports(spec)
  }

  func kind(self: *OsStr) -> ValueKind {
    ValueKind::Text
  }
}

impl AsRef<[u8]> for OsStr {
  /// Returns the native bytes as a shared slice view.
  func as_ref(self: *OsStr) -> *[u8] {
    self.as_bytes()
  }
}

impl From<*str> for OsStr {
  /// Creates a view of a Seal string without copying.
  func from(value: *str) -> OsStr {
    OsStr::from_str(value)
  }
}
