// Method receivers may use the shorthand `self`, `*self`, `*mut self`, and the
// region forms without repeating the receiver type. Inside an implementation,
// `Self` is the concrete self type: it constructs and matches aggregates,
// reaches associated constants and functions, and carries generic arguments.
//
// The documented result is 42.

struct Counter {
  value: i32,
}

struct Pair<T, U> {
  first: T,
  second: U,
}

enum Mode {
  Idle,
  Busy(i32),
}

trait Step {
  const BONUS: i32 = 2;

  func next(*mut self) -> Self;

  func bonus(self: *Self) -> i32 {
    Self::BONUS
  }
}

impl Counter {
  const BASE: i32 = 10;

  func make(value: i32) -> Self {
    Self { value: value }
  }

  func bump(*mut self) {
    (*self).value += Self::BASE;
  }
}

impl Step for Counter {
  func next(*mut self) -> Self {
    (*self).value += 7;
    Self { value: (*self).value }
  }
}

impl<T: Copy, U: Copy> Pair<T, U> {
  func copied(self: *Self) -> Self {
    Self { first: (*self).first, second: (*self).second }
  }
}

impl Mode {
  func busy(code: i32) -> Self {
    Self::Busy(code)
  }

  func idle() -> Self {
    Self::Idle
  }

  func code(self: *Self) -> i32 {
    match self {
      Self::Idle => 0,
      Self::Busy(value) => value,
    }
  }
}

func main() -> i32 {
  let mut counter = Counter::make(5);
  counter.bump();
  let next = counter.next();
  let bonus = next.bonus();

  let pair = Pair { first: 8, second: 4 };
  let copied = pair.copied();
  let pair_total = copied.first + copied.second;

  let mode = Mode::busy(40);
  let idle = Mode::idle().code();

  if bonus == 2 && idle == 0 && pair_total == 12 {
    mode.code() + 2
  } else {
    1
  }
}
