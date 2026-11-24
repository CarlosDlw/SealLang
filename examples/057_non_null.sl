// `NonNull<T>` stores a raw pointer whose data word is never null. The field
// is private, so construction goes through the checked `new` or the unsafe
// `new_unchecked`. The wrapper is `Copy`, keeps the pointee's thin or fat
// shape, and exposes unchecked shared and exclusive views.
//
// This program rejects a null pointer, writes and reads a thin value, copies
// the wrapper, exercises `new_unchecked`, and checks a string, a slice, and a
// trait object. The documented result is 0; a wrong value or layout returns a
// non-zero status.

use std::ptr::NonNull;

trait Area {
  func area(self: *Self) -> i32;
}

struct Square {
  side: i32,
}

impl Area for Square {
  func area(self: *Square) -> i32 {
    (*self).side * (*self).side
  }
}

func main() -> i32 {
  let null: *raw mut i32 = 0usize as *raw mut i32;
  match NonNull::new(null) {
    Option::Some(_) => {
      return 1;
    }
    Option::None => {}
  }

  let mut value = 40;
  let mut pointer = match NonNull::new(&mut value as *raw mut i32) {
    Option::Some(pointer) => pointer,
    Option::None => {
      return 2;
    }
  };

  if pointer.as_ptr().is_null() {
    return 3;
  }

  unsafe { *pointer.as_mut() = 41; }
  if value != 41 {
    return 4;
  }
  if unsafe { *pointer.as_ref() } != 41 {
    return 5;
  }

  // `NonNull` is `Copy` even though its pointee is not.
  let copied = pointer;
  if unsafe { *copied.as_ref() } != 41 || unsafe { *pointer.as_ref() } != 41 {
    return 6;
  }

  let mut unchecked = unsafe { NonNull::new_unchecked(&mut value as *raw mut i32) };
  unsafe { *unchecked.as_mut() = *unchecked.as_ref() + 1; }
  if value != 42 {
    return 7;
  }

  // A string, a slice, and a trait object keep their two-word representation.
  let text_pointer = match NonNull::new("seal" as *raw str as *raw mut str) {
    Option::Some(pointer) => pointer,
    Option::None => {
      return 8;
    }
  };
  if unsafe { text_pointer.as_ref().len() } != 4 {
    return 9;
  }
  if unsafe { text_pointer.as_ref() } != "seal" {
    return 10;
  }

  let mut numbers = [3, 5, 7];
  let slice_pointer = match NonNull::new(&mut numbers[..] as *raw mut [i32]) {
    Option::Some(pointer) => pointer,
    Option::None => {
      return 11;
    }
  };
  let slice = unsafe { slice_pointer.as_ref() };
  if slice.len() != 3 {
    return 12;
  }
  if slice[1] != 5 {
    return 13;
  }

  let mut square = Square { side: 6 };
  let object_pointer = match NonNull::new(&mut square as *raw mut dyn Area) {
    Option::Some(pointer) => pointer,
    Option::None => {
      return 14;
    }
  };
  if unsafe { object_pointer.as_ref().area() } != 36 {
    return 15;
  }

  let word = size_of::<usize>();
  if size_of::<NonNull<i32>>() != word {
    return 16;
  }
  if size_of::<NonNull<str>>() != 2 * word {
    return 17;
  }
  if size_of::<NonNull<[i32]>>() != 2 * word {
    return 18;
  }
  if size_of::<NonNull<dyn Area>>() != 2 * word {
    return 19;
  }

  0
}
