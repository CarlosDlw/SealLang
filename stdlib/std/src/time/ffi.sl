module time;

// Private declaration for the runtime clock ABI.
//
// The symbol is internal to the compiler and its runtime. Seal code reads the
// clock through `now()` and never calls this ABI directly.
//
// `clock` selects the source: 0 is the wall clock and 1 is the monotonic clock.
// The function returns 0 on success and stores the seconds and the nanoseconds
// below one second through the out-parameters.
extern "c" {
  func seal_clock_now(clock: i32, seconds: *raw mut i64, nanos: *raw mut i32) -> i32;
}
