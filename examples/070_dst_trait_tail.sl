// A dyn tail takes its size, alignment, and drop slot from the concrete
// vtable. The tail offset is therefore a runtime value even when the prefix is
// fixed. The documented result is 0.

use std::mem::forget;
use std::ptr::drop_in_place;

static mut ORDER: i32 = 0;

trait Marked {
  func mark(self: *Self) -> i32;
}

struct Wide {
  value: u64,
}

impl Marked for Wide {
  func mark(self: *Wide) -> i32 {
    (*self).value as i32
  }
}

impl Drop for Wide {
  func drop(self: *mut Wide) {
    unsafe {
      ORDER = ORDER * 10 + 1;
    }
  }
}

struct Narrow {
  value: u8,
}

impl Marked for Narrow {
  func mark(self: *Narrow) -> i32 {
    (*self).value as i32
  }
}

impl Drop for Narrow {
  func drop(self: *mut Narrow) {
    unsafe {
      ORDER = ORDER * 10 + 2;
    }
  }
}

struct Frame<T: ?Sized> {
  tag: u8,
  tail: T,
}

impl<T: ?Sized> Drop for Frame<T> {
  func drop(self: *mut Frame<T>) {
    unsafe {
      ORDER = ORDER * 10 + 9;
    }
  }
}

func tail_of(value: *mut Frame<dyn Marked>) -> *dyn Marked {
  &(*value).tail
}

func main() -> i32 {
  // A u64 tail starts at offset 8; the complete value is 16 bytes, align 8.
  let mut wide = Frame { tag: 1u8, tail: Wide { value: 7u64 } };
  let wide_view: *mut Frame<dyn Marked> = &mut wide;
  if (*wide_view).tag != 1 {
    return 1;
  }
  if size_of_val(wide_view) != 16 {
    return 2;
  }
  if align_of_val(wide_view) != 8 {
    return 3;
  }
  if offset_of::<Frame<dyn Marked>>(tag) != 0 {
    return 4;
  }
  if tail_of(wide_view).mark() != 7 {
    return 5;
  }

  // A u8 tail starts at offset 1; the same struct type is 2 bytes, align 1.
  let mut narrow = Frame { tag: 2u8, tail: Narrow { value: 3u8 } };
  let narrow_view: *mut Frame<dyn Marked> = &mut narrow;
  if size_of_val(narrow_view) != 2 {
    return 6;
  }
  if align_of_val(narrow_view) != 1 {
    return 7;
  }
  if tail_of(narrow_view).mark() != 3 {
    return 8;
  }

  // The dynamic tail is dropped through its vtable slot, after the enclosing
  // destructor and before the caller forgets the storage.
  unsafe {
    ORDER = 0;
  }
  unsafe {
    drop_in_place(wide_view);
  }
  if unsafe { ORDER } != 91 {
    return 9;
  }
  forget(wide);

  // The narrow tail selects a different vtable drop slot and a different
  // dynamic offset.
  unsafe {
    ORDER = 0;
  }
  unsafe {
    drop_in_place(narrow_view);
  }
  if unsafe { ORDER } != 92 {
    return 10;
  }
  forget(narrow);

  0
}
