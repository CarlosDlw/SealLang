//! Borrow-checking matrix for the thin `raw_view` loan.

use super::support::{Fixture, check_clean, check_errors};

#[test]
fn a_thin_raw_view_creates_a_pointee_loan() {
    let fixture = check_errors(
        "func f(pointer: *raw mut i32) -> i32 {\n\
           let first = unsafe { raw_view(pointer) };\n\
           let second = unsafe { raw_view(pointer) };\n\
           *first + *second\n\
         }",
    );
    fixture.expect("E5008", "raw view");
}

#[test]
fn a_thin_exclusive_raw_view_conflicts_with_a_live_shared_view() {
    let fixture = check_errors(
        "func f() -> i32 {\n\
           let mut value = 1;\n\
           let shared = unsafe { raw_view(&value as *raw i32) };\n\
           let exclusive = unsafe { raw_view(&mut value as *raw mut i32) };\n\
           *shared + *exclusive\n\
         }",
    );
    fixture.expect("E5008", "raw view");
}

#[test]
fn a_thin_raw_view_loan_conflicts_with_a_pointee_write() {
    let fixture = check_errors(
        "func f(pointer: *raw mut i32) -> i32 {\n\
           let view = unsafe { raw_view(pointer) };\n\
           unsafe { *pointer = 1; }\n\
           *view\n\
         }",
    );
    fixture.expect("E5008", "raw view");
}

#[test]
fn a_raw_view_conflict_explains_the_loan_extent() {
    let fixture = check_errors(
        "func f(pointer: *raw mut i32) -> i32 {\n\
           let view = unsafe { raw_view(pointer) };\n\
           unsafe { *pointer = 1; }\n\
           *view\n\
         }",
    );
    let diagnostic = fixture
        .diagnostics()
        .into_iter()
        .find(|diagnostic| diagnostic.code().map(|code| code.as_str()) == Some("E5008"))
        .expect("the write conflicts with the raw view");
    let labels: Vec<&str> = diagnostic
        .labels()
        .iter()
        .map(|label| label.message.as_str())
        .collect();
    assert!(
        labels
            .iter()
            .any(|label| label.contains("raw view creates a checked loan")),
        "expected the creation label, got {labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|label| label.contains("the raw view is live until this use")),
        "expected the last-use label, got {labels:?}"
    );
    assert!(
        diagnostic.notes().iter().any(|note| {
            note.contains("pointer value itself does not keep the source borrowed")
        }),
        "expected the view explanation, got {:?}",
        diagnostic.notes()
    );
}

#[test]
fn a_thin_raw_view_may_escape_the_frame() {
    check_clean(
        "func view(pointer: *raw i32) -> *i32 { unsafe { raw_view(pointer) } }\n\
         func f(pointer: *raw i32) -> i32 { *view(pointer) + 1 }",
    );
}

#[test]
fn two_shared_thin_raw_views_coexist() {
    check_clean(
        "func f(pointer: *raw i32) -> i32 {\n\
           let first = unsafe { raw_view(pointer) };\n\
           let second = unsafe { raw_view(pointer) };\n\
           *first + *second\n\
         }",
    );
}

#[test]
fn two_shared_fat_views_coexist() {
    check_clean(
        "trait Shape { func area(self: *Self) -> i32; }\n\
         struct Square { side: i32 }\n\
         impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }\n\
         func f(text: *raw str, values: *raw [i32], object: *raw dyn Shape) -> i32 {\n\
           let first_text = unsafe { raw_view(text) };\n\
           let second_text = unsafe { raw_view(text) };\n\
           let first_slice = unsafe { raw_view(values) };\n\
           let second_slice = unsafe { raw_view(values) };\n\
           let first_object = unsafe { raw_view(object) };\n\
           let second_object = unsafe { raw_view(object) };\n\
           first_text.len() as i32\n\
             + second_text.len() as i32\n\
             + first_slice[0] + second_slice[0]\n\
             + first_object.area() + second_object.area()\n\
         }",
    );
}

#[test]
fn an_exclusive_fat_view_conflicts_with_a_live_shared_view() {
    let fixture = check_errors(
        "func f() -> i32 {\n\
           let mut values = [1, 2, 3];\n\
           let shared = unsafe { raw_view(&values[..] as *raw [i32]) };\n\
           let exclusive = unsafe { raw_view(&mut values[..] as *raw mut [i32]) };\n\
           shared[0] + exclusive[0]\n\
         }",
    );
    fixture.expect("E5008", "raw view");
}

#[test]
fn different_raw_pointer_paths_are_not_reported() {
    check_clean(
        "func f() -> i32 {\n\
           let mut first = [1, 2];\n\
           let mut second = [3, 4];\n\
           let first_pointer = &mut first[..] as *raw mut [i32];\n\
           let second_pointer = &mut second[..] as *raw mut [i32];\n\
           let first_view = unsafe { raw_view(first_pointer) };\n\
           let second_view = unsafe { raw_view(second_pointer) };\n\
           first_view[0] + second_view[0]\n\
         }",
    );
}

#[test]
fn a_fat_raw_view_may_escape_the_frame() {
    check_clean(
        "func view(pointer: *raw str) -> *str { unsafe { raw_view(pointer) } }\n\
         func f(pointer: *raw str) -> usize { view(pointer).len() }",
    );
}

#[test]
fn a_raw_view_does_not_borrow_its_pointer_storage() {
    check_clean(
        "struct Buffer { pointer: *raw i32 }\n\
         func f() -> i32 {\n\
           let value = 1;\n\
           let buffer = Buffer { pointer: &value as *raw i32 };\n\
           let view = unsafe { raw_view(buffer.pointer) };\n\
           let moved = buffer;\n\
           let _ = moved;\n\
           *view\n\
         }",
    );
}

#[test]
fn a_body_that_creates_a_raw_view_withholds_noalias() {
    let fixture = Fixture::new(
        "func copy(source: *raw i32, output: *mut i32) {\n\
           let view = unsafe { raw_view(source) };\n\
           *output = *view;\n\
         }\n\
         func main() -> i32 {\n\
           let value = 1;\n\
           let mut output = 0;\n\
           copy(&value as *raw i32, &mut output);\n\
           output\n\
         }",
    );
    let (hir, mir, facts) = fixture.check_facts();
    let owner = mir
        .bodies()
        .iter()
        .find(|body| fixture.symbol(hir.definitions().name(body.owner)) == "copy")
        .expect("the copy body is present")
        .owner;
    assert!(
        !facts.noalias_functions().contains(&owner),
        "a raw view reaches storage the reference model does not track"
    );
}
