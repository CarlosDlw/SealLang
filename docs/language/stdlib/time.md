# Time

`core::time` declares `Duration`, a span of time with nanosecond precision, and
`Timestamp`, a moment in UTC. The module is pure data: it never reads a clock,
never allocates, and has no operating-system dependency, so a `core`-only
package can use it for timeouts, budgets, and formatting.

Reading a clock is a hosted concern. `std::time` re-exports both types and adds
`now()`, which samples the system wall clock and returns a `Timestamp`;
`Instant`, an opaque monotonic reading; and `ClockError`, the failure of a
clock read. See [Reading the clock](#reading-the-clock) and
[Monotonic instants](#monotonic-instants).

The chapter covers `Duration` first, then [`Timestamp`](#timestamps), the
[ISO 8601 renderer](#iso-8601), the hosted wall clock, and monotonic instants.

```seal
use core::time::Duration;

func main() -> i32 {
  let timeout = Duration::from_millis(1_500);
  println!("{} {} {}", timeout.as_secs(), timeout.subsec_millis(), timeout.as_nanos());
  println!("{}", timeout);
  0
}
```

```text
1 500 1500000000
1.500s
```

## Representation

```seal
public struct Duration {
  seconds: u64,
  nanos: u32,
}
```

A duration is always normalized: `nanos` is below one second. Two equal spans
therefore have exactly one representation, which is what makes comparison and
arithmetic total. The fields are private; build a value with a constructor and
read it with `as_secs` or `subsec_nanos`.

The largest representable duration is `Duration::max()`, which is
`18_446_744_073_709_551_615` seconds and `999_999_999` nanoseconds.

## Construction

| Function | Result |
|----------|--------|
| `Duration::zero()` | The zero duration |
| `Duration::max()` | The largest representable duration |
| `Duration::nanosecond()`, `microsecond()`, `millisecond()`, `second()`, `minute()`, `hour()`, `day()` | One unit |
| `Duration::from_secs(u64)`, `from_millis(u64)`, `from_micros(u64)`, `from_nanos(u64)` | A duration from a whole-unit count; cannot overflow |
| `Duration::from_mins(u64)`, `from_hours(u64)`, `from_days(u64)` | `Option<Duration>`; `Option::None` when the count does not fit in `u64` seconds |
| `Duration::new(seconds: u64, nanos: u32)` | `Option<Duration>`; `Option::None` when `nanos` is one second or more |

`Duration::new` rejects an unnormalized pair instead of silently carrying it,
because accepting it would break the single-representation invariant every
other operation relies on.

`Duration` is `Copy` and `Default`; the default value is `Duration::zero()`.

## Reading

| Function | Result |
|----------|--------|
| `as_secs()` | Whole seconds as `u64` |
| `subsec_nanos()`, `subsec_millis()`, `subsec_micros()` | The part below one second, as `u32` |
| `as_millis()`, `as_micros()`, `as_nanos()` | The whole span, truncated, as `u128` |
| `as_secs_f64()` | The span in seconds as `f64`; rounds, so use `as_nanos` when the exact value matters |
| `is_zero()` | Whether the span is zero |

## Arithmetic

The language has no operator overloading, so arithmetic is explicit. Every
operation is available in a checked and a saturating form:

| Checked | Saturating | Failure |
|---------|------------|---------|
| `checked_add(Duration)` | `saturating_add` | Overflow clamps to `Duration::max()` |
| `checked_sub(Duration)` | `saturating_sub` | Underflow clamps to `Duration::zero()` |
| `checked_mul(u32)` | `saturating_mul` | Overflow clamps to `Duration::max()` |
| `checked_div(u32)` | — | Division by zero returns `Option::None` |

The checked forms return `Option<Duration>`; `Option::None` means the result is
not representable, never a wrapped value. Division truncates toward zero, so
`Duration::from_nanos(7).checked_div(2)` is three nanoseconds.

```seal
let left = Duration::new(1, 600_000_000).unwrap();
let right = Duration::new(0, 500_000_000).unwrap();
let sum = left.checked_add(right).unwrap();
println!("{} {}", sum.as_secs(), sum.subsec_nanos());   // 2 100000000
println!("{:?}", Duration::max().checked_add(Duration::nanosecond()));
// None
```

## Formatting

`Duration` implements `Format<Human>` and `Format<Developer>` from
`core::fmt`, so `{}` and `{:?}` work in every formatting macro.

The human form picks the unit from the magnitude: `ns`, `us`, `ms`, or `s`. A
fractional part appears only when it is non-zero and is truncated to three
digits:

| Value | Human |
|-------|-------|
| `Duration::zero()` | `0s` |
| `Duration::from_nanos(500)` | `500ns` |
| `Duration::from_nanos(1_500)` | `1.500us` |
| `Duration::from_micros(250)` | `250us` |
| `Duration::from_millis(1)` | `1ms` |
| `Duration::from_micros(1_500)` | `1.500ms` |
| `Duration::second()` | `1s` |
| `Duration::from_millis(1_500)` | `1.500s` |
| `Duration::from_nanos(1_000_000_001)` | `1.000s` |

The last row is the documented truncation: the human form keeps milliseconds,
so a span of one second and one nanosecond renders as `1.000s`. The developer
form keeps the exact value:

```seal
println!("{}", Duration::from_millis(1_500));             // 1.500s
println!("{:?}", Duration::new(1, 500_000_000).unwrap()); // Duration { seconds: 1, nanos: 500000000 }
println!("{:.3}", Duration::from_millis(1_500));          // 1.5
```

Both presentations accept alignment, width, and precision, and reject the
numeric-only flags (`+`, space, `0`, `#`). Precision truncates the rendered
text, so `{:.3}` on `1.500s` writes `1.5`.

Rendering writes into a fixed stack buffer and never allocates, so a duration
can be formatted in a `core`-only package and inside a logger that must not
allocate.

## Timestamps

```seal
public struct Timestamp {
  seconds: u64,
  nanos: u32,
}
```

A timestamp is the pair of whole seconds and sub-second nanoseconds since the
UNIX epoch, 1970-01-01T00:00:00Z. The fields are private and the pair is
normalized like a duration, so `subsec_nanos` is always below one second and
every moment has exactly one representation.

The calendar is the proleptic Gregorian one, which is what every ISO 8601
consumer expects. Leap seconds are not represented: the day counter divides
evenly, the same choice Rust and Go make.

| Function | Result |
|----------|--------|
| `Timestamp::unix_epoch()` | The epoch, 1970-01-01T00:00:00Z; a `const` function |
| `Timestamp::from_unix(seconds: u64, nanos: u32)` | `Option<Timestamp>`; `Option::None` when `nanos` is one second or more |
| `unix_seconds()` | Whole seconds since the epoch, as `u64` |
| `subsec_nanos()`, `subsec_millis()` | The part below one second, as `u32` |
| `to_unix_nanos()` | The whole moment as `u128`, so no pair of fields is lost to overflow |

`Timestamp` is `Copy` and `Default`; the default value is the epoch.

## ISO 8601

`write_iso8601` writes `YYYY-MM-DDTHH:MM:SS.mmmZ` in UTC. The form is a profile
of ISO 8601 and RFC 3339: four-digit years, a `T` separator, and a `Z`
designator, so the result is unambiguous and sorts lexicographically.

```seal
use std::io::FixedBuffer;
use std::io::Write;
use std::time::Timestamp;

func main() -> i32 {
  let moment = Timestamp::from_unix(1_709_164_799, 123_456_789).unwrap();
  let mut storage: [u8; 48] = [0u8; 48];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  let mut pointer = &mut sink;
  let erased: *mut dyn Write = &mut pointer;
  match moment.write_iso8601(erased) {
    Result::Ok(_) => println!("{}", sink.as_str().unwrap()),
    Result::Err(_) => println!("overflow"),
  }
  0
}
```

```text
2024-02-28T23:59:59.123Z
```

Fractional seconds keep exactly three digits, and a sub-millisecond remainder is
truncated, not rounded: the renderer takes `subsec_millis`. The exact value stays
available through `subsec_nanos`. A moment before the epoch is not representable,
because `seconds` is unsigned.

The renderer formats into a 48-byte stack buffer and issues a single `write_all`,
so a failed write never leaves half a timestamp in the sink. It returns
`Result<(), WriteError>`: the error comes from the sink, and the renderer itself
cannot overflow a 48-byte buffer.

## Reading the clock

```seal
use std::time::now;

func main() -> i32 {
  let moment = now();
  println!("{} {}", moment.unix_seconds(), moment.subsec_nanos());
  0
}
```

`now()` reads `CLOCK_REALTIME` through one runtime hook, `seal_clock_now`, and
returns a normalized `Timestamp`. It belongs to `std`, so a `core`-only or
freestanding target cannot select it: such a target has no clock and receives
one from its environment instead.

The call panics when the operating system cannot read the clock. That is a broken
process rather than a recoverable condition, and returning a fabricated time
would hide the failure in every log line that follows. A negative field or an
unnormalized nanosecond field is also rejected instead of being converted into a
fabricated timestamp.

The wall clock is not a stopwatch. The operating system disciplines it, so it can
move backwards or jump forwards; measure elapsed time with a duration taken from
a monotonic source instead of subtracting two timestamps.

## Monotonic instants

```seal
public struct Instant {
  seconds: u64,
  nanos: u32,
}
```

`Instant` is a reading from the system's monotonic clock. It is not a
`Timestamp`: its origin is arbitrary, it has no calendar meaning, and it cannot
be converted to a UTC date. Its fields are private and normalized, so only
differences between two instants from the same process are meaningful. `Instant`
is `Copy`, `Clone`, `PartialEq`, and `Eq`; it deliberately does not implement
`Default`, because an instant without a clock reading has no meaningful default
value.

| Function | Result |
|----------|--------|
| `Instant::try_now()` | `Result<Instant, ClockError>`; reads selector 1 of `seal_clock_now` |
| `Instant::now()` | `Instant`; convenience form that panics on a clock failure |
| `checked_duration_since(earlier: Instant)` | `Option<Duration>`; `Option::Some` with a non-negative duration when `earlier` is not later than `self`, including zero for equal readings; `Option::None` when `earlier` is later |

`try_now()` uses the same runtime hook as `now()` with the monotonic selector
(`CLOCK_MONOTONIC` on POSIX and the performance counter on Windows). It returns
`ClockError::Unavailable` when the runtime call fails and
`ClockError::InvalidReading` when the call succeeds but returns a negative field
or a nanoseconds field of one second or more. It never converts an invalid
reading into a fabricated instant.

`Instant::now()` panics with a distinct message for each of those two errors,
following the failure style of `std::time::now()`. Use `try_now()` when the
failure must be handled instead of stopping the process.

`checked_duration_since` subtracts the readings field by field, borrowing one
second when needed. A later `earlier` returns `Option::None` rather than a
negative duration or a silent clamp to zero. `ClockError` implements
`Format<Human>` and `Format<Developer>` and has a `message()` method, so both
`{}` and `{:?}` are usable in diagnostics.

```seal
use std::time::Instant;

func main() -> i32 {
  let start = Instant::try_now().unwrap();
  let end = Instant::now();
  match end.checked_duration_since(start) {
    Option::Some(elapsed) => println!("{} ns", elapsed.as_nanos()),
    Option::None => println!("clock moved backwards"),
  }
  0
}
```
