//! Runtime behavior of destructuring bindings, `let ... else`, and parameter
//! patterns.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

const TOKEN: &str = "\
struct Token { tag: i32 } \
impl Drop for Token { \
    func drop(self: *mut Token) { \
        unsafe { COUNT = COUNT * 10 + (*self).tag; } \
    } \
} \
static mut COUNT: i32 = 0;";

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
fn let_patterns_and_let_else_run_at_runtime() {
    assert_runs(
        "destructuring-let",
        r#"
struct Point { x: i32, y: i32 }
enum Slot { Empty, Full(i32) }

func main() -> i32 {
  let (left, right) = (20, 22);
  if left + right != 42 { return 1; }
  let Point { x, y } = Point { x: 40, y: 2 };
  if x + y != 42 { return 2; }
  let (0, n) | (n, 0) = (0, 42) else { return 3; };
  if n != 42 { return 4; }

  let present = Slot::Full(42);
  let Slot::Full(value) = present else { return 5; };
  if value != 42 { return 6; }

  let absent = Slot::Empty;
  let Slot::Full(ignored) = absent else { return 42; };
  let _ = ignored;
  return 7;
}
"#,
        42,
    );
}

#[test]
fn parameter_patterns_closures_methods_and_generics_run_at_runtime() {
    assert_runs(
        "destructuring-params",
        r#"
struct Point { x: i32, y: i32 }
struct Pair<T> { first: T, second: T }

trait AddPair {
  func add(self: *Self, Pair { first, second }: Pair<i32>) -> i32 {
    first + second + 30
  }
}

impl AddPair for Point {}

func sum(Point { x, y }: Point) -> i32 { x + y }
func first<T>(Pair { first, second: _ }: Pair<T>) -> T { first }
public func simple(a: i32, b: i32) -> i32 { a + b }

func main() -> i32 {
  if sum(Point { x: 40, y: 2 }) != 42 { return 1; }
  if first(Pair { first: 41, second: 0 }) != 41 { return 2; }
  if first(Pair { first: 42u8, second: 0u8 }) != 42u8 { return 3; }
  if simple(20, 22) != 42 { return 4; }
  let closure = |(a, b): (i32, i32)| a + b;
  if closure((20, 22)) != 42 { return 5; }
  let point = Point { x: 0, y: 0 };
  if point.add(Pair { first: 10, second: 2 }) != 42 { return 6; }
  42
}
"#,
        42,
    );
}

#[test]
fn a_destructured_success_drops_each_field_once() {
    let source = format!(
        "{TOKEN} \
         struct Pair {{ first: Token, second: Token }} \
         func release() {{ \
            let Pair {{ first, second: _ }} = \
              Pair {{ first: Token {{ tag: 1 }}, second: Token {{ tag: 2 }} }}; \
            let _ = first; \
         }} \
         func main() -> i32 {{ release(); unsafe {{ COUNT }} }}"
    );
    assert_runs("destructuring-drop-success", &source, 21);
}

#[test]
fn a_failed_value_subject_drops_before_the_else_block() {
    let source = format!(
        "{TOKEN} \
         func release() {{ \
            let (token, 0) = (Token {{ tag: 1 }}, 1) else {{ \
              unsafe {{ COUNT = COUNT * 10 + 9; }} \
              return; \
            }}; \
            let _ = token; \
         }} \
         func main() -> i32 {{ release(); unsafe {{ COUNT }} }}"
    );
    assert_runs("destructuring-drop-else", &source, 19);
}

#[test]
fn a_parameter_pattern_drops_bindings_before_the_remaining_fields() {
    let source = format!(
        "{TOKEN} \
         struct Pair {{ first: Token, second: Token }} \
         func consume(Pair {{ first, second: _ }}: Pair) -> i32 {{ first.tag }} \
         func main() -> i32 {{ \
            consume(Pair {{ first: Token {{ tag: 1 }}, second: Token {{ tag: 2 }} }}); \
            unsafe {{ COUNT }} \
         }}"
    );
    assert_runs("destructuring-drop-param", &source, 12);
}

#[test]
fn a_let_else_loop_drops_failure_temporaries_and_success_bindings_once() {
    let source = format!(
        "{TOKEN} \
         func release() {{ \
            let mut index = 0; \
            while index < 2 {{ \
              let (token, 0) = (Token {{ tag: 1 }}, index) else {{ \
                index += 1; \
                continue; \
              }}; \
              let _ = token; \
              index += 1; \
            }} \
         }} \
         func main() -> i32 {{ release(); unsafe {{ COUNT }} }}"
    );
    assert_runs("destructuring-drop-loop", &source, 11);
}
