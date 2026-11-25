// `NonNull` rejects null, preserves thin and fat pointer metadata, is `Copy`
// for every pointee, and exposes shared and exclusive views behind `unsafe`.

use std::ptr::NonNull;

trait Area {
  func area(self: *Self) -> i32;
}

struct Square {
  side: i32,
}

struct NotCopy {
  value: i32,
}

struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}

impl Area for Square {
  func area(self: *Square) -> i32 {
    (*self).side * (*self).side
  }
}

func expect_non_null<T: ?Sized>(pointer: *raw mut T) -> NonNull<T> {
  match NonNull::new(pointer) {
    Option::Some(value) => value,
    Option::None => panic("expected a non-null pointer"),
  }
}

test func new_rejects_a_null_pointer() {
  let pointer: *raw mut i32 = 0usize as *raw mut i32;

  match NonNull::new(pointer) {
    Option::Some(_) => panic("a null pointer must not become NonNull"),
    Option::None => {}
  }
}

test func new_round_trips_a_non_null_address() {
  let mut value = 7;
  let pointer = expect_non_null(&mut value as *raw mut i32);

  assert(pointer.as_ptr().addr() == (&mut value as *raw mut i32).addr());
  assert(!pointer.as_ptr().is_null());
}

test func copy_keeps_both_handles_usable() {
  let mut value = 7;
  let pointer = expect_non_null(&mut value as *raw mut i32);
  let mut copied = pointer;

  unsafe { *copied.as_mut() = 8; }

  assert(value == 8);
  assert(unsafe { *pointer.as_ref() } == 8);
}

test func new_unchecked_constructs_from_a_non_null_pointer() {
  let mut value = 1;
  let mut pointer = unsafe { NonNull::new_unchecked(&mut value as *raw mut i32) };

  unsafe { *pointer.as_mut() = 2; }

  assert(value == 2);
  assert(unsafe { *pointer.as_ref() } == 2);
}

test func non_null_is_copy_for_a_non_copy_pointee() {
  let mut value = NotCopy { value: 9 };
  let pointer = expect_non_null(&mut value as *raw mut NotCopy);
  let copied = pointer;

  let copied_view = unsafe { copied.as_ref() };
  let pointer_view = unsafe { pointer.as_ref() };
  assert((*copied_view).value == 9);
  assert((*pointer_view).value == 9);
}

test func str_and_slice_metadata_is_preserved() {
  let text_pointer = expect_non_null("seal" as *raw str as *raw mut str);
  let text = unsafe { text_pointer.as_ref() };
  assert(text.len() == 4);
  assert(text == "seal");

  let mut values = [3, 5, 7];
  let mut slice_pointer = expect_non_null(&mut values[..] as *raw mut [i32]);
  assert(slice_pointer.as_ptr().len() == 3);

  let slice = unsafe { slice_pointer.as_mut() };
  slice[1] = 11;

  assert(values[1] == 11);
  assert(slice.len() == 3);
}

test func trait_object_metadata_is_preserved() {
  let mut square = Square { side: 6 };
  let object_pointer = expect_non_null(&mut square as *raw mut dyn Area);

  assert(unsafe { object_pointer.as_ref().area() } == 36);
}

test func non_null_is_pointer_shaped() {
  let word = size_of::<usize>();

  assert(size_of::<NonNull<i32>>() == word);
  assert(size_of::<NonNull<NotCopy>>() == word);
  assert(size_of::<NonNull<str>>() == 2 * word);
  assert(size_of::<NonNull<[i32]>>() == 2 * word);
  assert(size_of::<NonNull<dyn Area>>() == 2 * word);
  assert(size_of::<NonNull<SliceBox<[i32]>>>() == 2 * word);
}

test func custom_dst_metadata_is_preserved() {
  let mut sized = SliceBox { head: 7, tail: [10, 20, 30] };
  let pointer = expect_non_null(&mut sized as *raw mut SliceBox<[i32]>);
  let recovered = pointer.as_ptr();

  assert(recovered.len() == 3);
  assert(unsafe { (*recovered).head } == 7);
  assert(unsafe { (*recovered).tail[1] } == 20);
}
