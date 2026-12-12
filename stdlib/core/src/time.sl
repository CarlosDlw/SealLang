module time;

use clone::Clone;
use default::Default;
use fmt::Developer;
use fmt::Error;
use fmt::Format;
use fmt::Formatter;
use fmt::Human;
use fmt::Sign;
use fmt::Spec;
use io::Write;
use io::WriteError;
use option::Option;
use result::Result;
use str::from_utf8;

/// Nanoseconds in one second.
const NANOS_PER_SEC: u64 = 1_000_000_000;
/// Nanoseconds in one millisecond.
const NANOS_PER_MILLI: u64 = 1_000_000;
/// Nanoseconds in one microsecond.
const NANOS_PER_MICRO: u64 = 1_000;
/// Seconds in one minute.
const SECS_PER_MINUTE: u64 = 60;
/// Seconds in one hour.
const SECS_PER_HOUR: u64 = 3_600;
/// Seconds in one day.
const SECS_PER_DAY: u64 = 86_400;
/// The largest `u64`, used for the overflow checks.
const U64_MAX: u64 = 18_446_744_073_709_551_615;
/// The largest representable duration, in nanoseconds.
const MAX_NANOS: u128 = 18_446_744_073_709_551_615_999_999_999;

/// A span of time with nanosecond precision.
///
/// A duration is always normalized: `nanos` is below one second, so two equal
/// spans have exactly one representation. The fields are private because that
/// invariant is what makes comparison and arithmetic total; build a value with
/// a constructor and read it with `as_secs` or `subsec_nanos`.
///
/// The type is pure data: it never reads a clock and never allocates, so a
/// `core`-only package can use it for timeouts, budgets, and formatting.
///
/// ```seal
/// let timeout = Duration::from_millis(1500);
/// assert_eq(timeout.as_secs(), 1);
/// assert_eq(timeout.subsec_millis(), 500);
/// ```
public struct Duration {
  seconds: u64,
  nanos: u32,
}

impl Copy for Duration {}

impl Clone for Duration {
  /// Returns the same span of time.
  func clone(self: *Duration) -> Duration {
    Duration {
      seconds: (*self).seconds,
      nanos: (*self).nanos,
    }
  }
}

impl Default for Duration {
  func default() -> Duration {
    Duration::zero()
  }
}

impl Duration {
  /// Returns the zero duration.
  public const func zero() -> Duration {
    Duration { seconds: 0, nanos: 0 }
  }

  /// Returns the largest representable duration.
  public const func max() -> Duration {
    Duration { seconds: U64_MAX, nanos: 999_999_999 }
  }

  /// Returns one nanosecond.
  public const func nanosecond() -> Duration {
    Duration { seconds: 0, nanos: 1 }
  }

  /// Returns one microsecond.
  public const func microsecond() -> Duration {
    Duration { seconds: 0, nanos: 1_000 }
  }

  /// Returns one millisecond.
  public const func millisecond() -> Duration {
    Duration { seconds: 0, nanos: 1_000_000 }
  }

  /// Returns one second.
  public const func second() -> Duration {
    Duration { seconds: 1, nanos: 0 }
  }

  /// Returns one minute.
  public const func minute() -> Duration {
    Duration { seconds: SECS_PER_MINUTE, nanos: 0 }
  }

  /// Returns one hour.
  public const func hour() -> Duration {
    Duration { seconds: SECS_PER_HOUR, nanos: 0 }
  }

  /// Returns one day.
  public const func day() -> Duration {
    Duration { seconds: SECS_PER_DAY, nanos: 0 }
  }

  /// Builds a duration from whole seconds.
  public const func from_secs(seconds: u64) -> Duration {
    Duration { seconds: seconds, nanos: 0 }
  }

  /// Builds a duration from whole milliseconds.
  public const func from_millis(millis: u64) -> Duration {
    Duration {
      seconds: millis / 1_000,
      nanos: ((millis % 1_000) * NANOS_PER_MILLI) as u32,
    }
  }

  /// Builds a duration from whole microseconds.
  public const func from_micros(micros: u64) -> Duration {
    Duration {
      seconds: micros / 1_000_000,
      nanos: ((micros % 1_000_000) * NANOS_PER_MICRO) as u32,
    }
  }

  /// Builds a duration from whole nanoseconds.
  public const func from_nanos(nanos: u64) -> Duration {
    Duration {
      seconds: nanos / NANOS_PER_SEC,
      nanos: (nanos % NANOS_PER_SEC) as u32,
    }
  }

  /// Builds a duration from whole minutes, or `Option::None` on overflow.
  public func from_mins(minutes: u64) -> Option<Duration> {
    if minutes > U64_MAX / SECS_PER_MINUTE {
      return Option::None;
    }
    Option::Some(Duration::from_secs(minutes * SECS_PER_MINUTE))
  }

  /// Builds a duration from whole hours, or `Option::None` on overflow.
  public func from_hours(hours: u64) -> Option<Duration> {
    if hours > U64_MAX / SECS_PER_HOUR {
      return Option::None;
    }
    Option::Some(Duration::from_secs(hours * SECS_PER_HOUR))
  }

  /// Builds a duration from whole days, or `Option::None` on overflow.
  public func from_days(days: u64) -> Option<Duration> {
    if days > U64_MAX / SECS_PER_DAY {
      return Option::None;
    }
    Option::Some(Duration::from_secs(days * SECS_PER_DAY))
  }

  /// Builds a duration from a seconds and nanoseconds pair.
  ///
  /// Returns `Option::None` when `nanos` is one second or more: accepting it
  /// would break the normalized representation every other operation relies
  /// on.
  public func new(seconds: u64, nanos: u32) -> Option<Duration> {
    if nanos >= NANOS_PER_SEC as u32 {
      return Option::None;
    }
    Option::Some(Duration { seconds: seconds, nanos: nanos })
  }

  /// Returns the whole seconds.
  public func as_secs(self: *Duration) -> u64 {
    (*self).seconds
  }

  /// Returns the nanoseconds that do not fill a whole second.
  public func subsec_nanos(self: *Duration) -> u32 {
    (*self).nanos
  }

  /// Returns the milliseconds that do not fill a whole second.
  public func subsec_millis(self: *Duration) -> u32 {
    (*self).nanos / 1_000_000
  }

  /// Returns the microseconds that do not fill a whole second.
  public func subsec_micros(self: *Duration) -> u32 {
    (*self).nanos / 1_000
  }

  /// Returns the whole duration in milliseconds, truncated.
  public func as_millis(self: *Duration) -> u128 {
    ((*self).seconds as u128) * 1_000 + (((*self).nanos / 1_000_000) as u128)
  }

  /// Returns the whole duration in microseconds, truncated.
  public func as_micros(self: *Duration) -> u128 {
    ((*self).seconds as u128) * 1_000_000 + (((*self).nanos / 1_000) as u128)
  }

  /// Returns the whole duration in nanoseconds.
  public func as_nanos(self: *Duration) -> u128 {
    ((*self).seconds as u128) * (NANOS_PER_SEC as u128) + ((*self).nanos as u128)
  }

  /// Returns the duration in seconds as a floating-point value.
  ///
  /// The conversion rounds, so a duration that is not exactly representable
  /// loses precision. Use `as_nanos` when the exact value matters.
  public func as_secs_f64(self: *Duration) -> f64 {
    ((*self).seconds as f64) + (((*self).nanos as f64) / 1_000_000_000.0)
  }

  /// Reports whether the duration is zero.
  public func is_zero(self: *Duration) -> bool {
    (*self).seconds == 0 && (*self).nanos == 0
  }

  /// Adds two durations, or returns `Option::None` on overflow.
  public func checked_add(self: *Duration, other: Duration) -> Option<Duration> {
    if (*self).seconds > U64_MAX - other.seconds {
      return Option::None;
    }
    let mut seconds = (*self).seconds + other.seconds;
    let mut nanos = (*self).nanos + other.nanos;
    if nanos >= NANOS_PER_SEC as u32 {
      if seconds == U64_MAX {
        return Option::None;
      }
      seconds += 1;
      nanos -= NANOS_PER_SEC as u32;
    }
    Option::Some(Duration { seconds: seconds, nanos: nanos })
  }

  /// Subtracts `other`, or returns `Option::None` when it is larger.
  public func checked_sub(self: *Duration, other: Duration) -> Option<Duration> {
    if (*self).seconds < other.seconds {
      return Option::None;
    }
    if (*self).seconds == other.seconds && (*self).nanos < other.nanos {
      return Option::None;
    }
    let mut seconds = (*self).seconds - other.seconds;
    let nanos = if (*self).nanos >= other.nanos {
      (*self).nanos - other.nanos
    } else {
      seconds -= 1;
      (*self).nanos + (NANOS_PER_SEC as u32) - other.nanos
    };
    Option::Some(Duration { seconds: seconds, nanos: nanos })
  }

  /// Multiplies by `factor`, or returns `Option::None` on overflow.
  public func checked_mul(self: *Duration, factor: u32) -> Option<Duration> {
    let total = self.as_nanos() * (factor as u128);
    if total > MAX_NANOS {
      return Option::None;
    }
    Option::Some(from_nanos_u128(total))
  }

  /// Divides by `divisor`, truncating, or returns `Option::None` when it is
  /// zero.
  public func checked_div(self: *Duration, divisor: u32) -> Option<Duration> {
    if divisor == 0 {
      return Option::None;
    }
    Option::Some(from_nanos_u128(self.as_nanos() / (divisor as u128)))
  }

  /// Adds two durations, saturating at `Duration::max()`.
  public func saturating_add(self: *Duration, other: Duration) -> Duration {
    match self.checked_add(other) {
      Option::Some(value) => value,
      Option::None => Duration::max(),
    }
  }

  /// Subtracts `other`, saturating at zero.
  public func saturating_sub(self: *Duration, other: Duration) -> Duration {
    match self.checked_sub(other) {
      Option::Some(value) => value,
      Option::None => Duration::zero(),
    }
  }

  /// Multiplies by `factor`, saturating at `Duration::max()`.
  public func saturating_mul(self: *Duration, factor: u32) -> Duration {
    match self.checked_mul(factor) {
      Option::Some(value) => value,
      Option::None => Duration::max(),
    }
  }
}

/// A moment in UTC, measured from the UNIX epoch.
///
/// The pair is normalized like `Duration`: `nanos` is below one second, so every
/// value has exactly one representation. The type never reads a clock; the
/// hosted `std::time::now` samples the system clock and returns it.
///
/// The epoch is 1970-01-01T00:00:00Z, and the calendar is the proleptic
/// Gregorian one every ISO 8601 consumer expects. Leap seconds are not
/// represented: the day counter divides evenly, like Rust and Go.
public struct Timestamp {
  seconds: u64,
  nanos: u32,
}

impl Copy for Timestamp {}

impl Default for Timestamp {
  func default() -> Timestamp {
    Timestamp::unix_epoch()
  }
}

impl Timestamp {
  /// Returns the UNIX epoch, 1970-01-01T00:00:00Z.
  public const func unix_epoch() -> Timestamp {
    Timestamp { seconds: 0, nanos: 0 }
  }

  /// Builds a timestamp from a seconds and nanoseconds pair.
  ///
  /// Returns `Option::None` when `nanos` is one second or more.
  public func from_unix(seconds: u64, nanos: u32) -> Option<Timestamp> {
    if nanos >= NANOS_PER_SEC as u32 {
      return Option::None;
    }
    Option::Some(Timestamp { seconds: seconds, nanos: nanos })
  }

  /// Returns the whole seconds since the epoch.
  public func unix_seconds(self: *Timestamp) -> u64 {
    (*self).seconds
  }

  /// Returns the nanoseconds below one second.
  public func subsec_nanos(self: *Timestamp) -> u32 {
    (*self).nanos
  }

  /// Returns the milliseconds below one second.
  public func subsec_millis(self: *Timestamp) -> u32 {
    (*self).nanos / 1_000_000
  }

  /// Returns the whole moment as nanoseconds since the epoch.
  public func to_unix_nanos(self: *Timestamp) -> u128 {
    ((*self).seconds as u128) * (NANOS_PER_SEC as u128) + ((*self).nanos as u128)
  }

  /// Writes `YYYY-MM-DDTHH:MM:SS.mmmZ` in UTC.
  ///
  /// The form is a profile of ISO 8601 and RFC 3339: four-digit years, a `T`
  /// separator, and a `Z` designator, so the result is unambiguous and sorts
  /// lexicographically. Fractional seconds keep three digits; sub-millisecond
  /// precision stays available through `subsec_nanos`.
  ///
  /// The writer renders into a fixed stack buffer before one `write_all`, so a
  /// partial write never leaves half a timestamp in the sink.
  public func write_iso8601(self: *Timestamp, sink: *mut dyn Write) -> Result<(), WriteError> {
    let mut storage: [u8; 48] = [0u8; 48];
    let mut buffer = TextBuffer::new(&mut storage[..]);
    if !write_iso8601_text(&mut buffer, *self).is_ok() {
      return Result::Err(WriteError::Overflow);
    }
    match buffer.as_str() {
      Option::Some(text) => sink.write_all(text.as_bytes()),
      Option::None => Result::Err(WriteError::Overflow),
    }
  }
}

/// One proleptic Gregorian date.
struct CivilDate {
  year: u64,
  month: u64,
  day: u64,
}

/// Converts days since the UNIX epoch into a Gregorian date.
///
/// The algorithm is the constant-time days-from-civil inverse: it shifts the
/// epoch to March 1st so the leap day lands at the end of the year, then
/// recovers the year, the day of the year, and the month with integer
/// divisions only.
func civil_from_days(days: u64) -> CivilDate {
  let shifted = days + 719_468u64;
  let era = shifted / 146_097u64;
  let day_of_era = shifted % 146_097u64;
  let year_of_era =
    (day_of_era - day_of_era / 1_460u64 + day_of_era / 36_524u64 - day_of_era / 146_096u64)
    / 365u64;
  let day_of_year =
    day_of_era - (365u64 * year_of_era + year_of_era / 4u64 - year_of_era / 100u64);
  let month_index = (5u64 * day_of_year + 2u64) / 153u64;
  let day = day_of_year - (153u64 * month_index + 2u64) / 5u64 + 1u64;
  let month = if month_index < 10u64 { month_index + 3u64 } else { month_index - 9u64 };
  let year = year_of_era + era * 400u64 + (if month <= 2u64 { 1u64 } else { 0u64 });
  CivilDate { year: year, month: month, day: day }
}

/// Writes the ISO 8601 text for a timestamp into a text buffer.
func write_iso8601_text(buffer: *mut TextBuffer, value: Timestamp) -> Result<(), Error> {
  let days = value.seconds / SECS_PER_DAY;
  let day_seconds = value.seconds % SECS_PER_DAY;
  let date = civil_from_days(days);
  write_padded(buffer, date.year, 4)?;
  buffer.write_text("-")?;
  write_padded(buffer, date.month, 2)?;
  buffer.write_text("-")?;
  write_padded(buffer, date.day, 2)?;
  buffer.write_text("T")?;
  write_padded(buffer, day_seconds / 3_600u64, 2)?;
  buffer.write_text(":")?;
  write_padded(buffer, (day_seconds % 3_600u64) / 60u64, 2)?;
  buffer.write_text(":")?;
  write_padded(buffer, day_seconds % 60u64, 2)?;
  buffer.write_text(".")?;
  write_padded(buffer, (value.nanos / 1_000_000) as u64, 3)?;
  buffer.write_text("Z")
}

/// Builds a duration from a nanosecond count that already fits.
func from_nanos_u128(nanos: u128) -> Duration {
  Duration {
    seconds: (nanos / (NANOS_PER_SEC as u128)) as u64,
    nanos: (nanos % (NANOS_PER_SEC as u128)) as u32,
  }
}

/// Accepts the layout parameters a rendered duration supports.
///
/// A duration renders as text, so it takes alignment, width, and precision but
/// rejects the numeric-only flags.
func text_spec_supports(spec: Spec) -> bool {
  if spec.zero || spec.alternate {
    return false;
  }
  match spec.sign {
    Sign::Default => true,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

/// A byte cursor over caller-owned storage.
///
/// The formatting helpers write into a stack array, so a duration renders
/// without an allocator. A request that does not fit fails instead of writing
/// past the storage.
struct TextBuffer {
  storage: *mut [u8],
  length: usize,
}

impl TextBuffer {
  func new(storage: *mut [u8]) -> TextBuffer {
    TextBuffer { storage: storage, length: 0 }
  }

  func write_bytes(self: *mut TextBuffer, bytes: *[u8]) -> Result<(), Error> {
    let capacity = (*self).storage.len();
    let length = (*self).length;
    if bytes.len() > capacity - length {
      return Result::Err(Error::WriteFailed);
    }
    let mut index: usize = 0;
    while index < bytes.len() {
      (*self).storage[length + index] = bytes[index];
      index += 1;
    }
    (*self).length = length + bytes.len();
    Result::Ok(())
  }

  func write_text(self: *mut TextBuffer, text: *str) -> Result<(), Error> {
    self.write_bytes(text.as_bytes())
  }

  func as_str(self: *TextBuffer) -> Option<*str> {
    from_utf8(&(*self).storage[0..(*self).length])
  }
}

/// Writes an unsigned decimal integer into a text buffer.
func write_u64(buffer: *mut TextBuffer, value: u64) -> Result<(), Error> {
  let mut digits: [u8; 20] = [0u8; 20];
  let mut count: usize = 0;
  let mut rest = value;
  if rest == 0 {
    digits[0] = '0'.to_u32() as u8;
    count = 1;
  }
  while rest != 0 {
    digits[count] = ('0'.to_u32() as u8) + ((rest % 10) as u8);
    count += 1;
    rest = rest / 10;
  }
  let mut out: [u8; 20] = [0u8; 20];
  let mut index: usize = 0;
  while index < count {
    out[index] = digits[count - 1 - index];
    index += 1;
  }
  buffer.write_bytes(&out[0..count])
}

/// Writes an unsigned decimal integer padded with leading zeros to `width`.
func write_padded(buffer: *mut TextBuffer, value: u64, width: usize) -> Result<(), Error> {
  let mut digits: [u8; 20] = [0u8; 20];
  let mut count: usize = 0;
  let mut rest = value;
  if rest == 0 {
    digits[0] = '0'.to_u32() as u8;
    count = 1;
  }
  while rest != 0 {
    digits[count] = ('0'.to_u32() as u8) + ((rest % 10) as u8);
    count += 1;
    rest = rest / 10;
  }
  let mut out: [u8; 20] = [0u8; 20];
  let padding = if count < width { width - count } else { 0 };
  let mut index: usize = 0;
  while index < padding {
    out[index] = '0'.to_u32() as u8;
    index += 1;
  }
  let mut digit_index: usize = 0;
  while digit_index < count {
    out[index] = digits[count - 1 - digit_index];
    index += 1;
    digit_index += 1;
  }
  buffer.write_bytes(&out[0..index])
}

/// Writes the compact human form of a duration.
///
/// The unit follows the magnitude: `ns`, `us`, `ms`, or `s`. A fractional part
/// appears only when it is non-zero, and it is truncated to three digits, so
/// `1.000000001s` renders as `1.000s`. Use the developer form when the exact
/// nanoseconds matter.
func write_human(buffer: *mut TextBuffer, value: Duration) -> Result<(), Error> {
  let seconds = value.seconds;
  let nanos = value.nanos;
  if seconds != 0 {
    write_u64(buffer, seconds)?;
    if nanos != 0 {
      buffer.write_text(".")?;
      write_padded(buffer, (nanos / 1_000_000) as u64, 3)?;
    }
    return buffer.write_text("s");
  }
  if nanos == 0 {
    return buffer.write_text("0s");
  }
  if nanos >= 1_000_000 {
    write_u64(buffer, (nanos / 1_000_000) as u64)?;
    let rest = nanos % 1_000_000;
    if rest != 0 {
      buffer.write_text(".")?;
      write_padded(buffer, (rest / 1_000) as u64, 3)?;
    }
    return buffer.write_text("ms");
  }
  if nanos >= 1_000 {
    write_u64(buffer, (nanos / 1_000) as u64)?;
    let rest = nanos % 1_000;
    if rest != 0 {
      buffer.write_text(".")?;
      write_padded(buffer, rest as u64, 3)?;
    }
    return buffer.write_text("us");
  }
  write_u64(buffer, nanos as u64)?;
  buffer.write_text("ns")
}

/// Writes the exact developer form of a duration.
func write_developer(buffer: *mut TextBuffer, value: Duration) -> Result<(), Error> {
  buffer.write_text("Duration { seconds: ")?;
  write_u64(buffer, value.seconds)?;
  buffer.write_text(", nanos: ")?;
  write_u64(buffer, value.nanos as u64)?;
  buffer.write_text(" }")
}

impl Format<Human> for Duration {
  func fmt(self: *Duration, f: *mut Formatter) -> Result<(), Error> {
    let mut storage: [u8; 80] = [0u8; 80];
    let mut buffer = TextBuffer::new(&mut storage[..]);
    write_human(&mut buffer, *self)?;
    match buffer.as_str() {
      Option::Some(text) => f.text(text),
      Option::None => Result::Err(Error::WriteFailed),
    }
  }

  func supports(self: *Duration, spec: Spec) -> bool {
    text_spec_supports(spec)
  }
}

impl Format<Developer> for Duration {
  func fmt(self: *Duration, f: *mut Formatter) -> Result<(), Error> {
    let mut storage: [u8; 80] = [0u8; 80];
    let mut buffer = TextBuffer::new(&mut storage[..]);
    write_developer(&mut buffer, *self)?;
    match buffer.as_str() {
      Option::Some(text) => f.text(text),
      Option::None => Result::Err(Error::WriteFailed),
    }
  }

  func supports(self: *Duration, spec: Spec) -> bool {
    text_spec_supports(spec)
  }
}
