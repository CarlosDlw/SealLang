// `offset_of` reports where a field lives inside its aggregate. The selector is
// a field path, not a value: named fields, nested fields, and tuple elements are
// resolved at compile time and use the target layout, including padding.
// Generic queries apply the layout after monomorphization.
//
// The documented result is 0.

struct Header {
  tag: u8,
  length: u64,
}

struct Packet {
  header: Header,
  payload: u32,
}

struct Pair<T> {
  head: u8,
  tail: T,
}

union Slot {
  byte: u8,
  word: u64,
}

// These queries run while the constants are evaluated.
const LENGTH_OFFSET: usize = offset_of::<Header>(length);
const NESTED_OFFSET: usize = offset_of::<Packet>(header.length);

// A generic query records the field path; each instantiation applies its own
// layout.
func tail_offset<T>() -> usize {
  offset_of::<Pair<T>>(tail)
}

func main() -> i32 {
  let mut score = 0;

  // The first field and a union field are at offset zero.
  if offset_of::<Header>(tag) == 0 {
    score += 1;
  }
  if offset_of::<Slot>(word) == 0 {
    score += 1;
  }

  // `length` follows the one-byte tag at the next 8-byte boundary.
  if LENGTH_OFFSET == 8 {
    score += 1;
  }

  // `payload` follows the 16-byte header.
  if offset_of::<Packet>(payload) == 16 {
    score += 1;
  }

  // Nested paths sum the offsets of every selected field.
  if NESTED_OFFSET == 8 {
    score += 1;
  }
  if offset_of::<Packet>(header.length) == 8 {
    score += 1;
  }

  // A tuple element is selected by its index.
  if offset_of::<(u8, u32)>(1) == 4 {
    score += 1;
  }

  // The concrete `T` decides where `tail` starts.
  if tail_offset::<u64>() == 8 {
    score += 1;
  }
  if tail_offset::<u16>() == 2 {
    score += 1;
  }

  if score == 9 { 0 } else { score }
}
