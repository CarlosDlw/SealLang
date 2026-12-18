// Struct and variant patterns match through references without an explicit
// dereference. A `Copy` field binds by value. A non-`Copy` field binds by
// reference instead of moving out of storage the reference only borrows: a
// shared reference binds `*T` and an exclusive one binds `*mut T`. Binding
// modifiers (`mut`, `ref`, `ref mut`) and explicit `&`/`&mut` patterns control
// local mutability and borrow kind without changing that default.

struct Point {
  x: i32,
  y: i32,
}

enum Shape {
  Point,
  Pair(i32, i32),
  Label { value: i32 },
}

func manhattan(point: *Point) -> i32 {
  match point {
    Point { x: ref horizontal, y } => *horizontal + y,
  }
}

// A `..` rest ignores every field the arm does not use, also through a
// reference.
func abscissa(point: *Point) -> i32 {
  match point {
    Point { x, .. } => x,
  }
}

struct Token {
  value: i32,
}

enum MaybeToken {
  Empty,
  Full(Token),
}

// The payload is not `Copy`, so `token` binds as `*Token` and is read through
// an explicit dereference.
func token_value(value: *MaybeToken) -> i32 {
  match value {
    MaybeToken::Empty => 0,
    MaybeToken::Full(token) => (*token).value,
  }
}

// Explicit `&mut` peels the outer reference, and `ref mut` binds the payload
// exclusively so it can be written through the binding.
func replace_token(value: *mut MaybeToken, next: i32) -> i32 {
  match value {
    &mut MaybeToken::Empty => 0,
    &mut MaybeToken::Full(ref mut token) => {
      (*token).value = next;
      (*token).value
    }
  }
}

func shape_value(shape: *Shape) -> i32 {
  match shape {
    Shape::Point => 0,
    Shape::Pair(left, right) => left + right,
    Shape::Label { value } => value,
  }
}

func main() -> i32 {
  let point = Point { x: 3, y: 4 };
  let pair = Shape::Pair(17, 10);
  let label = Shape::Label { value: 5 };
  let mut maybe = MaybeToken::Full(Token { value: 10 });
  let chosen = match true {
    mut selected => {
      selected = false;
      selected
    },
  };
  if chosen { return 0; }
  manhattan(&point)
    + shape_value(&pair)
    + shape_value(&label)
    + abscissa(&point)
    + token_value(&maybe)
    + replace_token(&mut maybe, 9)
}
