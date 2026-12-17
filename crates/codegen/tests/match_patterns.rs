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
