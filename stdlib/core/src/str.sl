module str;

use fmt::Developer;
use fmt::Error as FmtError;
use fmt::Format;
use fmt::Formatter;
use fmt::Human;
use option::Option;
use result::Result;

/// Borrowed Unicode text. A `str` value is reached through `*str`, a fat pointer
/// carrying the data address and the exact byte length.
///
/// All indices in this module are byte offsets, never character counts. A valid
/// index is between zero and `len()` inclusive; an index at `len()` names the
/// end of the string. `is_char_boundary` returns true there and false for every
/// index past it. A range is end-exclusive, so `get(start, end)` and
/// `slice(start, end)` cover `end - start` bytes.
///
/// Every string reachable from safe code contains valid UTF-8. Methods that
/// build a view either validate the range (`slice` panics, `get` returns
/// `Option::None`) or validate the bytes (`from_utf8`). The unsafe constructors
/// `from_utf8_unchecked` and `as_str_unchecked` require the caller to establish
/// the UTF-8 contract.
///
/// No function in this module allocates. A view borrows the storage of its
/// source and cannot outlive it.
impl str {
  /// Reports whether the string contains no bytes. This is O(1).
  public func is_empty(self: *str) -> bool {
    self.len() == 0
  }

  /// Returns the substring covering `start..end`, or `Option::None` when either
  /// index is past the end, `start > end`, or an index falls inside a multibyte
  /// scalar.
  ///
  /// This is the total counterpart of `slice`: it never panics and accepts any
  /// `usize` pair. The returned view borrows `self`.
  public func get(self: *str, start: usize, end: usize) -> Option<*str> {
    if start > end {
      return Option::None;
    }
    let len = self.len();
    if end > len {
      return Option::None;
    }
    if !self.is_char_boundary(start) || !self.is_char_boundary(end) {
      return Option::None;
    }
    Option::Some(self.slice(start, end))
  }

  /// Splits the string at `index` and returns both halves.
  ///
  /// # Panics
  ///
  /// Panics when `index > self.len()` with `split_at index is out of bounds`,
  /// and when `index` falls inside a multibyte scalar with
  /// `split_at index is not a char boundary`.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func split_at(self: *str, index: usize) -> (*str, *str) {
    let end = self.len();
    if index > end {
      panic("split_at index is out of bounds");
    }
    if !self.is_char_boundary(index) {
      panic("split_at index is not a char boundary");
    }
    (self.slice(0, index), self.slice(index, end))
  }
}

/// Builds a view after all cursor state has been updated. Keeping the actual
/// `slice` call in a leaf helper prevents a returned view loan from overlapping
/// writes to iterator state in the caller.
func view_between(text: *str, start: usize, end: usize) -> *str {
  text.slice(start, end)
}

/// The position and length of the first invalid UTF-8 sequence.
///
/// `valid_up_to` is the byte index where the invalid sequence starts; every
/// byte before it is valid UTF-8. `error_len` is the number of bytes that form
/// the invalid sequence, or `Option::None` when the input ended before a
/// sequence was complete.
public struct Utf8Error {
  valid_up_to: usize,
  error_len: usize,
}

impl Copy for Utf8Error {}

impl Format<Human> for Utf8Error {
  func fmt(self: *Utf8Error, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("invalid UTF-8 at byte ")?;
    f.integer((*self).valid_up_to as i128, 64)
  }
}

impl Format<Developer> for Utf8Error {
  func fmt(self: *Utf8Error, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("Utf8Error { valid_up_to: ")?;
    f.integer((*self).valid_up_to as i128, 64)?;
    f.text(", error_len: ")?;
    match (*self).error_len() {
      Option::Some(length) => {
        f.text("Some(")?;
        f.integer(length as i128, 64)?;
        f.text(")")?;
      }
      Option::None => {
        f.text("None")?;
      }
    }
    f.text(" }")
  }
}

impl<'a> error::Error<'a> for Utf8Error {}

impl Utf8Error {
  /// Returns the byte index of the first invalid sequence.
  public func valid_up_to(self: Utf8Error) -> usize {
    self.valid_up_to
  }

  /// Returns the invalid sequence length, or `Option::None` for a sequence
  /// truncated by the end of the input.
  public func error_len(self: Utf8Error) -> Option<usize> {
    if self.error_len == max_usize() {
      Option::None
    } else {
      Option::Some(self.error_len)
    }
  }
}

/// Builds a view from bytes after validating the complete UTF-8 encoding.
///
/// Returns `Utf8Error` with the first invalid position when the input is
/// malformed. The view borrows `bytes`; its loan keeps the byte storage alive
/// for every use.
public func from_utf8_checked(bytes: *[u8]) -> Result<*str, Utf8Error> {
  let len = bytes.len();
  let mut index: usize = 0;

  while index < len {
    let lead = bytes[index];

    if lead < 0x80 {
      index += 1;
    } else if lead >= 0xc2 && lead <= 0xdf {
      if len - index < 2 {
        return Result::Err(incomplete_utf8(index));
      }
      if !is_continuation(bytes[index + 1]) {
        return Result::Err(invalid_utf8(index, 1));
      }
      index += 2;
    } else if lead >= 0xe0 && lead <= 0xef {
      if len - index < 3 {
        return Result::Err(incomplete_utf8(index));
      }
      let second = bytes[index + 1];
      let third = bytes[index + 2];
      let second_ok = if lead == 0xe0 {
        second >= 0xa0 && second <= 0xbf
      } else if lead == 0xed {
        second >= 0x80 && second <= 0x9f
      } else {
        is_continuation(second)
      };
      if !second_ok {
        return Result::Err(invalid_utf8(index, 1));
      }
      if !is_continuation(third) {
        return Result::Err(invalid_utf8(index, 2));
      }
      index += 3;
    } else if lead >= 0xf0 && lead <= 0xf4 {
      if len - index < 4 {
        return Result::Err(incomplete_utf8(index));
      }
      let second = bytes[index + 1];
      let third = bytes[index + 2];
      let fourth = bytes[index + 3];
      let second_ok = if lead == 0xf0 {
        second >= 0x90 && second <= 0xbf
      } else if lead == 0xf4 {
        second >= 0x80 && second <= 0x8f
      } else {
        is_continuation(second)
      };
      if !second_ok {
        return Result::Err(invalid_utf8(index, 1));
      }
      if !is_continuation(third) {
        return Result::Err(invalid_utf8(index, 2));
      }
      if !is_continuation(fourth) {
        return Result::Err(invalid_utf8(index, 3));
      }
      index += 4;
    } else {
      return Result::Err(invalid_utf8(index, 1));
    }
  }

  Result::Ok(unsafe { bytes.as_str_unchecked() })
}

/// Builds a string view from bytes after validating the complete UTF-8
/// encoding. Returns `Option::None` for malformed input and never allocates.
///
/// The view borrows `bytes`; its loan keeps the byte storage alive for every
/// use. Use [`from_utf8_checked`](from_utf8_checked) when the error position is
/// needed.
public func from_utf8(bytes: *[u8]) -> Option<*str> {
  match from_utf8_checked(bytes) {
    Result::Ok(view) => Option::Some(view),
    Result::Err(_) => Option::None,
  }
}

/// Builds a string view from bytes without validating them.
///
/// # Safety
///
/// The caller must guarantee that the whole byte slice is valid UTF-8. The
/// returned view borrows `bytes`.
public unsafe func from_utf8_unchecked(bytes: *[u8]) -> *str {
  unsafe { bytes.as_str_unchecked() }
}

/// Reports whether `byte` is a UTF-8 continuation byte (`0b10xx_xxxx`).
func is_continuation(byte: u8) -> bool {
  byte >= 0x80 && byte <= 0xbf
}

/// Returns the largest `usize`, used as the sentinel for a truncated sequence.
func max_usize() -> usize {
  0usize.wrapping_sub(1)
}

/// Builds an error for a sequence cut off by the end of the input.
func incomplete_utf8(index: usize) -> Utf8Error {
  Utf8Error { valid_up_to: index, error_len: max_usize() }
}

/// Builds an error for a malformed sequence of `length` bytes.
func invalid_utf8(index: usize, length: usize) -> Utf8Error {
  Utf8Error { valid_up_to: index, error_len: length }
}
