// The test target receives the same std prelude as the package binary.

test func option_variants() {
  let some = Option::Some(41);
  let none = Option::<i32>::None;
  assert(match some { Option::Some(value) => value, Option::None => 0 } == 41);
  assert(match none { Option::Some(_) => 1, Option::None => 0 } == 0);
}

test func result_variants() {
  let ok = Result::<i32, i32>::Ok(1);
  let err = Result::<i32, i32>::Err(2);
  assert(match ok { Result::Ok(value) => value, Result::Err(_) => 0 } == 1);
  assert(match err { Result::Ok(_) => 0, Result::Err(code) => code } == 2);
}

func default_of<T: Default>() -> T {
  T::default()
}

test func default_trait_is_in_the_std_prelude() {
  let number: i32 = default_of();
  assert(number == 0);
  assert(i32::default() == 0);
}

test func vec_is_in_the_std_prelude() {
  let mut values = Vec::<i32>::new();
  values.push(41);
  assert_eq(values.len(), 1);
  assert_eq(values[0], 41);
}

test func string_is_in_the_std_prelude() {
  let mut text = String::new();
  text.push_str("seal");
  assert(text.as_str() == "seal");
  assert_eq(text.len(), 4);
  assert(text.contains("sea"));
}
