// The `Clone` contract across the core and hosted types.

use std::hashmap::HashMap;
use std::string::String;
use core::time::Duration;

func clone_both<K: Clone, V: Clone>(key: *K, value: *V) -> (K, V) {
  let left = (*key).clone();
  let right = (*value).clone();
  (left, right)
}

test func cloning_two_views_makes_two_owned_values() {
  let first = 1i32;
  let second = 2i32;
  let pair = clone_both(&first, &second);
  assert(pair.0 == 1);
  assert(pair.1 == 2);
}

test func a_scalar_clone_equals_its_source() {
  let value = 41i32;
  let copy = value.clone();
  assert(copy == 41);
  assert(value == 41);
}

test func an_option_clone_copies_its_payload() {
  let value = Option::<i32>::Some(7);
  let copy = value.clone();
  assert(copy.unwrap() == 7);
  let empty = Option::<i32>::None;
  assert(empty.clone().is_none());
}

test func a_result_clone_copies_its_payload() {
  let value = Result::<i32, bool>::Ok(3);
  let copy = value.clone();
  assert(copy.unwrap() == 3);
}

test func a_text_view_clone_keeps_the_same_bytes() {
  let text = "seal";
  let copy = text.clone();
  assert(copy == text);
}

test func a_tuple_clone_copies_every_field() {
  let pair = (1i32, true);
  let copy = pair.clone();
  assert(copy.0 == 1);
  assert(copy.1);
}

test func a_vector_clone_owns_its_elements() {
  let mut values = Vec::<i32>::new();
  values.push(1);
  values.push(2);
  let copy = values.clone();
  values.push(3);
  assert(copy.len() == 2);
  assert(values.len() == 3);
  assert(*copy.get(0).unwrap() == 1);
}

test func a_string_clone_owns_its_bytes() {
  let mut text = String::from_str("seal").unwrap();
  let copy = text.clone();
  text.push_str("!");
  assert(copy.len() == 4);
  assert(text.len() == 5);
  assert(copy.as_str() == "seal");
}

test func a_duration_clone_keeps_the_same_span() {
  let span = Duration::from_mins(2).unwrap();
  let copy = span.clone();
  assert(span.as_secs() == 120);
  assert(copy.as_secs() == 120);
}

test func a_map_clone_is_independent() {
  let key = "answer";
  let mut map = HashMap::<*str, i32>::new();
  map.insert(key, 42);
  let copy = map.clone();
  map.insert(key, 7);
  assert(*copy.get(&key).unwrap() == 42);
  assert(*map.get(&key).unwrap() == 7);
}
