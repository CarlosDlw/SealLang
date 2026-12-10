// Coverage for the panic family of macros: `assert!`, `assert_eq!`,
// `assert_ne!`, `debug_assert!`, and `matches!`.
//
// Every case here succeeds, so the program runs to the end and returns zero. A
// case that fails stops the run with status 101 and a report naming the line
// that called the macro, which a program cannot check from inside: the driver
// tests build those programs and observe the status and the report.

use std::string::String;

@derive(Developer)
struct Point {
  x: i32,
  y: i32,
}

func always_true(value: i32) -> bool {
  value > 0
}

func main() -> i32 {
  // A passing assertion formats nothing: the message only runs on the failing
  // path.
  assert!(1 < 2);
  assert!(always_true(3), "the helper answers for positive values");
  assert!(1 < 2, "the literal message, with {holes}", holes = 2);

  // The bare form names the condition as the caller wrote it, which is only
  // read when the assertion fails.
  let limit = 5;
  assert!(limit > 9 || limit < 9);

  // Equality compares through the operator, so a place is borrowed and stays
  // usable afterwards.
  let mut count = 3;
  assert_eq!(count, 3);
  assert_ne!(count, 4, "the count is still {count}", count = count);
  count = 4;
  assert_eq!(count, 4);

  // Strings compare by value, and the report formats them the same way the
  // developer presentation does.
  let name: String = String::from_str("seal").unwrap();
  assert_eq!(name.as_str(), "seal");
  assert_ne!(name.as_str(), "Seal");

  // A derived struct compares field by field, in declaration order.
  let point = Point { x: 1, y: 2 };
  let same = Point { x: 1, y: 2 };
  assert_eq!(point, same);
  assert_ne!(point, Point { x: 2, y: 1 });

  // A call in an operand runs once: the assertion stores the value before it
  // reads the comparison.
  assert_eq!(always_true(4), true);

  // Debug assertions hold for any build; this one is true, so it never reports.
  debug_assert!(1 + 1 == 2);
  debug_assert!(1 + 1 == 2, "checked only when debug assertions run");

  // `matches!` tests a pattern and binds nothing in the caller's scope.
  let value = 5;
  let literal = matches!(value, 5);
  let alternative = matches!(value, 1 | 5);
  let guarded = matches!(value, candidate if candidate > 4);
  let wildcard = matches!(value, _);
  let some: Option<i32> = Option::Some(3);
  let variant = matches!(some, Option::Some(inner) if inner == 3);
  let none: Option<i32> = Option::None;
  let empty = matches!(none, Option::None);

  literal.to_i32()
    + alternative.to_i32()
    + guarded.to_i32()
    + wildcard.to_i32()
    + variant.to_i32()
    + empty.to_i32()
    - 6
}
