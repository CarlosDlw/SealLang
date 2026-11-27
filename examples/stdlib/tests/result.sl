// `Result` queries, transformations, composition, and extraction.

struct Token {
  value: i32,
}

func token_value(token: Token) -> i32 {
  token.value
}

test func is_ok_and_is_err_borrow_the_receiver() {
  let ok = Result::<i32, i32>::Ok(41);
  let err = Result::<i32, i32>::Err(7);

  assert(ok.is_ok());
  assert(!ok.is_err());
  assert(!err.is_ok());
  assert(err.is_err());
  assert(ok.is_ok());
}

test func is_ok_and_and_is_err_and_consume_the_payload() {
  assert(Result::<i32, i32>::Ok(41).is_ok_and(|value: i32| -> bool { value == 41 }));
  assert(!Result::<i32, i32>::Ok(41).is_ok_and(|value: i32| -> bool { value == 0 }));
  assert(!Result::<i32, i32>::Err(7).is_ok_and(|value: i32| -> bool { value == 41 }));
  assert(Result::<i32, i32>::Err(7).is_err_and(|code: i32| -> bool { code == 7 }));
  assert(!Result::<i32, i32>::Err(7).is_err_and(|code: i32| -> bool { code == 0 }));
  assert(!Result::<i32, i32>::Ok(41).is_err_and(|code: i32| -> bool { code == 7 }));
}

test func as_ref_borrows_both_payloads_without_moving() {
  let ok = Result::<Token, Token>::Ok(Token { value: 41 });
  let ok_view = match ok.as_ref() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("expected a success token"),
  };
  assert((*ok_view).value == 41);
  assert(ok.is_ok());

  let err = Result::<Token, Token>::Err(Token { value: 7 });
  let err_view = match err.as_ref() {
    Result::Ok(_) => panic("expected an error token"),
    Result::Err(value) => value,
  };
  assert((*err_view).value == 7);
  assert(err.is_err());
}

test func as_mut_borrows_both_payloads_without_moving() {
  let mut ok = Result::<Token, Token>::Ok(Token { value: 41 });
  let ok_view = match ok.as_mut() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("expected a success token"),
  };
  (*ok_view).value = 42;
  assert(match ok.as_ref() {
    Result::Ok(value) => (*value).value == 42,
    Result::Err(_) => false,
  });

  let mut err = Result::<Token, Token>::Err(Token { value: 7 });
  let err_view = match err.as_mut() {
    Result::Ok(_) => panic("expected an error token"),
    Result::Err(value) => value,
  };
  (*err_view).value = 8;
  assert(match err.as_ref() {
    Result::Ok(_) => false,
    Result::Err(value) => (*value).value == 8,
  });
}

test func map_transforms_only_the_success_payload() {
  let mapped: Result<i64, i32> = Result::<i32, i32>::Ok(41).map(
    |value: i32| -> i64 { value as i64 + 1 },
  );
  let failed: Result<i64, i32> = Result::<i32, i32>::Err(7).map(
    |value: i32| -> i64 { value as i64 + 1 },
  );

  assert(match mapped {
    Result::Ok(value) => value == 42,
    Result::Err(_) => false,
  });
  assert(match failed {
    Result::Ok(_) => false,
    Result::Err(code) => code == 7,
  });
}

test func map_or_and_map_or_else_choose_one_path() {
  assert(Result::<i32, i32>::Ok(41).map_or(0, |value: i32| -> i32 { value + 1 }) == 42);
  assert(Result::<i32, i32>::Err(7).map_or(42, |value: i32| -> i32 { value + 1 }) == 42);

  let succeeded: i32 = Result::<i32, i32>::Ok(41).map_or_else(
    |code: i32| -> i32 { code },
    |value: i32| -> i32 { value + 1 },
  );
  let failed: i32 = Result::<i32, i32>::Err(42).map_or_else(
    |code: i32| -> i32 { code },
    |value: i32| -> i32 { value + 1 },
  );

  assert(succeeded == 42);
  assert(failed == 42);
}

test func and_and_and_then_chain_success() {
  assert(match Result::<i32, i32>::Ok(41).and(Result::<u32, i32>::Ok(42u32)) {
    Result::Ok(value) => value == 42u32,
    Result::Err(_) => false,
  });
  assert(match Result::<i32, i32>::Err(7).and(Result::<u32, i32>::Ok(42u32)) {
    Result::Ok(_) => false,
    Result::Err(code) => code == 7,
  });

  let chained: Result<i32, i32> = Result::<i32, i32>::Ok(41).and_then(
    |value: i32| -> Result<i32, i32> { Result::Ok(value + 1) },
  );
  let failed: Result<i32, i32> = Result::<i32, i32>::Err(7).and_then(
    |value: i32| -> Result<i32, i32> { Result::Ok(value + 1) },
  );

  assert(match chained {
    Result::Ok(value) => value == 42,
    Result::Err(_) => false,
  });
  assert(match failed {
    Result::Ok(_) => false,
    Result::Err(code) => code == 7,
  });
}

test func or_and_or_else_replace_only_an_error() {
  assert(match Result::<i32, i32>::Ok(41).or(Result::<i32, u64>::Ok(0)) {
    Result::Ok(value) => value == 41,
    Result::Err(_) => false,
  });
  assert(match Result::<i32, i32>::Err(7).or(Result::<i32, u64>::Ok(42)) {
    Result::Ok(value) => value == 42,
    Result::Err(_) => false,
  });

  let succeeded: Result<i32, u64> = Result::<i32, i32>::Ok(41).or_else(
    |code: i32| -> Result<i32, u64> { Result::Ok(code as u64 as i32) },
  );
  let recovered: Result<i32, u64> = Result::<i32, i32>::Err(7).or_else(
    |code: i32| -> Result<i32, u64> { Result::Ok(code as u64 as i32 + 35) },
  );

  assert(match succeeded {
    Result::Ok(value) => value == 41,
    Result::Err(_) => false,
  });
  assert(match recovered {
    Result::Ok(value) => value == 42,
    Result::Err(_) => false,
  });
}

test func err_keeps_only_the_error_payload() {
  assert(match Result::<Token, Token>::Ok(Token { value: 41 }).err() {
    Option::Some(_) => false,
    Option::None => true,
  });
  assert(match Result::<Token, Token>::Err(Token { value: 7 }).err() {
    Option::Some(token) => token.value == 7,
    Option::None => false,
  });
}

test func unwrap_and_expect_return_a_success_payload() {
  assert(Result::<i32, i32>::Ok(42).unwrap() == 42);
  assert(Result::<i32, i32>::Ok(42).expect("the value must be present") == 42);
  let unwrapped = Result::<Token, i32>::Ok(Token { value: 7 }).unwrap();
  let expected = Result::<Token, i32>::Ok(Token { value: 7 })
    .expect("the token must exist");
  assert(unwrapped.value == 7);
  assert(expected.value == 7);
}

test func unwrap_err_and_expect_err_return_an_error_payload() {
  assert(Result::<i32, i32>::Err(7).unwrap_err() == 7);
  assert(Result::<i32, i32>::Err(7).expect_err("the error must be present") == 7);
  let unwrapped = Result::<i32, Token>::Err(Token { value: 7 }).unwrap_err();
  let expected = Result::<i32, Token>::Err(Token { value: 7 })
    .expect_err("the token error must exist");
  assert(unwrapped.value == 7);
  assert(expected.value == 7);
}

test func unwrap_or_and_unwrap_or_else_use_the_fallback() {
  assert(Result::<i32, i32>::Ok(41).unwrap_or(0) == 41);
  assert(Result::<i32, i32>::Err(7).unwrap_or(42) == 42);
  assert(Result::<i32, i32>::Ok(41).unwrap_or_else(|code: i32| -> i32 { code }) == 41);
  assert(Result::<i32, i32>::Err(7).unwrap_or_else(|code: i32| -> i32 { code + 35 }) == 42);
}

test func map_err_changes_only_the_error_payload() {
  let mapped: Result<i32, u64> = Result::<i32, i32>::Ok(7).map_err(
    |code: i32| -> u64 { code as u64 },
  );
  let failed: Result<i32, u64> = Result::<i32, i32>::Err(7).map_err(
    |code: i32| -> u64 { code as u64 },
  );

  assert(match mapped {
    Result::Ok(value) => value == 7,
    Result::Err(_) => false,
  });
  assert(match failed {
    Result::Ok(_) => false,
    Result::Err(code) => code == 7u64,
  });
}

test func ok_keeps_only_the_success_payload() {
  assert(match Result::<Token, Token>::Ok(Token { value: 41 }).ok() {
    Option::Some(token) => token_value(token) == 41,
    Option::None => false,
  });
  assert(match Result::<Token, Token>::Err(Token { value: 7 }).ok() {
    Option::Some(_) => false,
    Option::None => true,
  });
}

test func copied_copies_from_shared_and_exclusive_views() {
  let value = 41;
  let shared: Result<*i32, i32> = Result::Ok(&value);
  let copied = shared.copied();
  assert(match copied {
    Result::Ok(inner) => inner == 41,
    Result::Err(_) => false,
  });

  let mut mutable = 41;
  let exclusive: Result<*mut i32, i32> = Result::Ok(&mut mutable);
  let copied = exclusive.copied();
  assert(match copied {
    Result::Ok(inner) => inner == 41,
    Result::Err(_) => false,
  });

  assert(match Result::<*i32, i32>::Err(7).copied() {
    Result::Ok(_) => false,
    Result::Err(code) => code == 7,
  });
  assert(match Result::<*mut i32, i32>::Err(7).copied() {
    Result::Ok(_) => false,
    Result::Err(code) => code == 7,
  });
}

// `EntryReturn` for `Result`: the termination contract an entry point uses.

struct EntryToken {
  value: i32,
}

static mut ENTRY_DROPS: i32 = 0;

impl Drop for EntryToken {
  func drop(self: *mut EntryToken) {
    unsafe {
      ENTRY_DROPS += 1;
    }
  }
}

test func into_exit_code_maps_ok_to_zero_and_err_to_one() {
  assert(Result::<(), i32>::Ok(()).into_exit_code() == 0);
  assert(Result::<(), i32>::Err(7).into_exit_code() == 1);
  assert(Result::<i32, i32>::Err(42).into_exit_code() == 1);
  assert(Result::<EntryToken, i32>::Ok(EntryToken { value: 41 }).into_exit_code() == 0);
}

test func into_exit_code_drops_the_active_payload_once() {
  unsafe {
    ENTRY_DROPS = 0;
  }
  assert(Result::<EntryToken, i32>::Ok(EntryToken { value: 41 }).into_exit_code() == 0);
  unsafe {
    assert(ENTRY_DROPS == 1);
  }

  unsafe {
    ENTRY_DROPS = 0;
  }
  assert(Result::<i32, EntryToken>::Err(EntryToken { value: 7 }).into_exit_code() == 1);
  unsafe {
    assert(ENTRY_DROPS == 1);
  }
}
