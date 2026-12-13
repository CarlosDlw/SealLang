// Coverage for `std::vec::Vec`: constructors, growth, mutation, views,
// iterators, drops, zero-sized elements, custom allocators, and failures.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::alloc::TestAllocator;
use std::hash::BuildHasher;
use std::hash::DefaultBuildHasher;
use std::hash::Hash;
use std::vec::TryReserveError;

static mut ALLOCATIONS: usize = 0;
static mut DEALLOCATIONS: usize = 0;
static mut ALLOCATOR_DROPS: usize = 0;
static mut ELEMENT_DROPS: usize = 0;

struct CountingAllocator {
  tag: usize,
}

impl Allocator for CountingAllocator {
  unsafe func allocate(
    self: *mut CountingAllocator,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    let _ = self;
    match unsafe { alloc(layout) } {
      Result::Ok(pointer) => {
        unsafe { ALLOCATIONS += 1; }
        Result::Ok(pointer)
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  unsafe func deallocate(
    self: *mut CountingAllocator,
    pointer: *raw mut u8,
    layout: Layout,
  ) {
    let _ = self;
    unsafe {
      dealloc(pointer, layout);
      DEALLOCATIONS += 1;
    }
  }
}

impl Drop for CountingAllocator {
  func drop(self: *mut CountingAllocator) {
    let _ = self;
    unsafe { ALLOCATOR_DROPS += 1; }
  }
}

struct Payload {
  value: i32,
}

impl Drop for Payload {
  func drop(self: *mut Payload) {
    let _ = self;
    unsafe { ELEMENT_DROPS += 1; }
  }
}

struct ZeroDrop {}

impl Drop for ZeroDrop {
  func drop(self: *mut ZeroDrop) {
    let _ = self;
    unsafe { ELEMENT_DROPS += 1; }
  }
}

func reset_counters() {
  unsafe {
    ALLOCATIONS = 0;
    DEALLOCATIONS = 0;
    ALLOCATOR_DROPS = 0;
    ELEMENT_DROPS = 0;
  }
}

func new_payload(value: i32) -> Payload {
  Payload { value: value }
}

func expect_vec<T>(result: Result<Vec<T>, TryReserveError>) -> Vec<T> {
  match result {
    Result::Ok(values) => values,
    Result::Err(_) => panic("expected a successful vector operation"),
  }
}

func assert_int_values<A: Allocator>(values: *Vec<i32, A>, expected: *[i32]) {
  assert_eq(values.len(), expected.len());
  let mut index = 0usize;
  while index < expected.len() {
    assert_eq(values[index], expected[index]);
    index += 1;
  }
}

func sum_slice(values: *[i32]) -> i32 {
  let mut total = 0i32;
  let mut index = 0usize;
  while index < values.len() {
    total += values[index];
    index += 1;
  }
  total
}

test func vec_new_is_empty_and_push_grows() {
  let mut values = Vec::<i32>::new();
  assert(values.is_empty());
  assert_eq(values.len(), 0);
  assert_eq(values.capacity(), 0);

  values.push(10);
  values.push(20);
  values.push(30);
  assert_eq(values.len(), 3);
  assert(values.capacity() >= 3);
  assert_int_values(&values, &[10, 20, 30][..]);
  assert_eq(values.pop().unwrap(), 30);
  assert_eq(values.pop().unwrap(), 20);
  assert_eq(values.pop().unwrap(), 10);
  assert(values.pop().is_none());
}

test func vec_default_uses_the_global_allocator() {
  let mut values = Vec::<i32>::default();
  assert(values.is_empty());
  values.push(7);
  assert_eq(values[0], 7);
}

test func vec_insert_remove_and_swap_operations_preserve_order() {
  let mut values = expect_vec(Vec::<i32>::from_slice(&[1, 2, 3][..]));
  values.insert(1, 9);
  assert_int_values(&values, &[1, 9, 2, 3][..]);
  assert_eq(values.remove(1), 9);
  assert_int_values(&values, &[1, 2, 3][..]);

  assert_eq(values.swap_remove(0), 1);
  assert_int_values(&values, &[3, 2][..]);
  values.swap(0, 1);
  assert_int_values(&values, &[2, 3][..]);
}

test func vec_truncate_and_clear_drop_each_element_once() {
  reset_counters();
  let mut values = Vec::<Payload>::new();
  values.push(new_payload(1));
  values.push(new_payload(2));
  values.push(new_payload(3));

  values.truncate(1);
  unsafe { assert_eq(ELEMENT_DROPS, 2); }
  values.clear();
  unsafe { assert_eq(ELEMENT_DROPS, 3); }
  drop(values);
  unsafe { assert_eq(ELEMENT_DROPS, 3); }
}

test func vec_from_slice_and_from_elem_copy_independently() {
  let source = [4, 5, 6];
  let values = expect_vec(Vec::<i32>::from_slice(&source[..]));
  assert_int_values(&values, &[4, 5, 6][..]);

  let copied = expect_vec(Vec::<u8>::from_elem(9, 4));
  assert_eq(copied.len(), 4);
  let mut index = 0usize;
  while index < copied.len() {
    assert_eq(copied[index], 9);
    index += 1;
  }
}

test func vec_resize_fill_reverse_and_rotate() {
  let mut values = expect_vec(Vec::<i32>::from_elem(0, 5));
  values.resize(7, 8);
  assert_int_values(&values, &[0, 0, 0, 0, 0, 8, 8][..]);
  values.resize(3, 8);
  assert_int_values(&values, &[0, 0, 0][..]);

  values.fill(4);
  assert_int_values(&values, &[4, 4, 4][..]);
  values.reverse();
  assert_int_values(&values, &[4, 4, 4][..]);

  let mut ordered = expect_vec(Vec::<i32>::from_slice(&[1, 2, 3, 4, 5][..]));
  ordered.rotate_left(2);
  assert_int_values(&ordered, &[3, 4, 5, 1, 2][..]);
  ordered.rotate_right(2);
  assert_int_values(&ordered, &[1, 2, 3, 4, 5][..]);
}

test func vec_iterators_visit_every_element() {
  let mut values = expect_vec(Vec::<i32>::from_slice(&[1, 2, 3, 4][..]));

  let mut total = 0i32;
  let mut iterator = values.iter();
  while iterator.has_next() {
    total += *iterator.next();
  }
  assert_eq(total, 10);

  let mut iterator = values.iter_mut();
  while iterator.has_next() {
    *iterator.next() += 1;
  }
  assert_int_values(&values, &[2, 3, 4, 5][..]);

  let mut shared_total = 0i32;
  for value in &values {
    shared_total += *value;
  }
  assert_eq(shared_total, 14);

  for value in &mut values {
    *value *= 2;
  }
  assert_int_values(&values, &[4, 6, 8, 10][..]);

  let owned = expect_vec(Vec::<i32>::from_slice(&[1, 2, 3][..]));
  let mut owned_total = 0i32;
  for value in owned {
    owned_total += value;
  }
  assert_eq(owned_total, 6);
}

test func vec_into_iter_drops_the_remaining_elements_once() {
  reset_counters();
  let mut values = Vec::<Payload>::new();
  values.push(new_payload(1));
  values.push(new_payload(2));
  values.push(new_payload(3));

  let mut iterator = values.into_iter();
  drop(iterator.next());
  drop(iterator);
  unsafe { assert_eq(ELEMENT_DROPS, 3); }
}

test func vec_fully_consumed_into_iter_does_not_drop_twice() {
  reset_counters();
  let mut values = Vec::<Payload>::new();
  values.push(new_payload(1));
  values.push(new_payload(2));

  let mut iterator = values.into_iter();
  drop(iterator.next());
  drop(iterator.next());
  drop(iterator);
  unsafe { assert_eq(ELEMENT_DROPS, 2); }
}

test func vec_append_and_retain_preserve_their_contracts() {
  let mut left = expect_vec(Vec::<i32>::from_slice(&[1, 2][..]));
  let mut right = expect_vec(Vec::<i32>::from_slice(&[3, 4][..]));
  left.append(&mut right);
  assert_int_values(&left, &[1, 2, 3, 4][..]);
  assert(right.is_empty());

  reset_counters();
  let mut payloads = Vec::<Payload>::new();
  payloads.push(new_payload(1));
  payloads.push(new_payload(2));
  payloads.push(new_payload(3));
  payloads.push(new_payload(4));
  payloads.retain(|item: *mut Payload| (*item).value % 2 == 0);
  assert_eq(payloads.len(), 2);
  assert_eq(payloads[0].value, 2);
  assert_eq(payloads[1].value, 4);
  unsafe { assert_eq(ELEMENT_DROPS, 2); }
  drop(payloads);
  unsafe { assert_eq(ELEMENT_DROPS, 4); }
}

test func vec_index_deref_and_split_views_work() {
  let mut values = expect_vec(Vec::<i32>::from_slice(&[3, 4, 5][..]));
  assert_eq(values[0], 3);
  values[1] = 8;
  assert_eq(values[1], 8);
  assert_eq(sum_slice(&values), 16);

  let parts = values.split_at(2);
  let left = parts.0;
  let right = parts.1;
  assert_eq(left.len(), 2);
  assert_eq(right.len(), 1);
  assert_eq(left[1], 8);
  assert_eq(right[0], 5);
}

test func vec_split_off_keeps_the_tail_from_the_split_index() {
  let mut values = Vec::<i32>::new();
  values.push(10);
  values.push(20);
  values.push(30);
  values.push(40);

  let tail = values.split_off(2);
  assert_eq(values.len(), 2);
  assert_eq(values[0], 10);
  assert_eq(values[1], 20);
  assert_eq(tail.len(), 2);
  assert_eq(tail[0], 30);
  assert_eq(tail[1], 40);
}

test func vec_spare_capacity_and_raw_parts_round_trip() {
  let mut values = Vec::<u8>::with_capacity(2);
  let mut spare = values.spare_capacity_mut();
  assert_eq(spare.len(), 2);
  spare[0].write(7);
  spare[1].write(8);
  unsafe { values.set_len(2); }
  assert_eq(values[0], 7);
  assert_eq(values[1], 8);

  let parts = values.into_raw_parts();
  let pointer = parts.0;
  let length = parts.1;
  let capacity = parts.2;
  let rebuilt = unsafe { Vec::<u8>::from_raw_parts(pointer, length, capacity) };
  assert_eq(rebuilt.len(), 2);
  assert_eq(rebuilt[0], 7);
  assert_eq(rebuilt[1], 8);
  drop(rebuilt);
}

test func vec_reserve_and_shrink_preserve_elements() {
  let mut values = expect_vec(Vec::<i32>::from_slice(&[1, 2, 3][..]));
  values.reserve(8);
  assert(values.capacity() >= 11);
  values.shrink_to_fit();
  assert_eq(values.capacity(), 3);
  assert_int_values(&values, &[1, 2, 3][..]);

  values.shrink_to(2);
  assert_eq(values.capacity(), 3);
  values.push(4);
  assert_int_values(&values, &[1, 2, 3, 4][..]);
}

test func vec_zero_sized_elements_never_allocate() {
  reset_counters();
  let mut values = Vec::<ZeroDrop>::new();
  assert_eq(values.capacity(), 18446744073709551615usize);
  values.push(ZeroDrop {});
  values.push(ZeroDrop {});
  values.push(ZeroDrop {});
  assert_eq(values.len(), 3);
  unsafe {
    assert_eq(ALLOCATIONS, 0);
    assert_eq(ELEMENT_DROPS, 0);
  }
  drop(values);
  unsafe { assert_eq(ELEMENT_DROPS, 3); }
}

test func vec_custom_allocator_receives_every_block_and_is_dropped_once() {
  reset_counters();
  let mut values = Vec::<i32, CountingAllocator>::new_in(CountingAllocator { tag: 1 });
  values.push(1);
  values.push(2);
  values.push(3);
  assert_int_values(&values, &[1, 2, 3][..]);
  unsafe { assert(ALLOCATIONS >= 1); }

  drop(values);
  unsafe {
    assert_eq(ALLOCATIONS, 1);
    assert_eq(DEALLOCATIONS, 1);
    assert_eq(ALLOCATOR_DROPS, 1);
  }
}

test func vec_failed_reservations_leave_the_vector_unchanged() {
  let mut values = expect_vec(Vec::<i32>::from_slice(&[1, 2, 3][..]));
  let capacity = values.capacity();

  match values.try_reserve(18446744073709551615usize) {
    Result::Ok(_) => panic("the reservation must overflow"),
    Result::Err(_) => {}
  }
  assert_eq(values.capacity(), capacity);
  assert_int_values(&values, &[1, 2, 3][..]);

  match Vec::<u64>::try_with_capacity(18446744073709551615usize) {
    Result::Ok(_) => panic("the layout must overflow"),
    Result::Err(_) => {}
  }
}

test func vec_failed_custom_operations_preserve_elements() {
  let mut values = Vec::<i32, TestAllocator>::new_in(TestAllocator::failing_after(0));
  match values.try_push(1) {
    Result::Ok(_) => panic("the push must fail"),
    Result::Err(_) => {}
  }
  assert_eq(values.len(), 0);
  assert_eq(values.capacity(), 0);

  match values.try_insert(0, 2) {
    Result::Ok(_) => panic("the insert must fail"),
    Result::Err(_) => {}
  }
  assert_eq(values.len(), 0);

  let mut right = Vec::<i32, TestAllocator>::new_in(TestAllocator::new());
  right.push(9);
  match values.try_append(&mut right) {
    Result::Ok(_) => panic("the append must fail"),
    Result::Err(_) => {}
  }
  assert_eq(values.len(), 0);
  assert_eq(right.len(), 1);
  assert_eq(right[0], 9);
}

test func vec_failed_shrink_keeps_the_original_block() {
  let mut values = Vec::<i32, TestAllocator>::new_in(TestAllocator::failing_after(1));
  values.push(1);
  let capacity = values.capacity();
  assert(capacity > 1);

  match values.try_shrink_to(1) {
    Result::Ok(_) => panic("the shrink allocation must fail"),
    Result::Err(_) => {}
  }
  assert_eq(values.capacity(), capacity);
  assert_eq(values[0], 1);
}

// `PartialEq`, `Eq`, and `Hash` read the elements, so two vectors with the same
// elements compare equal and hash the same.

func digest<T: Hash>(value: *T) -> u64 {
  let factory = DefaultBuildHasher::default();
  let mut hasher = factory.build_hasher();
  value.hash(&mut hasher);
  hasher.finish()
}

func numbers(values: *[i32]) -> Vec<i32> {
  Vec::<i32>::from_slice(values).unwrap()
}

test func vectors_compare_element_by_element() {
  let first = [1, 2, 3];
  let shorter_items = [1, 2];
  let different_items = [1, 2, 4];
  let left = numbers(&first);
  let right = numbers(&first);
  let shorter = numbers(&shorter_items);
  let different = numbers(&different_items);
  assert(left == right);
  assert(!(left == shorter));
  assert(!(left == different));
  assert(left != different);
  assert(!(left != right));
}

test func equal_vectors_hash_the_same() {
  let same = [4, 5];
  let other = [4, 6];
  let left = numbers(&same);
  let right = numbers(&same);
  assert_eq(digest(&left), digest(&right));
  let different = numbers(&other);
  assert(digest(&left) != digest(&different));
}

test func a_vector_hashes_like_the_view_of_its_elements() {
  let items = [1u8, 2u8];
  let values = Vec::<u8>::from_slice(&items).unwrap();
  let view = values.as_slice();
  assert_eq(digest(&values), digest(&view));
}

test func vectors_of_owned_text_compare_and_hash_by_their_elements() {
  let mut left = Vec::<String>::new();
  left.push(String::from_str("a").unwrap());
  left.push(String::from_str("b").unwrap());
  let mut right = Vec::<String>::new();
  right.push(String::from_str("a").unwrap());
  right.push(String::from_str("b").unwrap());
  assert(left == right);
  assert_eq(digest(&left), digest(&right));
}
