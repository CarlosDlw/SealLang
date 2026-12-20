// The ordered map: storage, lookup, replacement, removal, rebalancing,
// retention, splitting, iteration, clone, drop accounting, and allocator
// accounting.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::btreemap::BTreeMap;
use core::clone::Clone;
use core::cmp::Ordering;
use std::cmp::Eq;
use std::cmp::Ord;
use std::cmp::PartialEq;
use std::cmp::PartialOrd;

static mut ALLOCATIONS: usize = 0;
static mut DEALLOCATIONS: usize = 0;
static mut VALUE_DROPS: usize = 0;
static mut KEY_DROPS: usize = 0;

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

struct Value {
  value: i32,
}

impl Drop for Value {
  func drop(self: *mut Value) {
    let _ = self;
    unsafe { VALUE_DROPS += 1; }
  }
}

struct Key {
  value: i32,
}

impl PartialEq for Key {
  func eq(self: *Key, other: *Key) -> bool {
    (*self).value == (*other).value
  }
}

impl Eq for Key {}

impl PartialOrd for Key {
  func partial_cmp(self: *Key, other: *Key) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for Key {
  func cmp(self: *Key, other: *Key) -> Ordering {
    if (*self).value < (*other).value {
      Ordering::Less
    } else if (*self).value > (*other).value {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl Drop for Key {
  func drop(self: *mut Key) {
    let _ = self;
    unsafe { KEY_DROPS += 1; }
  }
}

func reset_counters() {
  unsafe {
    ALLOCATIONS = 0;
    DEALLOCATIONS = 0;
    VALUE_DROPS = 0;
    KEY_DROPS = 0;
  }
}

func live_blocks() -> usize {
  unsafe { ALLOCATIONS - DEALLOCATIONS }
}

func new_key(value: i32) -> Key {
  Key { value: value }
}

func new_value(value: i32) -> Value {
  Value { value: value }
}

func collect_values(map: *BTreeMap<i32, i32>) -> Vec<i32> {
  let mut values = Vec::<i32>::new();
  let mut iter = map.iter();
  while iter.has_next() {
    let pair = iter.next();
    values.push(*pair.1);
  }
  values
}

func collect_keys(map: *BTreeMap<i32, i32>) -> Vec<i32> {
  let mut keys = Vec::<i32>::new();
  let mut iter = map.keys();
  while iter.has_next() {
    keys.push(*iter.next());
  }
  keys
}

func filled_map() -> BTreeMap<i32, i32> {
  let mut map = BTreeMap::<i32, i32>::new();
  let mut index = 0i32;
  while index < 40 {
    let _ = map.insert(index, index * 2);
    index += 1;
  }
  map
}

func drop_all_in_scope() {
  reset_counters();
  let mut map = BTreeMap::<Key, Value>::new();
  let _ = map.insert(new_key(1), new_value(10));
  let _ = map.insert(new_key(2), new_value(20));
  let _ = map.insert(new_key(3), new_value(30));
  // The replacement drops the incoming key once and hands the old value back.
  let old = map.insert(new_key(2), new_value(21));
  assert(old.is_some());
  // The removed pair drops both its key and value once.
  let lookup = new_key(1);
  let removed = map.remove_entry(&lookup);
  assert(removed.is_some());
  // The remaining key and value, the old value, the removed pair, and the
  // lookup key drop when they leave the scope.
}

func counted_map_scope() {
  reset_counters();
  let mut map = BTreeMap::<i32, i32, CountingAllocator>::with_capacity_in(
    64,
    CountingAllocator { tag: 1 },
  );
  let mut index = 0i32;
  while index < 300 {
    let _ = map.insert(index, index);
    index += 1;
  }
  assert_eq(map.len(), 300);
  index = 2i32;
  while index < 300 {
    let removed = map.remove_entry(&index);
    assert(removed.is_some());
    index += 3;
  }
  assert_eq(map.len(), 200);
  while map.len() > 0 {
    let _ = map.pop_first();
    if map.len() > 0 {
      let _ = map.pop_last();
    }
  }
  assert(map.is_empty());
}

test func a_map_stores_and_reads_pairs() {
  let ada = "ada";
  let grace = "grace";
  let mut ages = BTreeMap::<*str, u32>::new();
  assert(ages.is_empty());
  assert(ages.insert(ada, 36u32).is_none());
  assert_eq(ages.len(), 1);
  assert(ages.contains_key(&ada));
  assert(!ages.contains_key(&grace));
  assert_eq(*ages.get(&ada).unwrap(), 36u32);
  assert(ages.get(&grace).is_none());
}

test func insert_replaces_a_value_and_keeps_the_stored_key() {
  let key = String::from_str("ada").unwrap();
  let mut map = BTreeMap::<String, i32>::new();
  assert(map.insert(String::from_str("ada").unwrap(), 1).is_none());
  assert(map.insert(String::from_str("ada").unwrap(), 2).unwrap() == 1);
  assert_eq(map.len(), 1);
  assert_eq(*map.get(&key).unwrap(), 2);
  let other = String::from_str("grace").unwrap();
  assert(!map.contains_key(&other));
  assert_eq(map.remove(&key).unwrap(), 2);
  assert(map.is_empty());
}

test func lookups_get_mut_and_brackets_reach_the_stored_value() {
  let mut map = BTreeMap::<i32, i32>::new();
  let one = 1i32;
  map.insert(one, 10);
  match map.get_key_value(&one) {
    Option::Some(pair) => {
      assert_eq(*pair.0, 1);
      assert_eq(*pair.1, 10);
    }
    Option::None => panic("the stored pair must be found"),
  }
  match map.get_mut(&one) {
    Option::Some(value) => *value = 11,
    Option::None => panic("the mutable value must be found"),
  }
  assert_eq(map[&one], 11);
  map[&one] = 12;
  assert_eq(*map.get(&one).unwrap(), 12);
  let absent = 2i32;
  assert(map.get_key_value(&absent).is_none());
  assert(map.get_mut(&absent).is_none());
}

test func first_and_last_views_name_the_extremes() {
  let mut empty = BTreeMap::<i32, i32>::new();
  assert(empty.first_key().is_none());
  assert(empty.last_key().is_none());
  assert(empty.first_value().is_none());
  assert(empty.last_value().is_none());
  assert(empty.first_value_mut().is_none());
  assert(empty.last_value_mut().is_none());

  let mut map = BTreeMap::<i32, i32>::new();
  map.insert(2, 20);
  map.insert(1, 10);
  map.insert(3, 30);
  assert_eq(*map.first_key().unwrap(), 1);
  assert_eq(*map.last_key().unwrap(), 3);
  assert_eq(*map.first_value().unwrap(), 10);
  assert_eq(*map.last_value().unwrap(), 30);
  match map.first_value_mut() {
    Option::Some(value) => *value = 11,
    Option::None => panic("the first value must be found"),
  }
  match map.last_value_mut() {
    Option::Some(value) => *value = 31,
    Option::None => panic("the last value must be found"),
  }
  assert_eq(*map.first_value().unwrap(), 11);
  assert_eq(*map.last_value().unwrap(), 31);
  match map.first_key_value() {
    Option::Some(pair) => {
      assert_eq(*pair.0, 1);
      assert_eq(*pair.1, 11);
    }
    Option::None => panic("the first pair must be found"),
  }
  match map.last_key_value() {
    Option::Some(pair) => {
      assert_eq(*pair.0, 3);
      assert_eq(*pair.1, 31);
    }
    Option::None => panic("the last pair must be found"),
  }
}

test func iteration_visits_pairs_in_key_order_and_copies_cursors() {
  let mut map = BTreeMap::<i32, i32>::new();
  map.insert(30, 3);
  map.insert(10, 1);
  map.insert(20, 2);
  map.insert(40, 4);

  let expected_keys: [i32; 4] = [10, 20, 30, 40];
  let expected_values: [i32; 4] = [1, 2, 3, 4];
  let keys = collect_keys(&map);
  let values = collect_values(&map);
  assert_eq(keys.len(), 4);
  assert_eq(values.len(), 4);
  let mut index = 0usize;
  while index < 4 {
    assert_eq(keys[index], expected_keys[index]);
    assert_eq(values[index], expected_values[index]);
    index += 1;
  }

  let mut iter = map.iter();
  assert_eq(*iter.peek_key().unwrap(), 10);
  let mut probe = iter.clone();
  let probe_pair = probe.next();
  assert_eq(*probe_pair.0, 10);
  assert_eq(*iter.peek_key().unwrap(), 10);
  let first_pair = iter.next();
  assert_eq(*first_pair.0, 10);
  assert_eq(*iter.peek_key().unwrap(), 20);

  let mut keys = map.keys();
  let mut key_total = 0i32;
  while keys.has_next() {
    key_total += *keys.next();
  }
  assert_eq(key_total, 100);
}

test func mutable_and_owning_iterations_walk_every_pair() {
  let one = 1i32;
  let two = 2i32;
  let mut map = BTreeMap::<i32, i32>::new();
  map.insert(one, 1);
  map.insert(two, 2);
  let mut iter_mut = map.iter_mut();
  while iter_mut.has_next() {
    let pair = iter_mut.next();
    *pair.1 = *pair.1 + 10;
  }
  assert_eq(*map.get(&one).unwrap(), 11);
  assert_eq(*map.get(&two).unwrap(), 12);

  let mut values_mut = map.values_mut();
  while values_mut.has_next() {
    let value = values_mut.next();
    *value = *value + 1;
  }
  assert_eq(*map.get(&one).unwrap(), 12);
  assert_eq(*map.get(&two).unwrap(), 13);

  let mut keys = map.into_keys();
  let mut key_total = 0i32;
  while keys.has_next() {
    key_total += keys.next();
  }
  assert_eq(key_total, 3);

  let mut second = BTreeMap::<i32, i32>::new();
  second.insert(1, 10);
  second.insert(2, 20);
  let mut iter = second.into_iter();
  let mut total = 0i32;
  while iter.has_next() {
    let pair = iter.next();
    total += pair.0 + pair.1;
  }
  assert_eq(total, 33);

  let mut third = BTreeMap::<i32, i32>::new();
  third.insert(1, 4);
  third.insert(2, 5);
  let mut values = third.into_values();
  let mut value_total = 0i32;
  while values.has_next() {
    value_total += values.next();
  }
  assert_eq(value_total, 9);
}

test func removing_pairs_in_many_orders_keeps_the_tree_balanced() {
  let mut map = filled_map();
  assert_eq(map.len(), 40);
  let mut index = 0i32;
  while index < 40 {
    if index % 2 == 0 {
      let removed = map.remove_entry(&index);
      assert(removed.is_some());
    }
    index += 1;
  }
  assert_eq(map.len(), 20);
  index = 39i32;
  while index >= 0 {
    if index % 2 == 1 {
      let removed = map.remove(&index);
      assert(removed.is_some());
    }
    index -= 1;
  }
  assert(map.is_empty());
  assert(map.first_key().is_none());

  index = 0i32;
  while index < 100 {
    let value = (index * 37) % 101;
    let _ = map.insert(value, value);
    index += 1;
  }
  assert_eq(map.len(), 100);
  let mut previous = -1i32;
  let mut iter = map.keys();
  while iter.has_next() {
    let key = *iter.next();
    assert(key > previous);
    previous = key;
  }
  assert_eq(previous, 100);
}

test func popping_first_and_last_returns_the_extremes() {
  let mut map = BTreeMap::<i32, i32>::new();
  map.insert(2, 20);
  map.insert(1, 10);
  map.insert(3, 30);
  match map.pop_first() {
    Option::Some(pair) => {
      assert_eq(pair.0, 1);
      assert_eq(pair.1, 10);
    }
    Option::None => panic("the first pair must pop"),
  }
  match map.pop_last() {
    Option::Some(pair) => {
      assert_eq(pair.0, 3);
      assert_eq(pair.1, 30);
    }
    Option::None => panic("the last pair must pop"),
  }
  assert_eq(map.len(), 1);
  match map.pop_first() {
    Option::Some(pair) => {
      assert_eq(pair.0, 2);
      assert_eq(pair.1, 20);
    }
    Option::None => panic("the remaining pair must pop"),
  }
  assert(map.is_empty());
  assert(map.pop_first().is_none());
  assert(map.pop_last().is_none());
}

test func retain_keeps_accepted_pairs_and_splits_as_expected() {
  let mut map = filled_map();
  map.retain(|key: *i32, value: *i32| *key % 3 == 0 && *value % 6 == 0);
  assert_eq(map.len(), 14);
  let kept = 30i32;
  let rejected = 31i32;
  assert(map.contains_key(&kept));
  assert(!map.contains_key(&rejected));
  map.retain(|key: *i32, value: *i32| {
    let _ = key;
    let _ = value;
    false
  });
  assert(map.is_empty());
}

test func append_and_split_off_move_pairs_without_allocation_leaks() {
  let mut left = BTreeMap::<i32, i32>::new();
  left.insert(1, 10);
  left.insert(2, 20);
  let mut right = BTreeMap::<i32, i32>::new();
  right.insert(2, 200);
  right.insert(3, 30);
  left.append(&mut right);
  assert(right.is_empty());
  assert_eq(left.len(), 3);
  let two = 2i32;
  assert_eq(*left.get(&two).unwrap(), 200);

  let mut split = left.split_off(&two);
  let left_keys = collect_keys(&left);
  let split_keys = collect_keys(&split);
  assert_eq(left_keys.len(), 1);
  assert_eq(left_keys[0], 1);
  assert_eq(split_keys.len(), 2);
  assert_eq(split_keys[0], 2);
  assert_eq(split_keys[1], 3);
  let five = 5i32;
  let empty = left.split_off(&five);
  assert(empty.is_empty());
  assert_eq(left.len(), 1);
  let below = -1i32;
  let empty_left = split.split_off(&below);
  assert_eq(collect_keys(&empty_left).len(), 2);
  assert(split.is_empty());
}

test func clone_default_and_clear_keep_independent_state() {
  let mut map = BTreeMap::<i32, i32>::with_capacity(8);
  map.insert(1, 1);
  map.insert(2, 2);
  let copy = map.clone();
  map.insert(3, 3);
  assert_eq(map.len(), 3);
  assert_eq(copy.len(), 2);
  let three = 3i32;
  assert(!copy.contains_key(&three));
  assert(map.contains_key(&three));

  let mut default = BTreeMap::<i32, i32>::default();
  assert(default.is_empty());
  default.insert(4, 4);
  default.clear();
  assert(default.is_empty());
  assert(default.first_key_value().is_none());
  assert(default.insert(5, 5).is_none());
  assert_eq(default.len(), 1);
}

test func payloads_drop_exactly_once() {
  reset_counters();
  drop_all_in_scope();
  // Three stored keys, the duplicate key argument, and the lookup key.
  assert_eq(unsafe { KEY_DROPS }, 5);
  // Four inserted values: the replaced value, the removed value, and the two
  // remaining values all drop once.
  assert_eq(unsafe { VALUE_DROPS }, 4);
}

test func a_custom_allocator_releases_every_block() {
  reset_counters();
  counted_map_scope();
  assert_eq(live_blocks(), 0);
  assert(unsafe { ALLOCATIONS } > 0);
}
