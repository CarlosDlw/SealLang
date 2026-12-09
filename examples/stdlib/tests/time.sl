// Coverage for the hosted clock: rendering a timestamp as ISO 8601 and reading
// the system wall clock.

use std::io::FixedBuffer;
use std::io::Write;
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
