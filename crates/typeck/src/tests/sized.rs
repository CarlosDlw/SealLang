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
fn a_direct_tail_declaration_is_a_legal_custom_dst() {
    let (fixture, hir, _) = check_clean("struct Direct<T: ?Sized> { value: T } func main() {}");
    let entry = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == seal_def::DefKind::Struct && fixture.symbol(data.name) == "Direct"
        })
        .map(|(id, _)| id)
        .expect("the struct is declared");
    let adt = hir.adt(entry).expect("the struct has an aggregate");
    let text = hir.ty_ctxt().str_ty();
    let instance = hir
        .ty_ctxt()
        .adt_ty_with(adt, hir.ty_ctxt().substs(&[text]));
    assert!(hir.ty_ctxt().is_custom_dst(instance));
}

#[test]
fn pointer_layout_queries_accept_a_relaxed_parameter() {
    let source = format!(
        "{SHAPE} \
         func span<T: ?Sized>() -> usize {{ size_of::<*T>() + align_of::<*T>() }} \
         func sized() -> usize {{ span::<i32>() }} \
         func text() -> usize {{ span::<str>() }} \
         func bytes() -> usize {{ span::<[u8]>() }} \
         func object() -> usize {{ span::<dyn Shape>() }} \
         func concrete() -> usize {{ size_of::<*str>() + align_of::<*[u8]>() }}"
    );
    check_clean(&source);
}

#[test]
fn a_value_layout_query_rejects_a_relaxed_parameter() {
    let source = "\
        func size<T: ?Sized>() -> usize { size_of::<T>() } \
         func align<T: ?Sized>() -> usize { align_of::<T>() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3010", "size query");
    fixture.expect("E3010", "alignment query");
}

#[test]
fn pointer_shaped_aggregates_accept_every_unsized_argument() {
    let source = format!(
        "{SHAPE} \
         struct Single<T: ?Sized> {{ pointer: *T }} \
         enum Slot<T: ?Sized> {{ Empty, Full {{ pointer: *T }} }} \
         func array<T: ?Sized>(value: [*T; 3]) -> [*T; 3] {{ value }} \
         func tuple<T: ?Sized>(value: (*T, i32)) -> (*T, i32) {{ value }} \
         func use_all(text: *str, bytes: *[u8], object: *dyn Shape) {{ \
             let single: Single<str> = Single {{ pointer: text }}; \
             let slot: Slot<[u8]> = Slot::Full {{ pointer: bytes }}; \
             let empty: Slot<dyn Shape> = Slot::Empty; \
             let pointers = array::<dyn Shape>([object, object, object]); \
             let pair = tuple::<str>((text, 1)); \
             let size = size_of::<Single<dyn Shape>>(); \
         }}"
    );
    check_clean(&source);
}

#[test]
fn an_opaque_type_may_be_a_relaxed_type_argument() {
    let source = "\
        extern type Handle; \
         struct Raw<T: ?Sized> { pointer: *raw T } \
         func main() -> i32 { let holder: Raw<Handle>; 0 }";
    check_clean(source);
}

#[test]
fn a_sized_parameter_still_rejects_an_opaque_argument() {
    let source = r#"
        extern type Handle;
        extern "c" { func make() -> *raw mut Handle; }
        func take<T>(pointer: *raw mut T) -> i32 { 0 }
        func main() -> i32 { unsafe { take::<Handle>(make()) } }"#;
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3010", "unsized type `Handle`");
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
