// A generic declaration may give its trailing type parameters a default.
// The default is written after the bounds, must form a suffix, and is filled
// when a type position or a written turbofish omits the argument.
//
// A bare expression path still infers its arguments; only a written turbofish
// is completed from the defaults. A trait default may mention `Self`, and an
// impl header can omit it.

struct Pair<T, U = i32> {
  first: T,
  second: U,
}

impl<T, U> Pair<T, U> {
  func new(first: T, second: U) -> Pair<T, U> {
    Pair { first: first, second: second }
  }
}

enum Maybe<T, E = ()> {
  Some(T),
  None,
}

type PairAlias<T = bool> = Pair<T>;

trait Add<Rhs = Self> {
  func add(self: *Self, other: Rhs) -> Self;
}

struct Point {
  x: i32,
}

impl Add for Point {
  func add(self: *Point, other: Point) -> Point {
    Point { x: (*self).x + other.x }
  }
}

func discard(value: Maybe<bool>) -> i32 {
  0
}

func main() -> i32 {
  // The type annotation and the partial turbofish both omit `U`.
  let literal: Pair<bool> = Pair::<bool> { first: true, second: 14 };
  let associated: Pair<bool> = Pair::<bool>::new(true, 20);

  // The enum default is the unit type; the alias default is `bool`.
  let variant: Maybe<bool> = Maybe::<bool>::Some(true);
  let unit: Maybe<bool> = Maybe::<bool>::None;
  let alias: Pair<bool> = PairAlias::<bool> { first: true, second: 5 };

  // `impl Add for Point` omits `Rhs`, whose trait default is `Self`.
  let first = Point { x: 1 };
  let second = Point { x: 2 };
  let sum = first.add(second);

  literal.second + associated.second + alias.second + sum.x
    + discard(variant) + discard(unit)
}
