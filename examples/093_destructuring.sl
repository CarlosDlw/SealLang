// Patterns bind values in `let`, `let ... else`, parameters, closures, and
// trait default methods. This tour covers tuples, structs, enums, references,
// aliases, generics, `Self`, a custom DST prefix, and a diverging failure path.
// The documented result is 42.

struct Point {
  x: i32,
  y: i32,
}

struct Pair<T> {
  left: T,
  right: T,
}

enum Maybe {
  Some(i32),
  None,
}

type Coords = (i32, i32);

trait Score {
  func base() -> i32;

  func total((left, right): Coords) -> i32 {
    left * right + Self::base()
  }
}

struct Marker {}

impl Score for Marker {
  func base() -> i32 {
    1
  }
}

impl Pair<i32> {
  func sum(Self { left, right }: Self) -> i32 {
    left + right
  }
}

func add_pair((left, right): Coords) -> i32 {
  left + right
}

func apply(function: func((i32, i32)) -> i32, pair: Coords) -> i32 {
  function(pair)
}

func unwrap_or(maybe: Maybe, fallback: i32) -> i32 {
  let Maybe::Some(value) = maybe else {
    return fallback;
  };
  value
}

struct View<T: ?Sized> {
  head: i32,
  tail: T,
}

func boundary_sum(view: *View<[i32]>) -> i32 {
  let View { head, ref tail } = view;
  if tail.len() > 0 {
    head + tail[0]
  } else {
    head
  }
}

func main() -> i32 {
  let pair = (20, 22);
  let (left, right) = pair;
  if left + right != 42 {
    return 1;
  }

  let point = Point { x: 5, y: 7 };
  let Point { x, ref y } = point;
  if x + *y != 12 {
    return 2;
  }

  if add_pair(pair) != 42 {
    return 3;
  }

  let add = |(a, b): Coords| a + b;
  if add((6, 8)) != 14 {
    return 4;
  }
  if apply(|(a, b)| a + b, (9, 3)) != 12 {
    return 5;
  }

  if unwrap_or(Maybe::Some(7), 0) != 7 || unwrap_or(Maybe::None, 9) != 9 {
    return 6;
  }
  let Maybe::Some(found) = Maybe::Some(7) else {
    return 7;
  };
  if found != 7 || x != 5 {
    return 8;
  }

  let wrapped = Pair { left: 1, right: 2 };
  let other = Pair { left: 3, right: 4 };
  let Pair { left: first, right: second } = wrapped;
  if first + second != 3 {
    return 9;
  }
  if Pair::<i32>::sum(other) != 7 {
    return 10;
  }

  if Marker::total((5, 7)) != 36 {
    return 11;
  }

  let storage = View { head: 4, tail: [5, 6] };
  let view: *View<[i32]> = &storage;
  if boundary_sum(view) != 9 {
    return 12;
  }

  let (mut total, ref bonus) = (36, 6);
  total += *bonus;
  if total != 42 {
    return 13;
  }
  total
}
