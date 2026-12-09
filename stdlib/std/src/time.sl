//! The hosted clock surface.
//!
//! `std::time` re-exports the pure types from `core::time` and adds the system
//! clock. `now()` reads the wall clock through one runtime hook, `Timestamp` is
//! the UTC moment the logging layer prints, and `Duration` measures elapsed
//! time.
//!
//! This module belongs to the hosted `std` package: a freestanding target has
//! no clock and cannot select `std`.
module time;

use core::option::Option;
use core::time::Timestamp;

public use core::time::Duration;
public use core::time::Timestamp;

/// The runtime selector for the wall clock.
const CLOCK_REALTIME: i32 = 0;

/// Returns the current UTC time from the system clock.
///
/// The call panics when the operating system cannot read the clock. That is a
/// broken process, not a recoverable condition: a supported target fails only
/// when the runtime hook is unusable, and returning a fabricated time would
/// hide the failure in every log line that follows.
///
/// The returned value is normalized, so `subsec_nanos` is always below one
/// second. The wall clock can move backwards when the operating system
/// disciplines it, so it measures moments, not elapsed time.
public func now() -> Timestamp {
  let mut seconds: i64 = 0;
  let mut nanos: i32 = 0;
  let seconds_out = &mut seconds as *raw mut i64;
  let nanos_out = &mut nanos as *raw mut i32;
  // The hook writes through both out-parameters and reports failure by status;
  // the locals above are live for the whole call.
  let status = unsafe { seal_clock_now(CLOCK_REALTIME, seconds_out, nanos_out) };
  if status != 0 || seconds < 0 || nanos < 0 {
    panic("the system clock is unavailable");
  }
  match Timestamp::from_unix(seconds as u64, nanos as u32) {
    Option::Some(value) => value,
    Option::None => panic("the system clock returned an out-of-range time"),
  }
}
