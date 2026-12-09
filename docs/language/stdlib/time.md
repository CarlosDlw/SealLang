# Time

`core::time` declares `Duration`, a span of time with nanosecond precision. The
module is pure data: it never reads a clock, never allocates, and has no
operating-system dependency, so a `core`-only package can use it for timeouts,
budgets, and formatting.

Reading a clock is a hosted concern and does not live here.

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
