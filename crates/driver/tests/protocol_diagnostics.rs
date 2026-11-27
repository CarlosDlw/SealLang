//! Command-line regression tests for iteration and indexing diagnostics.

mod support;

use support::{SourceFile, reject};

#[test]
fn redeclaring_a_protocol_trait_reports_e2066() {
    for (name, trait_name) in [
        ("reserved-iterator", "Iterator"),
        ("reserved-deref", "Deref"),
        ("reserved-deref-mut", "DerefMut"),
    ] {
        reject(
            name,
            &format!("trait {trait_name} {{ }}\nfunc main() {{ }}\n"),
            "E2066",
            "reserved",
        );
    }
}

#[test]
fn a_box_view_keeps_the_box_loaned_reports_e5002() {
    reject(
        "box-deref-loan",
        r#"use std::boxed::Box;

func main() -> i32 {
  let boxed = match Box::new(41) {
    Result::Ok(value) => value,
    Result::Err(_) => { return 1; },
  };
  let view: *i32 = &*boxed;
  let moved = boxed;
  *view + *moved
}
"#,
        "E5002",
        "because it is borrowed",
    );
}

#[test]
fn a_pointer_deref_mut_view_cannot_escape_its_local() {
    reject(
        "pointer-deref-escape",
        r#"func main() -> *mut i32 {
  let mut value = 1;
  let mut pointer: *mut i32 = &mut value;
  pointer.deref_mut()
}
"#,
        "E5004",
        "local",
    );
}

#[test]
fn a_pointer_deref_mut_view_conflicts_with_a_direct_write() {
    reject(
        "pointer-deref-write-conflict",
        r#"func main() -> i32 {
  let mut value = 1;
  let mut pointer: *mut i32 = &mut value;
  let view: *mut i32 = pointer.deref_mut();
  *pointer = 2;
  *view
}
"#,
        "E5008",
        "is exclusively borrowed",
    );
}

#[test]
fn a_pointer_deref_mut_view_conflicts_with_a_write_through_a_copied_pointer() {
    reject(
        "pointer-deref-alias-write",
        r#"func main() -> i32 {
  let mut value = 1;
  let mut pointer: *mut i32 = &mut value;
  let alias = pointer;
  let view: *mut i32 = pointer.deref_mut();
  *alias = 2;
  *view
}
"#,
        "E5008",
        "is exclusively borrowed",
    );
}

#[test]
fn a_pointer_deref_mut_view_allows_reading_the_pointer() {
    let file = SourceFile::new(
        "pointer-deref-read",
        r#"func main() -> i32 {
  let mut value = 1;
  let mut pointer: *mut i32 = &mut value;
  let view: *mut i32 = pointer.deref_mut();
  let _copy = pointer;
  *view
}
"#,
    );
    let output = file.check();
    assert!(
        output.status.success(),
        "reading the pointer value does not access its pointee: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn writing_through_a_shared_only_deref_reports_e3133() {
    reject(
        "deref-not-mutable",
        r#"struct Wrapper { value: i32 }
impl Deref for Wrapper {
  type Target = i32;
  func deref(self: *Wrapper) -> *i32 { &(*self).value }
}
func main() {
  let mut value = Wrapper { value: 1 };
  *value = 2;
}
"#,
        "E3133",
        "does not implement `DerefMut`",
    );
}

#[test]
fn moving_a_non_copy_target_out_of_a_deref_reports_e3134() {
    reject(
        "deref-move-out",
        r#"struct Payload { value: i32 }
struct Wrapper { value: Payload }
impl Deref for Wrapper {
  type Target = Payload;
  func deref(self: *Wrapper) -> *Payload { &(*self).value }
}
func main() -> Payload {
  let value = Wrapper { value: Payload { value: 1 } };
  *value
}
"#,
        "E3134",
        "cannot move a value of type `Payload` out of a dereference",
    );
}

#[test]
fn box_autoderef_resolves_a_target_method() {
    let file = SourceFile::new(
        "box-autoderef",
        r#"use std::boxed::Box;

struct Content { value: i32 }
impl Content {
  func read(self: *Content) -> i32 { (*self).value }
}

func main() -> i32 {
  let boxed = match Box::new(Content { value: 42 }) {
    Result::Ok(value) => value,
    Result::Err(_) => { return 1; }
  };
  boxed.read()
}
"#,
    );
    let output = file.check();
    assert!(
        output.status.success(),
        "Box autoderef must resolve the target method: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_box_inherent_method_wins_over_a_same_named_target_method() {
    let file = SourceFile::new(
        "box-autoderef-shadow",
        r#"use std::boxed::Box;

struct Content { value: i32 }
impl Content {
  func as_ref(self: *Content) -> bool { true }
}

func main() -> i32 {
  let boxed = match Box::new(Content { value: 42 }) {
    Result::Ok(value) => value,
    Result::Err(_) => { return 1; }
  };
  let view = boxed.as_ref();
  (*view).value
}
"#,
    );
    let output = file.check();
    assert!(
        output.status.success(),
        "Box::as_ref must win over the target method: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_missing_method_without_a_deref_chain_reports_e3027_once() {
    reject(
        "autoderef-missing-method",
        r#"struct Plain { value: i32 }
func main() {
  let value = Plain { value: 1 };
  value.missing();
}
"#,
        "E3027",
        "no method named `missing`",
    );
}

#[test]
fn an_exclusive_autoderef_method_without_deref_mut_reports_e3133() {
    reject(
        "autoderef-not-mutable",
        r#"struct Content { value: i32 }
impl Content {
  func bump(self: *mut Content) { (*self).value += 1; }
}
struct Wrapper { content: Content }
impl Deref for Wrapper {
  type Target = Content;
  func deref(self: *Wrapper) -> *Content { &(*self).content }
}
func main() {
  let mut wrapper = Wrapper { content: Content { value: 1 } };
  wrapper.bump();
}
"#,
        "E3133",
        "does not implement `DerefMut`",
    );
}

#[test]
fn moving_a_non_copy_target_through_autoderef_reports_e3134() {
    reject(
        "autoderef-move-out",
        r#"struct Content { value: i32 }
impl Content {
  func consume(self: Content) -> i32 { self.value }
}
struct Wrapper { content: Content }
impl Deref for Wrapper {
  type Target = Content;
  func deref(self: *Wrapper) -> *Content { &(*self).content }
}
func main() -> i32 {
  let wrapper = Wrapper { content: Content { value: 1 } };
  wrapper.consume()
}
"#,
        "E3134",
        "cannot move a value of type `Content` out of a dereference",
    );
}

#[test]
fn a_cyclic_autoderef_chain_reports_e3132() {
    reject(
        "autoderef-cycle",
        r#"struct Loop { value: i32 }
impl Deref for Loop {
  type Target = Loop;
  func deref(self: *Loop) -> *Loop { self }
}
func main() {
  let value = Loop { value: 1 };
  value.missing();
}
"#,
        "E3132",
        "does not terminate",
    );
}

#[test]
fn a_custom_deref_in_a_constant_reports_e4017() {
    reject(
        "deref-const",
        r#"struct Wrapper { value: i32 }
impl Deref for Wrapper {
  type Target = i32;
  func deref(self: *Wrapper) -> *i32 { &(*self).value }
}
const VALUE: i32 = *Wrapper { value: 1 };
"#,
        "E4017",
        "cannot use a custom protocol",
    );
}

#[test]
fn a_custom_deref_in_a_const_function_reports_e4021() {
    reject(
        "deref-const-fn",
        r#"struct Wrapper { value: i32 }
impl Deref for Wrapper {
  type Target = i32;
  func deref(self: *Wrapper) -> *i32 { &(*self).value }
}
const func read(value: Wrapper) -> i32 { *value }
"#,
        "E4021",
        "a `const func` cannot use a custom protocol",
    );
}

#[test]
fn implementing_a_protocol_for_an_array_reports_e2067() {
    reject(
        "protocol-array",
        "impl Index<usize, i32> for [i32; 2] { }\nfunc main() { }\n",
        "E2067",
        "compiler-owned type",
    );
}

#[test]
fn two_into_iterator_impls_report_e3050() {
    reject(
        "ambiguous-into-iterator",
        r#"struct Source { value: i32 }
struct First { value: i32 }
struct Second { value: i32 }
impl Iterator<i32> for First {
  func has_next(self: *First) -> bool { true }
  func next(self: *mut First) -> i32 { 0 }
}
impl Iterator<i32> for Second {
  func has_next(self: *Second) -> bool { true }
  func next(self: *mut Second) -> i32 { 0 }
}
impl IntoIterator<First, i32> for Source {
  func iter(self: Source) -> First { First { value: 0 } }
}
impl IntoIterator<Second, i32> for Source {
  func iter(self: Source) -> Second { Second { value: 0 } }
}
func main() {
  let source = Source { value: 1 };
  for value in source { let _ = value; }
}
"#,
        "E3050",
        "cannot choose an `IntoIterator` implementation",
    );
}

#[test]
fn an_iterator_without_the_iterator_protocol_reports_e3051() {
    reject(
        "missing-iterator",
        r#"struct Source { value: i32 }
struct Cursor { value: i32 }
impl IntoIterator<Cursor, i32> for Source {
  func iter(self: Source) -> Cursor { Cursor { value: 0 } }
}
func main() {
  let source = Source { value: 1 };
  for value in source { let _ = value; }
}
"#,
        "E3051",
        "does not implement `Iterator<i32>`",
    );
}

#[test]
fn two_iterator_impls_report_e3052() {
    reject(
        "ambiguous-iterator",
        r#"struct Source { value: i32 }
impl Iterator<i32> for Source {
  func has_next(self: *Source) -> bool { true }
  func next(self: *mut Source) -> i32 { 0 }
}
impl Iterator<bool> for Source {
  func has_next(self: *Source) -> bool { true }
  func next(self: *mut Source) -> bool { false }
}
func main() {
  let source = Source { value: 1 };
  for value in source { let _ = value; }
}
"#,
        "E3052",
        "cannot choose an `Iterator` implementation",
    );
}

#[test]
fn two_index_impls_report_e3053() {
    reject(
        "ambiguous-index",
        r#"struct Grid { value: i32 }
impl Index<usize, i32> for Grid {
  func index(self: *Grid, index: usize) -> *i32 { &(*self).value }
}
impl Index<bool, i32> for Grid {
  func index(self: *Grid, index: bool) -> *i32 { &(*self).value }
}
func main() -> i32 {
  let grid = Grid { value: 7 };
  grid[0]
}
"#,
        "E3053",
        "cannot choose an `Index` implementation",
    );
}

#[test]
fn writing_through_an_index_only_reports_e3054() {
    reject(
        "index-not-mutable",
        r#"struct Grid { value: i32 }
impl Index<usize, i32> for Grid {
  func index(self: *Grid, index: usize) -> *i32 { &(*self).value }
}
func main() {
  let grid = Grid { value: 1 };
  grid[0] = 2;
}
"#,
        "E3054",
        "cannot write through an index",
    );
}

#[test]
fn an_unconstrained_index_element_reports_e3055() {
    reject(
        "unconstrained-index",
        r#"struct Grid { value: i32 }
impl<I, T> Index<I, T> for Grid {
  func index(self: *Grid, index: I) -> *T { self.index(index) }
}
func main() {
  let grid = Grid { value: 1 };
  let _ = grid[0];
}
"#,
        "E3055",
        "cannot infer",
    );
}
