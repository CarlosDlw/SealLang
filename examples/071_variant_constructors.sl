// Enum variants can be imported as values and used without the enum qualifier.
// The imported constructor and pattern have the same meaning as `Shape::Circle`.
// The documented result is 0.

use core::option::Option::{Some, None};
use core::result::Result::{Ok, Err};
use root::Shape::{Circle, Empty};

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
  let present: Option<i32> = Some(40);
  let absent: Option<i32> = None;
  let success: Result<i32, i32> = Ok(2);
  let failure: Result<i32, i32> = Err(1);

  let from_present = match present {
    Some(value) => value,
    None => 0,
  };
  let from_absent = match absent {
    Some(_) => 1,
    None => 0,
  };
  let from_success = match success {
    Ok(value) => value,
    Err(_) => 0,
  };
  let from_failure = match failure {
    Ok(_) => 0,
    Err(code) => code,
  };

  if from_present + from_absent + from_success + from_failure != 43 {
    return 1;
  }
  if area(Circle(6)) != 36 {
    return 2;
  }
  if area(Empty) != 0 {
    return 3;
  }
  0
}
