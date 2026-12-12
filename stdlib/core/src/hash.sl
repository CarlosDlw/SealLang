//! Hashing: turning a value into a number a container can bucket.
//!
//! The split follows the two steps of the job:
//!
//! - [`Hash`] is the contract a type implements to feed its own bytes into a
//!   hasher. Two values that compare equal must hash the same, which is why a
//!   container requires [`Eq`](crate::cmp::Eq) beside it.
//! - [`Hasher`] consumes those bytes and produces the number. Keeping the two
//!   apart lets a map choose its algorithm without the key types knowing.
//! - [`BuildHasher`] builds a fresh hasher for one operation, which is how a
//!   container starts every lookup from a clean state.
//!
//! [`DefaultHasher`] is SipHash-1-3, the algorithm Rust uses by default. It
//! resists the collision attacks that a simple polynomial hash allows, where an
//! attacker chooses keys that all land in one bucket. Its key is zero, so a run
//! is reproducible; a container that needs per-process keys supplies its own
//! hasher.
//!
//! A hash is a hint, never an identity: two values with the same result may be
//! different, so a container still compares the stored key.

module hash;

use clone::Clone;
use default::Default;

/// A type that feeds its own bytes into a hasher.
///
/// The contract is one sentence: if `a.eq(b)` is true, then `a` and `b` must
/// feed the same bytes. A container trusts that rule to find the value it
/// stored, so an implementation that breaks it makes lookups fail silently.
///
/// Hash a type field by field, in declaration order, and let a field type do its
/// own work:
///
/// ```seal
/// impl Hash for Point {
///   func hash<H: Hasher>(self: *Point, state: *mut H) {
///     (*self).x.hash(state);
///     (*self).y.hash(state);
///   }
/// }
/// ```
public trait Hash {
  /// Writes this value into `state`.
  func hash<H: Hasher>(self: *Self, state: *mut H);
}

/// A sink that turns bytes into a number.
///
/// A hasher accumulates. `finish` reads the result and leaves the state alone,
/// so a caller may collect one more value after it. The methods are the shapes a
/// key type needs; a type that has a natural byte form calls [`Hasher::write`].
public trait Hasher {
  /// Writes one byte.
  func write_u8(self: *mut Self, value: u8);

  /// Writes a 16-bit value.
  func write_u16(self: *mut Self, value: u16);

  /// Writes a 32-bit value.
  func write_u32(self: *mut Self, value: u32);

  /// Writes a 64-bit value.
  func write_u64(self: *mut Self, value: u64);

  /// Writes a 128-bit value as two 64-bit halves.
  func write_u128(self: *mut Self, value: u128);

  /// Writes a word-sized unsigned value.
  func write_usize(self: *mut Self, value: usize);

  /// Writes one byte worth of a signed value.
  func write_i8(self: *mut Self, value: i8);

  /// Writes a 16-bit signed value.
  func write_i16(self: *mut Self, value: i16);

  /// Writes a 32-bit signed value.
  func write_i32(self: *mut Self, value: i32);

  /// Writes a 64-bit signed value.
  func write_i64(self: *mut Self, value: i64);

  /// Writes a 128-bit signed value.
  func write_i128(self: *mut Self, value: i128);

  /// Writes a word-sized signed value.
  func write_isize(self: *mut Self, value: isize);

  /// Writes a run of bytes.
  func write(self: *mut Self, bytes: *[u8]);

  /// Returns the hash of everything written so far.
  func finish(self: *Self) -> u64;
}

/// A factory that builds a fresh hasher for one operation.
///
/// A container never reuses a hasher across operations: it asks the factory for
/// a clean one, writes the key, and reads the result. The associated type names
/// the hasher the factory produces, so a map can be generic over the factory and
/// still call the hasher's methods.
///
/// ```seal
/// func digest<B: BuildHasher>(factory: *B, value: u64) -> u64 {
///   let mut hasher = factory.build_hasher();
///   hasher.write_u64(value);
///   hasher.finish()
/// }
/// ```
public trait BuildHasher {
  /// The hasher this factory builds.
  type Hasher: Hasher;

  /// Builds a hasher with fresh state.
  func build_hasher(self: *Self) -> Self::Hasher;
}

/// SipHash-1-3 with a zero key.
///
/// The state is the four words SipHash keeps, one eight-byte buffer, and the
/// count of bytes written. `new` builds it; `finish` reads the hash.
public struct DefaultHasher {
  v0: u64,
  v1: u64,
  v2: u64,
  v3: u64,
  buffer: [u8; 8],
  buffered: usize,
  length: u64,
}

impl DefaultHasher {
  /// Builds a hasher with a zero key.
  public func new() -> DefaultHasher {
    DefaultHasher {
      v0: 0x736f6d6570736575u64,
      v1: 0x646f72616e646f6du64,
      v2: 0x6c7967656e657261u64,
      v3: 0x7465646279746573u64,
      buffer: [0u8; 8],
      buffered: 0usize,
      length: 0u64,
    }
  }

  /// Returns `value` rotated left by `shift` bits.
  func rotate_left(value: u64, shift: u64) -> u64 {
    (value << shift) | (value >> (64u64 - shift))
  }

  /// Runs one SipRound over the four state words.
  func round(self: *mut DefaultHasher) {
    (*self).v0 = (*self).v0.wrapping_add((*self).v1);
    (*self).v1 = DefaultHasher::rotate_left((*self).v1, 13u64);
    (*self).v1 = (*self).v1 ^ (*self).v0;
    (*self).v0 = DefaultHasher::rotate_left((*self).v0, 32u64);
    (*self).v2 = (*self).v2.wrapping_add((*self).v3);
    (*self).v3 = DefaultHasher::rotate_left((*self).v3, 16u64);
    (*self).v3 = (*self).v3 ^ (*self).v2;
    (*self).v0 = (*self).v0.wrapping_add((*self).v3);
    (*self).v3 = DefaultHasher::rotate_left((*self).v3, 21u64);
    (*self).v3 = (*self).v3 ^ (*self).v0;
    (*self).v2 = (*self).v2.wrapping_add((*self).v1);
    (*self).v1 = DefaultHasher::rotate_left((*self).v1, 17u64);
    (*self).v1 = (*self).v1 ^ (*self).v2;
    (*self).v2 = DefaultHasher::rotate_left((*self).v2, 32u64);
  }

  /// Feeds one complete eight-byte word.
  func ingest(self: *mut DefaultHasher, word: u64) {
    (*self).v3 = (*self).v3 ^ word;
    self.round();
    (*self).v0 = (*self).v0 ^ word;
  }

  /// Appends one byte, compressing the buffer when it fills.
  func push(self: *mut DefaultHasher, byte: u8) {
    let index = (*self).buffered;
    (*self).buffer[index] = byte;
    (*self).buffered = index + 1;
    (*self).length = (*self).length.wrapping_add(1u64);
    if (*self).buffered == 8 {
      let word = DefaultHasher::word_of((*self).buffer);
      (*self).buffered = 0;
      self.ingest(word);
    }
  }

  /// Reads eight bytes of `buffer` as a little-endian word.
  func word_of(buffer: [u8; 8]) -> u64 {
    let mut word: u64 = 0u64;
    let mut index = 0usize;
    while index < 8 {
      word = word | ((buffer[index] as u64) << (index as u64 * 8u64));
      index += 1;
    }
    word
  }
}

impl Hasher for DefaultHasher {
  func write_u8(self: *mut DefaultHasher, value: u8) {
    self.push(value);
  }

  func write_u16(self: *mut DefaultHasher, value: u16) {
    let bits = value as u64;
    self.push(bits as u8);
    self.push((bits >> 8) as u8);
  }

  func write_u32(self: *mut DefaultHasher, value: u32) {
    let bits = value as u64;
    self.push(bits as u8);
    self.push((bits >> 8) as u8);
    self.push((bits >> 16) as u8);
    self.push((bits >> 24) as u8);
  }

  func write_u64(self: *mut DefaultHasher, value: u64) {
    self.push(value as u8);
    self.push((value >> 8) as u8);
    self.push((value >> 16) as u8);
    self.push((value >> 24) as u8);
    self.push((value >> 32) as u8);
    self.push((value >> 40) as u8);
    self.push((value >> 48) as u8);
    self.push((value >> 56) as u8);
  }

  func write_u128(self: *mut DefaultHasher, value: u128) {
    self.write_u64(value as u64);
    self.write_u64((value >> 64) as u64);
  }

  func write_usize(self: *mut DefaultHasher, value: usize) {
    self.write_u64(value as u64);
  }

  func write_i8(self: *mut DefaultHasher, value: i8) {
    self.write_u8(value as u8);
  }

  func write_i16(self: *mut DefaultHasher, value: i16) {
    self.write_u16(value as u16);
  }

  func write_i32(self: *mut DefaultHasher, value: i32) {
    self.write_u32(value as u32);
  }

  func write_i64(self: *mut DefaultHasher, value: i64) {
    self.write_u64(value as u64);
  }

  func write_i128(self: *mut DefaultHasher, value: i128) {
    self.write_u128(value as u128);
  }

  func write_isize(self: *mut DefaultHasher, value: isize) {
    self.write_u64(value as u64);
  }

  func write(self: *mut DefaultHasher, bytes: *[u8]) {
    let mut index = 0usize;
    while index < bytes.len() {
      self.push(bytes[index]);
      index += 1;
    }
  }

  func finish(self: *DefaultHasher) -> u64 {
    let mut tail: u64 = 0u64;
    let mut index = 0usize;
    while index < (*self).buffered {
      tail = tail | ((*self).buffer[index] as u64) << (index as u64 * 8u64);
      index += 1;
    }
    // SipHash mixes the total length, in bytes, into the final block.
    tail = tail | (((*self).length & 0xffu64) << 56);
    let mut v0 = (*self).v0;
    let mut v1 = (*self).v1;
    let mut v2 = (*self).v2;
    let mut v3 = (*self).v3;
    v3 = v3 ^ tail;
    // One round, then the final marker, then three rounds.
    v0 = v0.wrapping_add(v1);
    v1 = DefaultHasher::rotate_left(v1, 13u64);
    v1 = v1 ^ v0;
    v0 = DefaultHasher::rotate_left(v0, 32u64);
    v2 = v2.wrapping_add(v3);
    v3 = DefaultHasher::rotate_left(v3, 16u64);
    v3 = v3 ^ v2;
    v0 = v0.wrapping_add(v3);
    v3 = DefaultHasher::rotate_left(v3, 21u64);
    v3 = v3 ^ v0;
    v2 = v2.wrapping_add(v1);
    v1 = DefaultHasher::rotate_left(v1, 17u64);
    v1 = v1 ^ v2;
    v2 = DefaultHasher::rotate_left(v2, 32u64);
    v0 = v0 ^ tail;
    v2 = v2 ^ 0xffu64;
    let mut step = 0;
    while step < 3 {
      v0 = v0.wrapping_add(v1);
      v1 = DefaultHasher::rotate_left(v1, 13u64);
      v1 = v1 ^ v0;
      v0 = DefaultHasher::rotate_left(v0, 32u64);
      v2 = v2.wrapping_add(v3);
      v3 = DefaultHasher::rotate_left(v3, 16u64);
      v3 = v3 ^ v2;
      v0 = v0.wrapping_add(v3);
      v3 = DefaultHasher::rotate_left(v3, 21u64);
      v3 = v3 ^ v0;
      v2 = v2.wrapping_add(v1);
      v1 = DefaultHasher::rotate_left(v1, 17u64);
      v1 = v1 ^ v2;
      v2 = DefaultHasher::rotate_left(v2, 32u64);
      step += 1;
    }
    v0 ^ v1 ^ v2 ^ v3
  }
}

impl Default for DefaultHasher {
  func default() -> DefaultHasher {
    DefaultHasher::new()
  }
}

/// Copies the state, so the copy continues from the same bytes.
impl Clone for DefaultHasher {
  func clone(self: *DefaultHasher) -> DefaultHasher {
    DefaultHasher {
      v0: (*self).v0,
      v1: (*self).v1,
      v2: (*self).v2,
      v3: (*self).v3,
      buffer: (*self).buffer,
      buffered: (*self).buffered,
      length: (*self).length,
    }
  }
}

/// Builds [`DefaultHasher`] values.
///
/// The factory holds no state, so it is `Copy` and every call returns the same
/// fresh hasher. A container that needs per-process keys supplies its own
/// factory instead.
public struct DefaultBuildHasher {}

impl Copy for DefaultBuildHasher {}

impl Clone for DefaultBuildHasher {
  func clone(self: *DefaultBuildHasher) -> DefaultBuildHasher {
    DefaultBuildHasher {}
  }
}

impl Default for DefaultBuildHasher {
  func default() -> DefaultBuildHasher {
    DefaultBuildHasher {}
  }
}

impl BuildHasher for DefaultBuildHasher {
  type Hasher = DefaultHasher;

  func build_hasher(self: *DefaultBuildHasher) -> DefaultHasher {
    DefaultHasher::new()
  }
}
