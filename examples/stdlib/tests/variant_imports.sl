// The standard prelude publishes `Some`, `None`, `Ok`, and `Err` as value
// constructors, so they work without an explicit import or enum qualifier.

test func prelude_some_and_none_are_constructors() {
  let present = Some(41);
  let absent: Option<i32> = None;

  assert(match present {
    Some(value) => value,
    None => 0,
  } == 41);
  assert(match absent {
    Some(_) => 1,
    None => 0,
  } == 0);
}

test func prelude_ok_and_err_are_constructors() {
  let success: Result<i32, i32> = Ok(41);
  let failure: Result<i32, i32> = Err(7);

  assert(match success {
    Ok(value) => value,
    Err(_) => 0,
  } == 41);
  assert(match failure {
    Ok(_) => 0,
    Err(code) => code,
  } == 7);
}

func shadowed(None: i32) -> i32 {
  let value = None;
  match value {
    None => None,
  }
}

test func a_local_binding_shadows_a_prelude_variant() {
  assert(shadowed(9) == 9);
}
