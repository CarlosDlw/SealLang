//! Type checking of pattern bindings, `let ... else`, and parameter patterns.

use seal_def::DefId;
use seal_hir::{Body, Hir, PatternKind};
use seal_ty::TyId;

use crate::TypeckResults;

use super::support::{Fixture, check_clean, check_errors, function, ty_text_with};

fn binding_named(fixture: &Fixture, body: &Body, name: &str) -> DefId {
    body.patterns()
        .iter()
        .find_map(|pattern| match &pattern.kind {
            PatternKind::Binding {
                name: symbol, def, ..
            } if fixture.symbol(*symbol) == name => Some(*def),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no pattern binding named `{name}`"))
}

fn local_ty_text(fixture: &Fixture, hir: &Hir, results: &TypeckResults, def: DefId) -> String {
    let ty: TyId = results
        .local_ty(def)
        .unwrap_or_else(|| panic!("local {def:?} has no type"));
    ty_text_with(fixture, hir, ty)
}

#[test]
fn structural_let_patterns_cover_aggregates_and_references() {
    let source = r#"
struct Point { x: i32, y: i32 }
struct Token { value: i32 }
struct Wrapper<T> { value: T }
enum Option { None, Some(i32) }
union Bits { integer: u32, float: f32 }
type PointAlias = Point;

func structs(point: Point, wrapper: Wrapper<i32>) -> i32 {
  let Point { x, y } = point;
  let Wrapper { value } = wrapper;
  x + y + value
}

func aliases(alias: PointAlias) -> i32 {
  let PointAlias { x, y } = alias;
  x + y
}

func tuples_and_units() -> i32 {
  let (first, second) = (1, 2);
  let () = ();
  first + second
}

func arrays(values: [i32; 3]) -> i32 {
  let [first, middle, last] = values;
  first + middle + last
}

func slices(values: *[i32]) -> i32 {
  let [first, .., last] = values else { return 0; };
  first + last
}

func refs(token: Token, pointer: *mut Token) -> i32 {
  let Token { ref value } = token;
  let Token { value: ref mut slot } = pointer;
  *slot = *slot + 1;
  *value + *slot
}

func optionals(option: Option) -> i32 {
  let Option::Some(inner) = option else { return 0; };
  inner
}

func unions() -> u32 {
  let bits = Bits { integer: 4u32 };
  let Bits { integer } = bits;
  integer
}

func main() -> i32 {
  let optional = Option::Some(2);
  let point = Point { x: 1, y: 2 };
  let numbers = [1, 2, 3];
  let mut token = Token { value: 6 };
  let result = structs(point, Wrapper { value: 3 });
  aliases(point) + result + tuples_and_units() + arrays([1, 2, 3])
    + slices(&numbers) + refs(Token { value: 5 }, &mut token)
    + optionals(optional) + unions() as i32
}
"#;
    let (fixture, hir, results) = check_clean(source);
    let total_patterns: usize = hir
        .bodies()
        .iter()
        .map(|body| body.patterns().iter().count())
        .sum();
    assert!(total_patterns > 10);

    let (_, slices_body) = function(&fixture, &hir, "slices");
    let first = binding_named(&fixture, slices_body, "first");
    assert_eq!(local_ty_text(&fixture, &hir, &results, first), "i32");

    let (_, refs_body) = function(&fixture, &hir, "refs");
    let value = binding_named(&fixture, refs_body, "value");
    let slot = binding_named(&fixture, refs_body, "slot");
    assert_eq!(local_ty_text(&fixture, &hir, &results, value), "*i32");
    assert_eq!(local_ty_text(&fixture, &hir, &results, slot), "*mut i32");
}

#[test]
fn methods_trait_defaults_and_expected_signature_closures_accept_patterns() {
    let source = r#"
struct Point { x: i32, y: i32 }

trait Combine {
  func combine(self: *Self, other: Point) -> i32;
  func default_combine(self: *Self, Point { x, y }: Point) -> i32 {
    x + y
  }
}

impl Combine for Point {
  func combine(self: *Point, Point { x, y }: Point) -> i32 {
    (*self).x + x + y
  }
}

impl Point {
  func sum(self: *Point, Self { x, y }: Self) -> i32 {
    (*self).x + x + y
  }
}

func apply(function: func(Point) -> i32) -> i32 {
  function(Point { x: 1, y: 2 })
}

func main() -> i32 {
  let point = Point { x: 3, y: 4 };
  let annotated = |Point { x, y }: Point| x + y;
  let expected = apply(|Point { x, y }| x + y);
  point.combine(point) + point.default_combine(point) + point.sum(point)
    + annotated(point) + expected
}
"#;
    let (fixture, hir, results) = check_clean(source);
    let (_, main) = function(&fixture, &hir, "main");
    let annotated = binding_named(&fixture, main, "annotated");
    assert_eq!(
        local_ty_text(&fixture, &hir, &results, annotated),
        "closure"
    );

    let fixture = Fixture::new(
        r#"
struct Point { x: i32, y: i32 }
func main() {
  let mismatched: func(i32) -> i32 = |Point { x, y }: Point| x + y;
  let _ = mismatched;
}
"#,
    );
    let _ = fixture.check(64);
    fixture.expect("E3094", "does not match the expected");
}

#[test]
fn refutable_let_patterns_report_e3161_with_witnesses() {
    let source = r#"
enum Option { None, Some(i32) }
struct Flag { on: bool }
func variant(option: Option) {
  let Option::Some(value) = option;
}
func literal(value: bool) {
  let true = value;
}
func nested(flag: Flag) {
  let Flag { on: true } = flag;
}
func combined(option: Option) {
  let Option::Some(1) | Option::Some(2) = option;
}
"#;
    let (fixture, _, _) = check_errors(source);
    fixture.expect(
        "E3161",
        "refutable pattern in `let` binding: the value `Option::None` is not covered",
    );
    fixture.expect_help("E3161", "use `let ... else { ... }`");
    fixture.expect(
        "E3161",
        "refutable pattern in `let` binding: the value `false` is not covered",
    );
    fixture.expect(
        "E3161",
        "refutable pattern in `let` binding: the value `Flag { on: false }` is not covered",
    );

    let fixture = Fixture::new("func main(value: (i32, i32, i32)) { let (a, b) = value; }");
    let _ = fixture.check(64);
    fixture.expect(
        "E3037",
        "this tuple pattern has 2 element(s), but the tuple has 3",
    );

    let fixture = Fixture::new("func main(values: [i32; 3]) { let [a, b] = values; }");
    let _ = fixture.check(64);
    fixture.expect(
        "E2049",
        "this pattern has 2 element(s), but the array has 3",
    );
}

#[test]
fn refutable_parameter_and_closure_patterns_report_e3162_and_e3163() {
    let source = r#"
enum Option { None, Some(i32) }
func function(Option::Some(value): Option) -> i32 { value }
func main() {
  let closure = |Option::Some(value): Option| value;
}
"#;
    let (fixture, _, _) = check_errors(source);
    fixture.expect(
        "E3162",
        "refutable pattern in parameter of type `Option`: the value `Option::None` is not covered",
    );
    fixture.expect_help(
        "E3162",
        "accept the whole value and match it inside the body",
    );
    fixture.expect(
        "E3163",
        "refutable pattern in closure parameter of type `Option`: the value `Option::None` is not covered",
    );
    fixture.expect_help(
        "E3163",
        "accept the whole value and match it inside the closure body",
    );
}

#[test]
fn let_else_accepts_every_diverging_failure_block() {
    let source = r#"
enum Option { None, Some(i32) }
func main(option: Option, values: [Option; 2]) -> i32 {
  let Option::Some(value) = option else { return 0; };
  let Option::Some(other) = option else { panic("missing"); };
  let Option::Some(third) = option else { exit(1); };
  let Option::Some(tail) = option else {
    if value > 0 { return 0; } else { panic("negative"); }
  };
  let mut total = value + other + third + tail;
  for current in values {
    let Option::Some(inner) = current else { break; };
    total += inner;
  }
  while true {
    let Option::Some(inner) = option else { continue; };
    total += inner;
    break;
  }
  total
}
"#;
    check_clean(source);
}

#[test]
fn let_else_rejects_fallthrough_and_isolates_failure_scope() {
    let source = r#"
enum Option { None, Some(i32) }
func empty(option: Option) {
  let Option::Some(value) = option else {};
}
func unit(option: Option) {
  let Option::Some(value) = option else { () };
}
func branch(option: Option) {
  let Option::Some(value) = option else { if true { return; } };
}
"#;
    let (fixture, _, _) = check_errors(source);
    let e3164: Vec<_> = fixture
        .diagnostics()
        .into_iter()
        .filter(|diagnostic| diagnostic.code().map(|code| code.as_str()) == Some("E3164"))
        .collect();
    assert_eq!(e3164.len(), 3, "each fallthrough else block is rejected");
    fixture.expect("E3164", "the `else` block of a `let` binding must diverge");
    fixture.expect_help("E3164", "call `panic(...)`");

    let (fixture, _, _) = check_errors(
        r#"
enum Option { None, Some(i32) }
func main(option: Option) -> i32 {
  let Option::Some(value) = option else { return value; };
  value
}
"#,
    );
    fixture.expect("E2002", "cannot find `value` in this scope");

    let (fixture, _, _) = check_errors(
        r#"
enum Option { None, Some(i32) }
func main(option: Option) {
  let Option::Some(first) = option else { break; };
  let Option::Some(second) = option else { continue; };
}
"#,
    );
    fixture.expect("E2003", "`break` outside of a loop");
    fixture.expect("E2004", "`continue` outside of a loop");

    let _ = check_clean(
        r#"
enum Option { None, Some(i32) }
func main(option: Option) -> i32 {
  let Option::Some(value) = option else {
    let fallback = match option { Option::None => 0, Option::Some(other) => other };
    return fallback;
  };
  value
}
"#,
    );

    // A diverging initializer never reaches the pattern test. The bindings are
    // still usable for type checking, and the else block must diverge on its own.
    check_clean(
        r#"
enum Option { None, Some(i32) }
func main() -> i32 {
  let value = return 0;
  value
}
func structural() -> i32 {
  let Option::Some(value) = panic("unreachable") else { return 0; };
  value
}
"#,
    );
    let fixture = Fixture::new(
        r#"
enum Option { None, Some(i32) }
func main() -> i32 {
  let Option::Some(value) = panic("unreachable") else {};
  value
}
"#,
    );
    let _ = fixture.check(64);
    fixture.expect("E3164", "the `else` block of a `let` binding must diverge");
}

#[test]
fn let_else_keeps_the_intact_place_for_the_failure_block() {
    let source = r#"
enum Option { None, Some(i32) }
func main(option: Option) -> i32 {
  let Option::Some(value) = option else {
    return match option { Option::None => 0, Option::Some(other) => other };
  };
  value
}
"#;
    check_clean(source);

    let fixture = Fixture::new(
        r#"
struct Payload { value: i32 }
enum Option { None, Some(Payload) }
func consume(option: Option) -> i32 { 0 }
func main(option: Option) -> i32 {
  let Option::Some(payload) = option else { return 0; };
  consume(option)
}
"#,
    );
    let _ = fixture.check(64);
    fixture.expect("E3011", "`option` is possibly uninitialized");
}

#[test]
fn let_without_initializer_requires_one_binding_and_stays_uninitialized() {
    let source = r#"
func main() -> i32 {
  let value: i32;
  let mut other: i32;
  value = 1;
  other = 2;
  other = other + 1;
  value + other
}
"#;
    check_clean(source);

    let fixture = Fixture::new("func main() { let value: i32; value + 1; }");
    let _ = fixture.check(64);
    fixture.expect("E3011", "`value` is possibly uninitialized");

    let fixture = Fixture::new(
        r#"
struct Point { x: i32, y: i32 }
func main() {
  let (first, second): (i32, i32);
  let _: i32;
  let Point { x, y }: Point;
}
"#,
    );
    let _ = fixture.check(64);
    let codes: Vec<_> = fixture
        .diagnostics()
        .iter()
        .filter_map(|diagnostic| diagnostic.code().map(|code| code.as_str().to_owned()))
        .collect();
    assert_eq!(
        codes.iter().filter(|code| code == &"E3165").count(),
        3,
        "each non-binding initializerless pattern is rejected: {codes:?}"
    );
    fixture.expect("E3165", "a `let` without an initializer must bind one name");
    fixture.expect_help("E3165", "add an initializer");

    let fixture = Fixture::new("func main() { let value; }");
    let _ = fixture.check(64);
    fixture.expect("E1007", "needs a type or an initializer");
    assert!(
        !fixture.codes().iter().any(|code| code == "E3165"),
        "a missing annotation does not cascade to E3165"
    );
}

#[test]
fn let_pattern_ownership_tracks_wildcards_partial_moves_and_drop() {
    check_clean(
        r#"
struct Token { value: i32 }
func keep(token: Token) -> i32 {
  let _ = token;
  token.value
}
"#,
    );
    check_clean(
        r#"
struct Token { value: i32 }
struct Pair { first: Token, second: Token }
func partial(pair: Pair) -> i32 {
  let Pair { first, second: _ } = pair;
  first.value + pair.second.value
}
"#,
    );
    let (fixture, _, _) = check_errors(
        r#"
struct Token { value: i32 }
struct Pair { first: Token, second: Token }
func partial(pair: Pair) -> i32 {
  let Pair { first, second: _ } = pair;
  first.value + pair.first.value
}
"#,
    );
    fixture.expect("E3011", "`pair.first` was moved");

    let (fixture, _, _) = check_errors(
        r#"
struct Token { value: i32 }
struct Pair { first: Token, second: Token }
func whole(pair: Pair) -> Pair {
  let Pair { first, second: _ } = pair;
  let _ = first;
  pair
}
"#,
    );
    fixture.expect("E3011", "`pair` is possibly uninitialized");

    let (fixture, _, _) = check_errors(
        r#"
struct Token { value: i32 }
func moved(token: Token) -> Token {
  let whole = token;
  let _ = whole;
  token
}
"#,
    );
    fixture.expect("E3011", "`token` was moved and cannot be used again");
}

#[test]
fn copied_bindings_do_not_move_and_union_facts_flow_to_bindings() {
    check_clean(
        r#"
struct CopyPoint { x: i32, y: i32 }
func use(point: CopyPoint) -> i32 {
  let CopyPoint { x, y } = point;
  let CopyPoint { x: x2, y: y2 } = point;
  x + y + x2 + y2
}
"#,
    );

    check_clean(
        r#"
union Bits { integer: u32, float: f32 }
func active() -> u32 {
  let bits = Bits { integer: 7u32 };
  let Bits { integer } = bits;
  integer
}
"#,
    );
    let (fixture, _, _) = check_errors(
        r#"
union Bits { integer: u32, float: f32 }
func inactive() -> f32 {
  let bits = Bits { integer: 7u32 };
  let Bits { float } = bits;
  float
}
"#,
    );
    fixture.expect("E3110", "matching `float` requires an `unsafe` block");
}

#[test]
fn closure_pattern_parameters_infer_types_and_reject_unknown_inference() {
    let source = r#"
struct Point { x: i32, y: i32 }
func main() -> i32 {
  let explicit = |Point { x, y }: Point| x + y;
  let expected: func(Point) -> i32 = |Point { x, y }| x + y;
  let point = Point { x: 2, y: 3 };
  explicit(point) + expected(point)
}
"#;
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let expected = binding_named(&fixture, body, "expected");
    assert_eq!(
        local_ty_text(&fixture, &hir, &results, expected),
        "func(Point) -> i32"
    );

    let (fixture, _, _) = check_errors("func main() { let closure = |Point { x, y }| x + y; }");
    fixture.expect(
        "E3094",
        "cannot infer the type of the closure parameter pattern",
    );
    fixture.expect_help("E3094", "annotate the parameter");
}

#[test]
fn custom_dst_patterns_bind_the_prefix_by_ref_and_reject_unsized_values() {
    let dst = "struct SliceBox<T: ?Sized> { head: i32, tail: T }";
    let source = format!(
        "{dst}
         func prefix(value: *SliceBox<[i32]>) -> i32 {{
           let SliceBox {{ head, ref tail }} = value;
           let _ = tail;
           head
         }}
         func mutable(value: *mut SliceBox<[i32]>) -> i32 {{
           let SliceBox {{ head, ref mut tail }} = value;
           let _ = tail;
           head
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "prefix");
    let tail = binding_named(&fixture, body, "tail");
    assert_eq!(local_ty_text(&fixture, &hir, &results, tail), "*[i32]");
    let (_, mutation) = function(&fixture, &hir, "mutable");
    let tail = binding_named(&fixture, mutation, "tail");
    assert_eq!(local_ty_text(&fixture, &hir, &results, tail), "*mut [i32]");

    let fixture = Fixture::new(&format!(
        "{dst} func main(value: *SliceBox<[i32]>) {{ let SliceBox {{ tail, .. }} = *value; }}"
    ));
    let _ = fixture.check(64);
    fixture.expect("E3010", "binding cannot have the unsized type");
}

#[test]
fn macro_generated_patterns_keep_bindings_and_type_errors() {
    check_clean(
        r#"
macro pair_pattern -> pat { ($first:pat, $second:pat) => ($first, $second) }
func main() -> i32 {
  let pair_pattern!(left, right) = (1, 2);
  left + right
}
"#,
    );

    let (fixture, _, _) = check_errors(
        r#"
macro one -> pat { () => 1 }
func main(value: i32) {
  let one!() = value;
}
"#,
    );
    fixture.expect("E3161", "refutable pattern in `let` binding");
}
