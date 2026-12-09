// `core::time::Duration` is pure data: it normalizes units, reports overflow
// instead of wrapping, and renders without an allocator.

use core::fmt::Argument;
use core::fmt::Error;
use core::fmt::Hole;
use core::fmt::Message;
use core::fmt::Spec;
use core::fmt::write_message;
use core::io::FixedBuffer;
use core::time::Duration;
use core::time::Timestamp;

func format_argument(buffer: *mut FixedBuffer, argument: Argument) -> Result<(), Error> {
  let arguments = [argument];
  let holes = [Hole {
    start: 0,
    end: 2,
    argument: 0,
    spec: Spec::default(),
  }];
  let message = Message {
    literal: "{}",
    holes: &holes[..],
    arguments: &arguments[..],
  };
  write_message(buffer, &message)
}

func assert_human(value: Duration, expected: *str) {
  let mut storage: [u8; 64] = [0u8; 64];
  let mut buffer = FixedBuffer::new(&mut storage[..]);
  format_argument(&mut buffer, Argument::human(&value)).unwrap();
  assert_eq(buffer.as_str().unwrap(), expected);
}

func assert_developer(value: Duration, expected: *str) {
  let mut storage: [u8; 64] = [0u8; 64];
  let mut buffer = FixedBuffer::new(&mut storage[..]);
  format_argument(&mut buffer, Argument::developer(&value)).unwrap();
  assert_eq(buffer.as_str().unwrap(), expected);
}

test func duration_constructors_normalize_every_unit() {
  let millis = Duration::from_millis(1_500);
  assert_eq(millis.as_secs(), 1);
  assert_eq(millis.subsec_millis(), 500);
  assert_eq(millis.subsec_nanos(), 500_000_000);
  assert_eq(millis.as_millis(), 1_500);

  let micros = Duration::from_micros(2_000_001);
  assert_eq(micros.as_secs(), 2);
  assert_eq(micros.subsec_micros(), 1);
  assert_eq(micros.as_micros(), 2_000_001);

  let nanos = Duration::from_nanos(3_000_000_007);
  assert_eq(nanos.as_secs(), 3);
  assert_eq(nanos.subsec_nanos(), 7);
  assert_eq(nanos.as_nanos(), 3_000_000_007);

  assert_eq(Duration::second().as_secs(), 1);
  assert_eq(Duration::minute().as_secs(), 60);
  assert_eq(Duration::hour().as_secs(), 3_600);
  assert_eq(Duration::day().as_secs(), 86_400);
  assert_eq(Duration::from_mins(2).unwrap().as_secs(), 120);
  assert_eq(Duration::from_hours(2).unwrap().as_secs(), 7_200);
  assert_eq(Duration::from_days(2).unwrap().as_secs(), 172_800);
}

test func duration_rejects_an_unnormalized_pair() {
  assert(Duration::new(1, 999_999_999).is_some());
  assert(Duration::new(1, 1_000_000_000).is_none());
  assert(Duration::new(0, 0).unwrap().is_zero());
  assert(Duration::default().is_zero());
  assert(Duration::zero().is_zero());
}

test func duration_checked_arithmetic_carries_and_borrows() {
  let left = Duration::new(1, 600_000_000).unwrap();
  let right = Duration::new(0, 500_000_000).unwrap();
  let sum = left.checked_add(right).unwrap();
  assert_eq(sum.as_secs(), 2);
  assert_eq(sum.subsec_nanos(), 100_000_000);

  let difference = left.checked_sub(right).unwrap();
  assert_eq(difference.as_secs(), 1);
  assert_eq(difference.subsec_nanos(), 100_000_000);

  let borrow = Duration::new(2, 100_000_000).unwrap();
  let borrowed = borrow.checked_sub(right).unwrap();
  assert_eq(borrowed.as_secs(), 1);
  assert_eq(borrowed.subsec_nanos(), 600_000_000);

  assert(Duration::second().checked_sub(Duration::millisecond()).is_some());
  assert(Duration::millisecond().checked_sub(Duration::second()).is_none());
  assert(Duration::new(1, 0).unwrap().checked_sub(Duration::new(1, 1).unwrap()).is_none());
  assert(Duration::max().checked_add(Duration::nanosecond()).is_none());
  assert(Duration::max().checked_sub(Duration::max()).unwrap().is_zero());
}

test func duration_checked_mul_and_div_report_limits() {
  let half = Duration::from_millis(1_500);
  assert_eq(half.checked_mul(2).unwrap().as_secs(), 3);
  assert_eq(half.checked_div(2).unwrap().as_millis(), 750);
  assert(half.checked_div(0).is_none());
  assert(Duration::max().checked_mul(2).is_none());

  let truncated = Duration::from_nanos(7).checked_div(2).unwrap();
  assert_eq(truncated.as_nanos(), 3);
}

test func duration_saturating_arithmetic_clamps() {
  let saturated = Duration::max().saturating_add(Duration::second());
  assert_eq(saturated.as_secs(), Duration::max().as_secs());
  assert_eq(saturated.subsec_nanos(), 999_999_999);

  assert(Duration::second().saturating_sub(Duration::minute()).is_zero());
  assert_eq(Duration::max().saturating_mul(2).as_secs(), Duration::max().as_secs());
}

test func duration_from_larger_units_rejects_overflow() {
  assert(Duration::from_days(18_446_744_073_709_551_615).is_none());
  assert(Duration::from_hours(18_446_744_073_709_551_615).is_none());
  assert(Duration::from_mins(18_446_744_073_709_551_615).is_none());
  assert(Duration::from_days(1).is_some());
}

test func duration_formats_human_by_magnitude() {
  assert_human(Duration::zero(), "0s");
  assert_human(Duration::from_nanos(500), "500ns");
  assert_human(Duration::from_nanos(1_500), "1.500us");
  assert_human(Duration::from_micros(250), "250us");
  assert_human(Duration::from_millis(1), "1ms");
  assert_human(Duration::from_micros(1_500), "1.500ms");
  assert_human(Duration::second(), "1s");
  assert_human(Duration::from_millis(1_500), "1.500s");
  assert_human(Duration::from_nanos(1_000_000_001), "1.000s");
  assert_human(Duration::from_secs(90), "90s");
}

test func timestamp_normalizes_and_reports_its_fields() {
  let epoch = Timestamp::default();
  assert_eq(epoch.unix_seconds(), 0);
  assert_eq(epoch.subsec_nanos(), 0);
  assert_eq(Timestamp::unix_epoch().to_unix_nanos(), 0);

  let moment = Timestamp::from_unix(2, 750_000_000).unwrap();
  assert_eq(moment.unix_seconds(), 2);
  assert_eq(moment.subsec_nanos(), 750_000_000);
  assert_eq(moment.subsec_millis(), 750);
  assert_eq(moment.to_unix_nanos(), 2_750_000_000);
  assert(Timestamp::from_unix(0, 1_000_000_000).is_none());
}

test func duration_formats_the_exact_developer_form() {
  assert_developer(Duration::zero(), "Duration { seconds: 0, nanos: 0 }");
  assert_developer(
    Duration::new(1, 500_000_000).unwrap(),
    "Duration { seconds: 1, nanos: 500000000 }",
  );
  assert_developer(
    Duration::max(),
    "Duration { seconds: 18446744073709551615, nanos: 999999999 }",
  );
}
