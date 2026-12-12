// The hashing contracts: `Hash`, `Hasher`, and `DefaultHasher`.

use std::hash::BuildHasher;
use std::hash::DefaultBuildHasher;
use std::hash::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher;

func digest<T: Hash>(value: *T) -> u64 {
  let mut hasher = DefaultHasher::new();
  value.hash(&mut hasher);
  hasher.finish()
}

func digest_with<B: BuildHasher>(factory: *B, value: u64) -> u64 {
  let mut hasher = factory.build_hasher();
  hasher.write_u64(value);
  hasher.finish()
}

struct Point {
  x: i32,
  y: i32,
}

impl Hash for Point {
  func hash<H: Hasher>(self: *Point, state: *mut H) {
    (*self).x.hash(state);
    (*self).y.hash(state);
  }
}

test func siphash_matches_the_reference_vectors() {
  // The expected values come from a SipHash-1-3 reference with a zero key.
  let zero = 0u64;
  let one = 1u64;
  let answer = 42u64;
  assert(digest::<u64>(&zero) == 0xbd60acb658c79e45u64);
  assert(digest::<u64>(&one) == 0x1e9f734161d62dd9u64);
  assert(digest::<u64>(&answer) == 0x7b3e724b36ebdf51u64);
  let yes = true;
  assert(digest::<bool>(&yes) == 0x44bc103b1f8540edu64);
  let letter = 'a';
  assert(digest::<char>(&letter) == 0x63280ee96b7cc407u64);
  let hello = "hello";
  assert(digest::<*str>(&hello) == 0xe037876b880b8ed9u64);
  let abc = "abc";
  assert(digest::<*str>(&abc) == 0xef09e0f4895a251du64);
  let empty = "";
  assert(digest::<*str>(&empty) == 0x30406ea523c53defu64);
}

test func equal_values_hash_the_same() {
  let left = 42u64;
  let right = 42u64;
  assert(digest::<u64>(&left) == digest::<u64>(&right));
  let first = "same text";
  let second = "same text";
  assert(digest::<*str>(&first) == digest::<*str>(&second));
  let one = Point { x: 1, y: 2 };
  let two = Point { x: 1, y: 2 };
  assert(digest::<Point>(&one) == digest::<Point>(&two));
}

test func different_values_hash_differently() {
  let one = 1u64;
  let two = 2u64;
  assert(digest::<u64>(&one) != digest::<u64>(&two));
  let first = "alpha";
  let second = "beta";
  assert(digest::<*str>(&first) != digest::<*str>(&second));
  let left = Point { x: 1, y: 2 };
  let right = Point { x: 2, y: 1 };
  assert(digest::<Point>(&left) != digest::<Point>(&right));
}

test func slices_hash_by_length_and_values() {
  let ascending = [1u64, 2u64];
  let reversed = [2u64, 1u64];
  let shorter = [1u64];
  let padded = [1u64, 0u64];
  let first = &ascending[..];
  let second = &reversed[..];
  let third = &shorter[..];
  let fourth = &padded[..];
  assert(digest::<*[u64]>(&first) != digest::<*[u64]>(&second));
  assert(digest::<*[u64]>(&third) != digest::<*[u64]>(&fourth));
  let copy = [1u64, 2u64];
  let fifth = &copy[..];
  assert(digest::<*[u64]>(&first) == digest::<*[u64]>(&fifth));
}

test func a_hasher_accumulates_and_finishes_stably() {
  let mut hasher = DefaultHasher::new();
  hasher.write_u8(1u8);
  hasher.write_u16(2u16);
  hasher.write_u32(3u32);
  hasher.write_u64(4u64);
  let first = hasher.finish();
  let second = hasher.finish();
  assert(first == second);
  hasher.write_u8(5u8);
  assert(hasher.finish() != first);
  let mut other = DefaultHasher::new();
  other.write_u8(1u8);
  other.write_u16(2u16);
  other.write_u32(3u32);
  other.write_u64(4u64);
  assert(other.finish() == first);
}

test func a_build_hasher_starts_each_operation_clean() {
  let factory = DefaultBuildHasher::default();
  let first = digest_with::<DefaultBuildHasher>(&factory, 42u64);
  let second = digest_with::<DefaultBuildHasher>(&factory, 42u64);
  assert(first == second);
  assert(first == 0x7b3e724b36ebdf51u64);
  let other = digest_with::<DefaultBuildHasher>(&factory, 1u64);
  assert(other != first);
}

test func a_build_hasher_returns_the_named_hasher() {
  let factory = DefaultBuildHasher {};
  let mut hasher = factory.build_hasher();
  hasher.write_u64(42u64);
  assert(hasher.finish() == 0x7b3e724b36ebdf51u64);
}

test func ordering_hashes_by_tag() {
  let less = Ordering::Less;
  let equal = Ordering::Equal;
  let greater = Ordering::Greater;
  assert(digest::<Ordering>(&less) != digest::<Ordering>(&equal));
  assert(digest::<Ordering>(&equal) != digest::<Ordering>(&greater));
  assert(digest::<Ordering>(&less) != digest::<Ordering>(&greater));
}
