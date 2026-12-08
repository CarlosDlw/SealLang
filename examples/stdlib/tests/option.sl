// `Option` queries, transformations, composition, insertion, and extraction.

struct Token {
  value: i32,
}

func token_value(token: Token) -> i32 {
  token.value
}

test func is_some_and_is_none_borrow_the_receiver() {
  let some = Option::Some(41);
  let none = Option::<i32>::None;

  assert(some.is_some());
  assert(!some.is_none());
  assert(!none.is_some());
  assert(none.is_none());
  assert(some.is_some());
}

test func is_some_and_and_is_none_or_consume_the_payload() {
  assert(Option::Some(41).is_some_and(|value: i32| -> bool { value == 41 }));
  assert(!Option::Some(41).is_some_and(|value: i32| -> bool { value == 0 }));
  assert(!Option::<i32>::None.is_some_and(|value: i32| -> bool { value == 41 }));
  assert(Option::Some(41).is_none_or(|value: i32| -> bool { value == 41 }));
  assert(!Option::Some(41).is_none_or(|value: i32| -> bool { value == 0 }));
  assert(Option::<i32>::None.is_none_or(|value: i32| -> bool { value == 0 }));
}

test func option_of_a_copy_payload_is_copy() {
  let option = Option::Some(41);
  let first = option;
  let second = option;
  assert(first.unwrap() == 41);
  assert(second.unwrap() == 41);

  let none: Option<i32> = Option::None;
  let missing = none;
  assert(missing.is_none());
  assert(none.is_none());
}

test func as_ref_borrows_a_non_copy_payload() {
  let option = Option::Some(Token { value: 41 });
  let view = match option.as_ref() {
    Option::Some(value) => value,
    Option::None => panic("expected a present token"),
  };

  assert((*view).value == 41);
  assert(option.is_some());
}

test func as_mut_borrows_a_non_copy_payload() {
  let mut option = Option::Some(Token { value: 41 });
  let view = match option.as_mut() {
    Option::Some(value) => value,
    Option::None => panic("expected a present token"),
  };

  (*view).value = 42;
  assert(match option.as_ref() {
    Option::Some(value) => (*value).value == 42,
    Option::None => false,
  });
}

test func map_transforms_only_a_present_payload() {
  let mapped: Option<i64> = Option::Some(41).map(
    |value: i32| -> i64 { value as i64 + 1 },
  );
  let missing: Option<i64> = Option::<i32>::None.map(
    |value: i32| -> i64 { value as i64 },
  );

  assert(match mapped {
    Option::Some(value) => value == 42,
    Option::None => false,
  });
  assert(match missing {
    Option::Some(_) => false,
    Option::None => true,
  });
}

test func map_or_and_map_or_else_choose_one_path() {
  assert(Option::Some(41).map_or(0, |value: i32| -> i32 { value + 1 }) == 42);
  assert(Option::<i32>::None.map_or(42, |value: i32| -> i32 { value + 1 }) == 42);

  let present: i32 = Option::Some(41).map_or_else(
    || -> i32 { 0 },
    |value: i32| -> i32 { value + 1 },
  );
  let absent: i32 = Option::<i32>::None.map_or_else(
    || -> i32 { 42 },
    |value: i32| -> i32 { value + 1 },
  );

  assert(present == 42);
  assert(absent == 42);
}

test func and_and_and_then_chain_presence() {
  assert(match Option::Some(41).and(Option::Some(42u32)) {
    Option::Some(value) => value == 42u32,
    Option::None => false,
  });
  assert(match Option::<i32>::None.and(Option::Some(42u32)) {
    Option::Some(_) => false,
    Option::None => true,
  });

  let chained: Option<i32> = Option::Some(41).and_then(
    |value: i32| -> Option<i32> { Option::Some(value + 1) },
  );
  let missing: Option<i32> = Option::<i32>::None.and_then(
    |value: i32| -> Option<i32> { Option::Some(value + 1) },
  );

  assert(match chained {
    Option::Some(value) => value == 42,
    Option::None => false,
  });
  assert(match missing {
    Option::Some(_) => false,
    Option::None => true,
  });
}

test func or_and_or_else_choose_the_first_present_value() {
  assert(match Option::Some(41).or(Option::Some(0)) {
    Option::Some(value) => value == 41,
    Option::None => false,
  });
  assert(match Option::<i32>::None.or(Option::Some(42)) {
    Option::Some(value) => value == 42,
    Option::None => false,
  });

  assert(match Option::Some(41).or_else(|| -> Option<i32> { Option::Some(0) }) {
    Option::Some(value) => value == 41,
    Option::None => false,
  });
  assert(match Option::<i32>::None.or_else(|| -> Option<i32> {
    Option::Some(42)
  }) {
    Option::Some(value) => value == 42,
    Option::None => false,
  });
}

test func xor_returns_a_value_only_when_one_side_is_present() {
  assert(match Option::Some(41).xor(Option::None) {
    Option::Some(value) => value == 41,
    Option::None => false,
  });
  assert(match Option::<i32>::None.xor(Option::Some(42)) {
    Option::Some(value) => value == 42,
    Option::None => false,
  });
  assert(match Option::<i32>::None.xor(Option::None) {
    Option::Some(_) => false,
    Option::None => true,
  });
  assert(match Option::Some(41).xor(Option::Some(42)) {
    Option::Some(_) => false,
    Option::None => true,
  });
}

test func filter_keeps_the_payload_only_when_accepted() {
  let kept = Option::Some(Token { value: 41 }).filter(
    |value: *Token| -> bool { (*value).value > 0 },
  );
  assert(match kept {
    Option::Some(token) => token.value == 41,
    Option::None => false,
  });

  let dropped = Option::Some(Token { value: 0 }).filter(
    |value: *Token| -> bool { (*value).value > 0 },
  );
  assert(match dropped {
    Option::Some(_) => false,
    Option::None => true,
  });

  assert(match Option::<i32>::None.filter(|value: *i32| -> bool { *value > 0 }) {
    Option::Some(_) => false,
    Option::None => true,
  });
}

test func zip_pairs_only_two_present_values() {
  assert(match Option::Some(40).zip(Option::Some(2u32)) {
    Option::Some(pair) => pair.0 == 40 && pair.1 == 2u32,
    Option::None => false,
  });
  assert(match Option::Some(40).zip(Option::<u32>::None) {
    Option::Some(_) => false,
    Option::None => true,
  });
  assert(match Option::<i32>::None.zip(Option::Some(2u32)) {
    Option::Some(_) => false,
    Option::None => true,
  });
}

test func unwrap_and_expect_return_a_present_payload() {
  assert(Option::Some(42).unwrap() == 42);
  assert(Option::Some(42).expect("the value must be present") == 42);
  let unwrapped = Option::Some(Token { value: 7 }).unwrap();
  let expected = Option::Some(Token { value: 7 }).expect("the token must exist");
  assert(unwrapped.value == 7);
  assert(expected.value == 7);
}

test func unwrap_or_and_unwrap_or_else_use_the_fallback() {
  assert(Option::Some(41).unwrap_or(0) == 41);
  assert(Option::<i32>::None.unwrap_or(42) == 42);
  assert(Option::Some(41).unwrap_or_else(|| -> i32 { 0 }) == 41);
  assert(Option::<i32>::None.unwrap_or_else(|| -> i32 { 42 }) == 42);
}

test func get_or_insert_initializes_once_and_returns_a_mutable_view() {
  let mut option: Option<i32> = Option::None;
  let first = option.get_or_insert(41);
  *first = 42;

  let second = option.get_or_insert(7);
  *second = 43;

  assert(match option {
    Option::Some(value) => value == 43,
    Option::None => false,
  });
}

test func get_or_insert_with_initializes_once_and_returns_a_mutable_view() {
  let mut option: Option<i32> = Option::None;
  let first = option.get_or_insert_with(|| -> i32 { 41 });
  *first = 42;

  let second = option.get_or_insert_with(|| -> i32 { 7 });
  *second = 43;

  assert(match option {
    Option::Some(value) => value == 43,
    Option::None => false,
  });
}

test func insert_replaces_the_old_value_and_returns_a_mutable_view() {
  let mut option = Option::Some(41);
  let value = option.insert(42);
  *value = 43;

  assert(match option {
    Option::Some(inner) => inner == 43,
    Option::None => false,
  });
}

test func insert_initializes_an_empty_option() {
  let mut option: Option<Token> = Option::None;
  let value = option.insert(Token { value: 41 });
  (*value).value = 42;

  assert(match option.as_ref() {
    Option::Some(token) => (*token).value == 42,
    Option::None => false,
  });
}

test func ok_or_moves_both_inputs() {
  assert(match Option::Some(Token { value: 7 }).ok_or(9) {
    Result::Ok(token) => token_value(token) == 7,
    Result::Err(_) => false,
  });
  assert(match Option::<Token>::None.ok_or(9) {
    Result::Ok(_) => false,
    Result::Err(code) => code == 9,
  });
}

test func copied_copies_from_shared_and_exclusive_views() {
  let value = 41;
  let shared: Option<*i32> = Option::Some(&value);
  let copied = shared.copied();
  assert(match copied {
    Option::Some(inner) => inner == 41,
    Option::None => false,
  });

  let mut mutable = 41;
  let exclusive: Option<*mut i32> = Option::Some(&mut mutable);
  let copied = exclusive.copied();
  assert(match copied {
    Option::Some(inner) => inner == 41,
    Option::None => false,
  });

  assert(match Option::<*i32>::None.copied() {
    Option::Some(_) => false,
    Option::None => true,
  });
  assert(match Option::<*mut i32>::None.copied() {
    Option::Some(_) => false,
    Option::None => true,
  });
}
