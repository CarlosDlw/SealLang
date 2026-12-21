module string;

use alloc::Allocator;
use core::borrow::Borrow;
use core::clone::Clone;
use core::convert::AsRef;
use core::convert::From;
use core::convert::TryFrom;
use alloc::Global;
use core::cmp::Eq;
use core::cmp::Ord;
use core::cmp::Ordering;
use core::cmp::PartialEq;
use core::cmp::PartialOrd;
use core::default::Default;
use core::error::Error;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::hash::Hash;
use core::hash::Hasher;
use core::option::Option;
use core::result::Result;
use core::str::from_utf8_checked;
use core::str::from_utf8_unchecked;
use core::str::Utf8Error;
use vec::TryReserveError;
use vec::Vec;

/// A growable, owned UTF-8 string.
///
/// `String<A = Global>` stores its bytes in a `Vec<u8, A>` and always keeps
/// them valid UTF-8. The field is private, so the safe constructors,
/// mutating methods, and `Deref<Target = str>` are the only ways to observe
/// the bytes. `from_utf8_unchecked` and `as_mut_vec` require the caller to
/// establish or restore the UTF-8 invariant.
///
/// Moving a `String` moves its allocation, length, capacity, and allocator
/// state; it does not copy the text. A `String` is not `Copy`. The default
/// allocator is `Global`, so `String` means `String<Global>`.
///
/// `Deref` exposes every read-only `str` method (`contains`, `find`, `split`,
/// `trim`, and so on) without duplicating them on `String`. Mutation goes
/// through the methods here, which keep the bytes valid; the unsafe
/// `as_mut_vec` is the escape hatch for bulk edits that restore UTF-8 before
/// the next safe use.
public struct String<A = Global> {
  bytes: Vec<u8, A>,
}

/// The bytes that failed UTF-8 validation.
///
/// `into_bytes` returns the original allocation, so a caller can repair the
/// input without copying it. `utf8_error` reports the first invalid position.
public struct FromUtf8Error<A = Global> {
  bytes: Vec<u8, A>,
  utf8_error: Utf8Error,
}

impl String {
  /// Creates an empty string on the global heap without allocating.
  public func new() -> String {
    String { bytes: Vec::<u8>::new() }
  }

  /// Creates a string with space for `capacity` bytes.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the global heap cannot satisfy the
  /// request. Use `try_with_capacity` for the fallible form. The panic reports
  /// the caller's source location.
  @track_caller
  public func with_capacity(capacity: usize) -> String {
    String { bytes: Vec::<u8>::with_capacity(capacity) }
  }

  /// Creates a string with space for `capacity` bytes, or returns the reason
  /// the allocation could not be made.
  public func try_with_capacity(capacity: usize) -> Result<String, TryReserveError> {
    match Vec::<u8>::try_with_capacity(capacity) {
      Result::Ok(bytes) => Result::Ok(String { bytes: bytes }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Copies `value` into a new global string.
  ///
  /// The source remains usable. Only the allocation can fail; the bytes are
  /// already valid UTF-8.
  public func from_str(value: *str) -> Result<String, TryReserveError> {
    String::from_str_in(value, Global {})
  }

  /// Splits the string at `at` and returns the tail as a new global string.
  ///
  /// The first `at` bytes stay in `self`; the remaining bytes are copied into
  /// the returned string. The source allocation is not changed.
  ///
  /// # Panics
  ///
  /// Panics when `at > len()`, when `at` is not a character boundary, or when
  /// the new allocation fails.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func split_off(self: *mut String, at: usize) -> String {
    match self.try_split_off(at) {
      Result::Ok(tail) => tail,
      Result::Err(error) => panic(reserve_message(error)),
    }
  }

  /// Fallible form of `split_off` for the global heap.
  ///
  /// # Panics
  ///
  /// Panics when `at > len()` or `at` is not a character boundary.
  public func try_split_off(
    self: *mut String,
    at: usize,
  ) -> Result<String, TryReserveError> {
    self.try_split_off_in(at, Global {})
  }
}

impl<A: Allocator> String<A> {
  /// Creates an empty string through `allocator` without allocating.
  public func new_in(allocator: A) -> String<A> {
    String { bytes: Vec::<u8, A>::new_in(allocator) }
  }

  /// Creates a string with space for `capacity` bytes through `allocator`.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or `allocator` cannot satisfy the
  /// request. The panic reports the caller's source location.
  @track_caller
  public func with_capacity_in(capacity: usize, allocator: A) -> String<A> {
    String { bytes: Vec::<u8, A>::with_capacity_in(capacity, allocator) }
  }

  /// Creates a string with space for `capacity` bytes, or returns the reason
  /// the allocation could not be made.
  public func try_with_capacity_in(
    capacity: usize,
    allocator: A,
  ) -> Result<String<A>, TryReserveError> {
    match Vec::<u8, A>::try_with_capacity_in(capacity, allocator) {
      Result::Ok(bytes) => Result::Ok(String { bytes: bytes }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Copies `value` into a new string through `allocator`.
  public func from_str_in(
    value: *str,
    allocator: A,
  ) -> Result<String<A>, TryReserveError> {
    match Vec::<u8, A>::from_slice_in(value.as_bytes(), allocator) {
      Result::Ok(bytes) => Result::Ok(String { bytes: bytes }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Wraps already validated UTF-8 bytes.
  ///
  /// Returns the original vector in `FromUtf8Error` when the bytes are not
  /// valid UTF-8. The vector is not copied.
  public func from_utf8(bytes: Vec<u8, A>) -> Result<String<A>, FromUtf8Error<A>> {
    let error: Option<Utf8Error> = match from_utf8_checked(bytes.as_slice()) {
      Result::Ok(_) => Option::None,
      Result::Err(error) => Option::Some(error),
    };
    match error {
      Option::None => Result::Ok(String { bytes: bytes }),
      Option::Some(error) => Result::Err(FromUtf8Error {
        bytes: bytes,
        utf8_error: error,
      }),
    }
  }

  /// Wraps bytes without validating them.
  ///
  /// # Safety
  ///
  /// The whole vector must contain valid UTF-8. Every safe `String`
  /// operation relies on that invariant.
  public unsafe func from_utf8_unchecked(bytes: Vec<u8, A>) -> String<A> {
    String { bytes: bytes }
  }

  /// Returns a shared view of the text.
  ///
  /// The view borrows the string, so the string cannot be moved, dropped, or
  /// mutated while the view is live.
  public func as_str(self: *String<A>) -> *str {
    unsafe { from_utf8_unchecked((*self).bytes.as_slice()) }
  }

  /// Returns a shared view of the raw UTF-8 bytes.
  public func as_bytes(self: *String<A>) -> *[u8] {
    (*self).bytes.as_slice()
  }

  /// Returns an exclusive view of the backing vector.
  ///
  /// # Safety
  ///
  /// The caller must leave the vector containing valid UTF-8 before the next
  /// safe use of the string. Mutating it to invalid bytes and then calling a
  /// safe `String` method is undefined behavior.
  public unsafe func as_mut_vec(self: *mut String<A>) -> *mut Vec<u8, A> {
    &mut (*self).bytes
  }

  /// Consumes the string and returns its backing vector.
  ///
  /// The vector still contains the valid UTF-8 that the string held.
  public func into_bytes(self: String<A>) -> Vec<u8, A> {
    self.bytes
  }

  /// Returns the byte length of the string.
  public func len(self: *String<A>) -> usize {
    (*self).bytes.len()
  }

  /// Reports whether the string contains no bytes.
  public func is_empty(self: *String<A>) -> bool {
    (*self).bytes.is_empty()
  }

  /// Returns the number of bytes the allocation can hold without growing.
  public func capacity(self: *String<A>) -> usize {
    (*self).bytes.capacity()
  }

  /// Reserves space for at least `additional` more bytes.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the backend cannot allocate. The panic
  /// reports the caller's source location.
  @track_caller
  public func reserve(self: *mut String<A>, additional: usize) {
    (*self).bytes.reserve(additional);
  }

  /// Reserves space for exactly `additional` more bytes.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the backend cannot allocate. The panic
  /// reports the caller's source location.
  @track_caller
  public func reserve_exact(self: *mut String<A>, additional: usize) {
    (*self).bytes.reserve_exact(additional);
  }

  /// Fallible form of `reserve`.
  public func try_reserve(
    self: *mut String<A>,
    additional: usize,
  ) -> Result<(), TryReserveError> {
    (*self).bytes.try_reserve(additional)
  }

  /// Fallible form of `reserve_exact`.
  public func try_reserve_exact(
    self: *mut String<A>,
    additional: usize,
  ) -> Result<(), TryReserveError> {
    (*self).bytes.try_reserve_exact(additional)
  }

  /// Shrinks the allocation to the current length.
  ///
  /// # Panics
  ///
  /// Panics when the backend cannot resize the block. The panic reports the
  /// caller's source location.
  @track_caller
  public func shrink_to_fit(self: *mut String<A>) {
    (*self).bytes.shrink_to_fit();
  }

  /// Fallible form of `shrink_to_fit`.
  public func try_shrink_to_fit(
    self: *mut String<A>,
  ) -> Result<(), TryReserveError> {
    (*self).bytes.try_shrink_to_fit()
  }

  /// Appends every byte of `value`.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the backend cannot allocate. The panic
  /// reports the caller's source location.
  @track_caller
  public func push_str(self: *mut String<A>, value: *str) {
    (*self).bytes.extend_from_slice(value.as_bytes());
  }

  /// Fallible form of `push_str`.
  ///
  /// On failure the string is unchanged.
  public func try_push_str(
    self: *mut String<A>,
    value: *str,
  ) -> Result<(), TryReserveError> {
    match (*self).bytes.try_reserve(value.len()) {
      Result::Ok(_) => {
        (*self).bytes.extend_from_slice(value.as_bytes());
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Appends one Unicode scalar value.
  ///
  /// # Panics
  ///
  /// Panics when the layout overflows or the backend cannot allocate. The panic
  /// reports the caller's source location.
  @track_caller
  public func push(self: *mut String<A>, value: char) {
    (*self).bytes.reserve(value.len_utf8());
    push_encoded(&mut (*self).bytes, value);
  }

  /// Fallible form of `push`.
  ///
  /// On failure the string is unchanged.
  public func try_push(
    self: *mut String<A>,
    value: char,
  ) -> Result<(), TryReserveError> {
    match (*self).bytes.try_reserve(value.len_utf8()) {
      Result::Ok(_) => {
        push_encoded(&mut (*self).bytes, value);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Removes and returns the last Unicode scalar value.
  ///
  /// Returns `Option::None` when the string is empty.
  public func pop(self: *mut String<A>) -> Option<char> {
    let len = (*self).bytes.len();
    if len == 0 {
      return Option::None;
    }
    let mut start = len - 1;
    while !self.as_str().is_char_boundary(start) {
      start -= 1;
    }
    let value = self.as_str().char_at(start);
    (*self).bytes.truncate(start);
    Option::Some(value)
  }

  /// Inserts `value` at byte `index`, shifting the following bytes right.
  ///
  /// # Panics
  ///
  /// Panics when `index > len()`, when `index` is not a character boundary, or
  /// when the string cannot grow.
  ///
  /// The panic reports the caller's source location.
  @track_caller
  public func insert(self: *mut String<A>, index: usize, value: char) {
    let len = (*self).bytes.len();
    if index > len {
      panic("String insert index is out of bounds");
    }
    if !self.as_str().is_char_boundary(index) {
      panic("String insert index is not a char boundary");
    }
    (*self).bytes.reserve(value.len_utf8());
    insert_encoded(&mut (*self).bytes, index, value);
  }

  /// Fallible form of `insert`.
  ///
  /// On failure the string is unchanged.
  ///
  /// # Panics
  ///
  /// Panics when `index > len()` or `index` is not a character boundary. The
  /// panic reports the caller's source location.
  @track_caller
  public func try_insert(
    self: *mut String<A>,
    index: usize,
    value: char,
  ) -> Result<(), TryReserveError> {
    let len = (*self).bytes.len();
    if index > len {
      panic("String insert index is out of bounds");
    }
    if !self.as_str().is_char_boundary(index) {
      panic("String insert index is not a char boundary");
    }
    match (*self).bytes.try_reserve(value.len_utf8()) {
      Result::Ok(_) => {
        insert_encoded(&mut (*self).bytes, index, value);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Removes and returns the Unicode scalar value starting at byte `index`.
  ///
  /// # Panics
  ///
  /// Panics when `index >= len()` or `index` is not a character boundary. The
  /// panic reports the caller's source location.
  @track_caller
  public func remove(self: *mut String<A>, index: usize) -> char {
    let len = (*self).bytes.len();
    if index >= len {
      panic("String remove index is out of bounds");
    }
    if !self.as_str().is_char_boundary(index) {
      panic("String remove index is not a char boundary");
    }
    let value = self.as_str().char_at(index);
    let mut offset = 0usize;
    while offset < value.len_utf8() {
      (*self).bytes.remove(index);
      offset += 1;
    }
    value
  }

  /// Shortens the string to `new_len` bytes.
  ///
  /// A length larger than the current one is a no-op.
  ///
  /// # Panics
  ///
  /// Panics when `new_len` is inside a multibyte scalar. The panic reports the
  /// caller's source location.
  @track_caller
  public func truncate(self: *mut String<A>, new_len: usize) {
    let len = (*self).bytes.len();
    if new_len >= len {
      return;
    }
    if !self.as_str().is_char_boundary(new_len) {
      panic("String truncate index is not a char boundary");
    }
    (*self).bytes.truncate(new_len);
  }

  /// Removes every byte, leaving an empty string.
  public func clear(self: *mut String<A>) {
    (*self).bytes.clear();
  }

  /// Splits the string at `at`, copying the tail into a new string allocated
  /// through `allocator`.
  ///
  /// On allocation failure `self` is unchanged and no byte is moved.
  ///
  /// # Panics
  ///
  /// Panics when `at > len()` or `at` is not a character boundary. The panic
  /// reports the caller's source location.
  @track_caller
  public func try_split_off_in(
    self: *mut String<A>,
    at: usize,
    allocator: A,
  ) -> Result<String<A>, TryReserveError> {
    let len = (*self).bytes.len();
    if at > len {
      panic("String split_off index is out of bounds");
    }
    if !self.as_str().is_char_boundary(at) {
      panic("String split_off index is not a char boundary");
    }
    let tail_len = len - at;
    match Vec::<u8, A>::try_with_capacity_in(tail_len, allocator) {
      Result::Ok(tail) => {
        let mut tail = tail;
        let mut index = at;
        while index < len {
          tail.push((*self).bytes[index]);
          index += 1;
        }
        (*self).bytes.truncate(at);
        Result::Ok(String { bytes: tail })
      }
      Result::Err(error) => Result::Err(error),
    }
  }
}

impl<A: Allocator> FromUtf8Error<A> {
  /// Returns the bytes that failed validation.
  public func as_bytes(self: *FromUtf8Error<A>) -> *[u8] {
    (*self).bytes.as_slice()
  }

  /// Returns the position and length of the first invalid sequence.
  public func utf8_error(self: *FromUtf8Error<A>) -> Utf8Error {
    (*self).utf8_error
  }

  /// Consumes the error and returns the original bytes.
  public func into_bytes(self: FromUtf8Error<A>) -> Vec<u8, A> {
    self.bytes
  }
}

impl Default for String {
  /// Creates an empty string on the global heap.
  func default() -> String {
    String::new()
  }
}

impl<A: Allocator + Clone> Clone for String<A> {
  /// Copies the bytes into an independent allocation.
  ///
  /// The copy owns its own block, so pushing to one string never changes the
  /// other.
  func clone(self: *String<A>) -> String<A> {
    String {
      bytes: (*self).bytes.clone(),
    }
  }
}

impl<'a, A: Allocator> Deref<'a> for String<A> {
  type Target = str;

  /// Returns the string as a borrowed `str` view.
  func deref(self: *'a String<A>) -> *'a str {
    self.as_str()
  }
}

impl<A: Allocator> PartialEq for String<A> {
  /// Compares the UTF-8 bytes, so equal text is equal however it is stored.
  func eq(self: *String<A>, other: *String<A>) -> bool {
    let left = (*self).as_bytes();
    let right = (*other).as_bytes();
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

impl<A: Allocator> Eq for String<A> {}

impl<A: Allocator> PartialOrd for String<A> {
  /// Compares the UTF-8 bytes lexicographically.
  func partial_cmp(self: *String<A>, other: *String<A>) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl<A: Allocator> Ord for String<A> {
  /// Orders strings lexicographically by UTF-8 byte.
  ///
  /// The order matches `*str`: bytes compare in unsigned order, and a prefix
  /// sorts before the longer text. It is not locale-aware collation.
  func cmp(self: *String<A>, other: *String<A>) -> Ordering {
    let left = (*self).as_bytes();
    let right = (*other).as_bytes();
    let limit = if left.len() < right.len() {
      left.len()
    } else {
      right.len()
    };
    let mut index = 0usize;
    while index < limit {
      if left[index] < right[index] {
        return Ordering::Less;
      }
      if left[index] > right[index] {
        return Ordering::Greater;
      }
      index += 1;
    }
    if left.len() < right.len() {
      Ordering::Less
    } else if left.len() > right.len() {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl<A: Allocator> Hash for String<A> {
  /// Feeds the bytes and a terminator, exactly as a `*str` view does, so equal
  /// text hashes the same in either form.
  func hash<H: Hasher>(self: *String<A>, state: *mut H) {
    (*state).write((*self).as_bytes());
    (*state).write_u8(0xffu8);
  }
}

/// Encodes one scalar into its UTF-8 bytes.
func encode_utf8(value: char) -> ([u8; 4], usize) {
  let code = value.to_u32();
  let mut bytes: [u8; 4] = [0u8, 0u8, 0u8, 0u8];
  if code < 0x80 {
    bytes[0] = code as u8;
    (bytes, 1)
  } else if code < 0x800 {
    bytes[0] = (0xc0u32 | (code >> 6)) as u8;
    bytes[1] = (0x80u32 | (code & 0x3f)) as u8;
    (bytes, 2)
  } else if code < 0x10000 {
    bytes[0] = (0xe0u32 | (code >> 12)) as u8;
    bytes[1] = (0x80u32 | ((code >> 6) & 0x3f)) as u8;
    bytes[2] = (0x80u32 | (code & 0x3f)) as u8;
    (bytes, 3)
  } else {
    bytes[0] = (0xf0u32 | (code >> 18)) as u8;
    bytes[1] = (0x80u32 | ((code >> 12) & 0x3f)) as u8;
    bytes[2] = (0x80u32 | ((code >> 6) & 0x3f)) as u8;
    bytes[3] = (0x80u32 | (code & 0x3f)) as u8;
    (bytes, 4)
  }
}

/// Appends one encoded scalar to a vector with spare capacity.
func push_encoded<A: Allocator>(bytes: *mut Vec<u8, A>, value: char) {
  let encoded = encode_utf8(value);
  let mut index = 0usize;
  while index < encoded.1 {
    (*bytes).push(encoded.0[index]);
    index += 1;
  }
}

/// Inserts one encoded scalar into a vector at a byte offset with spare
/// capacity.
func insert_encoded<A: Allocator>(bytes: *mut Vec<u8, A>, index: usize, value: char) {
  let encoded = encode_utf8(value);
  let mut offset = 0usize;
  while offset < encoded.1 {
    (*bytes).insert(index + offset, encoded.0[offset]);
    offset += 1;
  }
}

/// Returns the panic message for a failed string reservation.
func reserve_message(error: TryReserveError) -> *str {
  match error {
    TryReserveError::CapacityOverflow => "String capacity overflow",
    TryReserveError::AllocationFailed => "String allocation failed",
  }
}

impl<A: Allocator> AsRef<str> for String<A> {
  /// Returns the string content as a shared `str` view.
  func as_ref(self: *String<A>) -> *str {
    self.as_str()
  }
}

impl<A: Allocator> AsRef<[u8]> for String<A> {
  /// Returns the UTF-8 bytes as a shared slice view.
  func as_ref(self: *String<A>) -> *[u8] {
    self.as_bytes()
  }
}

impl<'a, A: Allocator> Borrow<'a, str> for String<A> {
  /// Borrows the text with the same key behavior as an owned string.
  func borrow(self: *'a String<A>) -> *'a str {
    self.as_str()
  }
}

impl<A: Allocator> From<String<A>> for Vec<u8, A> {
  /// Transfers the string's byte allocation without copying.
  func from(value: String<A>) -> Vec<u8, A> {
    value.into_bytes()
  }
}

impl<A: Allocator> From<FromUtf8Error<A>> for Vec<u8, A> {
  /// Recovers the bytes that failed UTF-8 validation without copying.
  func from(value: FromUtf8Error<A>) -> Vec<u8, A> {
    value.into_bytes()
  }
}

impl TryFrom<*str> for String {
  type Error = TryReserveError;

  /// Copies `value` into a new global string, or reports the allocation failure.
  func try_from(value: *str) -> Result<String, TryReserveError> {
    String::from_str(value)
  }
}

impl<A: Allocator> TryFrom<Vec<u8, A>> for String<A> {
  type Error = FromUtf8Error<A>;

  /// Wraps valid UTF-8 bytes, or returns the original vector in the error.
  func try_from(value: Vec<u8, A>) -> Result<String<A>, FromUtf8Error<A>> {
    String::<A>::from_utf8(value)
  }
}

/// Writes the invalid UTF-8 detail fields shared by developer formatting.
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

impl<A> Format<Human> for FromUtf8Error<A> {
  func fmt(self: *FromUtf8Error<A>, f: *mut Formatter) -> Result<(), FmtError> {
    let error = (*self).utf8_error;
    f.text("invalid UTF-8 at byte ")?;
    f.integer(error.valid_up_to() as i128, 64)
  }
}

impl<A> Format<Developer> for FromUtf8Error<A> {
  func fmt(self: *FromUtf8Error<A>, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("FromUtf8Error { ")?;
    let error = (*self).utf8_error;
    write_utf8_details(error, f)?;
    f.text(" }")
  }
}

impl<'a, A> Error<'a> for FromUtf8Error<A> {}
