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
fn an_unannotated_result_keeps_the_union_rule() {
    reject(
        "union_rule",
        r#"
func second(x: *i32, y: *i32) -> *i32 {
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
