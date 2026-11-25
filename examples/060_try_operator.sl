// The postfix `?` operator propagates the failure of a carrier and evaluates to
// its success payload. `Option` propagates into another `Option`, and `Result`
// propagates into another `Result` with the same error type.
//
// There is no implicit error conversion. `ok_or`, `map_err`, and `ok` are the
// explicit bridges between the two carriers, and each one appears below.

func parse(value: i32) -> Result<i32, i32> {
  if value < 0 {
    Result::Err(value)
  } else {
    Result::Ok(value)
  }
}

func doubled(value: i32) -> Result<i32, i32> {
  let inner = parse(value)?;
  Result::Ok(inner * 2)
}

func positive(value: Option<i32>) -> Option<i32> {
  let inner = value?;
  if inner > 0 {
    Option::Some(inner)
  } else {
    Option::None
  }
}

func required(value: Option<i32>) -> Result<i32, i32> {
  let inner = value.ok_or(9)?;
  Result::Ok(inner)
}

func widened(value: i32) -> Result<i32, i64> {
  let inner = parse(value).map_err(|code| code as i64)?;
  Result::Ok(inner)
}

func optional(value: Result<i32, i32>) -> Option<i32> {
  let inner = value.ok()?;
  if inner > 0 {
    Option::Some(inner)
  } else {
    Option::None
  }
}

func result_value(value: Result<i32, i32>) -> i32 {
  match value {
    Result::Ok(inner) => inner,
    Result::Err(code) => code,
  }
}

func wide_value(value: Result<i32, i64>) -> i64 {
  match value {
    Result::Ok(inner) => inner as i64,
    Result::Err(code) => code,
  }
}

func option_value(value: Option<i32>) -> i32 {
  match value {
    Option::Some(inner) => inner,
    Option::None => -1,
  }
}

func main() -> i32 {
  if result_value(doubled(20)) != 40 {
    return 1;
  }
  if result_value(doubled(-3)) != -3 {
    return 2;
  }
  if option_value(positive(Option::Some(7))) != 7 {
    return 3;
  }
  if option_value(positive(Option::<i32>::None)) != -1 {
    return 4;
  }
  if result_value(required(Option::Some(8))) != 8 {
    return 5;
  }
  if result_value(required(Option::<i32>::None)) != 9 {
    return 6;
  }
  if wide_value(widened(21)) != 21 {
    return 7;
  }
  if wide_value(widened(-4)) != -4 {
    return 8;
  }
  if option_value(optional(Result::Ok(6))) != 6 {
    return 9;
  }
  if option_value(optional(Result::Err(6))) != -1 {
    return 10;
  }
  0
}
