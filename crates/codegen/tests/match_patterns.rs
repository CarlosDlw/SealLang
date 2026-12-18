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

const TOKEN: &str = "\
struct Token { tag: i32 } \
impl Drop for Token { \
    func drop(self: *mut Token) { \
        unsafe { COUNT = COUNT * 10 + (*self).tag; } \
    } \
} \
static mut COUNT: i32 = 0;";

#[test]
fn non_moving_matches_keep_a_drop_value_usable() {
    let source = format!(
        "{TOKEN} \
         func check() -> i32 {{ \
           let token = Token {{ tag: 7 }}; \
           let first = match token {{ _ => 1 }}; \
           let second = match token {{ _ => 2 }}; \
           let tag = token.tag; \
           if first != 1 {{ return 100; }} \
           if second != 2 {{ return 101; }} \
           tag \
         }} \
         func main() -> i32 {{ \
           if check() != 7 {{ return 1; }} \
           if unsafe {{ COUNT }} != 7 {{ return 2; }} \
           42 \
         }}"
    );
    assert_runs("match-place-non-moving", &source, 42);
}

#[test]
fn literal_matches_read_a_copy_local_without_moving() {
    assert_runs(
        "match-place-copy-literal",
        r#"
func pick(value: i32) -> i32 {
  let matched = match value {
    0 => 10,
    _ => 20,
  };
  value + matched
}

func main() -> i32 {
  if pick(0) != 10 { return 1; }
  if pick(3) != 23 { return 2; }
  42
}
"#,
        42,
    );
}

#[test]
fn a_partial_struct_match_drops_each_field_once() {
    let source = format!(
        "{TOKEN} \
         struct Pair {{ first: Token, second: Token }} \
         func check() -> i32 {{ \
           let pair = Pair {{ first: Token {{ tag: 1 }}, second: Token {{ tag: 2 }} }}; \
           let moved = match pair {{ Pair {{ first, second: _ }} => first }}; \
           let kept = pair.second.tag; \
           if kept != 2 {{ return 99; }} \
           moved.tag + kept \
         }} \
         func main() -> i32 {{ \
           if check() != 3 {{ return 1; }} \
           if unsafe {{ COUNT }} != 12 {{ return 2; }} \
           42 \
         }}"
    );
    assert_runs("match-place-partial-struct", &source, 42);
}

#[test]
fn an_enum_variant_partial_move_drops_remaining_fields() {
    let source = format!(
        "{TOKEN} \
         enum Choice {{ Pack {{ first: Token, second: Token }}, Empty }} \
         func check() -> i32 {{ \
           let choice = Choice::Pack {{ \
             first: Token {{ tag: 1 }}, \
             second: Token {{ tag: 2 }}, \
           }}; \
           let moved = match choice {{ \
             Choice::Pack {{ first, second: _ }} => first, \
             Choice::Empty => Token {{ tag: 9 }}, \
           }}; \
           let tag = moved.tag; \
           if tag != 1 {{ return 99; }} \
           tag \
         }} \
         func main() -> i32 {{ \
           if check() != 1 {{ return 1; }} \
           if unsafe {{ COUNT }} != 12 {{ return 2; }} \
           42 \
         }}"
    );
    assert_runs("match-place-enum-partial", &source, 42);
}

#[test]
fn temporary_match_subjects_and_bindings_drop_once() {
    let source = format!(
        "{TOKEN} \
         struct Pair {{ first: Token, second: Token }} \
         func make_pair() -> Pair {{ \
           Pair {{ first: Token {{ tag: 1 }}, second: Token {{ tag: 2 }} }} \
         }} \
         func inspect_temporary() -> i32 {{ \
           match make_pair() {{ \
             Pair {{ first, second: _ }} => {{ \
               if first.tag != 1 {{ return 99; }} \
             }}, \
           }} \
           unsafe {{ COUNT }} \
         }} \
         func early(pair: Pair) -> i32 {{ \
           match pair {{ \
             Pair {{ first, second: _ }} => {{ \
               return first.tag + 6; \
             }}, \
           }} \
           0 \
         }} \
         func main() -> i32 {{ \
           if inspect_temporary() != 12 {{ return 1; }} \
           unsafe {{ COUNT = 0; }} \
           let pair = Pair {{ \
             first: Token {{ tag: 1 }}, \
             second: Token {{ tag: 2 }}, \
           }}; \
           if early(pair) != 7 {{ return 2; }} \
           if unsafe {{ COUNT }} != 12 {{ return 3; }} \
           42 \
         }}"
    );
    assert_runs("match-place-temporary-drops", &source, 42);
}

#[test]
fn failed_and_successful_if_let_drop_once() {
    let source = format!(
        "{TOKEN} \
         enum Maybe {{ Some(Token), None(Token) }} \
         enum Choice {{ Pack {{ first: Token, second: Token }}, Empty }} \
         func make_pack() -> Choice {{ \
           Choice::Pack {{ first: Token {{ tag: 1 }}, second: Token {{ tag: 2 }} }} \
         }} \
         func failed() -> i32 {{ \
           let value = Maybe::None(Token {{ tag: 5 }}); \
           if let Maybe::Some(token) = value {{ \
             return token.tag; \
           }} \
           0 \
         }} \
         func succeeded() -> i32 {{ \
           if let Choice::Pack {{ first, second: _ }} = make_pack() {{ \
             let value = first.tag; \
             if value != 1 {{ return 99; }} \
           }} else {{ \
             return 98; \
           }} \
           0 \
         }} \
         func main() -> i32 {{ \
           if failed() != 0 {{ return 1; }} \
           if unsafe {{ COUNT }} != 5 {{ return 2; }} \
           unsafe {{ COUNT = 0; }} \
           if succeeded() != 0 {{ return 3; }} \
           if unsafe {{ COUNT }} != 12 {{ return 4; }} \
           42 \
         }}"
    );
    assert_runs("match-place-if-let-drops", &source, 42);
}

#[test]
fn a_non_moving_while_let_keeps_the_loop_value_usable() {
    let source = format!(
        "{TOKEN} \
         enum Option {{ None, Some(Token) }} \
         func check() -> i32 {{ \
           let option = Option::Some(Token {{ tag: 4 }}); \
           let mut iterations = 0; \
           while let Option::Some(_) = option {{ \
             iterations += 1; \
             break; \
           }} \
           let tag = match option {{ \
             Option::Some(token) => token.tag, \
             Option::None => 0, \
           }}; \
           if iterations != 1 {{ return 99; }} \
           tag \
         }} \
         func main() -> i32 {{ \
           if check() != 4 {{ return 1; }} \
           if unsafe {{ COUNT }} != 4 {{ return 2; }} \
           42 \
         }}"
    );
    assert_runs("match-place-while-let", &source, 42);
}

#[test]
fn a_for_pattern_over_an_owned_array_drops_each_field_once() {
    let source = format!(
        "{TOKEN} \
         struct Pair {{ first: Token, second: Token }} \
         func check() -> i32 {{ \
           let pairs = [ \
             Pair {{ first: Token {{ tag: 1 }}, second: Token {{ tag: 2 }} }}, \
             Pair {{ first: Token {{ tag: 3 }}, second: Token {{ tag: 4 }} }}, \
           ]; \
           let mut total = 0; \
           for Pair {{ first, second: _ }} in pairs {{ \
             total += first.tag; \
           }} \
           total \
         }} \
         func main() -> i32 {{ \
           if check() != 4 {{ return 1; }} \
           if unsafe {{ COUNT }} != 1234 {{ return 2; }} \
           42 \
         }}"
    );
    assert_runs("match-place-for-array-partial", &source, 42);
}

#[test]
fn a_while_let_temporary_drops_once_per_iteration() {
    let source = format!(
        "{TOKEN} \
         enum Option {{ None, Some(Token) }} \
         static mut LEFT: i32 = 2; \
         func next() -> Option {{ \
           let remaining = unsafe {{ LEFT }}; \
           if remaining == 0 {{ \
             return Option::None; \
           }} \
           unsafe {{ LEFT = remaining - 1; }} \
           Option::Some(Token {{ tag: remaining }}) \
         }} \
         func check() -> i32 {{ \
           let mut total = 0; \
           while let Option::Some(token) = next() {{ \
             total += token.tag; \
           }} \
           total \
         }} \
         func main() -> i32 {{ \
           if check() != 3 {{ return 1; }} \
           if unsafe {{ COUNT }} != 21 {{ return 2; }} \
           42 \
         }}"
    );
    assert_runs("match-place-while-let-drop", &source, 42);
}

#[test]
fn a_break_in_a_partial_for_pattern_drops_current_and_remaining_once() {
    let source = format!(
        "{TOKEN} \
         struct Pair {{ first: Token, second: Token }} \
         func check() -> i32 {{ \
           let pairs = [ \
             Pair {{ first: Token {{ tag: 1 }}, second: Token {{ tag: 2 }} }}, \
             Pair {{ first: Token {{ tag: 3 }}, second: Token {{ tag: 4 }} }}, \
           ]; \
           let mut total = 0; \
           for Pair {{ first, second: _ }} in pairs {{ \
             total += first.tag; \
             break; \
           }} \
           total \
         }} \
         func main() -> i32 {{ \
           if check() != 1 {{ return 1; }} \
           if unsafe {{ COUNT }} != 1234 {{ return 2; }} \
           42 \
         }}"
    );
    assert_runs("match-place-for-array-break", &source, 42);
}

#[test]
fn binding_and_reference_patterns_mutate_at_runtime() {
    assert_runs(
        "binding-reference-runtime",
        r#"
struct Point { x: i32, y: i32 }

func replace(pointer: *mut i32, value: i32) -> i32 {
  match pointer {
    &mut ref mut slot => {
      *slot = value;
      *slot
    },
  }
}

func main() -> i32 {
  let mut point = Point { x: 1, y: 2 };
  let total = match point {
    Point { ref mut x, ref mut y } => {
      *x = 20;
      *y = 22;
      *x + *y
    },
  };
  if total != 42 { return 1; }
  if point.x != 20 { return 2; }
  if point.y != 22 { return 3; }

  let selected = match true {
    mut value => {
      value = false;
      value
    },
  };
  if selected { return 4; }

  let mut number = 1;
  if replace(&mut number, 42) != 42 { return 5; }
  if number != 42 { return 6; }

  let shared = &number;
  let read = match shared {
    &ref value => *value,
  };
  if read != 42 { return 7; }
  42
}
"#,
        42,
    );
}
