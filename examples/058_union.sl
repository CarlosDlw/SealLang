// A union stores exactly one of its fields at a time, and every field starts at
// offset zero. The compiler tracks the active field through literals and field
// writes: reading that field is safe, and reading another one needs `unsafe`.
//
// This program reads the proven field, overwrites it, puns the same word as a
// signed integer and as a float, moves a non-`Copy` dropless field out through
// a pattern, instantiates a generic union, and checks the layout and a
// zero-sized field. The documented result is 0; any mismatch returns a
// non-zero status.

/// One 32-bit word, readable as an unsigned integer, a signed integer, or a
/// float. Every field is `Copy`, so the union can opt in.
union Word {
  integer: u32,
  signed: i32,
  float: f32,
}

impl Copy for Word {}

/// A payload with no destructor. The union may hold it, and a pattern may move
/// it out because the union itself does not implement `Drop`.
struct Pair {
  left: u32,
  right: u32,
}

union Holder {
  pair: Pair,
  code: u32,
}

/// The parameter must be `Copy`: a union field has no drop order, so a field
/// type whose destructor could run is rejected.
union Slot<T: Copy> {
  value: T,
  flag: u8,
}

/// Every field is zero-sized, so the union occupies no bytes.
union Empty {
  unit: (),
  flag: (),
}

func main() -> i32 {
  // A literal proves its field active, so the read needs no `unsafe`.
  let word = Word { integer: 42u32 };
  if word.integer != 42u32 {
    return 1;
  }

  // A write selects the new active field. Reading the previous one
  // reinterprets the same bytes and needs `unsafe`.
  let mut word = Word { integer: 0u32 };
  word.signed = -1;
  if unsafe { word.integer } != 4294967295u32 {
    return 2;
  }

  // The same word read as a float: the bits of 1.5 are 0x3FC00000.
  word.float = 1.5f32;
  if unsafe { word.integer } != 1069547520u32 {
    return 3;
  }

  // Moving a dropless field out of a union is allowed, and the pattern names
  // the active field.
  let holder = Holder { pair: Pair { left: 20u32, right: 22u32 } };
  let total = match holder {
    Holder { pair } => pair.left + pair.right,
  };
  if total != 42u32 {
    return 4;
  }

  // A generic union is `Copy`-bounded: the field type must be dropless.
  let slot: Slot<u32> = Slot { value: 42u32 };
  if slot.value != 42u32 {
    return 5;
  }

  // Layout: size is the largest field rounded to the strictest alignment.
  if size_of::<Word>() != 4 || align_of::<Word>() != 4 {
    return 6;
  }
  if size_of::<Holder>() != 8 || align_of::<Holder>() != 4 {
    return 7;
  }

  // A zero-sized field still has a layout: no bytes, alignment one.
  let empty = Empty { unit: () };
  let _ = empty.unit;
  if size_of::<Empty>() != 0 || align_of::<Empty>() != 1 {
    return 8;
  }

  0
}
