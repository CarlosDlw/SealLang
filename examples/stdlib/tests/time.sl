// Coverage for the hosted clock: rendering a timestamp as ISO 8601 and reading
// the system wall clock.

use std::fmt::Argument;
use std::fmt::Hole;
use std::fmt::Message;
use std::fmt::Spec;
use std::fmt::format_message;
use std::io::FixedBuffer;
use std::io::Write;
use std::time::ClockError;
use std::time::Instant;
use std::time::Timestamp;
use std::time::now;

/// Renders `value` and compares the ISO 8601 text with `expected`.
func assert_iso(value: Timestamp, expected: *str) {
  let mut storage: [u8; 48] = [0u8; 48];
  let mut sink = FixedBuffer::new(&mut storage[..]);
  let mut pointer = &mut sink;
  let erased: *mut dyn Write = &mut pointer;
  match value.write_iso8601(erased) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("a timestamp fits the fixed buffer"),
  }
  assert_eq(sink.as_str().unwrap(), expected);
}

test func the_unix_epoch_renders_as_iso_8601() {
  assert_iso(Timestamp::unix_epoch(), "1970-01-01T00:00:00.000Z");
}

test func a_leap_day_renders_its_date() {
  assert_iso(
    Timestamp::from_unix(951_782_400u64, 0u32).unwrap(),
    "2000-02-29T00:00:00.000Z",
  );
}

test func the_first_moment_of_a_year_renders_its_date() {
  assert_iso(
    Timestamp::from_unix(1_704_067_200u64, 0u32).unwrap(),
    "2024-01-01T00:00:00.000Z",
  );
}

test func sub_millisecond_precision_truncates_to_three_digits() {
  assert_iso(
    Timestamp::from_unix(1_709_164_799u64, 123_456_789u32).unwrap(),
    "2024-02-28T23:59:59.123Z",
  );
}

test func the_last_second_before_the_year_2100_renders_its_date() {
  assert_iso(
    Timestamp::from_unix(4_102_444_799u64, 0u32).unwrap(),
    "2099-12-31T23:59:59.000Z",
  );
}

test func the_last_32_bit_second_within_range_renders_its_date() {
  assert_iso(
    Timestamp::from_unix(2_147_483_647u64, 999_999_999u32).unwrap(),
    "2038-01-19T03:14:07.999Z",
  );
}

test func from_unix_rejects_a_subsecond_overflow() {
  assert(Timestamp::from_unix(1u64, 1_000_000_000u32).is_none());
}

test func now_reads_a_normalized_wall_clock_time() {
  let moment = now();
  // 2020-01-01T00:00:00Z: a correct clock cannot be older than this.
  assert(moment.unix_seconds() > 1_577_836_800u64);
  assert(moment.subsec_nanos() < 1_000_000_000u32);
}

test func instant_try_now_and_now_return_copyable_monotonic_readings() {
  let first = match Instant::try_now() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the monotonic clock must be readable"),
  };
  let copy = first;
  let zero = first.checked_duration_since(copy);
  match zero {
    Option::Some(value) => assert(value.is_zero()),
    Option::None => panic("an instant is not after itself"),
  }
  let current = Instant::now();
  assert(current.checked_duration_since(first).is_some());
}

test func instant_checked_duration_since_rejects_an_earlier_future_reading() {
  let start = Instant::try_now().unwrap();
  let mut later = start;
  let mut attempts: usize = 0;
  let mut advanced = false;
  while attempts < 1_000_000 {
    later = Instant::now();
    match start.checked_duration_since(later) {
      Option::Some(_) => {
        attempts += 1;
      }
      Option::None => {
        advanced = true;
        break;
      }
    }
  }
  assert(advanced);
  match later.checked_duration_since(start) {
    Option::Some(value) => assert(!value.is_zero()),
    Option::None => panic("a later instant must not precede the start"),
  }
  assert(start.checked_duration_since(later).is_none());
}

test func clock_error_messages_and_formats_are_stable() {
  assert_eq!(ClockError::Unavailable.message(), "the clock is unavailable");
  assert_eq!(
    ClockError::InvalidReading.message(),
    "the clock returned an invalid reading",
  );
  let unavailable = ClockError::Unavailable;
  let human_args = [Argument::human(&unavailable)];
  let human_holes = [Hole {
    start: 0,
    end: 2,
    argument: 0,
    spec: Spec::default(),
  }];
  let human_message = Message {
    literal: "{}",
    holes: &human_holes[..],
    arguments: &human_args[..],
  };
  assert_eq!(
    format_message(&human_message).as_str(),
    "the clock is unavailable",
  );
  let invalid = ClockError::InvalidReading;
  let developer_args = [Argument::developer(&invalid)];
  let developer_holes = [Hole {
    start: 0,
    end: 2,
    argument: 0,
    spec: Spec::default(),
  }];
  let developer_message = Message {
    literal: "{}",
    holes: &developer_holes[..],
    arguments: &developer_args[..],
  };
  assert_eq!(
    format_message(&developer_message).as_str(),
    "ClockError::InvalidReading",
  );
}
