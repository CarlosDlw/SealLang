// `size_of_val` and `align_of_val` read layout from a pointer. Sized types use
// their compile-time layout; slices and strings read the length metadata, and a
// trait object reads the size and alignment from its vtable.
//
// The documented result is 0.

trait Shape {
  func area(self: *Self) -> i32;
}

struct Wide {
  high: u64,
  low: u32,
}

impl Shape for Wide {
  func area(self: *Wide) -> i32 {
    (*self).low as i32
  }
}

static WORD: u64 = 0;
const WORD_SIZE: usize = size_of_val(&WORD);
const TEXT_BYTES: usize = size_of_val("seal");

func bytes_of<T: ?Sized>(value: *T) -> usize {
  size_of_val(value)
}

func main() -> i32 {
  let mut score = 0;

  // A sized value has a compile-time layout.
  let value = 1u64;
  if size_of_val(&value) == 8 {
    score += 1;
  }
  if align_of_val(&value) == 8 {
    score += 2;
  }

  // A slice combines its runtime length with its element layout.
  let values = [1u32, 2, 3];
  let slice: *[u32] = &values;
  if size_of_val(slice) == 12 {
    score += 4;
  }
  if align_of_val(slice) == 4 {
    score += 8;
  }
  if bytes_of(slice) == 12 {
    score += 16;
  }

  // A string's size is its byte length; its alignment is one.
  let text: *str = "seal";
  if size_of_val(text) == 4 {
    score += 32;
  }
  if align_of_val(text) == 1 {
    score += 64;
  }

  // A trait object reads both answers from the concrete type's vtable.
  let wide = Wide { high: 1, low: 2 };
  let object: *dyn Shape = &wide;
  if size_of_val(object) == 16 {
    score += 128;
  }
  if align_of_val(object) == 8 {
    score += 256;
  }

  // Raw pointers carry the same metadata as shared references.
  let raw: *raw [u32] = slice as *raw [u32];
  if size_of_val(raw) == 12 {
    score += 512;
  }

  // Constants are evaluated with the target layout.
  if WORD_SIZE == 8 && TEXT_BYTES == 4 {
    score += 1024;
  }

  // Empty values keep their alignment but have zero size.
  let empty_text: *str = "";
  if size_of_val(empty_text) == 0 && align_of_val(empty_text) == 1 {
    score += 2048;
  }
  let empty: *[u32] = &values[0..0];
  if size_of_val(empty) == 0 && align_of_val(empty) == 4 {
    score += 4096;
  }

  if score == 8191 { 0 } else { score }
}
