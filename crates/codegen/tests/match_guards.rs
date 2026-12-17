//! Runtime tests for `match` guards over non-`Copy` bindings.
//!
//! Each program runs at both `-O0` and `-O2`.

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
fn a_guard_reads_a_non_copy_field_at_runtime() {
    assert_runs(
        "match-guard-non-copy-field",
        r#"
struct Token { value: i32 }
enum Holder { Empty, Full(Token) }

func pick(holder: Holder) -> i32 {
  match holder {
    Holder::Full(token) if token.value > 0 => token.value + 1,
    _ => 0,
  }
}

func main() -> i32 {
  let positive = Holder::Full(Token { value: 41 });
  let negative = Holder::Full(Token { value: -1 });
  if pick(positive) != 42 { return 1; }
  if pick(negative) != 0 { return 2; }
  if pick(Holder::Empty) != 0 { return 3; }
  42
}
"#,
        42,
    );
}

#[test]
fn a_failed_guard_keeps_the_value_intact_and_a_passing_guard_drops_once() {
    assert_runs(
        "match-guard-drop-once",
        r#"
struct Token { tag: i32 }
impl Drop for Token {
  func drop(self: *mut Token) {
    unsafe { COUNT = COUNT * 10 + (*self).tag; }
  }
}
static mut COUNT: i32 = 0;
enum Holder { Empty, Full(Token) }

func fail_guard() -> i32 {
  let holder = Holder::Full(Token { tag: 1 });
  match holder {
    Holder::Full(token) if token.tag < 0 => 100,
    Holder::Full(token) => token.tag,
    Holder::Empty => 101,
  }
}

func pass_guard() -> i32 {
  let holder = Holder::Full(Token { tag: 2 });
  match holder {
    Holder::Full(token) if token.tag > 0 => token.tag,
    _ => 102,
  }
}

func main() -> i32 {
  if fail_guard() != 1 { return 1; }
  if unsafe { COUNT } != 1 { return 2; }
  if pass_guard() != 2 { return 3; }
  if unsafe { COUNT } != 12 { return 4; }
  42
}
"#,
        42,
    );
}

#[test]
fn a_side_effecting_guard_on_an_overlapping_or_pattern_runs_once() {
    assert_runs(
        "match-guard-or-pattern-once",
        r#"
struct Token { tag: i32 }
impl Drop for Token {
  func drop(self: *mut Token) {
    unsafe { COUNT = COUNT * 10 + (*self).tag; }
  }
}
static mut COUNT: i32 = 0;
static mut CALLS: i32 = 0;
enum Holder { Empty, Full(Token), Other(Token) }

func bump_once() -> bool {
  unsafe { CALLS = CALLS + 1; }
  let calls = unsafe { CALLS };
  calls == 1
}

func pick(holder: Holder) -> i32 {
  match holder {
    Holder::Full(token) | Holder::Other(token) if bump_once() => token.tag,
    Holder::Full(_) => 10,
    Holder::Other(_) => 20,
    Holder::Empty => 0,
  }
}

func main() -> i32 {
  let first = Holder::Full(Token { tag: 3 });
  let second = Holder::Other(Token { tag: 4 });
  if pick(first) != 3 { return 1; }
  if pick(second) != 20 { return 2; }
  if unsafe { CALLS } != 2 { return 3; }
  if unsafe { COUNT } != 34 { return 4; }
  42
}
"#,
        42,
    );
}
