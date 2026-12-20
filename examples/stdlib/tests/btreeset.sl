// The ordered set: storage, lookup, replacement, removal, rebalancing,
// retention, split and append, iteration, algebra, clone, drop accounting,
// and allocator accounting.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::btreeset::BTreeSet;
use core::clone::Clone;
use core::cmp::Ordering;
use std::cmp::Eq;
use std::cmp::Ord;
use std::cmp::PartialEq;
use std::cmp::PartialOrd;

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

impl PartialOrd for Payload {
  func partial_cmp(self: *Payload, other: *Payload) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for Payload {
  func cmp(self: *Payload, other: *Payload) -> Ordering {
    if (*self).value < (*other).value {
      Ordering::Less
    } else if (*self).value > (*other).value {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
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

func filled_set() -> BTreeSet<i32> {
  let mut set = BTreeSet::<i32>::new();
  let mut index = 0i32;
  while index < 40 {
    let _ = set.insert(index);
    index += 1;
  }
  set
}

func collect(set: *BTreeSet<i32>) -> Vec<i32> {
  let mut values = Vec::<i32>::new();
  let mut iter = set.iter();
  while iter.has_next() {
    values.push(*iter.next());
  }
  values
}

func collect_union(left: *BTreeSet<i32>, right: *BTreeSet<i32>) -> Vec<i32> {
  let mut values = Vec::<i32>::new();
  let mut iter = left.union(right);
  while iter.has_next() {
    values.push(*iter.next());
  }
  values
}

func collect_intersection(left: *BTreeSet<i32>, right: *BTreeSet<i32>) -> Vec<i32> {
  let mut values = Vec::<i32>::new();
  let mut iter = left.intersection(right);
  while iter.has_next() {
    values.push(*iter.next());
  }
  values
}

func collect_difference(left: *BTreeSet<i32>, right: *BTreeSet<i32>) -> Vec<i32> {
  let mut values = Vec::<i32>::new();
  let mut iter = left.difference(right);
  while iter.has_next() {
    values.push(*iter.next());
  }
  values
}

func collect_symmetric(left: *BTreeSet<i32>, right: *BTreeSet<i32>) -> Vec<i32> {
  let mut values = Vec::<i32>::new();
  let mut iter = left.symmetric_difference(right);
  while iter.has_next() {
    values.push(*iter.next());
  }
  values
}

func fill_payload_set() {
  reset_counters();
  let mut set = BTreeSet::<Payload>::new();
  let _ = set.insert(new_payload(1));
  let _ = set.insert(new_payload(2));
  let _ = set.insert(new_payload(3));
  let lookup = new_payload(1);
  assert(set.remove(&lookup));
  set.retain(|value: *Payload| (*value).value < 3);
  // The removed element and the rejected element drop during the calls; the
  // kept element and the lookup element drop when they leave the scope.
}

func move_payload_set() {
  reset_counters();
  let mut set = BTreeSet::<Payload>::new();
  let _ = set.insert(new_payload(1));
  let _ = set.insert(new_payload(2));
  let mut total = 0i32;
  let mut iter = set.into_iter();
  while iter.has_next() {
    let element = iter.next();
    total += element.value;
  }
  assert_eq(total, 3);
  assert_eq(unsafe { ELEMENT_DROPS }, 2);
}

func counted_set_scope() {
  reset_counters();
  let mut set = BTreeSet::<i32, CountingAllocator>::with_capacity_in(
    64,
    CountingAllocator { tag: 1 },
  );
  let mut index = 0i32;
  while index < 300 {
    let _ = set.insert(index);
    index += 1;
  }
  assert_eq(set.len(), 300);
  index = 0i32;
  while index < 150 {
    let _ = set.pop_first();
    let _ = set.pop_last();
    index += 1;
  }
  assert(set.is_empty());
  index = 0i32;
  while index < 50 {
    let _ = set.insert(index);
    index += 1;
  }
  set.retain(|value: *i32| *value % 2 == 0);
  assert_eq(set.len(), 25);
}

test func a_set_stores_each_element_once_in_order() {
  let ada = "ada";
  let grace = "grace";
  let missing = "missing";
  let mut names = BTreeSet::<*str>::new();
  assert(names.is_empty());
  assert(names.insert(grace));
  assert(names.insert(ada));
  assert(!names.insert(ada));
  assert_eq(names.len(), 2);
  assert(names.contains(&ada));
  assert(!names.contains(&missing));
  assert_eq(*names.first().unwrap(), "ada");
  assert_eq(*names.last().unwrap(), "grace");
}

test func get_returns_the_stored_element() {
  let mut set = BTreeSet::<String>::new();
  let ada = String::from_str("ada").unwrap();
  set.insert(String::from_str("ada").unwrap());
  match set.get(&ada) {
    Option::Some(found) => assert(found.as_str() == "ada"),
    Option::None => panic("the stored element must be found"),
  }
  let absent = String::from_str("grace").unwrap();
  assert(set.get(&absent).is_none());
}

test func replace_remove_and_take_report_the_stored_element() {
  reset_counters();
  let mut set = BTreeSet::<Payload>::new();
  assert(set.replace(new_payload(1)).is_none());
  assert_eq(set.len(), 1);
  match set.replace(new_payload(1)) {
    Option::Some(stored) => {
      assert_eq(stored.value, 1);
      assert_eq(unsafe { ELEMENT_DROPS }, 0);
    }
    Option::None => panic("replace must return the stored element"),
  }
  let absent = new_payload(9);
  assert(!set.remove(&absent));
  let lookup = new_payload(1);
  match set.take(&lookup) {
    Option::Some(stored) => assert_eq(stored.value, 1),
    Option::None => panic("take must return the stored element"),
  }
  assert(set.is_empty());
  assert(set.take(&lookup).is_none());
}

test func iteration_is_ascending_and_cursors_copy() {
  let mut set = BTreeSet::<i32>::new();
  set.insert(30);
  set.insert(10);
  set.insert(20);
  let mut iter = set.iter();
  assert_eq(*iter.peek().unwrap(), 10);
  let mut probe = iter.clone();
  assert_eq(*probe.next(), 10);
  assert_eq(*iter.peek().unwrap(), 10);
  let mut looked: Vec<i32> = Vec::<i32>::new();
  while iter.has_next() {
    looked.push(*iter.next());
  }
  assert_eq(looked.len(), 3);
  assert_eq(looked[0], 10);
  assert_eq(looked[1], 20);
  assert_eq(looked[2], 30);
  assert(iter.peek().is_none());
}

test func removing_elements_in_many_orders_keeps_the_tree_balanced() {
  let mut set = filled_set();
  let mut index = 0i32;
  while index < 40 {
    if index % 2 == 0 {
      assert(set.remove(&index));
    }
    index += 1;
  }
  assert_eq(set.len(), 20);
  index = 39i32;
  while index >= 0 {
    if index % 2 == 1 {
      assert(set.remove(&index));
    }
    index -= 1;
  }
  assert(set.is_empty());
  assert(set.first().is_none());

  index = 0i32;
  while index < 100 {
    let value = (index * 37) % 101;
    let _ = set.insert(value);
    index += 1;
  }
  assert_eq(set.len(), 100);
  let mut previous = -1i32;
  let mut iter = set.iter();
  while iter.has_next() {
    let value = *iter.next();
    assert(value > previous);
    previous = value;
  }
  assert_eq(previous, 100);
}

test func popping_first_and_last_extracts_the_extremes() {
  let mut set = BTreeSet::<i32>::new();
  set.insert(2);
  set.insert(1);
  set.insert(3);
  assert_eq(set.pop_first().unwrap(), 1);
  assert_eq(set.pop_last().unwrap(), 3);
  assert_eq(set.len(), 1);
  assert_eq(set.pop_first().unwrap(), 2);
  assert(set.pop_first().is_none());
  assert(set.pop_last().is_none());
  set.insert(4);
  set.clear();
  assert(set.is_empty());
}

test func retain_keeps_the_accepted_elements() {
  let mut set = filled_set();
  set.retain(|value: *i32| *value % 3 == 0);
  assert_eq(set.len(), 14);
  let zero = 0i32;
  let thirty_nine = 39i32;
  let one = 1i32;
  assert(set.contains(&zero));
  assert(set.contains(&thirty_nine));
  assert(!set.contains(&one));
  set.retain(|value: *i32| {
    let _ = value;
    false
  });
  assert(set.is_empty());
}

test func relationships_and_set_operations_are_ordered() {
  let mut left = BTreeSet::<i32>::new();
  left.insert(3);
  left.insert(1);
  left.insert(2);
  let mut right = BTreeSet::<i32>::new();
  right.insert(4);
  right.insert(2);
  right.insert(3);
  let mut separate = BTreeSet::<i32>::new();
  separate.insert(9);

  assert(!left.is_disjoint(&right));
  assert(left.is_disjoint(&separate));
  assert(!left.is_subset(&right));
  assert(!right.is_superset(&left));
  assert(!right.is_subset(&left));
  let mut subset = BTreeSet::<i32>::new();
  subset.insert(2);
  subset.insert(3);
  assert(subset.is_subset(&right));
  assert(right.is_superset(&subset));
  let mut larger = left.clone();
  larger.insert(10);
  assert(!larger.is_subset(&left));
  assert(larger.is_superset(&left));
  let empty = BTreeSet::<i32>::new();
  assert(empty.is_subset(&left));
  assert(empty.is_disjoint(&left));
  assert(left.is_superset(&empty));

  let union = collect_union(&left, &right);
  assert_eq(union.len(), 4);
  assert_eq(union[0], 1);
  assert_eq(union[1], 2);
  assert_eq(union[2], 3);
  assert_eq(union[3], 4);
  let intersection = collect_intersection(&left, &right);
  assert_eq(intersection.len(), 2);
  assert_eq(intersection[0], 2);
  assert_eq(intersection[1], 3);
  let difference = collect_difference(&left, &right);
  assert_eq(difference.len(), 1);
  assert_eq(difference[0], 1);
  let symmetric = collect_symmetric(&left, &right);
  assert_eq(symmetric.len(), 2);
  assert_eq(symmetric[0], 1);
  assert_eq(symmetric[1], 4);
  assert(collect_difference(&right, &left).len() == 1);
  assert(collect_intersection(&left, &empty).is_empty());
  assert(collect_symmetric(&left, &left).is_empty());
  assert(collect_union(&empty, &empty).is_empty());
}

test func append_and_split_off_preserve_order_and_duplicates() {
  let mut left = BTreeSet::<i32>::new();
  left.insert(1);
  left.insert(2);
  let mut right = BTreeSet::<i32>::new();
  right.insert(2);
  right.insert(3);
  left.append(&mut right);
  assert(right.is_empty());
  let appended = collect(&left);
  assert_eq(appended.len(), 3);
  assert_eq(appended[0], 1);
  assert_eq(appended[1], 2);
  assert_eq(appended[2], 3);

  let two = 2i32;
  let mut tail = left.split_off(&two);
  let head = collect(&left);
  let rest = collect(&tail);
  assert_eq(head.len(), 1);
  assert_eq(head[0], 1);
  assert_eq(rest.len(), 2);
  assert_eq(rest[0], 2);
  assert_eq(rest[1], 3);
  let ten = 10i32;
  let empty = left.split_off(&ten);
  assert(empty.is_empty());
}

test func clone_default_and_clear_are_independent() {
  let mut set = BTreeSet::<i32>::with_capacity(8);
  set.insert(1);
  set.insert(2);
  let copy = set.clone();
  set.insert(3);
  assert_eq(set.len(), 3);
  assert_eq(copy.len(), 2);
  let three = 3i32;
  let one = 1i32;
  assert(!copy.contains(&three));
  assert(copy.contains(&one));

  let mut default = BTreeSet::<i32>::default();
  assert(default.is_empty());
  default.insert(7);
  default.clear();
  assert(default.is_empty());
  assert(default.first().is_none());
  assert(default.insert(7));
}

test func payloads_drop_exactly_once() {
  fill_payload_set();
  // Four values were created: the removed one, the rejected one, the kept one,
  // and the lookup probe.
  assert_eq(unsafe { ELEMENT_DROPS }, 4);
  move_payload_set();
  assert_eq(unsafe { ELEMENT_DROPS }, 2);
}

test func a_custom_allocator_releases_every_block() {
  reset_counters();
  counted_set_scope();
  assert_eq(live_blocks(), 0);
  assert(unsafe { ALLOCATIONS } > 0);
}
