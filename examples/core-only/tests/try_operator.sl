// The core package provides the canonical `Option` and `Result` propagation
// implementations and the explicit conversion methods.

use core::try_residual::ResultResidual;

func option_success(value: i32) -> Option<i32> {
  let inner = Option::Some(value)?;
  Option::Some(inner + 1)
}

func option_failure() -> Option<i32> {
  let inner = Option::<i32>::None?;
  Option::Some(inner)
}

func result_success(value: i32) -> Result<i32, i32> {
  let inner = Result::<i32, i32>::Ok(value)?;
  Result::Ok(inner + 1)
}

func result_failure(code: i32) -> Result<i32, i32> {
  let inner = Result::<i32, i32>::Err(code)?;
  Result::Ok(inner)
}

func option_to_result_some(value: i32) -> Result<i32, i32> {
  Option::Some(value).ok_or(9)
}

func option_to_result_none() -> Result<i32, i32> {
  Option::<i32>::None.ok_or(9)
}

func map_success(value: i32) -> Result<i32, i64> {
  Result::<i32, i32>::Ok(value).map_err(|code: i32| -> i64 { code as i64 })
}

func map_failure(code: i32) -> Result<i32, i64> {
  Result::<i32, i32>::Err(code).map_err(|code: i32| -> i64 { code as i64 })
}

func map_captured(code: i32, offset: i32) -> Result<i32, i64> {
  Result::<i32, i32>::Err(code).map_err(move |value| (value + offset) as i64)
}

func map_ok_without_calling() -> Result<i32, i64> {
  Result::<i32, i32>::Ok(5).map_err(|_| -> i64 { panic("map_err must not run") })
}

func result_to_option_success(value: i32) -> Option<i32> {
  Result::<i32, i32>::Ok(value).ok()
}

func result_to_option_failure(code: i32) -> Option<i32> {
  Result::<i32, i32>::Err(code).ok()
}

func residual_alias(residual: ResultResidual<i32>) -> ResultResidual<i32> {
  residual
}

test func option_propagation_success() {
  assert(match option_success(41) {
    Option::Some(value) => value == 42,
    Option::None => false,
  });
}

test func option_propagation_failure() {
  assert(match option_failure() {
    Option::Some(_) => false,
    Option::None => true,
  });
}

test func result_propagation_success() {
  assert(match result_success(41) {
    Result::Ok(value) => value == 42,
    Result::Err(_) => false,
  });
}

test func result_propagation_failure() {
  assert(match result_failure(7) {
    Result::Ok(_) => false,
    Result::Err(code) => code == 7,
  });
}

test func ok_or_converts_both_variants() {
  assert(match option_to_result_some(5) {
    Result::Ok(value) => value == 5,
    Result::Err(_) => false,
  });
  assert(match option_to_result_none() {
    Result::Ok(_) => false,
    Result::Err(code) => code == 9,
  });
}

test func map_err_converts_both_variants() {
  assert(match map_success(5) {
    Result::Ok(value) => value == 5,
    Result::Err(_) => false,
  });
  assert(match map_failure(-5) {
    Result::Ok(_) => false,
    Result::Err(code) => code == -5,
  });
}

test func map_err_supports_captures_and_skips_success() {
  assert(match map_captured(-5, 10) {
    Result::Ok(_) => false,
    Result::Err(code) => code == 5,
  });
  assert(match map_ok_without_calling() {
    Result::Ok(value) => value == 5,
    Result::Err(_) => false,
  });
}

test func ok_converts_both_variants() {
  assert(match result_to_option_success(5) {
    Option::Some(value) => value == 5,
    Option::None => false,
  });
  assert(match result_to_option_failure(5) {
    Option::Some(_) => false,
    Option::None => true,
  });
}

test func residual_markers_are_public() {
  let residual = residual_alias(ResultResidual::Err(3));
  assert(match residual {
    ResultResidual::Err(code) => code == 3,
  });
}
