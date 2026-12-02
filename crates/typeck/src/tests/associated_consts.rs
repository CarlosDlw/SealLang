//! Associated constants: declarations, implementations, and value bodies.

use super::support::{check_clean, check_errors};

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
fn reading_an_associated_constant_names_the_missing_value() {
    // The name resolves, but the value is produced together with the
    // implementation's instance, which this pipeline does not evaluate. The
    // read is reported instead of being typed from nothing.
    let source = format!("{LIMIT} func main() -> i32 {{ Counter::MAX }}");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect(
        "E3144",
        "the value of the associated constant `MAX` is not available",
    );
}

#[test]
fn every_spelling_of_a_constant_read_is_reported() {
    let source = format!(
        "{LIMIT} \
         func inherited() -> i32 {{ Counter::MIN }} \
         func qualified() -> i32 {{ <Counter as Limit>::MAX }} \
         func bounded<T: Limit>() -> i32 {{ T::MAX }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3144", "the value of the associated constant `MIN`");
    fixture.expect("E3144", "the value of the associated constant `MAX`");
}

#[test]
fn a_read_inside_a_constant_initializer_is_reported() {
    let source = format!("{LIMIT} const DOUBLE: i32 = Counter::MAX * 2;");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect(
        "E3144",
        "the value of the associated constant `MAX` is not available",
    );
}

#[test]
fn an_associated_constant_of_a_generic_impl_checks_against_its_parameter() {
    check_clean(
        "trait Boxed { const EMPTY: Self; } \
         struct Holder<T> { value: T } \
         impl Boxed for Holder<i32> { const EMPTY: Self = Holder { value: 0 }; }",
    );
}
