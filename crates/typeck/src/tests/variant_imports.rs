//! Type checking for unqualified variant constructors.

use super::support::{
    Fixture, check_clean, check_package_clean, check_with_prelude_clean, expr_ty, function,
    let_binding, statements, tail, ty_text_with,
};

#[test]
fn the_shipped_prelude_constructs_some_without_an_import() {
    let (fixture, hir, results) = check_with_prelude_clean(&[
        (
            "main.sl",
            "public enum Option { Some(i32), None }\n\
             func main() -> Option { Some(1) }",
        ),
        (
            "prelude.sl",
            "module prelude;\n\
             public use root::Option::{Some, None};",
        ),
    ]);
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, tail(&hir, body))),
        "Option"
    );
}

#[test]
fn the_shipped_prelude_matches_some_and_none_without_an_import() {
    check_with_prelude_clean(&[
        (
            "main.sl",
            "public enum Option { Some(i32), None }\n\
             func main(option: Option) -> i32 {\n\
               match option { Some(value) => value, None => 0 }\n\
             }",
        ),
        (
            "prelude.sl",
            "module prelude;\n\
             public use root::Option::{Some, None};",
        ),
    ]);
}

#[test]
fn a_local_named_none_shadows_the_prelude_in_a_pattern() {
    check_with_prelude_clean(&[
        (
            "main.sl",
            "public enum Option { Some(i32), None }\n\
             func main(None: i32) -> i32 {\n\
               let value = None;\n\
               match value { None => None }\n\
             }",
        ),
        (
            "prelude.sl",
            "module prelude;\n\
             public use root::Option::{Some, None};",
        ),
    ]);
}

#[test]
fn a_module_item_named_some_shadows_the_prelude_without_a_collision() {
    check_with_prelude_clean(&[
        (
            "main.sl",
            "public enum Option { Some(i32), None }\n\
             public func Some() -> i32 { 7 }\n\
             func main() -> i32 { Some() }",
        ),
        (
            "prelude.sl",
            "module prelude;\n\
             public use root::Option::{Some, None};",
        ),
    ]);
}

#[test]
fn a_module_glob_imports_functions_and_types_into_their_namespaces() {
    let (fixture, hir, results) = check_package_clean(&[
        (
            "main.sl",
            "use math::*;\nuse shapes::*;\n\
             func main() -> i32 {\n\
               let point: Point = Point { x: 40 };\n\
               add(point.x, 2)\n\
             }",
        ),
        (
            "math.sl",
            "module math;\n\
             internal func add(left: i32, right: i32) -> i32 { left + right }",
        ),
        (
            "shapes.sl",
            "module shapes;\ninternal struct Point { internal x: i32 }",
        ),
    ]);
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, tail(&hir, body))),
        "i32"
    );
}

#[test]
fn a_glob_imported_ambiguous_pattern_is_rejected() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use a::OptionA::*;\nuse b::OptionB::*;\n\
             func main(value: a::OptionA) -> i32 {\n\
               match value { Some(inner) => inner, None => 0 }\n\
             }",
        ),
        (
            "a.sl",
            "module a;\ninternal enum OptionA { Some(i32), None }",
        ),
        (
            "b.sl",
            "module b;\ninternal enum OptionB { Some(i32), None }",
        ),
    ]);
    let _ = fixture.check(64);
    fixture.expect("E2105", "ambiguous");
}

#[test]
fn a_glob_import_infers_the_enum_arguments_from_its_payload() {
    let (fixture, hir, results) = check_clean(
        "use root::Option::*; \
         enum Option<T> { Some(T), None } \
         func main() -> Option<i32> { Some(10) }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, tail(&hir, body))),
        "Option<i32>"
    );
}

#[test]
fn a_glob_imported_unit_variant_uses_the_expected_arguments() {
    let (fixture, hir, results) = check_clean(
        "use root::Option::*; \
         enum Option<T> { Some(T), None } \
         func main() -> Option<i32> { None }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, tail(&hir, body))),
        "Option<i32>"
    );
}

#[test]
fn a_constructor_infers_the_enum_arguments_from_its_payload() {
    let (fixture, hir, results) = check_clean(
        "use root::Option::Some; \
         enum Option<T> { Some(T), None } \
         func main() -> Option<i32> { Some(10) }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, tail(&hir, body))),
        "Option<i32>"
    );
}

#[test]
fn a_constructor_follows_the_expected_enum_arguments() {
    let (fixture, hir, results) = check_clean(
        "use root::Option::Some; \
         enum Option<T> { Some(T), None } \
         func main() { let value: Option<bool> = Some(true); }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let local = let_binding(&hir, statements(&hir, body)[0]);
    let local_ty = results.local_ty(local).expect("binding type");
    assert_eq!(ty_text_with(&fixture, &hir, local_ty), "Option<bool>");
}

#[test]
fn a_unit_constructor_uses_the_expected_enum_arguments() {
    let (fixture, hir, results) = check_clean(
        "use root::Option::None; \
         enum Option<T> { Some(T), None } \
         func main() -> Option<i32> { None }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, tail(&hir, body))),
        "Option<i32>"
    );
}

#[test]
fn a_unit_constructor_without_a_context_needs_annotations() {
    let fixture = Fixture::new(
        "use root::Option::None; \
         enum Option<T> { Some(T), None } \
         func main() { let absent = None; }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3038", "cannot infer type parameter");
}

#[test]
fn a_constructor_with_the_wrong_arity_is_rejected() {
    let fixture = super::support::Fixture::new(
        "use root::Option::{Some, None}; \
         enum Option<T> { Some(T), None } \
         func main() { let missing = Some(); let extra = Some(1, 2); }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2038", "takes 1 field(s)");
}

#[test]
fn a_unit_constructor_called_with_parentheses_is_rejected() {
    let fixture = super::support::Fixture::new(
        "use root::Option::None; \
         enum Option<T> { Some(T), None } \
         func main() { let absent = None(); }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2039", "without parentheses");
}

#[test]
fn a_named_variant_cannot_be_called_positionally() {
    let fixture = super::support::Fixture::new(
        "use root::Shape::Point; \
         enum Shape { Point { x: i32 } } \
         func main() { let point = Point(1); }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2037", "has named fields");
}

#[test]
fn a_fielded_constructor_used_as_a_value_is_rejected() {
    let fixture = super::support::Fixture::new(
        "use root::Option::Some; \
         enum Option<T> { Some(T), None } \
         func main() { let constructor = Some; }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2106", "has fields");
}

#[test]
fn explicit_type_arguments_on_a_bare_call_are_rejected() {
    let fixture = super::support::Fixture::new(
        "use root::Option::Some; \
         enum Option<T> { Some(T), None } \
         func main() { let value = Some::<i32>(1); }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2109", "cannot take type arguments");
}

#[test]
fn explicit_type_arguments_on_a_bare_unit_value_are_rejected() {
    let fixture = super::support::Fixture::new(
        "use root::Option::None; \
         enum Option<T> { Some(T), None } \
         func main() { let absent = None::<i32>; }",
    );
    let _ = fixture.check(64);
    fixture.expect("E2109", "cannot take type arguments");
}

#[test]
fn the_constructor_and_the_qualified_form_have_the_same_type() {
    let (fixture, hir, results) = check_clean(
        "use root::Option::Some; \
         enum Option<T> { Some(T), None } \
         func main() -> Option<i32> { \
           let unqualified = Some(1); \
           let qualified = Option::Some(1); \
           if true { unqualified } else { qualified } \
         }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, tail(&hir, body))),
        "Option<i32>"
    );
}

#[test]
fn imported_variants_check_exhaustively_in_a_match() {
    let _ = check_clean(
        "use root::Option::{Some, None}; \
         enum Option { Some(i32), None } \
         func main(option: Option) -> i32 { \
           match option { Some(value) => value, None => 0 } \
         }",
    );
}

#[test]
fn imported_variants_check_in_match_guards() {
    let _ = check_clean(
        "use root::Option::{Some, None}; \
         enum Option { Some(i32), None } \
         func main(option: Option) -> i32 { \
           match option { \
             Some(value) if value > 0 => value, \
             Some(_) => 0, \
             None => 0, \
           } \
         }",
    );
}

#[test]
fn an_imported_variant_checks_in_if_let() {
    let _ = check_clean(
        "use root::Option::Some; \
         enum Option { Some(i32), None } \
         func main(option: Option) -> i32 { \
           if let Some(value) = option { value } else { 0 } \
         }",
    );
}

#[test]
fn an_imported_variant_checks_in_while_let() {
    let _ = check_clean(
        "use root::Option::Some; \
         enum Option { Some(i32), None } \
         func next() -> Option { Option::None } \
         func main() -> i32 { \
           let mut total = 0; \
           while let Some(value) = next() { total += value; } \
           total \
         }",
    );
}

#[test]
fn a_const_annotation_checks_the_constructor_payload() {
    let fixture = super::support::Fixture::new(
        "use root::Option::Some; \
         enum Option<T> { Some(T), None } \
         const PRESENT: Option<i32> = Some(true); \
         func main() {}",
    );
    let _ = fixture.check(64);
    fixture.expect("E3001", "mismatched types");
}
