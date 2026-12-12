//! A region names the loan a value carries.
//!
//! These tests read the contract the standard library writes: a view of a
//! static lives for the program, and a view of an owned value lives only while
//! the owner does.

use std::boxed::Box;

static GLOBAL: i32 = 7;

struct Point {
  x: i32,
  y: i32,
}

test func a_static_view_outlives_every_call() {
  let view: *'static i32 = &GLOBAL;
  assert(*view == 7);
}

test func a_static_view_survives_a_local_holder() {
  let holder = Point { x: *&GLOBAL, y: 1 };
  assert(holder.x == 7);
}

test func a_deref_view_ends_before_the_owner_is_written() {
  let mut boxed = match Box::new(41) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  let view: *i32 = boxed.deref();
  assert(*view == 41);
  *boxed = 42;
  assert(*boxed == 42);
}

test func an_exclusive_view_writes_the_owned_value() {
  let mut value = 41;
  let mut view: *mut i32 = &mut value;
  (*view) = 42;
  assert(value == 42);
}
