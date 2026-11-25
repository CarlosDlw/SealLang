// `ptr::drop_in_place` runs a value's destructor and recursive drop glue
// without deallocating its storage. The tests cover a value with a destructor,
// array elements, fields, a type without a destructor, and the canonical
// `core`/`std` paths.

use core::ptr::drop_in_place as core_drop_in_place;
use std::mem::forget;
use std::ptr::drop_in_place;

struct Token {
  value: i32,
}

struct Pair {
  first: Token,
  second: Token,
}

static mut DROPS: i32 = 0;
static mut ORDER: i32 = 0;
static mut POINTER_CALLS: i32 = 0;

struct Ordered {
  tag: i32,
}

impl Drop for Ordered {
  func drop(self: *mut Ordered) {
    unsafe {
      ORDER = ORDER * 10 + (*self).tag;
    }
  }
}

trait Marked {
  func tag(self: *Self) -> i32;
}

impl Marked for Ordered {
  func tag(self: *Ordered) -> i32 {
    (*self).tag
  }
}

struct HeadSlice<T: ?Sized> {
  head: Ordered,
  tail: T,
}

impl<T: ?Sized> Drop for HeadSlice<T> {
  func drop(self: *mut HeadSlice<T>) {
    unsafe {
      ORDER = ORDER * 10 + 9;
    }
  }
}

struct Plain<T: ?Sized> {
  head: i32,
  tail: T,
}

struct Marker {}

impl Drop for Marker {
  func drop(self: *mut Marker) {
    unsafe {
      ORDER += 1;
    }
  }
}

impl Drop for Token {
  func drop(self: *mut Token) {
    unsafe {
      DROPS += 1;
    }
  }
}

test func drop_in_place_runs_destructors_and_drop_glue() {
  let mut token = Token { value: 1 };
  unsafe {
    drop_in_place(&mut token);
  }
  assert(unsafe { DROPS } == 1);
  forget(token);

  let mut tokens = [Token { value: 2 }, Token { value: 3 }];
  unsafe {
    drop_in_place(&mut tokens);
  }
  assert(unsafe { DROPS } == 3);
  forget(tokens);

  let mut pair = Pair {
    first: Token { value: 4 },
    second: Token { value: 5 },
  };
  unsafe {
    drop_in_place(&mut pair);
  }
  assert(unsafe { DROPS } == 5);
  forget(pair);

  let mut number = 42;
  unsafe {
    core_drop_in_place(&mut number);
  }
}

test func drop_in_place_drops_a_prefix_and_every_slice_element_in_order() {
  unsafe {
    ORDER = 0;
  }
  let mut value = HeadSlice {
    head: Ordered { tag: 1 },
    tail: [Ordered { tag: 2 }, Ordered { tag: 3 }],
  };
  let pointer: *mut HeadSlice<[Ordered]> = &mut value;
  unsafe {
    drop_in_place(pointer);
  }
  assert(unsafe { ORDER } == 9123);
  forget(value);
}

test func drop_in_place_on_an_empty_slice_tail_runs_only_the_prefix() {
  unsafe {
    ORDER = 0;
  }
  let empty: [Ordered; 0] = [];
  let mut value = HeadSlice {
    head: Ordered { tag: 1 },
    tail: empty,
  };
  let pointer: *mut HeadSlice<[Ordered]> = &mut value;
  unsafe {
    drop_in_place(pointer);
  }
  assert(unsafe { ORDER } == 91);
  forget(value);
}

test func drop_in_place_runs_a_zero_sized_element_once_per_length() {
  unsafe {
    ORDER = 0;
  }
  let mut value = HeadSlice {
    head: Ordered { tag: 1 },
    tail: [Marker {}, Marker {}, Marker {}],
  };
  let pointer: *mut HeadSlice<[Marker]> = &mut value;
  unsafe {
    drop_in_place(pointer);
  }
  assert(unsafe { ORDER } == 94);
  forget(value);
}

test func drop_in_place_on_a_str_tail_never_reads_bytes_as_elements() {
  unsafe {
    ORDER = 0;
  }
  let mut sized = HeadSlice {
    head: Ordered { tag: 1 },
    tail: [115u8, 101u8, 97u8],
  };
  let bytes: *raw mut HeadSlice<[u8]> = &mut sized as *raw mut HeadSlice<[u8]>;
  let text: *raw mut HeadSlice<str> = bytes as *raw mut HeadSlice<str>;
  let pointer: *mut HeadSlice<str> = unsafe { raw_view(text) };
  unsafe {
    drop_in_place(pointer);
  }
  assert(unsafe { ORDER } == 91);
  forget(sized);
}

test func drop_in_place_on_a_dyn_tail_calls_the_destructor_and_the_vtable() {
  unsafe {
    ORDER = 0;
  }
  let mut sized = HeadSlice {
    head: Ordered { tag: 1 },
    tail: Ordered { tag: 2 },
  };
  let pointer: *mut HeadSlice<dyn Marked> = &mut sized;
  unsafe {
    drop_in_place(pointer);
  }
  assert(unsafe { ORDER } == 912);
  forget(sized);
}

test func drop_in_place_accepts_a_bare_slice_and_a_bare_trait_object() {
  unsafe {
    ORDER = 0;
  }
  let mut values = [Ordered { tag: 1 }, Ordered { tag: 2 }];
  let slice: *mut [Ordered] = &mut values;
  unsafe {
    drop_in_place(slice);
  }
  assert(unsafe { ORDER } == 12);
  forget(values);

  let mut object = Ordered { tag: 3 };
  let dynamic: *mut dyn Marked = &mut object;
  unsafe {
    drop_in_place(dynamic);
  }
  assert(unsafe { ORDER } == 123);
  forget(object);
}

test func drop_in_place_on_a_dropless_custom_dst_evaluates_the_pointer_once() {
  unsafe {
    POINTER_CALLS = 0;
  }
  let mut value = Plain { head: 1, tail: [4, 5] };
  let pointer: *mut Plain<[i32]> = &mut value;
  unsafe {
    drop_in_place(pointer_once(pointer));
  }
  assert(unsafe { POINTER_CALLS } == 1);
  forget(value);
}

func pointer_once<T: ?Sized>(pointer: *mut T) -> *mut T {
  unsafe {
    POINTER_CALLS += 1;
  }
  pointer
}
