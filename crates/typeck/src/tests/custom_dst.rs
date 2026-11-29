//! Custom dynamically sized structs in type checking and layout queries.

use seal_ty::CastKind;

use super::support::{check_clean, check_errors, expr_ty, function, tail, ty_text_with};
use crate::results::Coercion;

const SLICE_BOX: &str = "\
struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}
";

#[test]
fn a_pointer_unsizes_structurally_at_a_return_boundary() {
    let source = format!(
        "{SLICE_BOX}\
         func convert(value: *SliceBox<[i32; 3]>) -> *SliceBox<[i32]> {{ value }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "convert");
    assert!(
        matches!(
            results.coercion(body, tail(body)),
            Some(Coercion::Unsized { .. })
        ),
        "the structural coercion is recorded"
    );

    let source = format!(
        "{SLICE_BOX}\
         struct Holder {{ view: *SliceBox<[i32]> }}\
         func take(value: *SliceBox<[i32]>) {{}}\
         func convert(value: *SliceBox<[i32; 3]>) -> *SliceBox<[i32]> {{\
           let local: *SliceBox<[i32]> = value;\
           take(value);\
           value\
         }}\
         func build(value: *SliceBox<[i32; 3]>) -> Holder {{\
           Holder {{ view: value }}\
         }}\
         func natural(value: *SliceBox<[i32; 3]>) -> *SliceBox<[i32; 3]> {{\
           value\
         }}"
    );
    check_clean(&source);
}

#[test]
fn impls_may_target_a_custom_dst_by_pointer() {
    let source = format!(
        "{SLICE_BOX}\
         trait Tag {{ func tag(self: *Self) -> i32; }}\
         impl<T: ?Sized> Tag for SliceBox<T> {{\
           func tag(self: *SliceBox<T>) -> i32 {{ (*self).head }}\
         }}\
         impl<T: ?Sized> SliceBox<T> {{\
           func head_value(self: *Self) -> i32 {{ (*self).head }}\
         }}\
         impl<T: ?Sized> Drop for SliceBox<T> {{\
           func drop(self: *mut SliceBox<T>) {{}}\
         }}"
    );
    check_clean(&source);

    let source = format!(
        "{SLICE_BOX}\
         impl<T: ?Sized> SliceBox<T> {{\
           func by_value(self: Self) -> i32 {{ 0 }}\
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3010", "unsized");
}

#[test]
fn explicit_reference_to_raw_and_raw_to_raw_unsize() {
    let source = format!(
        "{SLICE_BOX}\
         func from_reference(value: *SliceBox<[i32; 3]>) -> *raw SliceBox<[i32]> {{ \
           value as *raw SliceBox<[i32]> \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "from_reference");
    let expr = tail(body);
    assert_eq!(
        results.cast_kind(body, expr),
        Some(CastKind::RefToRaw { mutable: false })
    );
    assert!(results.coercion(body, expr).is_some());

    let source = format!(
        "{SLICE_BOX}\
         func from_raw(value: *raw SliceBox<[i32; 3]>) -> *raw SliceBox<[i32]> {{ \
           value as *raw SliceBox<[i32]> \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "from_raw");
    let expr = tail(body);
    assert_eq!(results.cast_kind(body, expr), Some(CastKind::RawToRaw));
    assert!(results.coercion(body, expr).is_some());
}

#[test]
fn raw_pointer_casts_compare_metadata_through_the_tail() {
    let source = "\
struct ByteBox<T: ?Sized> { tag: u8, tail: T }\n\
                   func as_text(value: *raw ByteBox<[u8]>) -> *raw ByteBox<str> {\n\
                     value as *raw ByteBox<str>\n\
                   }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "as_text");
    assert_eq!(
        results.cast_kind(body, tail(body)),
        Some(CastKind::RawToRaw)
    );

    let source = "\
trait First { func first(self: *Self) -> i32; }\n\
                   trait Second { func second(self: *Self) -> i32; }\n\
                   struct DynBox<T: ?Sized> { tag: u8, tail: T }\n\
                   func as_second(value: *raw DynBox<dyn First>) -> *raw DynBox<dyn Second> {\n\
                     value as *raw DynBox<dyn Second>\n\
                   }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3074", "cannot cast");
}

#[test]
fn explicit_dyn_cast_checks_the_terminal_implementation() {
    let source = "\
trait Area { func area(self: *Self) -> i32; }\n\
                   struct Square { side: i32 }\n\
                   impl Area for Square { func area(self: *Square) -> i32 { (*self).side } }\n\
                   struct DynBox<T: ?Sized> { head: i32, tail: T }\n\
                   func convert(value: *DynBox<Square>) -> *raw DynBox<dyn Area> {\n\
                     value as *raw DynBox<dyn Area>\n\
                   }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "convert");
    let expr = tail(body);
    assert_eq!(
        results.cast_kind(body, expr),
        Some(CastKind::RefToRaw { mutable: false })
    );
    assert!(matches!(
        results.coercion(body, expr),
        Some(Coercion::Unsized { .. })
    ));

    let source = "\
trait Area { func area(self: *Self) -> i32; }\n\
                   struct Missing { side: i32 }\n\
                   struct DynBox<T: ?Sized> { head: i32, tail: T }\n\
                   func convert(value: *DynBox<Missing>) -> *raw DynBox<dyn Area> {\n\
                     value as *raw DynBox<dyn Area>\n\
                   }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3046", "does not implement");
}

#[test]
fn offset_of_accepts_a_sized_prefix_and_rejects_the_tail() {
    let source = format!(
        "{SLICE_BOX}\
         func prefix() -> usize {{ offset_of::<SliceBox<[i32]>>(head) }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "prefix");
    assert_eq!(results.offset_path(body, tail(body)), Some(&[0][..]));

    let source = format!(
        "{SLICE_BOX}\
         func tail_offset() -> usize {{ offset_of::<SliceBox<[i32]>>(tail) }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3122", "unsized tail");
}

#[test]
fn drop_and_forget_reject_an_unsized_place() {
    let source = format!(
        "{SLICE_BOX}\
         func release(value: *SliceBox<[i32]>) {{\
           drop(*value);\n         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3018", "cannot move");

    let source = format!(
        "{SLICE_BOX}\
         func release(value: *SliceBox<[i32]>) {{\
           forget(*value);\n         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3018", "cannot move");
}

#[test]
fn raw_len_and_data_recognize_the_custom_dst_metadata() {
    let source = format!(
        "{SLICE_BOX}\
         func words(value: *raw SliceBox<[i32]>) -> usize {{ value.len() }}"
    );
    check_clean(&source);

    let source = format!(
        "{SLICE_BOX}\
         func data(value: *raw mut SliceBox<[i32]>) -> *raw mut () {{ value.data() }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "data");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "*raw mut ()"
    );

    let source = format!(
        "{SLICE_BOX}\
         func dependent<T: ?Sized>(value: *raw SliceBox<T>) -> usize {{\
           value.len()\n         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3108", "concrete metadata");
}

#[test]
fn an_unsized_tail_can_be_borrowed_only_through_a_pointer() {
    let source = format!(
        "{SLICE_BOX}\
         func tail_view(value: *SliceBox<[i32]>) -> *[i32] {{ &(*value).tail }}"
    );
    check_clean(&source);

    let source = format!(
        "{SLICE_BOX}\
         func invalid(value: *raw SliceBox<[i32]>) -> *SliceBox<[i32]> {{ &*value }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3106", "fat raw pointer");
}

#[test]
fn an_unsized_value_cannot_be_stored_or_measured_statically() {
    let source = format!(
        "{SLICE_BOX}\
         func invalid(value: *SliceBox<[i32]>) -> i32 {{\n\
           let copy = *value;\n\
           1\n\
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3010", "unsized type");

    let source = format!(
        "{SLICE_BOX}\
         func invalid() -> usize {{ size_of::<SliceBox<[i32]>>() }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3010", "size query");

    let source = format!(
        "{SLICE_BOX}\
         func invalid() -> usize {{ align_of::<SliceBox<[i32]>>() }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3010", "alignment query");

    let source = format!(
        "{SLICE_BOX}\
         func measure(value: *SliceBox<[i32]>) -> usize {{\
           size_of_val(value) + align_of_val(value)\
         }}"
    );
    check_clean(&source);
}

#[test]
fn a_custom_dst_is_rejected_at_every_value_storage_boundary() {
    for (code, source, message) in [
        (
            "E3010",
            format!("{SLICE_BOX} func main() {{ let value: SliceBox<[i32]>; }}"),
            "binding cannot have the unsized type `SliceBox<[i32]>`",
        ),
        (
            "E3010",
            format!("{SLICE_BOX} func take(value: SliceBox<[i32]>) {{}}"),
            "parameter cannot have the unsized type `SliceBox<[i32]>`",
        ),
        (
            "E3010",
            format!("{SLICE_BOX} func make() -> SliceBox<[i32]> {{ loop {{}} }}"),
            "return type cannot have the unsized type `SliceBox<[i32]>`",
        ),
        (
            "E3057",
            format!("{SLICE_BOX} const VALUE: SliceBox<[i32]> = 0;"),
            "a constant must have a `Sized` type, found `SliceBox<[i32]>`",
        ),
        (
            "E3056",
            format!("{SLICE_BOX} static VALUE: SliceBox<[i32]> = 0;"),
            "a static must have a `Sized` type, found `SliceBox<[i32]>`",
        ),
        (
            "E3010",
            format!("{SLICE_BOX} func array(value: [SliceBox<[i32]>; 2]) {{}}"),
            "array element cannot have the unsized type",
        ),
        (
            "E3010",
            format!("{SLICE_BOX} func tuple(value: (SliceBox<[i32]>, i32)) {{}}"),
            "tuple element cannot have the unsized type",
        ),
    ] {
        let (fixture, _, _) = check_errors(&source);
        fixture.expect(code, message);
    }
}

#[test]
fn a_projection_tail_unsizes_and_carries_length_metadata() {
    let source = "
        trait Container { type Item: ?Sized; }
        struct Three {}
        struct Slice {}
        impl Container for Three { type Item = [i32; 3]; }
        impl Container for Slice { type Item = [i32]; }
        struct Tail<T: Container> { head: i32, tail: T::Item }
        func convert(value: *Tail<Three>) -> *Tail<Slice> { value }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "convert");
    assert!(
        matches!(
            results.coercion(body, tail(body)),
            Some(Coercion::Unsized { .. })
        ),
        "the projection tail unsizes structurally"
    );

    // The concrete tail supplies a length word, so a raw length query is legal.
    check_clean(source);
    check_clean(
        "
        trait Container { type Item: ?Sized; }
        struct Slice {}
        impl Container for Slice { type Item = [i32]; }
        struct Tail<T: Container> { head: i32, tail: T::Item }
        func words(value: *raw Tail<Slice>) -> usize { value.len() }",
    );

    // Before monomorphization the metadata depends on the argument, so the same
    // query through a parameter is rejected rather than assumed thin.
    let (fixture, _, _) = check_errors(
        "
        trait Container { type Item: ?Sized; }
        struct Tail<T: Container> { head: i32, tail: T::Item }
        func words<T: Container>(value: *raw Tail<T>) -> usize { value.len() }",
    );
    fixture.expect("E3108", "concrete metadata");
}

#[test]
fn only_a_trailing_projection_may_be_unsized() {
    let (fixture, _, _) = check_errors(
        "
        trait Container { type Item: ?Sized; }
        struct Wrong<T: Container> { tail: T::Item, head: i32 }",
    );
    fixture.expect("E3010", "a field cannot have the unsized type");
}

#[test]
fn a_length_tail_is_required_for_raw_len() {
    let source = "
        trait Area { func area(self: *Self) -> i32; }
        struct DynBox<T: ?Sized> { head: i32, tail: T }
        func words(value: *raw DynBox<dyn Area>) -> usize { value.len() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3075", "requires a raw pointer with length metadata");
}

#[test]
fn structural_unsize_rejections_use_e3047() {
    let cases = [
        (
            format!(
                "{SLICE_BOX} \
                 func convert(value: *SliceBox<[i32; 3]>) -> *SliceBox<[i64]> {{ value }}"
            ),
            "their layouts do not agree",
        ),
        (
            "struct Pair<A, B: ?Sized> { head: A, tail: B } \
             func convert(value: *Pair<i32, [i32; 3]>) -> *Pair<i64, [i32]> { value }"
                .to_owned(),
            "their layouts do not agree",
        ),
        (
            format!(
                "{SLICE_BOX} \
                 func convert(value: *SliceBox<[u8; 3]>) -> *SliceBox<str> {{ value }}"
            ),
            "their layouts do not agree",
        ),
        (
            "struct Source<T: ?Sized> { head: i32, tail: T } \
             struct Target<T: ?Sized> { head: i32, tail: T } \
             func convert(value: *Source<[i32; 3]>) -> *Target<[i32]> { value }"
                .to_owned(),
            "their layouts do not agree",
        ),
        (
            format!(
                "{SLICE_BOX} \
                 func convert(value: *i32) -> *SliceBox<[i32]> {{ value }}"
            ),
            "their layouts do not agree",
        ),
        (
            format!(
                "{SLICE_BOX} \
                 func convert(value: *SliceBox<[i32]>) -> *SliceBox<[i64]> {{ value }}"
            ),
            "its pointee is unsized",
        ),
        (
            format!(
                "{SLICE_BOX} \
                 func convert(value: i32) -> *SliceBox<[i32]> {{ value }}"
            ),
            "custom DST pointer",
        ),
    ];
    for (source, message) in cases {
        let (fixture, _, _) = check_errors(&source);
        fixture.expect("E3047", message);
    }

    let source = format!(
        "{SLICE_BOX} \
         func convert(value: *SliceBox<[i32; 3]>) -> *SliceBox<[i64]> {{ value }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect_help(
        "E3047",
        "unsizing requires the same struct definition, identical prefix fields, and a legal unsized tail",
    );

    let source = format!(
        "{SLICE_BOX} \
         func convert(value: *SliceBox<[i32]>) -> *SliceBox<[i64]> {{ value }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect_help("E3047", "only a pointer to a sized value can be unsized");

    let source = format!(
        "{SLICE_BOX} \
         func convert(value: i32) -> *SliceBox<[i32]> {{ value }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect_help("E3047", "requires a pointer to a sized value");
}

#[test]
fn missing_trait_impls_are_reported_for_structural_unsizing() {
    let source = "
        trait Area { func area(self: *Self) -> i32; }
        struct Missing { side: i32 }
        struct DynBox<T: ?Sized> { head: i32, tail: T }
        func convert(value: *DynBox<Missing>) -> *DynBox<dyn Area> { value }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3046", "does not implement");
    fixture.expect_help("E3046", "implement the trait");
}

#[test]
fn overlapping_impls_report_both_coherence_and_the_ambiguous_proof() {
    let source = "
        trait Area { func area(self: *Self) -> i32; }
        trait Left {}
        trait Right {}
        struct Square { side: i32 }
        impl<T: Left> Area for T { func area(self: *T) -> i32 { 0 } }
        impl<T: Right> Area for T { func area(self: *T) -> i32 { 0 } }
        impl Left for Square {}
        impl Right for Square {}
        struct DynBox<T: ?Sized> { head: i32, tail: T }
        func convert(value: *DynBox<Square>) -> *DynBox<dyn Area> { value }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E2058", "overlaps");
    fixture.expect("E3046", "more than one implementation");
}

#[test]
fn a_custom_dst_cannot_implement_copy() {
    let source = format!(
        "{SLICE_BOX}\
         impl Copy for SliceBox<[i32]> {{}}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3076", "unsized");
}

#[test]
fn illegal_tails_and_c_representation_tails_are_rejected() {
    let (fixture, _, _) = check_errors("struct Bad { tail: [i32], head: i32 }");
    fixture.expect("E3010", "unsized type");

    let (fixture, _, _) = check_errors("extern struct Bad { head: c_int, tail: [c_int] }");
    fixture.expect("E3084", "unsized");
}
