//! Trait method dispatch, ambiguity, and shared reborrow.

use seal_def::{DefId, DefKind};
use seal_hir::ExprKind;

use crate::{MethodKind, ReceiverAdjust};

use super::support::{Fixture, check_clean, check_errors, expr_ty, function, tail, ty_text_with};

const SHAPE: &str = "\
struct Circle { radius: i32 } \
trait Shape { func area(self: *Self) -> i32; } \
impl Shape for Circle { func area(self: *Circle) -> i32 { (*self).radius * (*self).radius } }";

#[test]
fn a_self_default_resolves_through_a_bound_and_an_impl_header() {
    let source = "\
trait Add<Rhs = Self> { func add(self: *Self, other: Rhs) -> Self; } \
struct Point { x: i32 } \
impl Add for Point { \
    func add(self: *Point, other: Point) -> Point { Point { x: (*self).x + other.x } } \
} \
func call_impl(first: *Point, second: Point) -> Point { first.add(second) } \
func call_bound<T: Add>(first: *T, second: T) -> T { first.add(second) }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "call_impl");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "Point"
    );
    let (_, body) = function(&fixture, &hir, "call_bound");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "T"
    );
}

#[test]
fn a_bound_projection_is_concrete_at_the_call_site_and_rigid_in_the_body() {
    let source = "\
        trait Container { type Item; func first(self: *Self) -> Self::Item; } \
        struct Bytes { value: u8 } \
        impl Container for Bytes { \
            type Item = u8; \
            func first(self: *Bytes) -> u8 { (*self).value } \
        } \
        func read<T: Container>(value: *T) -> T::Item { value.first() } \
        func call(value: *Bytes) -> u8 { read(value) }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "read");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "<T as Container>::Item"
    );
    let (_, body) = function(&fixture, &hir, "call");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "u8"
    );
}

#[test]
fn a_rigid_projection_is_not_a_concrete_type() {
    let source = "\
        trait Container { type Item; } \
        func read<T: Container>(value: *T) -> u8 { 0 } \
        func misuse<T: Container>(value: T) -> u8 { value }";
    let fixture = Fixture::new(source);
    let _ = fixture.check(64);
    assert!(!fixture.codes().is_empty(), "the mismatch is reported");
}

#[test]
fn a_bound_with_a_binding_is_proven_only_by_the_matching_implementation() {
    let source = "\
        trait Container { type Item; } \
        struct Bytes { value: u8 } \
        impl Container for Bytes { type Item = u8; } \
        func read<T: Container<Item = u8>>(value: *T) { } \
        func call(value: *Bytes) { read(value) }";
    let (fixture, hir, _) = check_clean(source);
    let _ = hir;
    fixture.assert_clean();
}

#[test]
fn a_call_that_violates_a_bound_binding_is_rejected() {
    let source = "\
        trait Container { type Item; } \
        struct Bytes { value: u8 } \
        impl Container for Bytes { type Item = i32; } \
        func read<T: Container<Item = u8>>(value: *T) { } \
        func call(value: *Bytes) { read(value) }";
    let fixture = Fixture::new(source);
    let _ = fixture.check(64);
    assert!(
        fixture.codes().iter().any(|code| code == "E3039"),
        "the binding is not satisfied: {:?}",
        fixture.codes()
    );
}

#[test]
fn only_the_qualified_form_resolves_between_two_traits() {
    let ambiguous = "\
        trait Left { type Item; func left(self: *Self) -> Self::Item; } \
        trait Right { type Item; func right(self: *Self) -> Self::Item; } \
        func pick<T: Left + Right>(value: *T) -> T::Item { value.left() }";
    let fixture = Fixture::new(ambiguous);
    let _ = fixture.check(64);
    fixture.expect("E3129", "is ambiguous");

    let qualified = "\
        trait Left { type Item; func left(self: *Self) -> Self::Item; } \
        trait Right { type Item; func right(self: *Self) -> Self::Item; } \
        func pick<T: Left + Right>(value: *T) -> <T as Left>::Item { value.left() } \
        func call(value: *Bytes) -> u8 { pick(value) } \
        struct Bytes { value: u8 } \
        impl Left for Bytes { type Item = u8; func left(self: *Bytes) -> u8 { (*self).value } } \
        impl Right for Bytes { type Item = i32; func right(self: *Bytes) -> i32 { 0 } }";
    check_clean(qualified);
}

const TWO_VALUE_TRAITS: &str = "\
struct Counter { hits: i32 } \
        trait Left { func value(self: *Self) -> i32; } \
        trait Right { func value(self: *Self) -> i32; } \
        impl Left for Counter { func value(self: *Counter) -> i32 { (*self).hits } } \
        impl Right for Counter { func value(self: *Counter) -> i32 { (*self).hits + 1 } }";

#[test]
fn a_ufcs_call_selects_the_written_trait() {
    let source = format!(
        "{TWO_VALUE_TRAITS} \
         func left(value: *Counter) -> i32 {{ <Counter as Left>::value(value) }} \
         func right(value: *Counter) -> i32 {{ <Counter as Right>::value(value) }}"
    );
    check_clean(&source);
}

#[test]
fn a_ufcs_call_works_through_a_trait_bound() {
    check_clean(
        "trait Value { func value(self: *Self) -> i32; } \
         func read<T: Value>(value: *T) -> i32 { <T as Value>::value(value) }",
    );
}

#[test]
fn a_ufcs_call_requires_the_exact_receiver_type() {
    let source = format!(
        "{TWO_VALUE_TRAITS} \
         func call(value: Counter) -> i32 {{ <Counter as Left>::value(value) }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn a_ufcs_call_requires_the_written_trait_to_be_implemented() {
    let source = "\
        trait Value { func value(self: *Self) -> i32; } \
        struct Counter { hits: i32 } \
        func call(value: *Counter) -> i32 { <Counter as Value>::value(value) }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3027", "trait `Value`");
}

#[test]
fn a_diamond_names_one_declaration_and_a_shadowing_supertrait_two() {
    // The diamond reaches `Base` once, so the shorthand is not ambiguous.
    check_clean(
        "trait Base { type Item; func item(self: *Self) -> Self::Item; } \
         trait Left: Base { } \
         trait Right: Base { } \
         func read<T: Left + Right>(value: *T) -> T::Item { value.item() }",
    );

    // A supertrait that redeclares the same name is a second declaration.
    let fixture = Fixture::new(
        "trait Base { type Item; } \
         trait Sub: Base { type Item; } \
         func read<T: Sub>(value: *T) -> T::Item { value.item() }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3129", "is ambiguous");
}

#[test]
fn each_cycle_reports_exactly_one_diagnostic() {
    let cases = [
        (
            "trait Container { type Item; } \
             struct Bytes { value: u8 } \
             impl Container for Bytes { type Item = Self::Item; }",
            "E3129",
        ),
        (
            "trait Container { type Item; type Other; } \
             struct Bytes { value: u8 } \
             impl Container for Bytes { type Item = Self::Other; type Other = Self::Item; }",
            "E3129",
        ),
        ("trait Left: Right { } trait Right: Left { }", "E2064"),
    ];
    for (source, code) in cases {
        let fixture = Fixture::new(source);
        let _ = fixture.check(64);
        let codes = fixture.codes();
        assert_eq!(
            codes.iter().filter(|candidate| *candidate == code).count(),
            1,
            "one cycle is one {code}: {codes:?}"
        );
    }
}

#[test]
fn a_projection_over_a_concrete_type_without_an_implementation_is_one_diagnostic() {
    let source = "\
        trait Container { type Item; } \
        struct Bytes { value: u8 } \
        func read() -> <Bytes as Container>::Item { panic(\"none\") }";
    let fixture = Fixture::new(source);
    let _ = fixture.check(64);
    let codes = fixture.codes();
    assert_eq!(
        codes.iter().filter(|code| *code == "E3129").count(),
        1,
        "the missing implementation is reported once: {codes:?}"
    );
    assert!(
        !codes.iter().any(|code| code == "E3001"),
        "the body does not cascade into a mismatch: {codes:?}"
    );
}

#[test]
fn an_implementation_that_violates_a_declared_bound_is_rejected() {
    let source = "\
        trait Container { type Item: Copy; } \
        struct Uncopyable { value: i32 } \
        impl Container for Uncopyable { type Item = Uncopyable; }";
    let fixture = Fixture::new(source);
    let _ = fixture.check(64);
    fixture.expect("E3128", "does not satisfy `Copy`");
}

#[test]
fn an_associated_type_without_a_size_bound_behind_a_pointer_is_accepted() {
    let source = "\
        trait Container { type Item: ?Sized; func borrow(self: *Self) -> *Self::Item; } \
        struct Bytes { value: u32 } \
        impl Container for Bytes { \
            type Item = str; \
            func borrow(self: *Bytes) -> *str { panic(\"sized\") } \
        } \
        func read<T: Container>(value: *T) -> *T::Item { value.borrow() }";
    let (fixture, hir, _) = check_clean(source);
    let _ = hir;
    fixture.assert_clean();
}

#[test]
fn a_relaxed_associated_type_cannot_be_stored_by_value() {
    let source = "\
        trait Container { type Item: ?Sized; } \
        func read<T: Container>(value: T::Item) -> i32 { 0 }";
    let fixture = Fixture::new(source);
    let _ = fixture.check(64);
    fixture.expect("E3010", "cannot have the unsized type");
}

#[test]
fn an_associated_type_for_a_primitive_provides_a_callable_method() {
    let source = "\
        trait Show { func show(self: *Self) -> i32; } \
        impl Show for i32 { func show(self: *i32) -> i32 { *self } } \
        func main() -> i32 { 7.show() }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("show is resolved");
    assert!(matches!(
        resolved.kind,
        MethodKind::Trait {
            receiver: seal_hir::ReceiverKind::Shared,
            ..
        }
    ));
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::SharedBorrow);
}

#[test]
fn primitive_associated_call_selects_the_matching_trait_argument() {
    let source = "\
        trait Make<T> { func make(value: T) -> Self; } \
        impl Make<u8> for i32 { func make(value: u8) -> i32 { value as i32 } } \
        impl Make<u16> for i32 { func make(value: u16) -> i32 { value as i32 } } \
        func from_u8() -> i32 { i32::make(7u8) } \
        func from_u16() -> i32 { i32::make(300u16) }";
    check_clean(source);
}

#[test]
fn primitive_associated_functions_cover_every_scalar_name() {
    let canonical = [
        ("i8", "0i8"),
        ("i16", "0i16"),
        ("i32", "0i32"),
        ("i64", "0i64"),
        ("i128", "0i128"),
        ("isize", "0isize"),
        ("u8", "0u8"),
        ("u16", "0u16"),
        ("u32", "0u32"),
        ("u64", "0u64"),
        ("u128", "0u128"),
        ("usize", "0usize"),
        ("f32", "0.0f32"),
        ("f64", "0.0f64"),
        ("bool", "false"),
        ("char", "'a'"),
    ];
    let aliases = [
        "c_char",
        "c_schar",
        "c_uchar",
        "c_short",
        "c_ushort",
        "c_int",
        "c_uint",
        "c_long",
        "c_ulong",
        "c_longlong",
        "c_ulonglong",
        "c_float",
        "c_double",
        "c_bool",
        "c_wchar",
        "size_t",
        "ssize_t",
        "ptrdiff_t",
        "intptr_t",
        "uintptr_t",
    ];

    let mut source = String::from("trait Zero { func zero() -> Self; } ");
    for (ty, value) in canonical {
        source.push_str(&format!(
            "impl Zero for {ty} {{ func zero() -> {ty} {{ {value} }} }} "
        ));
    }
    source.push_str("func main() { ");
    for (index, (ty, _)) in canonical.iter().enumerate() {
        source.push_str(&format!(
            "let v{index}: {ty} = {ty}::zero(); let _ = v{index}; "
        ));
    }
    for (index, ty) in aliases.iter().enumerate() {
        let name = index + canonical.len();
        source.push_str(&format!(
            "let v{name}: {ty} = {ty}::zero(); let _ = v{name}; "
        ));
    }
    source.push('}');

    let _ = check_clean(&source);
}

#[test]
fn an_implemented_trait_wins_over_the_intrinsic_catalog() {
    let source = "\
        trait Size { func len(self: *Self) -> bool; } \
        impl Size for [i32; 2] { func len(self: *[i32; 2]) -> bool { true } } \
        func main() -> bool { \
            let values = [1, 2]; \
            values.len() \
        }";
    check_clean(source);
}

#[test]
fn a_generic_trait_impl_matches_the_self_arguments() {
    let source = "\
        trait Keyed<K> { func key(self: *Self) -> K; } \
        struct Pair<T, U> { first: T, second: U } \
        impl<K> Keyed<K> for Pair<K, K> { \
            func key(self: *Pair<K, K>) -> K { (*self).first } \
        } \
        func main() -> i32 { \
            let pair = Pair { first: 1, second: 2 }; \
            pair.key() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("key is resolved");
    assert!(matches!(resolved.kind, MethodKind::Trait { .. }));
    assert_eq!(resolved.arg_tys.len(), 0);
}

#[test]
fn a_partially_fixed_trait_impl_matches_only_compatible_types() {
    let source = "\
        trait Keyed<K> { func key(self: *Self) -> K; } \
        struct Pair<T, U> { first: T, second: U } \
        impl<T> Keyed<i32> for Pair<T, i32> { \
            func key(self: *Pair<T, i32>) -> i32 { (*self).second } \
        } \
        func good() -> i32 { Pair { first: true, second: 1 }.key() } \
        func bad() -> i32 { Pair { first: 1, second: true }.key() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3027", "no method named `key`");
}

#[test]
fn a_bound_associated_function_records_its_symbolic_instantiation() {
    let source = "\
        trait Factory { func make() -> i32; } \
        func build<T: Factory>() -> i32 { T::make() }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "build");
    let call = tail(body);
    let ExprKind::Call { callee, .. } = body.expr(call).kind.clone() else {
        panic!("expected a call");
    };
    let ExprKind::Path {
        res: seal_hir::Res::TraitFunction { function, .. },
        ..
    } = body.expr(callee).kind
    else {
        panic!("expected a symbolic trait function path");
    };
    let instance = results
        .instantiation(body, call)
        .expect("instantiation recorded");
    assert_eq!(instance.def, function);
    assert_eq!(hir.ty_ctxt().substs_args(instance.args).len(), 1);
}

#[test]
fn a_generic_trait_method_infers_its_own_parameter_for_a_concrete_impl() {
    let source = "\
        trait Convert { func convert<U>(self: *Self, value: U) -> U; } \
        impl Convert for i32 { func convert<U>(self: *i32, value: U) -> U { value } } \
        func main() -> bool { 1.convert(true) }";
    check_clean(source);
}

#[test]
fn a_generic_trait_method_infers_its_own_parameter_through_a_bound() {
    let source = "\
        trait Convert { func convert<U>(self: *Self, value: U) -> U; } \
        func pass<T: Convert, U>(value: *T, input: U) -> U { value.convert(input) }";
    check_clean(source);
}

#[test]
fn a_trait_impl_for_a_reference_is_callable_on_a_reference() {
    let source = "\
        trait Show { func show(self: *Self) -> i32; } \
        impl Show for *i32 { func show(self: **i32) -> i32 { **self } } \
        func main() -> i32 { \
            let value = 7; \
            let pointer = &value; \
            pointer.show() \
        }";
    check_clean(source);
}

#[test]
fn a_generic_trait_impl_respects_value_and_exclusive_receivers() {
    let source = "\
        struct Wrapper<T> { value: T } \
        trait Take { func take(self: Self) -> i32; } \
        trait Reset { func reset(self: *mut Self); } \
        impl<T> Take for Wrapper<T> { func take(self: Wrapper<T>) -> i32 { 1 } } \
        impl<T> Reset for Wrapper<T> { \
            func reset(self: *mut Wrapper<T>) { } \
        } \
        func main() -> i32 { \
            let mut wrapper = Wrapper { value: 0 }; \
            wrapper.reset(); \
            wrapper.take() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let take = tail(body);
    assert!(matches!(
        results.method(body, take).expect("take is resolved").kind,
        MethodKind::Trait { .. }
    ));
}

#[test]
fn bound_checks_do_not_depend_on_call_order() {
    let source = "\
        trait Show { } \
        struct First { } struct Second { } \
        impl Show for First { } impl Show for Second { } \
        func need<T: Show>(value: T) { } \
        func forward() { need(First { }); need(Second { }); } \
        func backward() { need(Second { }); need(First { }); }";
    check_clean(source);
}

#[test]
fn trait_impls_cover_bool_and_tuples() {
    let source = "\
        trait Flag { func flag(self: *Self) -> bool; } \
        trait First { func first(self: *Self) -> i32; } \
        impl Flag for bool { func flag(self: *bool) -> bool { *self } } \
        impl First for (i32, bool) { func first(self: *(i32, bool)) -> i32 { (*self).0 } } \
        func main() -> bool { \
            let pair = (1, true); \
            let first = pair.first(); \
            let flag = pair.1; \
            flag.flag() \
        }";
    check_clean(source);
}

#[test]
fn a_transitive_supertrait_method_is_visible_from_the_leaf_trait() {
    let source = "\
        trait Root { func root(self: *Self) -> i32; } \
        trait Mid: Root { } \
        trait Leaf: Mid { } \
        func read<T: Leaf>(value: *T) -> i32 { value.root() }";
    check_clean(source);
}

#[test]
fn self_in_a_generic_trait_impl_method_is_the_implementing_type() {
    let source = "\
        struct Wrapper<T> { value: T } \
        trait Same { func same(self: Self) -> Self; } \
        impl<T> Same for Wrapper<T> { func same(self: Wrapper<T>) -> Wrapper<T> { self } } \
        func main() -> i32 { \
            let wrapper = Wrapper { value: 1 }; \
            let copy = wrapper.same(); \
            copy.value \
        }";
    check_clean(source);
}

#[test]
fn a_subtrait_method_is_callable_through_the_supertrait_relation() {
    let source = "\
        trait Base { func base(self: *Self) -> i32; } \
        trait Child: Base { } \
        struct Point { x: i32 } \
        impl Base for Point { func base(self: *Point) -> i32 { (*self).x } } \
        impl Child for Point { } \
        func read<T: Child>(value: *T) -> i32 { value.base() }";
    check_clean(source);
}

#[test]
fn trait_methods_resolve_statically_to_the_implementation() {
    let (fixture, hir, results) = check_clean(&format!(
        "{SHAPE} func main() -> i32 {{ let circle = Circle {{ radius: 3 }}; circle.area() }}"
    ));
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("area is resolved");
    assert!(matches!(resolved.kind, MethodKind::Trait { .. }));
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::SharedBorrow);
}

#[test]
fn a_trait_associated_function_has_a_signature() {
    let (fixture, hir, results) = check_clean(
        "struct Circle { radius: i32 } \
         trait Shape { func unit() -> i32; } \
         impl Shape for Circle { func unit() -> i32 { 7 } } \
         func main() -> i32 { Circle::unit() }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    let ExprKind::Path {
        res: seal_hir::Res::Function(function),
        ..
    } = body.expr(callee).kind
    else {
        panic!("expected a function path");
    };
    let signature = results
        .signature(function)
        .expect("the associated function has a signature");
    assert!(signature.params.is_empty());
    assert_eq!(
        signature.ret,
        results.signature(function).expect("signed").ret
    );
}

#[test]
fn a_qualified_default_function_is_checked_and_recorded() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Factory { func make() -> i32 { 1 } } \
        impl Factory for Circle { } \
        func main() -> i32 { Circle::make() }";
    let (fixture, hir, results) = check_clean(source);
    let make = trait_method_named(&fixture, &hir, "make");
    let (_, body) = function(&fixture, &hir, "main");
    let call = tail(body);
    let ExprKind::Call { callee, .. } = body.expr(call).kind.clone() else {
        panic!("expected a call");
    };
    assert!(matches!(
        body.expr(callee).kind,
        ExprKind::Path {
            res: seal_hir::Res::TraitFunction { .. },
            ..
        }
    ));
    let instance = results
        .instantiation(body, call)
        .expect("the default function is instantiated");
    assert_eq!(instance.def, make);
    assert_eq!(
        super::support::ty_text_with(
            &fixture,
            &hir,
            super::support::expr_ty(&results, body, call)
        ),
        "i32"
    );
}

#[test]
fn a_generic_qualified_default_uses_the_written_type_arguments() {
    let source = "\
        struct Wrapper<T> { value: T } \
        trait Factory<T> { func make(value: T) -> T { value } } \
        impl<T> Factory<T> for Wrapper<T> { } \
        func main() -> i32 { Wrapper::<i32>::make(7) }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let call = tail(body);
    let instance = results
        .instantiation(body, call)
        .expect("the generic default is instantiated");
    let arguments = hir.ty_ctxt().substs_args(instance.args);
    assert_eq!(arguments.len(), 2);
    assert_eq!(
        hir.ty_ctxt()
            .display_generic_arg_with(arguments[0], fixture.interner()),
        "Wrapper<i32>"
    );
    assert_eq!(
        hir.ty_ctxt()
            .display_generic_arg_with(arguments[1], fixture.interner()),
        "i32"
    );
}

#[test]
fn self_as_an_associated_function_is_symbolic_in_a_default_body() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Factory { \
            func make() -> i32 { 1 } \
            func twice() -> i32 { Self::make() } \
        } \
        impl Factory for Circle { } \
        func main() -> i32 { Circle::twice() }";
    let (fixture, hir, results) = check_clean(source);
    let make = trait_method_named(&fixture, &hir, "make");
    let twice = trait_method_named(&fixture, &hir, "twice");
    let body = hir.body_of(twice).expect("twice has a default body");
    let inner = results
        .instantiation(body, tail(body))
        .expect("Self::make is instantiated symbolically");
    assert_eq!(inner.def, make);
    let (_, main) = function(&fixture, &hir, "main");
    let outer = results
        .instantiation(main, tail(main))
        .expect("twice is instantiated on Circle");
    assert_eq!(outer.def, twice);
}

#[test]
fn an_override_of_an_associated_default_is_used() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Factory { func make() -> i32 { 1 } } \
        impl Factory for Circle { func make() -> i32 { 2 } } \
        func main() -> i32 { Circle::make() }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let call = tail(body);
    let instance = results
        .instantiation(body, call)
        .expect("make is instantiated");
    assert_eq!(hir.definitions().kind(instance.def), DefKind::Function);
}

#[test]
fn an_inherent_method_shadows_a_trait_method() {
    let source = "\
struct Circle { radius: i32 } \
trait Shape { func size(self: *Self) -> i32; } \
impl Shape for Circle { func size(self: *Circle) -> i32 { 1 } } \
impl Circle { func size(self: *Circle) -> i32 { 2 } } \
func main() -> i32 { let circle = Circle { radius: 1 }; circle.size() }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("size is resolved");
    assert!(matches!(resolved.kind, MethodKind::User { .. }));
}

#[test]
fn two_traits_with_the_same_method_name_are_ambiguous() {
    let source = "\
struct Circle { radius: i32 } \
trait Shape { func size(self: *Self) -> i32; } \
trait Area { func size(self: *Self) -> i32; } \
impl Shape for Circle { func size(self: *Circle) -> i32 { 1 } } \
impl Area for Circle { func size(self: *Circle) -> i32 { 2 } } \
func main() -> i32 { let circle = Circle { radius: 1 }; circle.size() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E2028", "declared by more than one trait");
}

#[test]
fn an_ambiguous_trait_associated_function_is_reported() {
    let source = "\
struct Circle { radius: i32 } \
trait Shape { func unit() -> i32; } \
trait Area { func unit() -> i32; } \
impl Shape for Circle { func unit() -> i32 { 1 } } \
impl Area for Circle { func unit() -> i32 { 2 } } \
func main() -> i32 { Circle::unit() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E2028", "declared by more than one trait");
}

#[test]
fn a_mutable_receiver_reborrows_shared_for_a_read_only_trait_method() {
    let source = "\
struct Counter { value: i32 } \
trait Peak { func peak(self: *Self) -> i32; } \
impl Peak for Counter { func peak(self: *Counter) -> i32 { (*self).value } } \
func main() -> i32 { \
    let mut counter = Counter { value: 41 }; \
    let pointer = &mut counter; \
    pointer.peak() \
}";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("peak is resolved");
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::SharedReborrow);
    assert!(matches!(
        resolved.kind,
        MethodKind::Trait {
            receiver: seal_hir::ReceiverKind::Shared,
            ..
        }
    ));
}

#[test]
fn a_shared_receiver_cannot_call_an_exclusive_trait_method() {
    let source = "\
struct Counter { value: i32 } \
trait Bump { func bump(self: *mut Self); } \
impl Bump for Counter { func bump(self: *mut Counter) { (*self).value += 1; } } \
func main() { \
    let mut counter = Counter { value: 0 }; \
    let pointer = &counter; \
    pointer.bump(); \
}";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3031", "expects `*mut Counter`");
}

#[test]
fn a_blanket_pointer_impl_takes_precedence_over_the_pointee_impl() {
    let source = "\
struct Counter { value: i32 } \
trait Peak { func peak(self: *mut Self) -> i32; func extra(self: *mut Self) -> i32 { self.peak() + 1 } } \
impl Peak for Counter { func peak(self: *mut Counter) -> i32 { (*self).value } } \
impl<T: Peak + ?Sized> Peak for *mut T { func peak(self: *mut *mut T) -> i32 { let target = *self; target.peak() + 10 } } \
func main() -> i32 { \
    let mut counter = Counter { value: 4 }; \
    let mut pointer: *mut Counter = &mut counter; \
    pointer.extra() \
}";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("extra is resolved");
    assert!(matches!(resolved.kind, MethodKind::TraitBound { .. }));
}

#[test]
fn an_inherent_method_still_wins_over_a_trait_associated_function() {
    let source = "\
struct Circle { radius: i32 } \
trait Shape { func unit() -> i32; } \
impl Shape for Circle { func unit() -> i32 { 1 } } \
impl Circle { func unit() -> i32 { 2 } } \
func main() -> i32 { Circle::unit() }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    let ExprKind::Path {
        res: seal_hir::Res::Function(function),
        ..
    } = body.expr(callee).kind
    else {
        panic!("expected a function path");
    };
    assert_eq!(
        hir.definitions().get(function).parent,
        Some(
            hir.definitions()
                .iter_enumerated()
                .find(|(_, data)| data.kind == seal_def::DefKind::Struct)
                .map(|(id, _)| id)
                .expect("Circle exists")
        )
    );
    assert!(results.signature(function).is_some());
}

#[test]
fn a_value_receiver_rejects_a_reference_receiver() {
    let source = "\
struct Token { value: i32 } \
trait Consume { func consume(self: Self) -> i32; } \
impl Consume for Token { func consume(self: Token) -> i32 { self.value } } \
func main() -> i32 { let token = Token { value: 1 }; let view = &token; view.consume() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3031", "expects `Token`");
}

#[test]
fn a_value_receiver_cannot_move_out_of_a_reference() {
    let source = "\
struct Token { value: i32 } \
trait Consume { func consume(self: Self) -> i32; } \
impl Consume for Token { func consume(self: Token) -> i32 { self.value } } \
func take(p: *mut Token) -> i32 { (*p).consume() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3018", "cannot move out of a reference");
}

#[test]
fn a_value_receiver_cannot_move_out_of_a_slice() {
    let source = "\
struct Token { value: i32 } \
trait Consume { func consume(self: Self) -> i32; } \
impl Consume for Token { func consume(self: Token) -> i32 { self.value } } \
func first(tokens: *[Token]) -> i32 { tokens[0].consume() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3018", "cannot move out of a reference");
}

#[test]
fn a_shared_receiver_borrows_a_slice_element_instead_of_moving_it() {
    check_clean(
        "struct Token { value: i32 }\n\
         trait View { func view(self: *Self) -> i32; }\n\
         impl View for Token { func view(self: *Token) -> i32 { (*self).value } }\n\
         func first(tokens: *[Token]) -> i32 { tokens[0].view() }",
    );
}

#[test]
fn a_shared_receiver_borrows_an_explicit_dereference_instead_of_moving_it() {
    check_clean(
        "struct Token { value: i32 }\n\
         trait View { func view(self: *Self) -> i32; }\n\
         impl View for Token { func view(self: *Token) -> i32 { (*self).value } }\n\
         func peek(token: *mut Token) -> i32 { (*token).view() }",
    );
}

#[test]
fn a_value_receiver_cannot_move_out_of_an_array_behind_a_reference() {
    for reference in ["*[Token; 2]", "*mut [Token; 2]"] {
        let source = "struct Token { value: i32 } \
             trait Consume { func consume(self: Self) -> i32; } \
             impl Consume for Token { func consume(self: Token) -> i32 { self.value } } \
             func first(tokens: REF) -> i32 { tokens[0].consume() }";
        let (fixture, _, _) = check_errors(&source.replace("REF", reference));
        fixture.expect("E3018", "cannot move out of a reference");
    }
}

#[test]
fn a_shared_receiver_borrows_an_array_element_behind_a_reference() {
    for reference in ["*[Token; 2]", "*mut [Token; 2]"] {
        let source = "struct Token { value: i32 } \
             trait View { func view(self: *Self) -> i32; } \
             impl View for Token { func view(self: *Token) -> i32 { (*self).value } } \
             func first(tokens: REF) -> i32 { tokens[0].view() }";
        check_clean(&source.replace("REF", reference));
    }
}

#[test]
fn a_value_receiver_cannot_move_a_field_out_of_a_dereference() {
    let source = "\
struct Token { value: i32 } \
struct Holder { token: Token } \
trait Consume { func consume(self: Self) -> i32; } \
impl Consume for Token { func consume(self: Token) -> i32 { self.value } } \
func take(holder: *mut Holder) -> i32 { (*holder).token.consume() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3018", "cannot move out of a reference");
}

#[test]
fn a_shared_receiver_borrows_a_field_of_a_dereference() {
    check_clean(
        "struct Token { value: i32 }\n\
         struct Holder { token: Token }\n\
         trait View { func view(self: *Self) -> i32; }\n\
         impl View for Token { func view(self: *Token) -> i32 { (*self).value } }\n\
         func peek(holder: *mut Holder) -> i32 { (*holder).token.view() }",
    );
}

#[test]
fn a_value_receiver_cannot_move_out_of_a_nested_dereference() {
    let source = "\
struct Token { value: i32 } \
trait Consume { func consume(self: Self) -> i32; } \
impl Consume for Token { func consume(self: Token) -> i32 { self.value } } \
func take(token: *mut *mut Token) -> i32 { (**token).consume() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3018", "cannot move out of a reference");
}

#[test]
fn a_shared_receiver_borrows_through_a_nested_dereference() {
    check_clean(
        "struct Token { value: i32 }\n\
         trait View { func view(self: *Self) -> i32; }\n\
         impl View for Token { func view(self: *Token) -> i32 { (*self).value } }\n\
         func peek(token: *mut *mut Token) -> i32 { (**token).view() }",
    );
}

#[test]
fn a_value_receiver_cannot_move_a_field_out_of_a_slice_element() {
    let source = "\
struct Token { value: i32 } \
struct Holder { token: Token } \
trait Consume { func consume(self: Self) -> i32; } \
impl Consume for Token { func consume(self: Token) -> i32 { self.value } } \
func first(holders: *[Holder]) -> i32 { holders[0].token.consume() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3018", "cannot move out of a reference");
}

#[test]
fn a_shared_receiver_borrows_a_field_of_a_slice_element() {
    check_clean(
        "struct Token { value: i32 }\n\
         struct Holder { token: Token }\n\
         trait View { func view(self: *Self) -> i32; }\n\
         impl View for Token { func view(self: *Token) -> i32 { (*self).value } }\n\
         func first(holders: *[Holder]) -> i32 { holders[0].token.view() }",
    );
}

#[test]
fn an_exclusive_receiver_borrows_a_mutable_slice_element() {
    check_clean(
        "struct Token { value: i32 }\n\
         trait Bump { func bump(self: *mut Self); }\n\
         impl Bump for Token { func bump(self: *mut Token) { (*self).value += 1; } }\n\
         func first(tokens: *mut [Token]) { tokens[0].bump() }",
    );
}

#[test]
fn an_exclusive_receiver_cannot_write_through_a_shared_slice() {
    let source = "\
struct Token { value: i32 } \
trait Bump { func bump(self: *mut Self); } \
impl Bump for Token { func bump(self: *mut Token) { (*self).value += 1; } } \
func first(tokens: *[Token]) { tokens[0].bump() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3029", "needs to modify");
}

#[test]
fn a_default_body_calls_its_own_trait_method_symbolically() {
    let source = "\
        trait Shape { \
            func area(self: *Self) -> i32; \
            func twice(self: *Self) -> i32 { self.area() } \
        } \
        struct Square { side: i32 } \
        impl Shape for Square { \
            func area(self: *Square) -> i32 { (*self).side * (*self).side } \
        } \
        func main() -> i32 { \
            let square = Square { side: 3 }; \
            square.twice() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let twice = trait_method_named(&fixture, &hir, "twice");
    let area = trait_method_named(&fixture, &hir, "area");
    let body = hir.body_of(twice).expect("twice has a default body");
    let resolved = results
        .method(body, tail(body))
        .expect("the inner area call is resolved");
    assert!(matches!(
        resolved.kind,
        MethodKind::TraitBound { method, .. } if method == area
    ));

    let (_, main) = function(&fixture, &hir, "main");
    let outer = results
        .method(main, tail(main))
        .expect("twice is resolved on Square");
    assert!(matches!(
        outer.kind,
        MethodKind::TraitBound { method, .. } if method == twice
    ));
}

#[test]
fn a_concrete_call_uses_an_omitted_default_method() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Shape { func area(self: *Self) -> i32 { 7 } } \
        impl Shape for Circle {} \
        func main() -> i32 { \
            let circle = Circle { radius: 1 }; \
            circle.area() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let area = trait_method_named(&fixture, &hir, "area");
    let (_, body) = function(&fixture, &hir, "main");
    let call = tail(body);
    let resolved = results.method(body, call).expect("area is resolved");
    assert!(matches!(
        resolved.kind,
        MethodKind::TraitBound { method, .. } if method == area
    ));
    assert_eq!(
        super::support::ty_text_with(
            &fixture,
            &hir,
            super::support::expr_ty(&results, body, call)
        ),
        "i32"
    );
    let instance = results
        .instantiation(body, call)
        .expect("instance is recorded");
    assert_eq!(instance.def, area);
    assert_eq!(hir.ty_ctxt().substs_args(instance.args).len(), 1);
}

#[test]
fn an_empty_impl_reaches_every_default_method() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Shape { \
            func area(self: *Self) -> i32 { 7 } \
            func perimeter(self: *Self) -> i32 { 8 } \
        } \
        impl Shape for Circle {} \
        func main() -> i32 { \
            let circle = Circle { radius: 1 }; \
            circle.area() + circle.perimeter() \
        }";
    check_clean(source);
}

#[test]
fn an_override_of_a_default_method_stays_concrete() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Shape { func area(self: *Self) -> i32 { 7 } } \
        impl Shape for Circle { func area(self: *Circle) -> i32 { 8 } } \
        func main() -> i32 { \
            let circle = Circle { radius: 1 }; \
            circle.area() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("area is resolved");
    assert!(matches!(resolved.kind, MethodKind::Trait { .. }));
}

#[test]
fn an_inherent_method_shadows_a_default_method() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Shape { func area(self: *Self) -> i32 { 7 } } \
        impl Circle { func area(self: *Circle) -> i32 { 9 } } \
        impl Shape for Circle {} \
        func main() -> i32 { \
            let circle = Circle { radius: 1 }; \
            circle.area() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("area is resolved");
    assert!(matches!(resolved.kind, MethodKind::User { .. }));
}

#[test]
fn two_default_methods_with_the_same_name_are_ambiguous() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Left { func area(self: *Self) -> i32 { 1 } } \
        trait Right { func area(self: *Self) -> i32 { 2 } } \
        impl Left for Circle {} \
        impl Right for Circle {} \
        func main() -> i32 { \
            let circle = Circle { radius: 1 }; \
            circle.area() \
        }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E2028", "declared by more than one trait");
}

#[test]
fn a_default_method_from_a_supertrait_is_visible() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Base { func area(self: *Self) -> i32 { 3 } } \
        trait Shape: Base {} \
        impl Base for Circle {} \
        impl Shape for Circle {} \
        func main() -> i32 { \
            let circle = Circle { radius: 1 }; \
            circle.area() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(body, tail(body)).expect("area is resolved");
    assert!(matches!(resolved.kind, MethodKind::TraitBound { .. }));
}

#[test]
fn a_generic_default_method_substitutes_the_trait_arguments() {
    let source = "\
        struct Wrapper<T> { value: T } \
        trait Convert<T> { \
            func value(self: *Self) -> T; \
            func twice(self: *Self) -> T { self.value() } \
        } \
        impl<T: Copy> Convert<T> for Wrapper<T> { \
            func value(self: *Wrapper<T>) -> T { (*self).value } \
        } \
        func main() -> i32 { \
            let wrapper = Wrapper { value: 7 }; \
            wrapper.twice() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let call = tail(body);
    let resolved = results.method(body, call).expect("twice is resolved");
    assert!(matches!(resolved.kind, MethodKind::TraitBound { .. }));
    let instance = results
        .instantiation(body, call)
        .expect("instance is recorded");
    assert_eq!(instance.def, trait_method_named(&fixture, &hir, "twice"));
    assert_eq!(hir.ty_ctxt().substs_args(instance.args).len(), 2);
}

#[test]
fn an_empty_associated_default_returns_unit() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Factory { func reset() { } } \
        impl Factory for Circle { } \
        func main() { Circle::reset() }";
    check_clean(source);
}

#[test]
fn a_default_method_may_declare_its_own_where_clause() {
    let source = "\
        struct Item { value: i32 } \
        trait Duplicate { \
            func copy<U>(self: *Self, value: U) -> U where U: Copy { value } \
        } \
        impl Duplicate for Item { } \
        func main() -> i32 { \
            let item = Item { value: 1 }; \
            item.copy(7) \
        }";
    check_clean(source);
}

#[test]
fn a_default_method_with_own_generics_accepts_explicit_arguments() {
    let source = "\
        struct Item { value: i32 } \
        trait Echo { \
            func echo<U>(self: *Self, value: U) -> U { value } \
        } \
        impl Echo for Item { } \
        func main() -> bool { \
            let item = Item { value: 1 }; \
            item.echo::<bool>(true) \
        }";
    check_clean(source);
}

#[test]
fn a_default_method_uses_two_trait_parameters() {
    let source = "\
        struct Item { value: i32 } \
        trait Pairing<A, B> { \
            func combine(self: *Self, first: A, second: B) -> (A, B) { \
                (first, second) \
            } \
        } \
        impl Pairing<i32, bool> for Item { } \
        func main() -> i32 { \
            let item = Item { value: 1 }; \
            let pair = item.combine(1, true); \
            pair.0 \
        }";
    check_clean(source);
}

#[test]
fn a_copy_bound_generic_impl_uses_a_default_for_repeated_parameters() {
    let source = "\
        struct Pair<T, U> { first: T, second: U } \
        trait Mark { func value(self: *Self) -> i32 { 12 } } \
        impl<T: Copy> Mark for Pair<T, T> { } \
        func main() -> i32 { \
            let pair = Pair { first: 1, second: 2 }; \
            pair.value() \
        }";
    check_clean(source);
}

#[test]
fn a_transitive_supertrait_chain_reaches_a_default() {
    let source = "\
        struct Item { value: i32 } \
        trait Base { func value(self: *Self) -> i32 { 9 } } \
        trait Mid: Base { } \
        trait Leaf: Mid { } \
        impl Base for Item { } \
        impl Mid for Item { } \
        impl Leaf for Item { } \
        func main() -> i32 { \
            let item = Item { value: 1 }; \
            item.value() \
        }";
    check_clean(source);
}

#[test]
fn a_non_exhaustive_match_in_a_default_body_is_reported() {
    let fixture = super::support::Fixture::new(
        "trait Flow { func value(self: *Self) -> i32 { match 3 { 3 => 1 } } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3032", "non-exhaustive match");
}

#[test]
fn two_types_use_their_own_defaults_and_overrides() {
    let source = "\
        struct Left { value: i32 } \
        struct Right { value: i32 } \
        trait Show { func value(self: *Self) -> i32 { 1 } } \
        impl Show for Left { } \
        impl Show for Right { func value(self: *Right) -> i32 { 2 } } \
        func main() -> i32 { \
            let left = Left { value: 0 }; \
            let right = Right { value: 0 }; \
            left.value() * 10 + right.value() \
        }";
    check_clean(source);
}

#[test]
fn default_methods_cover_primitive_array_tuple_and_reference_impls() {
    let source = "\
        trait IntTag { func int_tag(self: *Self) -> i32 { 1 } } \
        trait ArrayTag { func array_tag(self: *Self) -> i32 { 2 } } \
        trait TupleTag { func tuple_tag(self: *Self) -> i32 { 3 } } \
        trait RefTag { func ref_tag(self: *Self) -> i32 { 4 } } \
        impl IntTag for i32 { } \
        impl ArrayTag for [i32; 2] { } \
        impl TupleTag for (i32, bool) { } \
        impl RefTag for *i32 { } \
        func main() -> i32 { \
            let values = [1, 2]; \
            let pair = (1, true); \
            let value = 1; \
            let pointer = &value; \
            1.int_tag() + values.array_tag() + pair.tuple_tag() + pointer.ref_tag() \
        }";
    check_clean(source);
}

#[test]
fn a_default_body_handles_exclusive_and_value_receivers() {
    let source = "\
        struct Item { value: i32 } \
        trait Counter { \
            func read(self: *Self) -> i32; \
            func bump(self: *mut Self) -> i32 { self.read() } \
        } \
        impl Counter for Item { \
            func read(self: *Item) -> i32 { (*self).value } \
        } \
        trait Consume { \
            func value(self: Self) -> i32; \
            func twice(self: Self) -> i32 { self.value() } \
        } \
        impl Consume for Item { \
            func value(self: Item) -> i32 { self.value } \
        } \
        func main() -> i32 { \
            let mut item = Item { value: 4 }; \
            let first = item.bump(); \
            let second = item.twice(); \
            first + second \
        }";
    check_clean(source);
}

#[test]
fn an_exclusive_default_receiver_requires_a_writable_place() {
    let source = "\
        struct Item { value: i32 } \
        trait Counter { \
            func read(self: *Self) -> i32; \
            func bump(self: *mut Self) { self.read(); } \
        } \
        impl Counter for Item { \
            func read(self: *Item) -> i32 { (*self).value } \
        } \
        func main() { \
            let item = Item { value: 4 }; \
            item.bump(); \
        }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3029", "needs to modify");
}

#[test]
fn a_default_method_can_return_self() {
    let source = "\
        struct Item { value: i32 } \
        trait Duplicate { \
            func copy(self: *Self) -> Self; \
            func duplicate(self: *Self) -> Self { self.copy() } \
        } \
        impl Duplicate for Item { \
            func copy(self: *Item) -> Item { Item { value: (*self).value } } \
        } \
        func main() -> i32 { \
            let item = Item { value: 5 }; \
            let duplicate = item.duplicate(); \
            duplicate.value \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let tail = tail(body);
    let call = match &body.expr(tail).kind {
        ExprKind::Field { base, .. } => *base,
        other => panic!("expected a field access, got {other:?}"),
    };
    assert_eq!(
        super::support::ty_text_with(
            &fixture,
            &hir,
            super::support::expr_ty(&results, body, call)
        ),
        "Item"
    );
}

#[test]
fn a_default_method_from_a_supertrait_is_visible_through_a_bound() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Base { func area(self: *Self) -> i32 { 3 } } \
        trait Shape: Base {} \
        impl Base for Circle {} \
        impl Shape for Circle {} \
        func measure<T: Shape>(value: *T) -> i32 { value.area() }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "measure");
    let resolved = results
        .method(body, tail(body))
        .expect("area is resolved through the bound");
    assert!(matches!(resolved.kind, MethodKind::TraitBound { .. }));
}

#[test]
fn a_default_body_reports_a_return_type_mismatch() {
    let fixture =
        super::support::Fixture::new("trait Shape { func area(self: *Self) -> i32 { true } }");
    let _ = fixture.check(64);
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn a_default_body_reports_an_unknown_method() {
    let fixture = super::support::Fixture::new(
        "trait Shape { func area(self: *Self) -> i32 { self.missing() } }",
    );
    let _ = fixture.check(64);
    fixture.expect("E3027", "no method named `missing`");
}

#[test]
fn a_nominal_associated_trait_function_selects_by_argument_type() {
    let source = "\
        struct Text {} \
        trait Build<T> { func build(value: T) -> Self; } \
        impl Build<i32> for Text { \
            func build(value: i32) -> Text { let _ = value; Text {} } \
        } \
        impl Build<bool> for Text { \
            func build(value: bool) -> Text { let _ = value; Text {} } \
        } \
        func from_int() -> Text { Text::build(1i32) } \
        func from_bool() -> Text { Text::build(true) }";
    check_clean(source);
}

#[test]
fn a_blanket_try_from_does_not_steal_a_manual_impl_projection() {
    let source = "\
        enum Result<T, E> { Ok(T), Err(E) } \
        trait From<T> {} \
        trait Into<T> {} \
        trait TryFrom<T> { \
            type Error; \
            func try_from(value: T) -> Result<Self, Self::Error>; \
        } \
        struct Even { value: i32 } \
        struct NotEven { value: i32 } \
        impl<T, U: From<T>> Into<U> for T {} \
        impl<T, U: Into<T>> TryFrom<U> for T { \
            type Error = (); \
            func try_from(value: U) -> Result<T, ()> { \
                let _ = value; \
                Result::Err(()) \
            } \
        } \
        impl TryFrom<i32> for Even { \
            type Error = NotEven; \
            func try_from(value: i32) -> Result<Even, NotEven> { \
                Result::Err(NotEven { value: value }) \
            } \
        } \
        func tried<U, T: TryFrom<U>>(value: U) -> Result<T, <T as TryFrom<U>>::Error> { \
            T::try_from(value) \
        } \
        func parse(value: i32) -> Result<Even, NotEven> { tried(value) }";
    check_clean(source);
}

fn trait_method_named(fixture: &super::support::Fixture, hir: &seal_hir::Hir, name: &str) -> DefId {
    let symbol = fixture.interner().intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::TraitMethod && data.name == symbol)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no trait method named `{name}`"))
}
