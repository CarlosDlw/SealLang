// `mem::swap`, `mem::replace`, and `mem::take` transfer ownership without
// running a destructor for the moved old value. The tests cover non-`Copy`
// values, drop counts, a custom `Default`, primitives, and the canonical
// `core`/`std` re-exports.

use core::mem::swap as core_swap;
use std::mem::replace;
use std::mem::swap;
use std::mem::take;

struct SwapToken {
  value: i32,
}

struct ReplaceToken {
  value: i32,
}

struct TakeToken {
  value: i32,
}

static mut SWAP_DROPS: i32 = 0;
static mut REPLACE_DROPS: i32 = 0;
static mut TAKE_DROPS: i32 = 0;

impl Drop for SwapToken {
  func drop(self: *mut SwapToken) {
    unsafe {
      SWAP_DROPS += 1;
    }
  }
}

impl Drop for ReplaceToken {
  func drop(self: *mut ReplaceToken) {
    unsafe {
      REPLACE_DROPS += 1;
    }
  }
}

impl Drop for TakeToken {
  func drop(self: *mut TakeToken) {
    unsafe {
      TAKE_DROPS += 1;
    }
  }
}

impl Default for TakeToken {
  func default() -> TakeToken {
    TakeToken { value: 0 }
  }
}

test func swap_moves_both_values_without_dropping() {
  let mut left = SwapToken { value: 1 };
  let mut right = SwapToken { value: 2 };

  swap(&mut left, &mut right);
  assert(left.value == 2);
  assert(right.value == 1);
  assert(unsafe { SWAP_DROPS } == 0);

  drop(left);
  drop(right);
  assert(unsafe { SWAP_DROPS } == 2);
}

test func replace_returns_the_old_value_and_writes_the_new_one() {
  let mut slot = ReplaceToken { value: 1 };
  let old = replace(&mut slot, ReplaceToken { value: 2 });

  assert(old.value == 1);
  assert(slot.value == 2);
  assert(unsafe { REPLACE_DROPS } == 0);

  drop(old);
  assert(unsafe { REPLACE_DROPS } == 1);
  drop(slot);
  assert(unsafe { REPLACE_DROPS } == 2);
}

test func take_writes_the_default_and_returns_the_old_value() {
  let mut slot = TakeToken { value: 9 };
  let old = take(&mut slot);

  assert(old.value == 9);
  assert(slot.value == 0);
  assert(unsafe { TAKE_DROPS } == 0);

  drop(old);
  assert(unsafe { TAKE_DROPS } == 1);
  drop(slot);
  assert(unsafe { TAKE_DROPS } == 2);
}

test func take_supports_primitives() {
  let mut number = 42;
  let old = take(&mut number);
  assert(old == 42);
  assert(number == 0);
}

test func core_and_std_mem_paths_are_canonical() {
  let mut left = 1;
  let mut right = 2;

  core_swap(&mut left, &mut right);
  assert(left == 2);
  assert(right == 1);

  let old = replace(&mut left, 3);
  assert(old == 2);
  assert(left == 3);

  let old = take(&mut left);
  assert(old == 3);
  assert(left == 0);
}
