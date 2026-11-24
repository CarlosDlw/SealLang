// `raw_view(pointer)` copies a raw pointer's representation into a checked
// reference without attaching an owner loan. The caller owns the liveness,
// alignment, initialization, metadata, and aliasing contract.
//
// This program builds shared and exclusive views over a thin value, a string,
// a slice, and a trait object, then uses a dependent Handle for the same four
// shapes. It also returns a view from a function to show that a raw view may
// escape its frame. Every pointee is stack or static storage; the program does
// not allocate.
//
// The documented result is 42. A wrong value, length, or dispatch returns a
// non-zero status.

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

struct Handle<T: ?Sized> {
  pointer: *raw mut T,
}

impl<T: ?Sized> Handle<T> {
  func as_ref(self: *Self) -> *T {
    let pointer = (*self).pointer;
    unsafe { raw_view(pointer as *raw T) }
  }

  func as_mut(self: *mut Self) -> *mut T {
    let pointer = (*self).pointer;
    unsafe { raw_view(pointer) }
  }
}

// A raw view carries no owner loan, so it may escape the frame. The caller is
// responsible for keeping the pointee alive.
func escape(pointer: *raw i32) -> *i32 {
  unsafe { raw_view(pointer) }
}

func main() -> i32 {
  // Thin shared and exclusive views over the same value.
  let mut value = 40;
  let shared = unsafe { raw_view(&value as *raw i32) };
  if *shared != 40 { return 1; }

  // The shared view ends at its last use, so the exclusive view may follow.
  let exclusive = unsafe { raw_view(&mut value as *raw mut i32) };
  unsafe { *exclusive = 41; }
  if value != 41 { return 2; }

  // A string view copies the data and length words.
  let text = "seal";
  let text_view = unsafe { raw_view(text as *raw str) };
  if text_view.len() != 4 { return 3; }
  if text_view != "seal" { return 4; }

  // A slice view copies the data and length words.
  let values = [1, 2, 3];
  let slice_view = unsafe { raw_view(&values[..] as *raw [i32]) };
  if slice_view.len() != 3 { return 5; }
  if slice_view[1] != 2 { return 6; }

  // A trait-object view copies the data and vtable words and dispatches
  // through the source vtable.
  let square = Square { side: 7 };
  let object = unsafe { raw_view(&square as *raw dyn Area) };
  if object.area() != 49 { return 7; }

  // A generic Handle resolves the pointee per instance. Shared and exclusive
  // access come from the stored raw pointer kind.
  let mut number = 42;
  let number_handle: Handle<i32> = Handle {
    pointer: &mut number as *raw mut i32,
  };
  if *number_handle.as_ref() != 42 { return 8; }

  let mut editable = 10;
  let mut mutable_handle: Handle<i32> = Handle {
    pointer: &mut editable as *raw mut i32,
  };
  let edit = mutable_handle.as_mut();
  unsafe { *edit = 11; }
  if editable != 11 { return 9; }

  let mut text_bytes = [115u8, 101u8, 97u8, 108u8];
  let text_pointer = unsafe { (&mut text_bytes[..] as *raw mut [u8]).as_str() };
  let text_handle: Handle<str> = Handle { pointer: text_pointer };
  if text_handle.as_ref().len() != 4 { return 10; }

  let mut handle_values = [3, 5, 7];
  let slice_handle: Handle<[i32]> = Handle {
    pointer: &mut handle_values[..] as *raw mut [i32],
  };
  if slice_handle.as_ref().len() != 3 { return 11; }

  let mut handle_square = Square { side: 6 };
  let object_handle: Handle<dyn Area> = Handle {
    pointer: &mut handle_square as *raw mut dyn Area,
  };
  if object_handle.as_ref().area() != 36 { return 12; }

  // A view returned from a function is the caller's liveness obligation.
  let escaped = escape(&value as *raw i32);
  if *escaped != 41 { return 13; }

  42
}
