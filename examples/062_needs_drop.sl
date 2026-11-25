// `needs_drop` answers whether dropping a type runs any destructor or drop
// glue. The query is resolved at compile time, including inside constants and
// generic functions, and accepts unsized types because it needs no layout.
//
// The documented result is 0.

struct Plain {
  tag: u8,
  value: u64,
}

struct Tracked {
  id: i32,
}

union Bits {
  byte: u8,
  word: u64,
}

static mut DROPS: i32 = 0;

impl Drop for Tracked {
  func drop(self: *mut Tracked) {
    unsafe { DROPS += 1; }
  }
}

// The boolean is evaluated with the rest of the constant.
const TRACKED_NEEDS_DROP: bool = needs_drop::<Tracked>();

// A generic query is resolved for each concrete instantiation.
func query<T>() -> bool {
  needs_drop::<T>()
}

func main() -> i32 {
  let mut score = 0;

  // A declared destructor makes the type droppable.
  if needs_drop::<Tracked>() {
    score += 1;
  }

  // Scalars, pointers, and unsized views have no drop glue.
  if !needs_drop::<u64>() {
    score += 2;
  }
  if !needs_drop::<*mut Tracked>() {
    score += 4;
  }
  if !needs_drop::<str>() {
    score += 8;
  }

  // Aggregates propagate the answer from their fields and elements.
  if !needs_drop::<Plain>() {
    score += 16;
  }
  if needs_drop::<(u8, Tracked)>() {
    score += 32;
  }
  if needs_drop::<[Tracked; 2]>() {
    score += 64;
  }

  // A union without its own destructor never drops its fields.
  if !needs_drop::<Bits>() {
    score += 128;
  }

  if query::<Tracked>() && !query::<u64>() {
    score += 256;
  }
  if TRACKED_NEEDS_DROP {
    score += 512;
  }

  // The query describes real drop glue: leaving this block runs `drop`.
  {
    let tracked = Tracked { id: 7 };
    if needs_drop::<Tracked>() {
      score += 1024;
    }
  };
  if unsafe { DROPS } == 1 {
    score += 2048;
  }

  if score == 4095 { 0 } else { score }
}
