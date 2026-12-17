//! Runtime tests for `match` and pattern lowering.
//!
//! Each program returns 42 only when every pattern behavior agrees with the
//! language rules. Programs run at both `-O0` and `-O2`.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

fn assert_runs(name: &str, source: &str, expected: i32) {
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new(name);
        compile(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "{name} returned the wrong value at {opt_level:?}"
        );
    }
}

#[test]
fn an_at_binding_matches_every_alternative_at_runtime() {
    assert_runs(
        "at-or-alternatives",
        r#"
func classify(value: i32) -> i32 {
  match value {
    n @ (1 | 2) => n + 40,
    _ => 0,
  }
}

func main() -> i32 {
  if classify(1) != 41 { return 1; }
  if classify(2) != 42 { return 2; }
  if classify(3) != 0 { return 3; }
  let values: [i32; 3] = [1, 2, 3];
  let mut total = 0;
  for value in values {
    let _ = match value {
      n @ (1 | 2) => { total += n; },
      _ => {},
    };
  }
  if total != 3 { return 4; }
  42
}
"#,
        42,
    );
}

#[test]
fn a_failed_guard_advances_to_the_next_arm_and_runs_once() {
    assert_runs(
        "at-or-guard-once",
        r#"
static mut CALLS: i32 = 0;

func bump() -> bool {
  unsafe { CALLS = CALLS + 1; }
  false
}

func pick(value: i32) -> i32 {
  match value {
    n @ (1 | 1..=5) if bump() => n,
    _ => 7,
  }
}

func main() -> i32 {
  if pick(1) != 7 { return 1; }
  if unsafe { CALLS } != 1 { return 2; }
  if pick(3) != 7 { return 3; }
  if unsafe { CALLS } != 2 { return 4; }
  42
}
"#,
        42,
    );
}

#[test]
fn if_let_while_let_and_for_share_the_at_expansion() {
    assert_runs(
        "at-or-control-flow",
        r#"
func main() -> i32 {
  let mut total = 0;
  let value = 2;
  if let n @ (1 | 2) = value {
    total += n;
  }
  let mut current = 1;
  while let n @ (1 | 2) = current {
    total += n;
    current += 1;
  }
  let flags: [bool; 2] = [true, false];
  let mut count = 0;
  for flag @ (true | false) in flags {
    if flag { count += 1; }
  }
  if total != 5 { return 1; }
  if count != 1 { return 2; }
  42
}
"#,
        42,
    );
}

#[test]
fn generic_match_patterns_run_with_instantiated_types() {
    assert_runs(
        "generic-pattern-runtime",
        r#"
enum Maybe<T> { Just(T), Nothing }
struct Buffer<const N: usize> { data: [u8; N] }
struct Wrapper<T> { value: T }

func classify(value: Maybe<u8>) -> i32 {
  match value {
    Maybe::Just(0..=255) => 1,
    Maybe::Nothing => 0,
  }
}

func inner(wrapper: Wrapper<u8>) -> i32 {
  match wrapper {
    Wrapper { value } => value as i32,
  }
}

func total(buffer: Buffer<2>) -> i32 {
  match buffer {
    Buffer { data: [left, right] } => left as i32 + right as i32,
  }
}

func main() -> i32 {
  let just: Maybe<u8> = Maybe::<u8>::Just(7);
  let nothing: Maybe<u8> = Maybe::<u8>::Nothing;
  if classify(just) != 1 { return 1; }
  if classify(nothing) != 0 { return 2; }
  let wrapper: Wrapper<u8> = Wrapper { value: 20 };
  if inner(wrapper) != 20 { return 3; }
  let buffer: Buffer<2> = Buffer { data: [19, 23] };
  if total(buffer) != 42 { return 4; }
  42
}
"#,
        42,
    );
}

#[test]
fn char_segments_and_i128_ranges_run() {
    assert_runs(
        "char-i128-ranges-runtime",
        r#"
func classify_char(letter: char) -> i32 {
  match letter {
    '\u{0}'..='\u{d7ff}' => 1,
    '\u{e000}'..='\u{10ffff}' => 2,
  }
}

func classify_i128(value: i128) -> i32 {
  match value {
    -170141183460469231731687303715884105728..=-1 => 1,
    0..=170141183460469231731687303715884105727 => 2,
  }
}

func main() -> i32 {
  if classify_char('A') != 1 { return 1; }
  if classify_char('\u{d7ff}') != 1 { return 2; }
  if classify_char('\u{e000}') != 2 { return 3; }
  if classify_char('\u{10ffff}') != 2 { return 4; }
  let minimum: i128 = (-170141183460469231731687303715884105727i128) - 1i128;
  let maximum: i128 = 170141183460469231731687303715884105727i128;
  if classify_i128(minimum) != 1 { return 5; }
  if classify_i128(-1) != 1 { return 6; }
  if classify_i128(0) != 2 { return 7; }
  if classify_i128(maximum) != 2 { return 8; }
  42
}
"#,
        42,
    );
}

#[test]
fn empty_matches_compile_for_uninhabited_types() {
    assert_runs(
        "empty-match-uninhabited",
        r#"
enum Empty {}

func reject(value: Empty) -> i32 {
  match value {}
}

func diverge() -> i32 {
  match panic("never") {}
}

func main() -> i32 {
  42
}
"#,
        42,
    );
}
