// The standard library provides the canonical dereference implementations:
// `Box<T, A>` dereferences to `T`, and checked references dereference to their
// pointee. These tests exercise reads, writes, custom allocators, and unsized
// targets.

use std::alloc::TestAllocator;
use std::boxed::Box;

struct Point { x: i32, y: i32 }

test func box_deref_reads_the_owned_value() {
  let boxed = match Box::new(41) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  assert(*boxed == 41);
}

test func a_deref_view_ends_before_the_owner_is_written() {
  let mut boxed = match Box::new(41) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  let view: *i32 = boxed.deref();
  assert(*view == 41);
  // The view ends at its last use, so the owner is writable again.
  *boxed = 42;
  assert(*boxed == 42);
}

test func box_deref_mut_writes_the_owned_value() {
  let mut boxed = match Box::new(41) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  *boxed = *boxed + 1;
  assert(*boxed == 42);
}

test func box_with_a_custom_allocator_implements_both_protocols() {
  let mut boxed = match Box::new_in(41, TestAllocator::new()) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the test allocation must succeed"),
  };
  *boxed = *boxed + 1;
  assert(*boxed == 42);
}

test func checked_references_implement_deref() {
  let mut value = 41;
  let shared: *i32 = &value;
  let shared_again: *i32 = shared.deref();
  assert(*(shared_again) == 41);

  let mut exclusive: *mut i32 = &mut value;
  let exclusive_again: *mut i32 = exclusive.deref_mut();
  *exclusive_again = 42;
  assert(*(exclusive_again) == 42);
}

test func unsized_references_implement_deref() {
  let text: *str = "seal";
  let text_again: *str = text.deref();
  assert(text_again.len() == 4);

  let values: [i32; 2] = [1, 2];
  let slice: *[i32] = &values[..];
  let slice_again: *[i32] = slice.deref();
  assert(slice_again.len() == 2);
}

test func a_pointer_view_can_be_released() {
  let mut value = 1;
  let mut pointer: *mut i32 = &mut value;
  let view: *mut i32 = pointer.deref_mut();
  *view = 42;
  assert(value == 42);
}

test func box_deref_reads_a_field() {
  let boxed = match Box::new(Point { x: 40, y: 2 }) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  assert(boxed.x + boxed.y == 42);
}

test func box_deref_mut_writes_a_field() {
  let mut boxed = match Box::new(Point { x: 40, y: 2 }) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  boxed.x += 2;
  assert(boxed.x == 42);
}

test func a_reference_deref_reads_a_field() {
  let point = Point { x: 40, y: 2 };
  let reference: *Point = &point;
  assert(reference.x + reference.y == 42);
}

test func a_mutable_reference_deref_writes_a_field() {
  let mut point = Point { x: 40, y: 2 };
  let pointer: *mut Point = &mut point;
  pointer.x += 2;
  assert(point.x == 42);
}

test func box_deref_reads_a_tuple_field() {
  let boxed = match Box::new((40, 2)) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  assert(boxed.0 + boxed.1 == 42);
}

test func a_mutable_reference_deref_writes_a_tuple_field() {
  let mut pair = (40, 2);
  let pointer: *mut (i32, i32) = &mut pair;
  pointer.0 += 2;
  assert(pair.0 == 42);
}

func read_pointer(value: *i32) -> i32 { *value }

func write_pointer(value: *mut i32) { *value = 42; }

trait Measured { func measure(self: *Self) -> i32; }

struct Measure { value: i32 }

impl Measured for Measure {
  func measure(self: *Self) -> i32 { (*self).value }
}

func read_measured(value: *dyn Measured) -> i32 { value.measure() }

trait Doubled { func measure(self: *Self) -> i32; }

impl Doubled for Measure {
  func measure(self: *Self) -> i32 { (*self).value * 2 }
}

test func a_ufcs_call_selects_the_written_trait() {
  let measure = Measure { value: 21 };
  assert(<Measure as Measured>::measure(&measure) == 21);
  assert(<Measure as Doubled>::measure(&measure) == 42);
}

test func a_box_reference_coerces_to_the_value_pointer() {
  let boxed = match Box::new(41) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  let reference: *Box<i32> = &boxed;
  assert(read_pointer(reference) == 41);
}

test func a_mutable_box_reference_coerces_to_the_mutable_value_pointer() {
  let mut boxed = match Box::new(41) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  let reference: *mut Box<i32> = &mut boxed;
  write_pointer(reference);
  assert(*boxed == 42);
}

test func nested_boxes_coerce_through_every_deref_step() {
  let inner = match Box::new(42) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  let outer = match Box::new(inner) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  let reference: *Box<Box<i32>> = &outer;
  assert(read_pointer(reference) == 42);
}

test func a_box_reference_coerces_to_a_trait_object() {
  let boxed = match Box::new(Measure { value: 42 }) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation must succeed"),
  };
  let reference: *Box<Measure> = &boxed;
  assert(read_measured(reference) == 42);
}
