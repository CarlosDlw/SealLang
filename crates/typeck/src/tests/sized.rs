//! Sized-storage and relaxed-bound tests.

use super::support::{check_clean, check_errors};

const SHAPE: &str = "\
struct Circle { radius: i32 } \
trait Shape { func area(self: *Self) -> i32; } \
impl Shape for Circle { func area(self: *Circle) -> i32 { (*self).radius } }";

const SHARED: &str = "struct Shared<T: ?Sized> { pointer: *T }";

#[test]
fn unsized_parameters_are_reported() {
    let (fixture, _, _) = check_errors("func f(text: str) {}");
    fixture.expect("E3010", "unsized");
}

#[test]
fn unsized_return_types_are_reported() {
    let (fixture, _, _) = check_errors("func f() -> str { }");
    fixture.expect("E3010", "unsized");
}

#[test]
fn unsized_bindings_are_reported() {
    let (fixture, _, _) = check_errors("func main() { let text: str = \"hi\"; }");
    fixture.expect("E3010", "unsized");
}

#[test]
fn references_to_str_are_sized_and_accepted() {
    let (fixture, _, _) = check_clean("func identity(text: *str) -> *str { text }");
    let _ = fixture;

    let (fixture, _, _) = check_clean("func main() -> *str { \"hi\" }");
    let _ = fixture;
}

#[test]
fn a_relaxed_pointer_identity_accepts_str_slices_and_trait_objects() {
    let source = format!(
        "{SHAPE} \
         func identity<T: ?Sized>(value: *T) -> *T {{ value }} \
         func text(value: *str) -> usize {{ identity::<str>(value).len() }} \
         func bytes(value: *[u8]) -> usize {{ identity::<[u8]>(value).len() }} \
         func object(value: *dyn Shape) -> *dyn Shape {{ identity::<dyn Shape>(value) }} \
         func inferred(value: *str) -> *str {{ identity(value) }}"
    );
    check_clean(&source);
}

#[test]
fn a_pointer_holding_aggregate_accepts_every_supported_unsized_argument() {
    let source = format!(
        "{SHAPE} {SHARED} \
         func thin(value: *i32) -> Shared<i32> {{ Shared {{ pointer: value }} }} \
         func text(value: *str) -> Shared<str> {{ Shared {{ pointer: value }} }} \
         func bytes(value: *[u8]) -> Shared<[u8]> {{ Shared {{ pointer: value }} }} \
         func object(value: *dyn Shape) -> Shared<dyn Shape> {{
             Shared {{ pointer: value }}
         }}"
    );
    check_clean(&source);
}

#[test]
fn a_relaxed_parameter_is_still_rejected_by_value() {
    let sources = [
        "func local<T: ?Sized>() { let value: T; }",
        "func parameter<T: ?Sized>(value: T) {}",
        "func result<T: ?Sized>() -> T { loop {} }",
        "struct Direct<T: ?Sized> { value: T }",
        "enum DirectEnum<T: ?Sized> { Value(T) }",
        "func array<T: ?Sized>(value: [T; 2]) {}",
        "func slice<T: ?Sized>(value: [T]) {}",
        "func tuple<T: ?Sized>(value: (T, i32)) {}",
    ];
    for source in sources {
        let (fixture, _, _) = check_errors(source);
        fixture.expect("E3010", "unsized");
    }
}

#[test]
fn pointer_storage_around_a_relaxed_parameter_is_accepted() {
    let source = "\
        struct Holder<T: ?Sized> { pointer: *T } \
        func pointer<T: ?Sized>(value: *T) -> *T { value } \
        func array<T: ?Sized>(value: [*T; 2]) -> [*T; 2] { value } \
        func tuple<T: ?Sized>(value: (*T, i32)) -> (*T, i32) { value }";
    check_clean(source);
}

#[test]
fn non_relaxed_parameters_still_reject_unsized_arguments() {
    let source = format!(
        "{SHAPE} \
         func take<T>(value: *T) {{}} \
         func text(value: *str) {{ take::<str>(value); }} \
         func bytes(value: *[u8]) {{ take::<[u8]>(value); }} \
         func object(value: *dyn Shape) {{ take::<dyn Shape>(value); }}"
    );
    let (fixture, _, _) = check_errors(&source);
    let unsized_count = fixture
        .codes()
        .iter()
        .filter(|code| code.as_str() == "E3010")
        .count();
    assert_eq!(unsized_count, 3, "diagnostics: {:?}", fixture.codes());
}

#[test]
fn a_relaxed_parameter_cannot_be_a_function_trait_result() {
    let (fixture, _, _) = check_errors("func apply<T: ?Sized, F: Fn() -> T>(f: F) {}");
    fixture.expect("E3096", "must be sized");
}

#[test]
fn relaxed_parameters_still_check_trait_and_copy_bounds() {
    let source = format!(
        "{SHAPE} \
         struct Plain {{ value: i32 }} \
         trait Marker {{}} \
         impl Marker for Plain {{}} \
         func marked<T: ?Sized + Marker>(value: *T) {{}} \
         func copied<T: ?Sized + Copy>(value: *T) {{}} \
         func ok(value: *Plain) {{ marked(value); }} \
         func missing_trait(value: *str) {{ marked::<str>(value); }} \
         func missing_copy(value: *Plain) {{ copied::<Plain>(value); }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3039", "not satisfied");
    fixture.expect("E3043", "does not satisfy the `Copy` bound");
}
