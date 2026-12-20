//! The hosted clock surface.
//!
//! `std::time` re-exports the pure types from `core::time` and adds the system
//! clocks. `now()` reads the wall clock through one runtime hook, `Timestamp` is
//! the UTC moment the logging layer prints, `Instant` is an opaque monotonic
//! reading for measuring elapsed time, and `Duration` measures spans.
//!
//! This module belongs to the hosted `std` package: a freestanding target has
//! no clock and cannot select `std`.
module time;

use core::clone::Clone;
use core::cmp::Eq;
use core::cmp::PartialEq;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::error::Error;
use core::fmt::Sign;
use core::fmt::Spec;
use core::option::Option;
use core::result::Result;
use core::time::Duration;
use core::time::Timestamp;

public use core::time::Duration;
public use core::time::Timestamp;

/// The runtime selector for the wall clock.
const CLOCK_REALTIME: i32 = 0;
/// The runtime selector for the monotonic clock.
const CLOCK_MONOTONIC: i32 = 1;
/// Nanoseconds in one second.
const NANOS_PER_SEC: i32 = 1_000_000_000;

/// Why the runtime could not read a clock.
///
/// `Unavailable` means the operating-system call failed. `InvalidReading`
/// means the call succeeded but returned a value that violates the clock
/// contract, such as a negative field or a nanosecond field of one second or
/// more; the caller must not treat such a reading as a valid time.
public enum ClockError {
  /// The operating system or runtime hook could not read the clock.
  Unavailable,
  /// The runtime returned a negative or unnormalized reading.
  InvalidReading,
}

impl Copy for ClockError {}

impl ClockError {
  /// Returns a short static description of the failure.
  public func message(self: *ClockError) -> *str {
    match (*self) {
      ClockError::Unavailable => "the clock is unavailable",
      ClockError::InvalidReading => "the clock returned an invalid reading",
    }
  }
}

func clock_error_supports(spec: Spec) -> bool {
  if spec.zero || spec.alternate {
    return false;
  }
  match spec.sign {
    Sign::Default => true,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

impl Format<Human> for ClockError {
  func fmt(self: *ClockError, f: *mut Formatter) -> Result<(), FmtError> {
    f.text((*self).message())
  }

  func supports(self: *ClockError, spec: Spec) -> bool {
    clock_error_supports(spec)
  }
}

impl Format<Developer> for ClockError {
  func fmt(self: *ClockError, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("ClockError::")?;
    f.text(match (*self) {
      ClockError::Unavailable => "Unavailable",
      ClockError::InvalidReading => "InvalidReading",
    })
  }

  func supports(self: *ClockError, spec: Spec) -> bool {
    clock_error_supports(spec)
  }
}

impl<'a> Error<'a> for ClockError {}

/// Reads one runtime clock and validates its pair before exposing it.
func read_clock(clock: i32) -> Result<(u64, u32), ClockError> {
  let mut seconds: i64 = 0;
  let mut nanos: i32 = 0;
  let seconds_out = &mut seconds as *raw mut i64;
  let nanos_out = &mut nanos as *raw mut i32;
  // The hook writes through both out-parameters and reports failure by status;
  // the locals above are live for the whole call.
  let status = unsafe { seal_clock_now(clock, seconds_out, nanos_out) };
  if status != 0 {
    return Result::Err(ClockError::Unavailable);
  }
  if seconds < 0 || nanos < 0 || nanos >= NANOS_PER_SEC {
    return Result::Err(ClockError::InvalidReading);
  }
  Result::Ok((seconds as u64, nanos as u32))
}

/// Returns the current UTC time from the system clock.
///
/// The call panics when the operating system cannot read the clock. That is a
/// broken process, not a recoverable condition: a supported target fails only
/// when the runtime hook is unusable, and returning a fabricated time would
/// hide the failure in every log line that follows.
///
/// The returned value is normalized, so `subsec_nanos` is always below one
/// second. The wall clock can move backwards when the operating system
/// disciplines it, so it measures moments, not elapsed time. Use [`Instant`]
/// for elapsed time.
public func now() -> Timestamp {
  match read_clock(CLOCK_REALTIME) {
    Result::Ok(parts) => match Timestamp::from_unix(parts.0, parts.1) {
      Option::Some(value) => value,
      Option::None => panic("the system clock returned an out-of-range time"),
    },
    Result::Err(ClockError::Unavailable) => panic("the system clock is unavailable"),
    Result::Err(ClockError::InvalidReading) => {
      panic("the system clock returned an out-of-range time")
    }
  }
}

/// An opaque reading from the operating system's monotonic clock.
///
/// An `Instant` is not a `Timestamp`: it has no calendar meaning and cannot be
/// converted to a UTC date. Its origin is arbitrary, so only differences
/// between two instants from the same process are meaningful. The clock never
/// jumps backwards when the operating system disciplines the wall clock.
///
/// The pair is normalized like a duration: `nanos` is below one second and the
/// fields are private, so every valid reading has one representation. `Instant`
/// is `Copy` and deliberately does not implement `Default`: an instant without
/// a clock reading has no meaningful default value.
public struct Instant {
  seconds: u64,
  nanos: u32,
}

impl Copy for Instant {}

impl Clone for Instant {
  /// Returns the same monotonic reading.
  func clone(self: *Instant) -> Instant {
    Instant {
      seconds: (*self).seconds,
      nanos: (*self).nanos,
    }
  }
}

impl PartialEq for Instant {
  func eq(self: *Instant, other: *Instant) -> bool {
    (*self).seconds == (*other).seconds && (*self).nanos == (*other).nanos
  }
}

impl Eq for Instant {}

impl Instant {
  /// Reads the monotonic clock and returns a reading, or a clock failure.
  ///
  /// The runtime call uses clock selector 1 (`CLOCK_MONOTONIC` on POSIX and the
  /// performance counter on Windows). A failed call returns
  /// [`ClockError::Unavailable`]; a successful call with a negative field or an
  /// unnormalized nanosecond field returns [`ClockError::InvalidReading`]
  /// instead of fabricating a value.
  public func try_now() -> Result<Instant, ClockError> {
    match read_clock(CLOCK_MONOTONIC) {
      Result::Ok(parts) => Result::Ok(Instant { seconds: parts.0, nanos: parts.1 }),
      Result::Err(error) => Result::Err(error),
    }
  }

  /// Reads the monotonic clock and panics when the clock is unavailable.
  ///
  /// This is the convenience form of [`try_now`](Instant::try_now), matching
  /// the failure style of [`now`](now). A process that cannot read its
  /// monotonic clock is broken; use `try_now` when the failure must be handled.
  ///
  /// # Panics
  ///
  /// Panics when the runtime cannot read the monotonic clock or returns an
  /// invalid reading.
  public func now() -> Instant {
    match Instant::try_now() {
      Result::Ok(value) => value,
      Result::Err(ClockError::Unavailable) => panic("the monotonic clock is unavailable"),
      Result::Err(ClockError::InvalidReading) => {
        panic("the monotonic clock returned an invalid reading")
      }
    }
  }

  /// Returns the time elapsed from `earlier` to this instant.
  ///
  /// Returns `Option::Some(Duration)` with a normalized, non-negative duration
  /// when `earlier` is not after this instant, including `Some(Duration::zero())`
  /// when both readings are equal. Returns `Option::None` when `earlier` is
  /// later than this instant, so a backwards comparison is never turned into a
  /// negative duration or silently clamped.
  public func checked_duration_since(self: *Instant, earlier: Instant) -> Option<Duration> {
    if (*self).seconds < earlier.seconds {
      return Option::None;
    }
    if (*self).seconds == earlier.seconds && (*self).nanos < earlier.nanos {
      return Option::None;
    }
    let mut seconds = (*self).seconds - earlier.seconds;
    let nanos = if (*self).nanos >= earlier.nanos {
      (*self).nanos - earlier.nanos
    } else {
      seconds -= 1;
      (*self).nanos + (NANOS_PER_SEC as u32) - earlier.nanos
    };
    Duration::new(seconds, nanos)
  }
}
