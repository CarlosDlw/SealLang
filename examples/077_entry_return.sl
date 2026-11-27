// The entry point's return type decides the process status. Two scalar forms
// need no trait: `main() -> i32` exits with its value, and `main()` exits with
// 0.
//
// Any other return type goes through `EntryReturn`. The trait has one method,
// `into_exit_code`, which receives the returned value and returns the status.
// The core library implements it for `Result`: `Ok` exits with 0 and `Err`
// exits with 1. The payload is dropped before the process exits, exactly once.
//
// `?` works inside the entry because the entry's own return type is the
// carrier it propagates into.

func parse(flag: bool) -> Result<i32, i32> {
  if flag {
    Result::Ok(7)
  } else {
    Result::Err(2)
  }
}

func check(flag: bool) -> Result<(), i32> {
  let value = parse(flag)?;
  if value != 7 {
    return Result::Err(3);
  }
  Result::Ok(())
}

func main() -> Result<(), i32> {
  // `check(true)` succeeds, so the entry returns `Ok(())` and the process
  // exits with 0. Passing `false` would propagate `Err(2)`, and the core
  // `EntryReturn` implementation maps `Err` to status 1, not 2.
  check(true)?;
  Result::Ok(())
}
