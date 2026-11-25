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
