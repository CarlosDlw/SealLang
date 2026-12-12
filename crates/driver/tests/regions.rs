//! Region annotations end to end: the contract, the call site, and the errors.
//!
//! The RFC's four motivating programs appear here in their annotated form: the
//! call site stops freezing an owner the result never borrows from. The negative
//! cases pin the exact diagnostic code, so a change in the analysis cannot
//! silently weaken the check.

mod support;

use std::process::Command;

use support::{SourceFile, reject};

/// Compiles `source`, runs the program, and returns its exit status.
fn run(name: &str, source: &str) -> i32 {
    let file = SourceFile::new(name, source);
    let binary = file.path().with_extension("bin");
    let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("build")
        .arg(file.path())
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("the compiler runs");
    assert!(
        build.status.success(),
        "{name}: the program did not build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary)
        .output()
        .expect("the built program runs");
    let _ = std::fs::remove_file(&binary);
    run.status
        .code()
        .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
}

#[test]
fn a_question_mark_over_a_result_that_carries_a_borrow_compiles() {
    // `?` binds the success field and returns the error field. The success
    // field borrows `bag`; the error field holds nothing of it. Reading the
    // error field must not carry that borrow out of the frame, so the failure
    // path of a correct function is not an escape.
    let status = run(
        "borrowed_payload",
        r#"
enum Failure {
  Bad(*str),
}

struct Bag {
  value: i32,
}

struct View<'a> {
  target: *'a Bag,
}

impl Bag {
  func view<'a>(self: *'a Bag) -> View<'a> {
    View { target: self }
  }

  func chain<'a>(self: *'a Bag, other: View<'a>) -> Result<View<'a>, Failure> {
    Result::Ok(other)
  }
}

func build() -> Result<(), Failure> {
  let bag = Bag { value: 1 };
  let view = bag.view();
  let again = bag.chain(view)?;
  let _ = again;
  Result::Ok(())
}

func main() -> i32 {
  match build() {
    Result::Ok(()) => 0,
    Result::Err(_) => 1,
  }
}
"#,
    );
    assert_eq!(status, 0, "the error field of the result carries no borrow");
}

#[test]
fn an_annotated_result_borrows_only_its_region() {
    let status = run(
        "second_annotated",
        r#"
func second<'b>(x: *i32, y: *'b i32) -> *'b i32 {
  y
}

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  let p = second(&a, &b);
  a = 5;
  *p
}
"#,
    );
    assert_eq!(status, 2, "the result borrows from `b` only");
}

#[test]
fn a_method_result_borrows_only_its_receiver() {
    let status = run(
        "method_annotated",
        r#"
struct Holder { value: i32 }

impl Holder {
  func pick<'a>(self: *'a Holder, other: *i32) -> *'a i32 {
    &(*self).value
  }
}

func main() -> i32 {
  let h = Holder { value: 3 };
  let mut other = 4;
  let p = (&h).pick(&other);
  other = 9;
  *p
}
"#,
    );
    assert_eq!(status, 3, "the result borrows from the receiver only");
}

#[test]
fn a_static_result_does_not_freeze_its_argument() {
    let status = run(
        "static_result",
        r#"
func name_of<'a>(other: *'a i32) -> *'static str {
  "constant"
}

func main() -> i32 {
  let mut other = 4;
  let s = name_of(&other);
  other = 9;
  s.len() as i32 - 8
}
"#,
    );
    assert_eq!(status, 0, "a static result keeps no loan from the argument");
}

#[test]
fn an_elided_error_payload_does_not_freeze_a_borrowed_local() {
    // The error type carries a reference whose region is elided where the type
    // is declared, so no signature that mentions it can name the region. The
    // callee returns no reference at all, and the carrier therefore holds no
    // loan: leaving the frame with it is not an escape.
    let status = run(
        "elided_error_payload",
        r#"
enum Error {
  Name(*str),
}

struct Bag {
  raw: i32,
}

func plain_free(bag: *Bag) -> Result<(), Error> {
  let _ = bag;
  Result::Ok(())
}

func make() -> Bag {
  Bag { raw: 1 }
}

func build() -> Result<(), Error> {
  let bag = make();
  let _ = plain_free(&bag)?;
  Result::Ok(())
}

func main() -> i32 {
  let outcome = build();
  match outcome {
    Result::Ok(()) => 0,
    Result::Err(_) => 1,
  }
}
"#,
    );
    assert_eq!(status, 0, "the callee returns no reference to keep alive");
}

#[test]
fn an_unannotated_result_follows_the_body() {
    // The union rule covers a callee with no body in this unit. With a body,
    // the returned argument decides: here the result continues `y`, so `a` is
    // free as soon as the call returns.
    let status = run(
        "union_rule",
        r#"
func second(x: *i32, y: *i32) -> *i32 {
  let _ = x; y
}

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  let p = second(&a, &b);
  a = 5;
  *p
}
"#,
    );
    assert_eq!(status, 2, "the result borrows from `b` only");
    // The same signature that returns `x` keeps the first argument's loan.
    reject(
        "union_rule_borrowed",
        r#"
func second(x: *i32, y: *i32) -> *i32 {
  let _ = y; x
}

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  let p = second(&a, &b);
  a = 5;
  *p
}
"#,
        "E5001",
        "cannot assign to `a`",
    );
}

#[test]
fn returning_the_other_named_region_is_rejected() {
    let output = reject(
        "wrong_region",
        r#"
func first<'a, 'b>(x: *'a i32, y: *'b i32) -> *'a i32 {
  y
}

func main() -> i32 {
  let mut a = 1;
    let mut b = 2;
  *first(&a, &b)
}
"#,
        "E5018",
        "borrows from `'b`",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("the result type promises `'a`"),
        "the diagnostic names the promised region: {stderr}"
    );
}

#[test]
fn a_parameter_without_a_region_cannot_satisfy_a_named_result() {
    reject(
        "unnamed_parameter",
        r#"
func f<'a>(x: *i32) -> *'a i32 {
  x
}

func main() -> i32 {
  let mut a = 1;
  *f(&a)
}
"#,
        "E5017",
        "which the result type does not name",
    );
}

#[test]
fn promising_static_while_returning_a_shorter_region_is_rejected() {
    reject(
        "static_promise",
        r#"
func bad<'a>(x: *'a i32) -> *'static i32 {
  x
}

func main() -> i32 {
  let mut a = 1;
  *bad(&a)
}
"#,
        "E5021",
        "the result promises `'static`",
    );
}

#[test]
fn an_outlives_bound_is_accepted_and_checked_at_the_call() {
    let status = run(
        "widen_ok",
        r#"
func widen<'a, 'b: 'a>(x: *'a i32, y: *'b i32) -> *'a i32 {
  y
}

func main() -> i32 {
  let mut a = 1;
  *widen(&a, &a)
}
"#,
    );
    assert_eq!(status, 1);

    reject(
        "widen_bad",
        r#"
func widen<'a, 'b: 'a>(x: *'a i32, y: *'b i32) -> *'a i32 {
  y
}

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  *widen(&a, &b)
}
"#,
        "E5019",
        "does not satisfy `'b: 'a`",
    );
}

#[test]
fn a_region_name_must_be_declared() {
    reject(
        "undeclared_region",
        r#"
func f<'a>(x: *'b i32) -> *'a i32 {
  x
}

func main() -> i32 {
  let mut a = 1;
  *f(&a)
}
"#,
        "E3144",
        "the region `'b` is not declared",
    );
}

#[test]
fn an_unused_region_parameter_is_rejected() {
    reject(
        "unused_region",
        r#"
func f<'a>(x: *i32) -> i32 {
  *x
}

func main() -> i32 {
  let a = 1;
  f(&a)
}
"#,
        "E3146",
        "the region parameter `'a` is unused",
    );
}

#[test]
fn a_duplicate_region_parameter_is_rejected() {
    reject(
        "duplicate_region",
        r#"
func f<'a, 'a>(x: *'a i32) -> *'a i32 {
  x
}

func main() -> i32 {
  let mut a = 1;
  *f(&a)
}
"#,
        "E3147",
        "is declared twice",
    );
}

#[test]
fn static_cannot_be_declared_as_a_parameter() {
    reject(
        "static_parameter",
        r#"
func f<'static>(x: *'static i32) -> *'static i32 {
  x
}

func main() -> i32 {
  let mut a = 1;
  *f(&a)
}
"#,
        "E3149",
        "cannot be declared as a region parameter",
    );
}

#[test]
fn an_inferred_result_with_several_inputs_is_ambiguous() {
    reject(
        "infer_result",
        r#"
func f(x: *i32, y: *i32) -> *'_ i32 {
  x
}

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  *f(&a, &b)
}
"#,
        "E3145",
        "is ambiguous",
    );
}

#[test]
fn a_raw_pointer_cannot_carry_a_region() {
    reject(
        "raw_region",
        r#"
func f<'a>(x: *raw 'a i32) -> i32 {
  0
}

func main() -> i32 {
  f(0 as *raw i32)
}
"#,
        "E3148",
        "a raw pointer cannot carry a region",
    );
}

// An aggregate lists its regions positionally, and every field promises the
// region at its position. These cases pin the read of a field, the two ways a
// field receives a value, and the region shapes the phase covers: a struct, an
// enum payload, a union field, an alias, and a method of an annotated `impl`.

#[test]
fn a_field_borrow_is_read_through_the_aggregate_region() {
    let status = run(
        "held_field",
        r#"
struct Held<'a> {
  value: *'a i32,
}

func wrap<'a>(value: *'a i32) -> Held<'a> {
  Held { value: value }
}

func read<'a>(held: *'a Held<'a>) -> *'a i32 {
  (*held).value
}

func main() -> i32 {
  let mut x = 7;
  let held = wrap(&x);
  *read(&held)
}
"#,
    );
    assert_eq!(status, 7, "the field carries the aggregate's region");
}

#[test]
fn a_field_initialized_from_another_region_is_rejected() {
    let output = reject(
        "held_wrong_field",
        r#"
struct Held<'a> {
  value: *'a i32,
}

func bad<'a>(v: *'a i32) -> Held<'a> {
  let mut local = 3;
  Held { value: &local }
}

func main() -> i32 {
  let mut a = 1;
  let h = bad(&a);
  *h.value
}
"#,
        "E5020",
        "holds a borrow the aggregate does not name",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("this value promises 'a"),
        "the diagnostic names the promise: {stderr}"
    );
}

#[test]
fn a_field_assigned_from_another_region_is_rejected() {
    let output = reject(
        "held_field_write",
        r#"
struct Held<'a> {
  value: *'a i32,
}

func overwrite<'a, 'b>(x: *'a i32, y: *'b i32) -> *'a i32 {
  let mut h = Held { value: x };
  h.value = y;
  h.value
}

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  *overwrite(&a, &b)
}
"#,
        "E5020",
        "assigned here",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("holds a value from `'b`"),
        "the diagnostic names the borrow the assignment carries: {stderr}"
    );
}

#[test]
fn a_promised_static_field_accepts_a_literal_and_rejects_a_frame_borrow() {
    let status = run(
        "static_field_ok",
        r#"
struct Name<'a> {
  text: *'a str,
}

func name_of<'a>(other: *'a i32) -> Name<'static> {
  Name::<'static> { text: "constant" }
}

func main() -> i32 {
  let mut other = 4;
  let name = name_of(&other);
  other = 9;
  name.text.len() as i32 - 8
}
"#,
    );
    assert_eq!(
        status, 0,
        "a literal satisfies the promise and freezes nothing"
    );

    let output = reject(
        "static_field_bad",
        r#"
struct Held<'a> {
  value: *'a i32,
}

func bad() -> Held<'static> {
  let mut local = 1;
  Held::<'static> { value: &local }
}

func main() -> i32 {
  let h = bad();
  *h.value
}
"#,
        "E5020",
        "this value promises 'static",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("such as a literal or a constant"),
        "the help names what satisfies a static promise: {stderr}"
    );
}

#[test]
fn field_regions_stay_independent() {
    let status = run(
        "pair_regions",
        r#"
struct Pair<'a, 'b> {
  first: *'a i32,
  second: *'b i32,
}

func first_only<'a, 'b>(x: *'a i32, y: *'b i32) -> *'a i32 {
  let pair = Pair { first: x, second: y };
  pair.first
}

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  let p = first_only(&a, &b);
  b = 20;
  *p
}
"#,
    );
    assert_eq!(status, 1, "the read names `'a` only, so `b` stays free");
}

#[test]
fn reading_the_other_field_region_is_rejected() {
    reject(
        "pair_wrong_field",
        r#"
struct Pair<'a, 'b> {
  first: *'a i32,
  second: *'b i32,
}

func wrong<'a, 'b>(x: *'a i32, y: *'b i32) -> *'a i32 {
  let pair = Pair { first: x, second: y };
  pair.second
}

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  *wrong(&a, &b)
}
"#,
        "E5018",
        "borrows from `'b`",
    );
}

#[test]
fn an_enum_payload_carries_the_enum_region() {
    let status = run(
        "enum_region",
        r#"
enum Slot<'a> {
  Empty,
  Full(*'a i32),
}

func take<'a>(value: *'a i32) -> Slot<'a> {
  Slot::<'a>::Full(value)
}

func first<'a>(slot: Slot<'a>) -> *'a i32 {
  match slot {
    Slot::Full(value) => value,
    Slot::Empty => panic("empty"),
  }
}

func main() -> i32 {
  let mut x = 6;
  *first(take(&x))
}
"#,
    );
    assert_eq!(status, 6, "the payload carries the enum's region");
}

#[test]
fn a_union_field_carries_the_union_region() {
    let status = run(
        "union_region",
        r#"
union Bits<'a> {
  number: *'a i32,
}

func main() -> i32 {
  let mut x = 9;
  let bits = Bits { number: &x };
  *bits.number
}
"#,
    );
    assert_eq!(status, 9);
}

#[test]
fn an_alias_expands_to_a_region_aggregate() {
    let status = run(
        "alias_region",
        r#"
type View<'a> = *'a i32;

struct Holder<'a> {
  value: View<'a>,
}

impl<'a> Holder<'a> {
  func get(self: *'a Holder<'a>) -> View<'a> {
    (*self).value
  }
}

func main() -> i32 {
  let mut x = 5;
  let holder = Holder { value: &x };
  *(&holder).get()
}
"#,
    );
    assert_eq!(status, 5, "the alias and the method keep the region");
}

#[test]
fn a_region_argument_count_must_match_the_declaration() {
    reject(
        "aggregate_arity",
        r#"
struct Held<'a> {
  value: *'a i32,
}

func main() -> i32 {
  let mut a = 1;
  let h: Held<'a, 'a> = Held { value: &a };
  *h.value
}
"#,
        "E3152",
        "region argument(s) were supplied",
    );
}

#[test]
fn an_unused_aggregate_region_parameter_is_rejected() {
    reject(
        "aggregate_unused",
        r#"
struct Plain<'a> {
  value: i32,
}

func main() -> i32 {
  0
}
"#,
        "E3146",
        "is not used by any type of `Plain`",
    );
}

#[test]
fn a_destructor_keeps_the_field_borrow_live() {
    reject(
        "drop_region",
        r#"
struct Watched<'a> {
  value: *'a i32,
}

impl<'a> Drop for Watched<'a> {
  func drop(self: *mut Watched<'a>) {
    let mut read = *(*self).value;
    read = read + 1;
  }
}

func main() -> i32 {
  let mut x = 1;
  let h = Watched { value: &x };
  x = 2;
  *h.value
}
"#,
        "E5001",
        "cannot assign to `x`",
    );
}

#[test]
fn a_region_argument_cannot_be_written_in_a_turbofish() {
    reject(
        "turbofish_region",
        r#"
func f<'a, T>(value: T) -> T {
  value
}

func main() -> i32 {
  f::<'a, i32>(1)
}
"#,
        "E3152",
        "a region argument cannot be written in an expression",
    );
}

#[test]
fn a_generic_field_type_keeps_its_region() {
    let status = run(
        "generic_field",
        r#"
struct Pair<'a, T> {
  first: *'a T,
  second: T,
}

func make<'a, T>(first: *'a T, second: T) -> Pair<'a, T> {
  Pair { first: first, second: second }
}

func main() -> i32 {
  let mut number = 8;
  let pair = make(&number, 4);
  *pair.first + pair.second - 8
}
"#,
    );
    assert_eq!(status, 4);
}

#[test]
fn an_inferred_result_names_the_single_input() {
    let status = run(
        "inferred-single-input",
        r#"
func one<'a>(x: *'a i32) -> *'_ i32 {
  x
}

func main() -> i32 {
  let data = 12;
  *one(&data)
}
"#,
    );
    assert_eq!(status, 12);
}

#[test]
fn an_inferred_result_without_input_promises_a_static() {
    let status = run(
        "inferred-static",
        r#"
static GLOBAL: i32 = 9;

func none() -> *'_ i32 {
  &GLOBAL
}

func main() -> i32 {
  *none()
}
"#,
    );
    assert_eq!(status, 9);
}

#[test]
fn a_universal_pointer_result_continues_the_argument() {
    let status = run(
        "universal-pointer-result",
        r#"
func call<'a>(callback: for<'b> func(*'b i32) -> *'b i32, value: *'a i32) -> *'a i32 {
  let out = callback(value);
  out
}

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(status, 0);
}

#[test]
fn a_result_that_names_a_region_the_parameter_does_not_borrow_from_is_reported() {
    reject(
        "result-region-not-param",
        r#"
func f<'a>(x: *i32) -> *'a i32 { x }

func main() -> i32 { 0 }
"#,
        "E5017",
        "does not name",
    );
}

// The corpus: one compile-fail case for each region check the phase added.

#[test]
fn an_undeclared_region_is_reported() {
    reject(
        "undeclared_region",
        r#"
func read(value: *'b i32) -> i32 {
  *value
}

func main() -> i32 {
  let data = 12;
  read(&data)
}
"#,
        "E3144",
        "is not declared",
    );
}

#[test]
fn a_region_argument_count_is_reported() {
    reject(
        "region_count",
        r#"
trait Fetch<'a> {
  func get(self: *'a Self) -> *'a i32;
}

struct Data {
  value: i32,
}

impl<'a, 'b> Fetch<'a, 'b> for Data {
  func get(self: *'a Data) -> *'a i32 {
    &(*self).value
  }
}

func main() -> i32 {
  let data = Data { value: 12 };
  *(data).get()
}
"#,
        "E3152",
        "region argument",
    );
}

// A C signature carries no region: the call follows the C ABI, so a header may
// name one and the declaration checks nothing about it.

#[test]
fn an_extern_header_accepts_a_region() {
    let status = run(
        "ffi_header",
        r#"
extern "c" func take<'a>(pointer: *raw i32) -> i32;

func main() -> i32 {
  0
}
"#,
    );
    assert_eq!(status, 0);
}

#[test]
fn an_extern_header_still_rejects_a_type_parameter() {
    reject(
        "ffi_type_param",
        r#"
extern "c" func take<T>(pointer: *raw T) -> i32;

func main() -> i32 {
  0
}
"#,
        "E3093",
        "generic parameters",
    );
}

// Every dispatch form carries the contract of its declaration. A bound writes
// the region on the trait, the call chooses it, and the result names only what
// the callee promised.

#[test]
fn a_bound_call_chooses_the_region_and_keeps_it() {
    let status = run(
        "bound_region",
        r#"
trait Fetch<'a> {
  func get(self: *'a Self) -> *'a i32;
}

struct Data {
  value: i32,
}

impl<'a> Fetch<'a> for Data {
  func get(self: *'a Data) -> *'a i32 {
    &(*self).value
  }
}

func read<'a, T: Fetch<'a>>(value: *'a T) -> *'a i32 {
  value.get()
}

func main() -> i32 {
  let first = Data { value: 12 };
  let second = Data { value: 30 };
  let a = read(&first);
  let b = read(&second);
  *a + *b - 12
}
"#,
    );
    assert_eq!(status, 30);
}

#[test]
fn a_bound_call_keeps_the_owner_frozen_while_the_view_lives() {
    let output = reject(
        "bound_region_after",
        r#"
trait Fetch<'a> {
  func get(self: *'a Self) -> *'a i32;
}

struct Data {
  value: i32,
}

impl<'a> Fetch<'a> for Data {
  func get(self: *'a Data) -> *'a i32 {
    &(*self).value
  }
}

func read<'a, T: Fetch<'a>>(value: *'a T) -> *'a i32 {
  value.get()
}

func main() -> i32 {
  let mut first = Data { value: 12 };
  let view = read(&first);
  first = Data { value: 1 };
  *view
}
"#,
        "E5001",
        "cannot assign to `first`",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("borrow of `first`"),
        "the view borrows through the bound call: {stderr}"
    );
}

#[test]
fn a_dynamic_call_chooses_the_region_at_each_call() {
    let status = run(
        "dyn_region_twice",
        r#"
trait Fetch<'a> {
  func get(self: *'a Self) -> *'a i32;
}

struct Data {
  value: i32,
}

impl<'a> Fetch<'a> for Data {
  func get(self: *'a Data) -> *'a i32 {
    &(*self).value
  }
}

func read<'a>(object: *'a dyn Fetch<'a> + 'a) -> *'a i32 {
  object.get()
}

func main() -> i32 {
  let first = Data { value: 12 };
  let second = Data { value: 30 };
  let a = read(&first);
  let b = read(&second);
  *a + *b - 12
}
"#,
    );
    assert_eq!(status, 30);
}

#[test]
fn a_closure_loan_is_not_attributed_to_another_variable() {
    let status = run(
        "closure_unrelated",
        r#"
func main() -> i32 {
  let data = 12;
  let mut other = 0;
  let read = || {
    &data
  };
  let view = read();
  other = 5;
  *view + other - 5
}
"#,
    );
    assert_eq!(status, 12);
}

#[test]
fn a_closure_result_lives_only_while_the_environment_does() {
    let output = reject(
        "closure_after",
        r#"
func main() -> i32 {
  let mut data = 12;
  let read = || {
    &data
  };
  let view = read();
  data = 1;
  *view
}
"#,
        "E5001",
        "cannot assign to `data`",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("borrow of `data`"),
        "the view borrows through the closure: {stderr}"
    );
}

// A function-pointer type is universal over the regions it names. The binder
// writes them, every call chooses them, and the type stores none of them.

#[test]
fn a_pointer_binds_the_regions_it_writes() {
    let status = run(
        "for_binder",
        r#"
func identity(value: *i32) -> *i32 {
  value
}

func apply(callback: for<'a> func(*'a i32) -> *'a i32, value: *i32) -> i32 {
  let view = callback(value);
  *view
}

func main() -> i32 {
  let data = 12;
  apply(identity, &data)
}
"#,
    );
    assert_eq!(status, 12);
}

#[test]
fn a_pointer_reports_a_region_from_the_declaration_around_it() {
    reject(
        "fn_ptr_capture",
        r#"
func pass<'a>(callback: func(*'a i32) -> *'a i32) -> i32 {
  0
}

func main() -> i32 {
  0
}
"#,
        "E3151",
        "captures a region from an enclosing scope",
    );
}

// A trait object names the owner of the data it reaches. The region is written
// after the trait, and dispatch keeps it: a view read through the object lives
// only while the owner does.

#[test]
fn a_dynamic_object_keeps_the_region_it_promises() {
    let output = reject(
        "dyn_region",
        r#"
trait Fetch<'a> {
  func get(self: *'a Self) -> *'a i32;
}

struct Data {
  value: i32,
}

impl<'a> Fetch<'a> for Data {
  func get(self: *'a Data) -> *'a i32 {
    &(*self).value
  }
}

func read<'a>(object: *'a dyn Fetch<'a> + 'a) -> *'a i32 {
  object.get()
}

func main() -> i32 {
  let mut data = Data { value: 12 };
  let object = &data;
  let view = read(object);
  data = Data { value: 1 };
  *view
}
"#,
        "E5001",
        "cannot assign to `data`",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("borrow of `data`"),
        "the view borrows through the object: {stderr}"
    );
}

#[test]
fn an_object_without_a_region_runs() {
    let status = run(
        "dyn_plain",
        r#"
trait Fetch {
  func get(self: *Self) -> i32;
}

struct Data {
  value: i32,
}

impl Fetch for Data {
  func get(self: *Data) -> i32 {
    (*self).value
  }
}

func read(object: *dyn Fetch) -> i32 {
  object.get()
}

func main() -> i32 {
  let data = Data { value: 12 };
  let object = &data;
  read(object)
}
"#,
    );
    assert_eq!(status, 12);
}
