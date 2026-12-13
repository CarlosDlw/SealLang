// The hash set: storage, lookup, replacement, removal, retention, growth,
// iteration, the four set operations, and allocator accounting.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use core::clone::Clone;
use std::cmp::Eq;
use std::cmp::PartialEq;
use std::hash::DefaultBuildHasher;
use std::hash::Hash;
use std::hash::Hasher;
use std::hashset::HashSet;

static mut ALLOCATIONS: usize = 0;
static mut DEALLOCATIONS: usize = 0;
static mut ELEMENT_DROPS: usize = 0;

struct CountingAllocator {
  tag: usize,
}

impl Clone for CountingAllocator {
  func clone(self: *CountingAllocator) -> CountingAllocator {
    CountingAllocator { tag: (*self).tag }
  }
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

struct Payload {
  value: i32,
}

impl PartialEq for Payload {
  func eq(self: *Payload, other: *Payload) -> bool {
    (*self).value == (*other).value
  }
}

impl Eq for Payload {}

impl Hash for Payload {
  func hash<H: Hasher>(self: *Payload, state: *mut H) {
    (*self).value.hash(state);
  }
}

impl Drop for Payload {
  func drop(self: *mut Payload) {
    let _ = self;
    unsafe { ELEMENT_DROPS += 1; }
  }
}

func reset_counters() {
  unsafe {
    ALLOCATIONS = 0;
    DEALLOCATIONS = 0;
    ELEMENT_DROPS = 0;
  }
}

func live_blocks() -> usize {
  unsafe { ALLOCATIONS - DEALLOCATIONS }
}

func new_payload(value: i32) -> Payload {
  Payload { value: value }
}

func filled_retain() {
  let mut set = HashSet::<Payload>::new();
  set.insert(new_payload(1));
  set.insert(new_payload(2));
  set.insert(new_payload(3));
  set.retain(|value: *Payload| (*value).value < 3);
  assert_eq(set.len(), 2);
  assert_eq(unsafe { ELEMENT_DROPS }, 1);
}

func counted_retain() {
  reset_counters();
  let mut set = HashSet::<i32, DefaultBuildHasher, CountingAllocator>::with_hasher_in(
    DefaultBuildHasher {},
    CountingAllocator { tag: 1 },
  );
  let mut index = 0i32;
  while index < 40 {
    set.insert(index);
    index += 1;
  }
  // Removing every element first grows the free list to its final capacity, so
  // the removal pass inside `retain` allocates nothing and the only block the
  // call takes from the allocator is its own temporary list.
  while index > 0 {
    index -= 1;
    set.remove(&index);
  }
  let mut again = 0i32;
  while again < 40 {
    set.insert(again);
    again += 1;
  }

  let live_before = live_blocks();
  let allocations_before = unsafe { ALLOCATIONS };
  set.retain(|value: *i32| *value < 4);
  assert_eq(set.len(), 4);
  // The temporary list used the set's allocator and was released before the
  // call returned, so the live blocks are the ones the table already owned.
  assert(unsafe { ALLOCATIONS } > allocations_before);
  assert_eq(live_blocks(), live_before);
  let kept = 3i32;
  let rejected = 4i32;
  assert(set.contains(&kept));
  assert(!set.contains(&rejected));
}

func insert_equal_payloads() {
  reset_counters();
  let mut set = HashSet::<Payload>::new();
  set.insert(new_payload(7));
  set.insert(new_payload(7));
  assert_eq(set.len(), 1);
  // The argument of the second insertion is the one that is dropped.
  assert_eq(unsafe { ELEMENT_DROPS }, 1);
}

func move_payloads() {
  reset_counters();
  let mut set = HashSet::<Payload>::new();
  set.insert(new_payload(1));
  set.insert(new_payload(2));
  let mut total = 0i32;
  let mut iter = set.into_iter();
  while iter.has_next() {
    let payload = iter.next();
    total += payload.value;
  }
  assert_eq(total, 3);
  // Every element was moved out and dropped as the iterator reached it.
  assert_eq(unsafe { ELEMENT_DROPS }, 2);
}

test func a_set_stores_each_element_once() {
  let ada = "ada";
  let grace = "grace";
  let mut names = HashSet::<*str>::new();
  assert(names.is_empty());
  assert_eq(names.len(), 0);
  assert(names.insert(ada));
  assert_eq(names.len(), 1);
  assert(names.contains(&ada));
  assert(!names.contains(&grace));
  assert(!names.insert(ada));
  assert_eq(names.len(), 1);
}

test func get_returns_the_stored_element() {
  let ada = "ada";
  let grace = "grace";
  let mut names = HashSet::<*str>::new();
  names.insert(ada);
  match names.get(&ada) {
    Option::Some(found) => assert(*found == ada),
    Option::None => panic("the stored element must be found"),
  }
  assert(names.get(&grace).is_none());
}

test func insert_keeps_the_stored_element() {
  insert_equal_payloads();
}

test func replace_returns_the_stored_element() {
  reset_counters();
  let mut set = HashSet::<Payload>::new();
  let absent = set.replace(new_payload(1));
  assert(absent.is_none());
  assert_eq(set.len(), 1);
  match set.replace(new_payload(1)) {
    Option::Some(stored) => {
      assert_eq(stored.value, 1);
      assert_eq(unsafe { ELEMENT_DROPS }, 0);
    }
    Option::None => panic("the second replace must return the stored element"),
  }
  assert_eq(set.len(), 1);
}

test func remove_and_take_report_the_removed_element() {
  let first = "first";
  let second = "second";
  let mut set = HashSet::<*str>::new();
  set.insert(first);
  set.insert(second);
  assert(set.remove(&first));
  assert(!set.remove(&first));
  assert_eq(set.len(), 1);
  match set.take(&second) {
    Option::Some(stored) => assert(stored == second),
    Option::None => panic("take must return the stored element"),
  }
  assert(set.is_empty());
  assert(set.take(&first).is_none());
}

test func growth_keeps_every_element() {
  let mut set = HashSet::<i32>::new();
  let mut index = 0i32;
  while index < 200 {
    assert(set.insert(index));
    index += 1;
  }
  assert_eq(set.len(), 200);
  let mut value = 0i32;
  while value < 200 {
    assert(set.contains(&value));
    value += 1;
  }
  let absent = 200i32;
  assert(!set.contains(&absent));
}

test func clear_removes_every_element_and_keeps_the_allocation() {
  let mut set = HashSet::<i32>::with_capacity(32);
  assert(set.capacity() >= 32);
  set.insert(1);
  set.insert(2);
  set.clear();
  assert(set.is_empty());
  assert(set.capacity() >= 32);
  let first = 1i32;
  assert(!set.contains(&first));
  assert(set.insert(3));
  let third = 3i32;
  assert(set.contains(&third));
}

test func retains_only_the_accepted_elements() {
  let mut set = HashSet::<i32>::new();
  let mut index = 0i32;
  while index < 30 {
    set.insert(index);
    index += 1;
  }
  set.retain(|value: *i32| *value % 3 == 0);
  assert_eq(set.len(), 10);
  let zero = 0i32;
  let twenty_seven = 27i32;
  let one = 1i32;
  assert(set.contains(&zero));
  assert(set.contains(&twenty_seven));
  assert(!set.contains(&one));
  set.retain(|value: *i32| {
    let _ = value;
    false
  });
  assert(set.is_empty());
}

test func retain_drops_rejected_elements_and_the_set_drops_the_rest() {
  reset_counters();
  filled_retain();
  // The two kept elements drop when the set leaves `filled_retain`.
  assert_eq(unsafe { ELEMENT_DROPS }, 3);
}

test func retain_releases_its_temporary_block() {
  counted_retain();
}

test func iteration_visits_every_element_once() {
  let mut set = HashSet::<i32>::new();
  let mut index = 0i32;
  while index < 20 {
    set.insert(index);
    index += 1;
  }
  let mut total = 0i32;
  let mut iter = set.iter();
  while iter.has_next() {
    total += *iter.next();
  }
  assert_eq(total, 190);
}

test func an_owning_iteration_moves_every_element() {
  move_payloads();
}

test func a_default_set_is_empty() {
  let set = HashSet::<i32>::default();
  assert(set.is_empty());
  assert_eq(set.len(), 0);
  let one = 1i32;
  assert(!set.contains(&one));
}

test func a_clone_is_independent() {
  let mut set = HashSet::<i32>::new();
  set.insert(1);
  set.insert(2);
  let copy = set.clone();
  assert(set.insert(3));
  assert_eq(set.len(), 3);
  assert_eq(copy.len(), 2);
  let third = 3i32;
  let first = 1i32;
  assert(!copy.contains(&third));
  assert(copy.contains(&first));
}

test func relationships_compare_membership() {
  let mut small = HashSet::<i32>::new();
  small.insert(1);
  small.insert(2);
  let mut large = HashSet::<i32>::new();
  large.insert(1);
  large.insert(2);
  large.insert(3);

  assert(small.is_subset(&large));
  assert(!large.is_subset(&small));
  assert(large.is_superset(&small));
  assert(!small.is_superset(&large));
  assert(!small.is_disjoint(&large));

  let mut separate = HashSet::<i32>::new();
  separate.insert(9);
  assert(separate.is_disjoint(&small));
  assert(!small.is_disjoint(&small));

  let empty = HashSet::<i32>::new();
  assert(empty.is_subset(&small));
  assert(small.is_superset(&empty));
  assert(empty.is_disjoint(&small));
}

test func union_and_intersection_visit_the_expected_elements() {
  let mut left = HashSet::<i32>::new();
  left.insert(1);
  left.insert(2);
  let mut right = HashSet::<i32>::new();
  right.insert(2);
  right.insert(3);

  let mut union = left.union(&right);
  let mut count = 0i32;
  let mut total = 0i32;
  while union.has_next() {
    total += *union.next();
    count += 1;
  }
  assert_eq(count, 3);
  assert_eq(total, 6);
  assert(!union.has_next());

  let mut intersection = left.intersection(&right);
  assert(intersection.has_next());
  assert_eq(*intersection.next(), 2);
  assert(!intersection.has_next());

  let empty = HashSet::<i32>::new();
  let mut none = left.intersection(&empty);
  assert(!none.has_next());
}

test func difference_and_symmetric_difference_visit_the_expected_elements() {
  let mut left = HashSet::<i32>::new();
  left.insert(1);
  left.insert(2);
  let mut right = HashSet::<i32>::new();
  right.insert(2);
  right.insert(3);

  let mut difference = left.difference(&right);
  assert(difference.has_next());
  assert_eq(*difference.next(), 1);
  assert(!difference.has_next());

  let mut symmetric = left.symmetric_difference(&right);
  let mut total = 0i32;
  let mut count = 0i32;
  while symmetric.has_next() {
    total += *symmetric.next();
    count += 1;
  }
  assert_eq(count, 2);
  assert_eq(total, 4);
  assert(!symmetric.has_next());

  let mut equal = left.symmetric_difference(&left);
  assert(!equal.has_next());
}

test func a_set_of_owned_elements_finds_and_removes_them() {
  reset_counters();
  let mut set = HashSet::<Payload>::new();
  assert(set.insert(new_payload(1)));
  assert(set.insert(new_payload(2)));
  assert_eq(set.len(), 2);
  let lookup = new_payload(1);
  match set.get(&lookup) {
    Option::Some(found) => assert_eq((*found).value, 1),
    Option::None => panic("the stored element must be found"),
  }
  assert(set.remove(&lookup));
  assert_eq(set.len(), 1);
  let kept = new_payload(2);
  assert(set.contains(&kept));
}

// An owned string is a key like any other: `Eq` and `Hash` read the text, so a
// probe built at the call site finds the element the set stored.

test func a_set_of_owned_strings_finds_and_removes_them() {
  let mut set = HashSet::<String>::new();
  let key = String::from_str("seal").unwrap();
  assert(set.insert(String::from_str("seal").unwrap()));
  assert(!set.insert(String::from_str("seal").unwrap()));
  assert_eq(set.len(), 1);
  assert(set.contains(&key));
  match set.get(&key) {
    Option::Some(found) => assert(found.as_str() == "seal"),
    Option::None => panic("the stored text must be found"),
  }
  assert(set.remove(&key));
  assert(set.is_empty());
}

func filled_string_set() {
  let mut set = HashSet::<
    String<CountingAllocator>,
    DefaultBuildHasher,
    CountingAllocator,
  >::with_hasher_in(DefaultBuildHasher {}, CountingAllocator { tag: 1 });
  let mut index = 0i32;
  while index < 8 {
    let text = String::<CountingAllocator>::from_str_in(
      "seal",
      CountingAllocator { tag: 1 },
    ).unwrap();
    set.insert(text);
    index += 1;
  }
  assert_eq(set.len(), 1);
}

test func a_set_of_owned_strings_drops_every_block_it_owns() {
  reset_counters();
  filled_string_set();
  // Every duplicate key is dropped by `insert`, and the set drops the surviving
  // key and its own blocks when it goes out of scope.
  assert_eq(live_blocks(), 0);
  assert_eq(unsafe { ELEMENT_DROPS }, 0);
}
