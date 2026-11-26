// Globs import visible names from a module or every variant from an enum.
// An explicit import wins over a glob without a collision. The documented
// result is 0.

use std::prelude::*;
use root::Choice::Some;
use root::Shape::*;

enum Choice {
  Some(i32),
  None,
}

enum Shape {
  Circle(i32),
  Empty,
}

func area(shape: Shape) -> i32 {
  match shape {
    Circle(radius) => radius * radius,
    Empty => 0,
  }
}

func main() -> i32 {
  // `Some` is the explicit `Choice::Some`; `None` comes from the module glob.
  let present = Some(6);
  let absent: Option<i32> = None;
  let shape = Circle(3);

  let total = match present {
    Choice::Some(value) => value,
    Choice::None => 0,
  };
  if !absent.is_none() {
    return 1;
  }
  if total != 6 {
    return 2;
  }
  if area(shape) != 9 {
    return 3;
  }
  0
}
