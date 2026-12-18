//! End-to-end behavior of shorthand receivers and concrete `Self` values.
//!
//! Each test compiles a real program through every compiler phase and runs
//! the resulting executable at `-O0` and `-O2`.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

fn assert_returns(source: &str, expected: i32) {
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new("self-type");
        compile(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("the program failed at {opt_level:?}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "the program returned the wrong value at {opt_level:?}"
        );
    }
}

#[test]
fn shorthand_receivers_and_self_constructions_run_end_to_end() {
    let source = "\
struct Counter { hits: i32 }
impl Counter {
  func new() -> Self { Self { hits: 0 } }
  func with(hits: i32) -> Self { Self { hits: hits } }
  func peek(*self) -> i32 { (*self).hits }
  func bump(*mut self) { (*self).hits += 1; }
  func add(*mut self, amount: i32) { (*self).hits += amount; }
  func consume(self) -> i32 { self.hits }
  func combine(self, other: Self) -> Self {
    Self { hits: self.hits + other.hits }
  }
}

trait Measure {
  func measure(*self) -> i32;
  func doubled(*self) -> i32 { self.measure() * 2 }
}

impl Measure for Counter {
  func measure(*self) -> i32 { (*self).hits }
}

enum Mode { Idle, Code(i32), Named { value: i32 } }
impl Mode {
  func idle() -> Self { Self::Idle }
  func code(value: i32) -> Self { Self::Code(value) }
  func named(value: i32) -> Self { Self::Named { value: value } }
  func label(self) -> i32 {
    match self {
      Self::Idle => 1,
      Self::Code(value) => value,
      Self::Named { value } => value + 10,
    }
  }
}

struct Pair<T> { left: T, right: T }
impl<T> Pair<T> {
  func make(left: T, right: T) -> Self { Self { left: left, right: right } }
  func swapped(self) -> Self { Self { left: self.right, right: self.left } }
}
impl Pair<i32> {
  func total(*self) -> i32 { (*self).left + (*self).right }
}

union Slot { integer: u32, float: f32 }
impl Slot {
  func from_int(value: u32) -> Self { Self { integer: value } }
}

func main() -> i32 {
  let mut counter = Counter::new();
  counter.bump();
  counter.add(40);
  if counter.peek() != 41 { return 1; }
  if counter.doubled() != 82 { return 2; }
  let combined = counter.combine(Counter::with(1));
  if combined.consume() != 42 { return 3; }
  if Mode::idle().label() != 1 { return 4; }
  if Mode::code(7).label() != 7 { return 5; }
  if Mode::named(3).label() != 13 { return 6; }
  let pair = Pair::make(20, 22);
  if pair.total() != 42 { return 7; }
  let swapped = pair.swapped();
  if swapped.total() != 42 { return 8; }
  if swapped.left != 22 { return 9; }
  let slot = Slot::from_int(5u32);
  if unsafe { slot.integer } != 5u32 { return 10; }
  0
}
";
    assert_returns(source, 0);
}
