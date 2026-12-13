// The hash table: storage, lookup, removal, growth, iteration, indexing, and
// owned text keys.

use std::string::String;
use std::hashmap::HashMap;

test func a_map_stores_and_reads_a_value() {
  let ada = "ada";
  let grace = "grace";
  let mut ages = HashMap::<*str, u32>::new();
  assert(ages.is_empty());
  assert(ages.len() == 0);
  assert(ages.insert(ada, 36u32).is_none());
  assert(ages.len() == 1);
  let found = ages.get(&ada).unwrap();
  assert(*found == 36u32);
  assert(ages.contains_key(&ada));
  assert(!ages.contains_key(&grace));
  assert(ages.get(&grace).is_none());
}

test func insert_replaces_a_value_and_returns_the_old_one() {
  let key = "answer";
  let mut map = HashMap::<*str, i32>::new();
  assert(map.insert(key, 41).is_none());
  let replaced = map.insert(key, 42).unwrap();
  assert(replaced == 41);
  assert(map.len() == 1);
  assert(*map.get(&key).unwrap() == 42);
}

test func remove_returns_the_value_and_frees_the_slot() {
  let first = "first";
  let second = "second";
  let mut map = HashMap::<*str, i32>::new();
  map.insert(first, 1);
  map.insert(second, 2);
  assert(map.remove(&first).unwrap() == 1);
  assert(!map.contains_key(&first));
  assert(map.len() == 1);
  assert(map.remove(&first).is_none());
  // The freed slot is reused, so a second key keeps working.
  map.insert(first, 3);
  assert(*map.get(&first).unwrap() == 3);
  assert(*map.get(&second).unwrap() == 2);
}

test func growth_keeps_every_pair() {
  let mut map = HashMap::<i32, i32>::new();
  let mut index = 0i32;
  while index < 100 {
    map.insert(index, index * 2);
    index += 1;
  }
  assert(map.len() == 100);
  let mut value = 0i32;
  while value < 100 {
    assert(*map.get(&value).unwrap() == value * 2);
    value += 1;
  }
  let absent = 1000i32;
  assert(!map.contains_key(&absent));
}

test func a_mutable_view_changes_the_value() {
  let key = "counter";
  let mut map = HashMap::<*str, u32>::new();
  map.insert(key, 1u32);
  let value = map.get_mut(&key).unwrap();
  *value = 7u32;
  assert(*map.get(&key).unwrap() == 7u32);
}

test func brackets_read_and_write_a_value() {
  let key = "level";
  let mut map = HashMap::<*str, u32>::new();
  map.insert(key, 1u32);
  assert(map[&key] == 1u32);
  map[&key] = 9u32;
  assert(*map.get(&key).unwrap() == 9u32);
}

test func iteration_visits_every_pair_once() {
  let mut map = HashMap::<i32, i32>::new();
  let mut index = 0i32;
  while index < 20 {
    map.insert(index, index);
    index += 1;
  }
  let mut total = 0i32;
  let mut iter = map.iter();
  while iter.has_next() {
    let pair = iter.next();
    total += *pair.1;
  }
  assert(total == 190);
}

test func a_mutable_iteration_updates_every_value() {
  let mut map = HashMap::<i32, i32>::new();
  let mut index = 0i32;
  while index < 10 {
    map.insert(index, index);
    index += 1;
  }
  let mut iter = map.iter_mut();
  while iter.has_next() {
    let pair = iter.next();
    *pair.1 = *pair.1 + 1;
  }
  let third = 3i32;
  assert(*map.get(&third).unwrap() == 4);
}

test func an_owning_iteration_moves_every_pair() {
  let mut map = HashMap::<i32, i32>::new();
  map.insert(1, 10);
  map.insert(2, 20);
  let mut values = 0i32;
  let mut iter = map.into_iter();
  while iter.has_next() {
    let pair = iter.next();
    values += pair.1;
  }
  assert(values == 30);
}

test func a_default_map_is_empty() {
  let map = HashMap::<i32, i32>::default();
  assert(map.is_empty());
  assert(map.len() == 0);
  let absent = 1i32;
  assert(!map.contains_key(&absent));
}

test func clear_removes_every_pair_and_keeps_the_allocation() {
  let mut map = HashMap::<i32, i32>::new();
  map.insert(1, 1);
  map.insert(2, 2);
  map.clear();
  assert(map.is_empty());
  let absent = 1i32;
  assert(!map.contains_key(&absent));
  map.insert(3, 3);
  let third = 3i32;
  assert(*map.get(&third).unwrap() == 3);
}

test func get_key_value_and_remove_entry_return_the_stored_pair() {
  let key = "ada";
  let mut map = HashMap::<*str, u32>::new();
  map.insert(key, 36u32);
  match map.get_key_value(&key) {
    Option::Some(pair) => {
      assert(*pair.0 == key);
      assert(*pair.1 == 36u32);
    }
    Option::None => panic("the stored pair must be found"),
  }
  let absent = "grace";
  assert(map.get_key_value(&absent).is_none());
  match map.remove_entry(&key) {
    Option::Some(pair) => {
      assert(pair.0 == key);
      assert(pair.1 == 36u32);
    }
    Option::None => panic("remove_entry must return the stored pair"),
  }
  assert(map.is_empty());
  assert(map.remove_entry(&key).is_none());
}

test func a_copied_cursor_does_not_move_the_original() {
  let mut map = HashMap::<i32, i32>::new();
  map.insert(1, 1);
  map.insert(2, 2);
  let mut iter = map.iter();
  let mut probe = iter.clone();
  let mut probed = 0i32;
  while probe.has_next() {
    let _ = probe.next();
    probed += 1;
  }
  assert_eq(probed, 2);
  let mut walked = 0i32;
  while iter.has_next() {
    let _ = iter.next();
    walked += 1;
  }
  assert_eq(walked, 2);
}

test func a_reserved_map_grows_no_bucket_before_it_fills() {
  let mut map = HashMap::<i32, i32>::with_capacity(32);
  assert(map.capacity() >= 32);
  map.insert(1, 1);
  assert(map.capacity() >= 32);
}

// An owned string is a key like any other: `Eq` and `Hash` read the text, so a
// probe with the same bytes reads and replaces the stored entry.

test func a_map_of_owned_string_keys_reads_them_by_text() {
  let mut map = HashMap::<String, i32>::new();
  assert(map.insert(String::from_str("ada").unwrap(), 1).is_none());
  let key = String::from_str("ada").unwrap();
  assert(map.contains_key(&key));
  assert_eq(*map.get(&key).unwrap(), 1);
  assert_eq(map.insert(String::from_str("ada").unwrap(), 2).unwrap(), 1);
  assert_eq(map.len(), 1);
  assert_eq(*map.get(&key).unwrap(), 2);
  let other = String::from_str("grace").unwrap();
  assert(!map.contains_key(&other));
  assert_eq(map.remove(&key).unwrap(), 2);
  assert(map.is_empty());
}

test func a_map_of_owned_string_keys_iterates_its_pairs() {
  let mut map = HashMap::<String, i32>::new();
  map.insert(String::from_str("a").unwrap(), 1);
  map.insert(String::from_str("b").unwrap(), 2);
  let mut total = 0i32;
  let mut walked = 0usize;
  let mut iter = map.iter();
  while iter.has_next() {
    let pair = iter.next();
    total += *pair.1;
    walked += 1;
  }
  assert_eq(total, 3);
  assert_eq(walked, 2);
}
