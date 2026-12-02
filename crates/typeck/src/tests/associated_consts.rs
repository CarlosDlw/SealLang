//! Associated constants: declarations, implementations, and value bodies.

use seal_ty::ConstRef;

use super::support::{check_clean, check_errors, expect_ty, expr_ty, function, tail};

const LIMIT: &str = "\
trait Limit { \
    const MAX: i32; \
    const MIN: i32 = 0; \
} \
struct Counter { hits: i32 } \
impl Limit for Counter { const MAX: i32 = 100; } \
";

#[test]
fn a_trait_and_its_implementation_declare_associated_constants() {
    check_clean(LIMIT);
}

#[test]
fn an_inherent_impl_declares_an_associated_constant() {
    check_clean(
        "struct Counter { hits: i32 } \
         impl Counter { const ZERO: i32 = 0; }",
    );
}

#[test]
fn an_associated_constant_body_is_a_constant_context() {
    // The callee is an ordinary function, so the value cannot be produced at
    // compile time. The diagnostic is the same one a module-scope `const`
    // receives, because the body kind is the same.
    let source = "\
        func compute() -> i32 { 1 } \
        trait Limit { const MAX: i32; } \
        struct Counter { hits: i32 } \
        impl Limit for Counter { const MAX: i32 = compute(); }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E4011", "cannot call a non-`const` function");
}

#[test]
fn an_associated_constant_may_call_a_const_function() {
    check_clean(
        "const func answer() -> i32 { 42 } \
         trait Limit { const MAX: i32; } \
         struct Counter { hits: i32 } \
         impl Limit for Counter { const MAX: i32 = answer(); }",
    );
}

#[test]
fn an_associated_constant_needs_a_sized_type() {
    let source = "\
        trait Limit { const NAME: str; } \
        struct Counter { hits: i32 } \
        impl Limit for Counter { const NAME: str = \"counter\"; }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3057", "must have a `Sized` type");
}

#[test]
fn reading_an_associated_constant_records_the_declaration() {
    // The read is typed from the declaration and records the trait reference
    // that selects the implementation, so the value is decided once the self
    // type is concrete.
    let source = format!("{LIMIT} func main() -> i32 {{ Counter::MAX }}");
    let (fixture, hir, results) = check_errors(&source);
    assert!(fixture.diagnostics().is_empty(), "the read is accepted");
    let (_, body) = function(&fixture, &hir, "main");
    let read = tail(body);
    let reference = results
        .assoc_const(body, read)
        .expect("a read records the constant it selects");
    let ConstRef::Projection { constant, .. } = reference else {
        panic!("an associated constant is read through a projection");
    };
    assert_eq!(
        fixture.symbol(hir.definitions().name(constant)),
        "MAX",
        "the projection names the declaration"
    );
    expect_ty(&hir, expr_ty(&results, body, read), "i32");
}

#[test]
fn every_spelling_of_a_constant_read_is_accepted() {
    let source = format!(
        "{LIMIT} \
         func inherited() -> i32 {{ Counter::MIN }} \
         func qualified() -> i32 {{ <Counter as Limit>::MAX }} \
         func bounded<T: Limit>() -> i32 {{ T::MAX }}"
    );
    check_clean(&source);
}

#[test]
fn a_read_inside_a_constant_initializer_is_accepted() {
    let source = format!("{LIMIT} const DOUBLE: i32 = Counter::MAX * 2;");
    check_clean(&source);
}

#[test]
fn a_required_constant_without_a_definition_is_reported() {
    let source = "\
        trait Limit { const MAX: i32; } \
        struct Counter { hits: i32 } \
        impl Limit for Counter {}";
    let (fixture, _, _) = check_errors(source);
    fixture.expect(
        "E3138",
        "requires the associated constant `MAX`, which `Counter` does not define",
    );
    fixture.expect_help("E3138", "add `const MAX: Type = value;` to this impl block");
}

#[test]
fn a_constant_the_trait_does_not_declare_is_reported() {
    let source = "\
        trait Limit { const MAX: i32; } \
        struct Counter { hits: i32 } \
        impl Limit for Counter { \
            const MAX: i32 = 100; \
            const OTHER: i32 = 1; \
        }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect(
        "E3139",
        "the trait `Limit` does not declare the associated constant `OTHER`",
    );
}

#[test]
fn an_implementation_type_must_match_the_declaration() {
    let source = "\
        trait Limit { const MAX: i32; } \
        struct Counter { hits: i32 } \
        impl Limit for Counter { const MAX: i64 = 100; }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3140", "the associated constant `MAX` has the wrong type");
    fixture.expect_help("E3140", "declares `MAX` as `i32`");
}

#[test]
fn a_declaration_of_type_self_is_the_implemented_type() {
    // The declaration is written over `Self`, so the comparison substitutes the
    // implementation's target before both sides are compared.
    check_clean(
        "trait Zero { const ZERO: Self; } \
         struct Counter { hits: i32 } \
         impl Zero for Counter { const ZERO: Self = Counter { hits: 0 }; }",
    );
}

#[test]
fn a_read_of_a_trait_constant_records_its_declaration() {
    let source = format!("{LIMIT} func main() -> i32 {{ Counter::MAX }}");
    let (fixture, hir, results) = check_errors(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let read = tail(body);
    let reference = results
        .assoc_const(body, read)
        .expect("a read records the constant it selects");
    let ConstRef::Projection {
        constant,
        trait_ref,
    } = reference
    else {
        panic!("a trait constant is a projection until the implementation is selected");
    };
    assert_eq!(
        fixture.symbol(hir.definitions().name(constant)),
        "MAX",
        "the reference names the declaration"
    );
    assert_eq!(
        fixture.symbol(hir.definitions().name(trait_ref.trait_def)),
        "Limit"
    );
    expect_ty(&hir, expr_ty(&results, body, read), "i32");
}

#[test]
fn a_read_of_an_inherent_constant_records_its_definition() {
    let source = "\
        struct Counter { hits: i32 } \
        impl Counter { const ZERO: i32 = 0; } \
        func main() -> i32 { Counter::ZERO }";
    let (fixture, hir, results) = check_errors(source);
    let (_, body) = function(&fixture, &hir, "main");
    let read = tail(body);
    let reference = results
        .assoc_const(body, read)
        .expect("a read records the constant it selects");
    let ConstRef::Def { def, .. } = reference else {
        panic!("an inherent constant is already a definition");
    };
    assert_eq!(
        fixture.symbol(hir.definitions().name(def)),
        "ZERO",
        "the reference names the definition"
    );
    expect_ty(&hir, expr_ty(&results, body, read), "i32");
    assert!(fixture.diagnostics().is_empty(), "the read is accepted");
}

#[test]
fn a_typed_read_agrees_with_the_declaration() {
    // The read is typed from the declaration, so a binding annotated with that
    // type agrees with it.
    let source = format!("{LIMIT} func main() -> i32 {{ let value: i32 = Counter::MIN; value }}");
    let (fixture, _, _) = check_errors(&source);
    assert!(
        fixture.codes().is_empty(),
        "the annotation matches the read"
    );
}

#[test]
fn a_read_through_a_trait_object_is_reported() {
    let source = "\
        trait Limit { const MAX: i32; } \
         func read() -> i32 { <dyn Limit as Limit>::MAX }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3143", "`MAX` cannot be read through a trait object");
}

#[test]
fn an_associated_constant_of_a_generic_impl_checks_against_its_parameter() {
    check_clean(
        "trait Boxed { const EMPTY: Self; } \
         struct Holder<T> { value: T } \
         impl Boxed for Holder<i32> { const EMPTY: Self = Holder { value: 0 }; }",
    );
}
