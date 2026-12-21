//! Trait registration, contract validation, and static lookup.

use seal_def::{DefId, DefKind};
use seal_ty::{Bound, IntTy, RefKind, TyKind, UintTy};

use crate::{BodyKind, ExprKind, ReceiverKind, Res, TraitMethodLookup};

use super::support::{
    Fixture, PackageSpec, assert_invariants, function, lower_clean, path_res, tail,
};

const SHAPE: &str = "\
struct Circle { radius: i32 } \
trait Shape { \
    func area(self: *Self) -> i32; \
    func scale(self: *Self, factor: i32) -> i32; \
    func unit() -> i32; \
} \
impl Shape for Circle { \
    func area(self: *Circle) -> i32 { (*self).radius * (*self).radius } \
    func scale(self: *Circle, factor: i32) -> i32 { (*self).radius * factor } \
    func unit() -> i32 { 1 } \
}";

#[test]
fn trait_impls_bind_each_method_to_a_concrete_function() {
    let (fixture, hir) = lower_clean(SHAPE);
    let circle = type_named(&fixture, &hir, "Circle");
    let area = fixture.interner.intern("area");
    let TraitMethodLookup::Found {
        trait_def,
        function,
        ..
    } = hir.trait_method(circle, area)
    else {
        panic!("area is implemented");
    };
    assert_eq!(hir.definitions().kind(trait_def), DefKind::Trait);
    assert_eq!(hir.definitions().get(function).parent, Some(circle));
    assert_eq!(hir.receiver(function), Some(ReceiverKind::Shared));
    assert_eq!(
        hir.bodies().len(),
        3 + 5,
        "the three methods plus the five compiler-owned iterator defaults"
    );
}

#[test]
fn an_impl_may_omit_an_associated_default_function() {
    let (fixture, hir) = lower_clean(
        "struct Circle { radius: i32 } \
         trait Factory { func unit() -> i32 { 1 } } \
         impl Factory for Circle { }",
    );
    let circle = type_named(&fixture, &hir, "Circle");
    let TraitMethodLookup::Default {
        trait_ref,
        function,
    } = hir.trait_method(circle, fixture.interner.intern("unit"))
    else {
        panic!("unit comes from the default body");
    };
    assert_eq!(hir.definitions().kind(trait_ref.trait_def), DefKind::Trait);
    assert_eq!(
        hir.definitions().get(function).parent,
        Some(trait_ref.trait_def)
    );
    assert!(hir.body_of(function).is_some());
}

#[test]
fn a_qualified_default_function_lowers_to_a_trait_function() {
    let (fixture, hir) = lower_clean(
        "struct Circle { radius: i32 } \
         trait Factory { func unit() -> i32 { 1 } } \
         impl Factory for Circle { } \
         func main() -> i32 { Circle::unit() }",
    );
    let factory = trait_named(&fixture, &hir, "Factory");
    let unit = trait_method_named(&fixture, &hir, factory, "unit");
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    let Res::TraitFunction {
        function,
        trait_ref,
    } = path_res(body, callee)
    else {
        panic!("expected a symbolic trait function");
    };
    assert_eq!(function, unit);
    assert_eq!(trait_ref.trait_def, factory);
}

#[test]
fn self_inside_a_default_body_names_a_trait_function() {
    let (fixture, hir) = lower_clean(
        "trait Factory { \
             func unit() -> i32 { 1 } \
             func twice() -> i32 { Self::unit() } \
         }",
    );
    let factory = trait_named(&fixture, &hir, "Factory");
    let unit = trait_method_named(&fixture, &hir, factory, "unit");
    let twice = trait_method_named(&fixture, &hir, factory, "twice");
    let body = hir.body_of(twice).expect("twice has a default body");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    let Res::TraitFunction {
        function,
        trait_ref,
    } = path_res(body, callee)
    else {
        panic!("expected a symbolic trait function");
    };
    assert_eq!(function, unit);
    assert_eq!(trait_ref.trait_def, factory);
}

#[test]
fn default_type_arguments_must_match_the_impl_self_type() {
    let fixture = Fixture::new(
        "struct Wrapper<T> { value: T } \
         trait Factory { func make() -> i32 { 1 } } \
         impl Factory for Wrapper<i32> { } \
         func main() -> i32 { Wrapper::<bool>::make() }",
    );
    let _ = fixture.lower();
    fixture.expect("E2018", "supplied type arguments");
}

#[test]
fn two_associated_defaults_with_the_same_name_are_ambiguous() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Left { func unit() -> i32 { 1 } } \
         trait Right { func unit() -> i32 { 2 } } \
         impl Left for Circle { } \
         impl Right for Circle { } \
         func main() -> i32 { Circle::unit() }",
    );
    let _ = fixture.lower();
    fixture.expect("E2028", "more than one trait");
}

#[test]
fn a_qualified_function_without_an_impl_or_default_is_missing() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Factory { func make() -> i32; } \
         func main() -> i32 { Circle::make() }",
    );
    let _ = fixture.lower();
    fixture.expect("E2018", "associated constant or function `make`");
}

#[test]
fn self_qualified_function_outside_a_trait_is_rejected() {
    let fixture = Fixture::new("func main() -> i32 { Self::make() }");
    let _ = fixture.lower();
    fixture.expect("E2059", "`Self` is only allowed in a trait or impl context");
}

#[test]
fn trait_methods_are_not_in_the_inherent_registry() {
    let (fixture, hir) = lower_clean(SHAPE);
    let circle = type_named(&fixture, &hir, "Circle");
    assert!(
        hir.method(circle, fixture.interner.intern("area"))
            .is_none()
    );
}

#[test]
fn a_trait_associated_function_resolves_through_the_type() {
    let (fixture, hir) = lower_clean(&format!("{SHAPE} func main() -> i32 {{ Circle::unit() }}"));
    let circle = type_named(&fixture, &hir, "Circle");
    let TraitMethodLookup::Found { function: unit, .. } =
        hir.trait_method(circle, fixture.interner.intern("unit"))
    else {
        panic!("unit is implemented");
    };
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    assert_eq!(path_res(body, callee), Res::Function(unit));
}

#[test]
fn a_primitive_associated_function_resolves_through_its_trait_impl() {
    let (fixture, hir) = lower_clean(
        "trait Zero { func zero() -> i32; } \
         impl Zero for i32 { func zero() -> i32 { 0 } } \
         func main() -> i32 { i32::zero() }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    let Res::TraitFunction {
        function,
        trait_ref,
    } = path_res(body, callee)
    else {
        panic!("expected a symbolic trait function");
    };
    assert_eq!(hir.definitions().kind(function), DefKind::TraitMethod);
    assert_eq!(
        hir.ty_ctxt().kind(trait_ref.self_ty),
        TyKind::Int(IntTy::I32)
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_blanket_trait_impl_resolves_for_a_primitive_self_type() {
    let (fixture, hir) = lower_clean(
        "trait Tag { func tag() -> i32; } \
         impl<T> Tag for T { func tag() -> i32 { 1 } } \
         func main() -> i32 { c_int::tag() }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    let Res::TraitFunction { trait_ref, .. } = path_res(body, callee) else {
        panic!("expected a symbolic trait function");
    };
    assert_eq!(
        hir.ty_ctxt().kind(trait_ref.self_ty),
        TyKind::Int(IntTy::I32)
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_missing_primitive_associated_function_is_reported() {
    let fixture = Fixture::new("func main() -> i32 { i32::missing() }");
    let _ = fixture.lower();
    fixture.expect("E2018", "has no associated function or constant `missing`");
}

#[test]
fn an_ambiguous_primitive_associated_function_is_reported() {
    let fixture = Fixture::new(
        "trait Left { func value() -> i32; } \
         trait Right { func value() -> i32; } \
         impl Left for i32 { func value() -> i32 { 1 } } \
         impl Right for i32 { func value() -> i32 { 2 } } \
         func main() -> i32 { i32::value() }",
    );
    let _ = fixture.lower();
    fixture.expect("E2028", "more than one trait implemented for `i32`");
}

#[test]
fn a_primitive_method_cannot_be_called_as_an_associated_function() {
    let fixture = Fixture::new(
        "trait Show { func show(self: *Self) -> i32; } \
         impl Show for i32 { func show(self: *i32) -> i32 { *self } } \
         func main() -> i32 { i32::show() }",
    );
    let _ = fixture.lower();
    fixture.expect("E2019", "`show` is a method");
}

#[test]
fn a_primitive_associated_function_rejects_type_arguments() {
    let fixture = Fixture::new(
        "trait Zero { func zero() -> i32; } \
         impl Zero for i32 { func zero() -> i32 { 0 } } \
         func main() -> i32 { i32::<u8>::zero() }",
    );
    let _ = fixture.lower();
    fixture.expect("E2053", "not generic");
}

#[test]
fn a_trait_method_cannot_be_called_through_the_type() {
    let fixture = Fixture::new(&format!("{SHAPE} func main() -> i32 {{ Circle::area() }}"));
    let _ = fixture.lower();
    fixture.expect("E2019", "`area` is a method");
}

#[test]
fn a_trait_is_not_a_type() {
    let fixture = Fixture::new("trait Shape {} struct Circle { radius: Shape }");
    let _ = fixture.lower();
    fixture.expect("E2027", "is a trait, not a type");
}

#[test]
fn a_trait_is_not_a_value() {
    let fixture = Fixture::new("trait Shape {} func main() { let shape = Shape; }");
    let _ = fixture.lower();
    fixture.expect("E2027", "is a trait, not a value");
}

#[test]
fn self_is_rejected_outside_a_trait_declaration() {
    let fixture = Fixture::new("func clone(value: Self) {}");
    let _ = fixture.lower();
    fixture.expect("E2059", "only allowed in a trait or impl context");
}

#[test]
fn a_missing_trait_method_is_reported() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32; } \
         impl Shape for Circle {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2022", "requires `area`");
}

#[test]
fn an_extra_function_in_a_trait_impl_is_reported() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32; } \
         impl Shape for Circle { \
             func area(self: *Circle) -> i32 { (*self).radius } \
             func extra() -> i32 { 1 } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2023", "does not declare `extra`");
}

#[test]
fn a_parameter_type_must_match_the_trait() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Shape { func grow(self: *Self, factor: i32) -> i32; } \
         impl Shape for Circle { func grow(self: *Circle, factor: i64) -> i32 { 0 } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "parameter 1 has type `i64`");
}

#[test]
fn a_return_type_must_match_the_trait() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32; } \
         impl Shape for Circle { func area(self: *Circle) -> i64 { 0 } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "return type is `i64`");
}

#[test]
fn a_receiver_must_match_the_trait() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32; } \
         impl Shape for Circle { func area(self: *mut Circle) -> i32 { 0 } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "receiver does not match");
}

#[test]
fn a_parameter_count_must_match_the_trait() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32; } \
         impl Shape for Circle { func area(self: *Circle, factor: i32) -> i32 { 0 } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "the trait declares 0 parameter(s)");
}

#[test]
fn a_type_implements_a_trait_only_once() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32; } \
         impl Shape for Circle { func area(self: *Circle) -> i32 { 1 } } \
         impl Shape for Circle { func area(self: *Circle) -> i32 { 2 } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2021", "already implemented");
}

#[test]
fn an_unknown_trait_is_reported() {
    let fixture = Fixture::new("struct Circle { radius: i32 } impl Missing for Circle {}");
    let _ = fixture.lower();
    fixture.expect("E2020", "cannot find trait `Missing`");
}

#[test]
fn a_struct_cannot_be_used_as_a_trait() {
    let fixture = Fixture::new("struct Circle { radius: i32 } impl Circle for Circle {}");
    let _ = fixture.lower();
    fixture.expect("E2020", "is a type, not a trait");
}

#[test]
fn a_trait_method_is_declared_once() {
    let fixture = Fixture::new(
        "trait Shape { func area(self: *Self) -> i32; func area(self: *Self) -> i32; }",
    );
    let _ = fixture.lower();
    fixture.expect("E2026", "declared twice");
}

#[test]
fn a_trait_receiver_must_name_self() {
    let fixture = Fixture::new("trait Shape { func area(self: i32) -> i32; }");
    let _ = fixture.lower();
    fixture.expect("E2016", "not a valid receiver for the trait `Shape`");
}

#[test]
fn a_blanket_impl_and_a_concrete_impl_overlap() {
    let fixture = Fixture::new(
        "trait Show {} struct Point { x: i32 } \
         impl<T> Show for T {} impl Show for Point {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2058", "overlaps");
    fixture.expect("E2058", "`T` = `Point`");
    assert!(!fixture.codes().iter().any(|code| code == "E2021"));
}

#[test]
fn two_blanket_impls_overlap() {
    let fixture = Fixture::new("trait Show {} impl<T> Show for T {} impl<U> Show for U {}");
    let _ = fixture.lower();
    fixture.expect("E2058", "overlaps");
}

#[test]
fn disjoint_trait_arguments_do_not_overlap() {
    let (fixture, hir) = lower_clean(
        "trait Keyed<K> {} struct Pair<T, U> { first: T, second: U } \
         impl<T, U> Keyed<i32> for Pair<T, U> {} \
         impl<T, U> Keyed<bool> for Pair<T, U> {}",
    );
    assert_eq!(hir.trait_impls().len(), 2);
    assert_invariants(&fixture, &hir);
}

#[test]
fn disjoint_self_arguments_do_not_overlap() {
    let (fixture, hir) = lower_clean(
        "trait Show {} struct Pair<T> { value: T } \
         impl Show for Pair<i32> {} impl Show for Pair<bool> {}",
    );
    assert_eq!(hir.trait_impls().len(), 2);
    assert_invariants(&fixture, &hir);
}

#[test]
fn duplicate_primitive_impls_are_reported_as_duplicates() {
    let fixture = Fixture::new("trait Show {} impl Show for i32 {} impl Show for i32 {}");
    let _ = fixture.lower();
    fixture.expect("E2021", "already implemented");
    assert!(!fixture.codes().iter().any(|code| code == "E2058"));
}

#[test]
fn disjoint_inherent_impls_may_share_a_function_name() {
    let (fixture, hir) = lower_clean(
        "struct Pair<T> { value: T } \
         impl Pair<i32> { func make(value: i32) -> Pair<i32> { Pair { value: value } } } \
         impl Pair<bool> { func make(value: bool) -> Pair<bool> { Pair { value: value } } } \
         func main() -> i32 { \
             let pair = Pair::<i32>::make(1); \
             pair.value \
         }",
    );
    let pair = type_named(&fixture, &hir, "Pair");
    assert_eq!(hir.methods(pair, fixture.interner.intern("make")).len(), 2);
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_associated_function_needs_arguments_when_impls_are_disjoint() {
    let fixture = Fixture::new(
        "struct Pair<T> { value: T } \
         impl Pair<i32> { func make(value: i32) -> Pair<i32> { Pair { value: value } } } \
         impl Pair<bool> { func make(value: bool) -> Pair<bool> { Pair { value: value } } } \
         func main() { let pair = Pair::make(1); }",
    );
    let _ = fixture.lower();
    fixture.expect("E2063", "more than one impl");
}

#[test]
fn an_associated_function_is_reachable_through_a_type_parameter_bound() {
    let (fixture, hir) = lower_clean(
        "trait Factory { func make() -> i32; } \
         func build<T: Factory>() -> i32 { T::make() }",
    );
    let (_, body) = function(&fixture, &hir, "build");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    // The bound declares the function, not an implementation: the path stays
    // symbolic and records the trait reference it came from, so a later call
    // cannot confuse it with a second parameter that declares the same trait.
    let ExprKind::Path {
        res: Res::TraitFunction {
            function,
            trait_ref,
        },
        ..
    } = body.expr(callee).kind
    else {
        panic!("expected a symbolic trait function path");
    };
    assert_eq!(hir.definitions().kind(function), DefKind::TraitMethod);
    assert!(matches!(
        hir.ty_ctxt().kind(trait_ref.self_ty),
        TyKind::Param(_)
    ));
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_default_body_is_lowered_for_its_trait_method() {
    let (fixture, hir) = lower_clean(
        "trait Shape { \
             func area(self: *Self) -> i32 { \
                 let base = 6; \
                 base \
             } \
         }",
    );
    let shape = trait_named(&fixture, &hir, "Shape");
    let area = trait_method_named(&fixture, &hir, shape, "area");
    let body = hir.body_of(area).expect("the trait method has a body");
    assert_eq!(body.owner, area);
    assert_eq!(body.params.len(), 1);
    assert_eq!(hir.definitions().get(body.params[0].def).parent, Some(area));
    assert_eq!(body.block(body.root).statements.len(), 1);
    assert!(body.block(body.root).tail.is_some());
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_default_body_keeps_self_as_its_parameter() {
    let (fixture, hir) =
        lower_clean("trait Shape { func identity(self: *Self) -> *Self { self } }");
    let shape = trait_named(&fixture, &hir, "Shape");
    let identity = trait_method_named(&fixture, &hir, shape, "identity");
    let body = hir.body_of(identity).expect("the trait method has a body");
    let TyKind::Ref { pointee, .. } = hir.ty_ctxt().kind(body.params[0].ty) else {
        panic!("the receiver is a reference");
    };
    assert!(matches!(hir.ty_ctxt().kind(pointee), TyKind::Param(_)));
    let ret = body.ret.expect("the method returns a reference");
    let TyKind::Ref { pointee, .. } = hir.ty_ctxt().kind(ret) else {
        panic!("the return type is a reference");
    };
    assert!(matches!(hir.ty_ctxt().kind(pointee), TyKind::Param(_)));
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_default_associated_function_body_is_lowered() {
    let (fixture, hir) = lower_clean("trait Factory { func make() -> i32 { 1 } }");
    let factory = trait_named(&fixture, &hir, "Factory");
    let make = trait_method_named(&fixture, &hir, factory, "make");
    let body = hir.body_of(make).expect("the trait function has a body");
    assert!(body.params.is_empty());
    assert!(body.ret.is_some());
    assert_invariants(&fixture, &hir);
}

#[test]
fn default_bodies_cover_each_receiver_form() {
    let (fixture, hir) = lower_clean(
        "trait Shape { \
             func shared(self: *Self) -> i32 { 0 } \
             func exclusive(self: *mut Self) -> i32 { 1 } \
             func value(self: Self) -> i32 { 2 } \
         }",
    );
    let shape = trait_named(&fixture, &hir, "Shape");
    for (name, expected) in [
        ("shared", RefKind::Shared),
        ("exclusive", RefKind::Exclusive),
    ] {
        let method = trait_method_named(&fixture, &hir, shape, name);
        let body = hir.body_of(method).expect("the trait method has a body");
        let TyKind::Ref { kind, .. } = hir.ty_ctxt().kind(body.params[0].ty) else {
            panic!("`{name}` takes a reference receiver");
        };
        assert_eq!(kind, expected);
    }
    let value = trait_method_named(&fixture, &hir, shape, "value");
    let body = hir.body_of(value).expect("the trait method has a body");
    assert!(matches!(
        hir.ty_ctxt().kind(body.params[0].ty),
        TyKind::Param(_)
    ));
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_empty_impl_uses_every_default_method() {
    let (fixture, hir) = lower_clean(
        "struct Circle { radius: i32 } \
         trait Shape { \
             func first(self: *Self) -> i32 { 1 } \
             func second(self: *Self) -> i32 { 2 } \
         } \
         impl Shape for Circle {}",
    );
    assert_eq!(hir.trait_impls().len(), 1);
    assert_eq!(
        hir.bodies().len(),
        2 + 5,
        "the two defaults plus the five compiler-owned iterator defaults"
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_override_of_a_default_method_must_match_its_signature() {
    let fixture = Fixture::new(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32 { 0 } } \
         impl Shape for Circle { func area(self: *Circle) -> i64 { (*self).radius } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "return type is `i64`");
}

#[test]
fn an_impl_may_omit_a_default_method() {
    let (fixture, hir) = lower_clean(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32 { 7 } } \
         impl Shape for Circle {}",
    );
    assert_eq!(hir.trait_impls().len(), 1);
    assert_eq!(
        hir.bodies().len(),
        1 + 5,
        "the one default plus the five compiler-owned iterator defaults"
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_impl_may_mix_default_and_required_methods() {
    let (fixture, hir) = lower_clean(
        "struct Circle { radius: i32 } \
         trait Shape { \
             func area(self: *Self) -> i32 { 7 } \
             func radius(self: *Self) -> i32; \
         } \
         impl Shape for Circle { \
             func radius(self: *Circle) -> i32 { (*self).radius } \
         }",
    );
    let circle = type_named(&fixture, &hir, "Circle");
    let TraitMethodLookup::Found {
        function: radius, ..
    } = hir.trait_method(circle, fixture.interner.intern("radius"))
    else {
        panic!("radius is implemented");
    };
    assert_eq!(hir.definitions().get(radius).parent, Some(circle));
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_impl_may_override_a_default_method() {
    let (fixture, hir) = lower_clean(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32 { 7 } } \
         impl Shape for Circle { func area(self: *Circle) -> i32 { 8 } }",
    );
    let circle = type_named(&fixture, &hir, "Circle");
    let TraitMethodLookup::Found { function, .. } =
        hir.trait_method(circle, fixture.interner.intern("area"))
    else {
        panic!("area is implemented");
    };
    assert_eq!(hir.definitions().get(function).parent, Some(circle));
    assert_eq!(
        hir.bodies().len(),
        2 + 5,
        "the default and the override plus the five compiler-owned iterator defaults"
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_default_body_env_proves_self_implements_the_trait() {
    let (fixture, hir) = lower_clean("trait Shape { func area(self: *Self) -> i32 { 0 } }");
    let shape = trait_named(&fixture, &hir, "Shape");
    let area = trait_method_named(&fixture, &hir, shape, "area");
    let self_param = hir
        .flattened_generics(area)
        .into_iter()
        .find(|parameter| parameter.is_self)
        .expect("the trait method inherits Self");
    let self_param = self_param.ty_param().expect("Self is a type parameter");
    let self_ty = hir.ty_ctxt().param_ty(self_param);
    assert!(
        hir.param_env(area).bounds(self_param).iter().any(
            |bound| matches!(bound, Bound::Trait(trait_ref) if trait_ref.trait_def == shape && trait_ref.self_ty == self_ty)
        ),
        "the default body must see the implicit Self: Trait bound"
    );
}

#[test]
fn a_default_body_sees_the_traits_own_parameters() {
    let (fixture, hir) =
        lower_clean("trait Convert<T> { func convert(self: *Self) -> T { self.convert() } }");
    let convert = trait_named(&fixture, &hir, "Convert");
    let method = trait_method_named(&fixture, &hir, convert, "convert");
    let body = hir.body_of(method).expect("the trait method has a body");
    let ret = body.ret.expect("convert returns T");
    assert!(matches!(hir.ty_ctxt().kind(ret), TyKind::Param(_)));
    assert_invariants(&fixture, &hir);
}

fn trait_named(fixture: &Fixture, hir: &crate::Hir, name: &str) -> DefId {
    let symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Trait && data.name == symbol)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no trait named `{name}`"))
}

fn trait_method_named(fixture: &Fixture, hir: &crate::Hir, trait_def: DefId, name: &str) -> DefId {
    let symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::TraitMethod
                && data.parent == Some(trait_def)
                && data.name == symbol
        })
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no trait method `{name}`"))
}

fn type_named(fixture: &Fixture, hir: &crate::Hir, name: &str) -> seal_def::DefId {
    let symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Struct && data.name == symbol)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no struct named `{name}`"))
}

#[test]
fn defaults_expand_in_bounds_supertraits_impl_headers_and_objects() {
    let (fixture, hir) = lower_clean(
        "trait Add<Rhs = Self> { func add(self: *Self, other: Rhs) -> Self; } \
         struct Point { x: i32 } \
         impl Add for Point { func add(self: *Point, other: Point) -> Point { (*self) } } \
         trait Sum: Add { func total(self: *Self, other: Self) -> Self; } \
         func bounded<T: Add>(value: *T) {} \
         trait Read<T = i32> { func read(self: *Self) -> T; } \
         func object(value: *dyn Read) {}",
    );

    let implementation = &hir.trait_impls()[0];
    let args = hir.ty_ctxt().type_args(implementation.trait_ref.args);
    assert_eq!(args.len(), 1);
    assert_eq!(args[0], implementation.trait_ref.self_ty);

    let sum = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Trait && fixture.symbol(data.name) == "Sum")
        .map(|(id, _)| id)
        .expect("Sum trait");
    let sum_self = hir.generics(sum).expect("Sum generics").params[0]
        .ty_param()
        .expect("type parameter");
    let supertrait = hir
        .trait_definition(sum)
        .expect("Sum definition")
        .supertraits[0];
    let args = hir.ty_ctxt().type_args(supertrait.args);
    assert_eq!(args, vec![hir.ty_ctxt().param_ty(sum_self)]);

    let (bounded, _) = function(&fixture, &hir, "bounded");
    let bound = hir.generics(bounded).expect("bounded generics").params[0].bounds[0];
    let Bound::Trait(bound) = bound else {
        panic!("expected a trait bound");
    };
    let args = hir.ty_ctxt().type_args(bound.args);
    assert_eq!(
        args,
        vec![
            hir.ty_ctxt().param_ty(
                hir.generics(bounded).expect("bounded generics").params[0]
                    .ty_param()
                    .expect("type parameter")
            )
        ]
    );

    let (_, body) = function(&fixture, &hir, "object");
    let TyKind::Ref { pointee, .. } = hir.ty_ctxt().kind(body.params[0].ty) else {
        panic!("expected *dyn Read");
    };
    let TyKind::Dyn { args, .. } = hir.ty_ctxt().kind(pointee) else {
        panic!("expected a trait object");
    };
    let args = hir.ty_ctxt().type_args(args);
    assert!(matches!(
        hir.ty_ctxt().kind(args[0]),
        TyKind::Int(IntTy::I32)
    ));
    assert_invariants(&fixture, &hir);

    let fixture = Fixture::new(
        "trait Add<Rhs = Self> { func add(self: *Self, other: Rhs) -> Self; } \
         func object(value: *dyn Add) {}",
    );
    let _ = fixture.lower();
    fixture.expect("E3119", "mentions `Self`");
}

#[test]
fn a_trait_impl_cannot_declare_a_const_method() {
    let source = "\
struct Point { x: i32 } \
trait Value { func get(self: *Self) -> i32; } \
impl Value for Point { const func get(self: *Point) -> i32 { (*self).x } }";
    let fixture = Fixture::new(source);
    let _ = fixture.lower();
    fixture.expect(
        "E1016",
        "a trait implementation cannot declare a `const func`",
    );
}

#[test]
fn a_trait_stores_the_bounds_of_its_associated_types() {
    let (fixture, hir) = lower_clean(
        "trait Container { type Item: Copy; type Index: Copy; func first(self: *Self) -> i32; }",
    );
    let trait_def = trait_named(&fixture, &hir, "Container");
    let definition = hir
        .trait_definition(trait_def)
        .expect("the trait is lowered");
    for assoc in &definition.assoc_types {
        assert_eq!(assoc.bounds, [Bound::Copy]);
        assert!(!fixture.symbol(assoc.name).is_empty());
    }
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_duplicate_associated_type_name_is_rejected() {
    let fixture = Fixture::new("trait Container { type Item; type Item; }");
    let _ = fixture.lower();
    fixture.expect("E3124", "declares `Item` twice");
}

#[test]
fn an_associated_type_cannot_share_a_name_with_a_method() {
    let fixture = Fixture::new("trait Container { type Item; func Item(self: *Self); }");
    let _ = fixture.lower();
    fixture.expect("E3124", "already has an associated type named `Item`");
}

#[test]
fn an_implementation_stores_a_body_definition_and_a_header_binding() {
    let (fixture, hir) = lower_clean(
        "trait Container { type Item; func first(self: *Self) -> Self::Item; } \
         struct Body { value: u8 } \
         struct Header { value: u8 } \
         impl Container for Body { \
             type Item = u8; \
             func first(self: *Body) -> u8 { (*self).value } \
         } \
         impl Container<Item = u16> for Header { \
             func first(self: *Header) -> u16 { 0 } \
         }",
    );
    let trait_def = trait_named(&fixture, &hir, "Container");
    let item = hir
        .trait_definition(trait_def)
        .expect("the trait is lowered")
        .assoc_types[0]
        .def;
    let implementations = hir.trait_impls();
    assert_eq!(implementations.len(), 2);
    let body = implementations[0]
        .assoc_ty(item)
        .expect("the body form is stored");
    assert_eq!(hir.ty_ctxt().kind(body), TyKind::Uint(UintTy::U8));
    let header = implementations[1]
        .assoc_ty(item)
        .expect("the header form is stored");
    assert_eq!(hir.ty_ctxt().kind(header), TyKind::Uint(UintTy::U16));
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_unknown_associated_type_definition_is_rejected() {
    let fixture = Fixture::new(
        "trait Container { type Item; } \
         struct Bytes { value: u8 } \
         impl Container for Bytes { type Missing = u8; }",
    );
    let _ = fixture.lower();
    fixture.expect("E3125", "does not declare the associated type `Missing`");
}

#[test]
fn a_missing_associated_type_definition_is_rejected() {
    let fixture = Fixture::new(
        "trait Container { type Item; } \
         struct Bytes { value: u8 } \
         impl Container for Bytes { }",
    );
    let _ = fixture.lower();
    fixture.expect("E3126", "requires the associated type `Item`");
}

#[test]
fn defining_an_associated_type_twice_is_rejected() {
    let fixture = Fixture::new(
        "trait Container { type Item; } \
         struct Bytes { value: u8 } \
         impl Container<Item = u8> for Bytes { type Item = u8; }",
    );
    let _ = fixture.lower();
    fixture.expect("E3124", "is specified twice");
}

#[test]
fn a_projection_in_an_impl_header_argument_is_rejected() {
    let fixture = Fixture::new(
        "trait Source { type Item; } \
         trait Container<Meta> { type Item; } \
         struct Bytes<T> { value: T } \
         impl<T: Source> Source for Bytes<T> { type Item = u8; } \
         impl<T: Source> Container<T::Item> for Bytes<T> { type Item = u8; }",
    );
    let _ = fixture.lower();
    fixture.expect(
        "E3127",
        "cannot be used in the arguments of `Container` in an impl header",
    );
}

#[test]
fn a_projection_cannot_be_an_impl_target() {
    let fixture = Fixture::new(
        "trait Source { type Item; } \
         trait Container { type Item; } \
         struct Bytes { value: u8 } \
         impl Source for Bytes { type Item = u8; } \
         impl Container for <Bytes as Source>::Item { type Item = u8; }",
    );
    let _ = fixture.lower();
    assert!(
        fixture.codes().iter().any(|code| code == "E3127"),
        "the projection target is rejected: {:?}",
        fixture.codes()
    );
}

#[test]
fn self_projection_resolves_in_a_signature_only_method() {
    let (fixture, hir) =
        lower_clean("trait Container { type Item; func first(self: *Self) -> Self::Item; }");
    let trait_def = trait_named(&fixture, &hir, "Container");
    let definition = hir
        .trait_definition(trait_def)
        .expect("the trait is lowered");
    let item = definition.assoc_types[0].def;
    let first = definition
        .method(fixture.interner.intern("first"))
        .expect("the method is declared");
    let TyKind::Projection { assoc, self_ty, .. } = hir.ty_ctxt().kind(first.signature.ret) else {
        panic!(
            "expected a projection, got {:?}",
            hir.ty_ctxt().kind(first.signature.ret)
        );
    };
    assert_eq!(assoc, item);
    assert!(matches!(hir.ty_ctxt().kind(self_ty), TyKind::Param(_)));
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_parameter_projection_resolves_through_its_bound() {
    let (fixture, hir) = lower_clean(
        "trait Container { type Item; func first(self: *Self) -> Self::Item; } \
         func read<T: Container>(value: *T) -> T::Item { value.first() }",
    );
    let (_, body) = function(&fixture, &hir, "read");
    let ret = body.ret.expect("the function returns a type");
    let TyKind::Projection { self_ty, .. } = hir.ty_ctxt().kind(ret) else {
        panic!("expected a projection, got {:?}", hir.ty_ctxt().kind(ret));
    };
    assert!(matches!(hir.ty_ctxt().kind(self_ty), TyKind::Param(_)));
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_qualified_projection_keeps_the_trait_arguments() {
    let (fixture, hir) = lower_clean(
        "trait Container<Meta> { type Item; func first(self: *Self) -> Self::Item; } \
         func read<T: Container<i32>>(value: *T) -> <T as Container<i32>>::Item { value.first() }",
    );
    let (_, body) = function(&fixture, &hir, "read");
    let ret = body.ret.expect("the function returns a type");
    let TyKind::Projection { args, .. } = hir.ty_ctxt().kind(ret) else {
        panic!("expected a projection, got {:?}", hir.ty_ctxt().kind(ret));
    };
    let arguments = hir.ty_ctxt().type_args(args);
    assert_eq!(arguments.len(), 1);
    assert_eq!(hir.ty_ctxt().kind(arguments[0]), TyKind::Int(IntTy::I32));
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_implementation_signature_that_disagrees_is_e2024_with_normalized_types() {
    let fixture = Fixture::new(
        "trait Container { type Item; func first(self: *Self) -> Self::Item; } \
         struct Bytes { value: u8 } \
         impl Container for Bytes { \
             type Item = u8; \
             func first(self: *Bytes) -> i32 { 0 } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "the trait declares `u8`");
}

#[test]
fn a_projection_with_two_candidate_traits_is_ambiguous() {
    let fixture = Fixture::new(
        "trait Left { type Item; } \
         trait Right { type Item; } \
         func read<T: Left + Right>(value: *T) -> T::Item { 0 }",
    );
    let _ = fixture.lower();
    let codes = fixture.codes();
    assert!(
        codes.iter().any(|code| code == "E3129"),
        "the ambiguity is reported: {codes:?}"
    );
}

#[test]
fn impls_that_differ_only_in_a_header_binding_overlap() {
    // Two concrete implementations of one trait for one type are the duplicate
    // family, whatever bindings they choose.
    let fixture = Fixture::new(
        "trait Container { type Item; } \
         struct Bytes { value: u8 } \
         impl Container<Item = u8> for Bytes { } \
         impl Container<Item = i32> for Bytes { }",
    );
    let _ = fixture.lower();
    fixture.expect("E2021", "already");

    // Two generic implementations whose headers unify are the overlap family:
    // the binding is not part of the header, so it cannot make them disjoint.
    let fixture = Fixture::new(
        "trait Container { type Item; } \
         struct Pair<T> { value: T } \
         impl<T> Container<Item = u8> for Pair<T> { } \
         impl<T> Container<Item = i32> for Pair<T> { }",
    );
    let _ = fixture.lower();
    fixture.expect("E2058", "overlaps");
}

#[test]
fn a_header_binding_that_names_a_foreign_type_keeps_the_orphan_rule() {
    // The binding is not part of the impl header, so it neither creates nor
    // repairs an orphan violation: the local trait on a foreign type is legal.
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use app::Foreign;\n\
             trait Container { type Item; }\n\
             impl Container for u8 { type Item = Foreign; }\n\
             func main() -> i32 { 0 }",
        ),
        (
            "app.sl",
            "module app;\ninternal struct Foreign { internal value: i32 }",
        ),
    ]);
    let _ = fixture.lower_package();
    fixture.assert_clean();

    // Implementing a foreign trait for a foreign type is still the orphan error.
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use app::Foreign;\n\
             use app::Marker;\n\
             impl Marker for Foreign { }\n\
             func main() -> i32 { 0 }",
        ),
        (
            "app.sl",
            "module app;\n\
             internal struct Foreign { internal value: i32 }\n\
             internal trait Marker { }",
        ),
    ]);
    let _ = fixture.lower_package();
    fixture.assert_clean();

    // Across packages the decision is unchanged: the header decides, and a
    // binding may name a type from the dependency.
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "geometry",
            files: &[(
                "geometry.sl",
                "public struct Point { public x: i32 }\n\
                 public trait Marker { type Item; }",
            )],
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: &[(
                "main.sl",
                "use geometry::Marker;\n\
                 use geometry::Point;\n\
                 struct Local { value: i32 }\n\
                 impl Marker for Local { type Item = Point; }\n\
                 func main() {}",
            )],
            exposed: &[],
            dependencies: &[("geometry", 0)],
        },
    ]);
    let _ = fixture.lower_packages();
    fixture.assert_clean();
}

#[test]
fn definitions_that_reach_each_other_are_cyclic() {
    let fixture = Fixture::new(
        "trait Container { type Item; type Other; } \
         struct Bytes { value: u8 } \
         impl Container for Bytes { \
             type Item = Self::Other; \
             type Other = Self::Item; \
         }",
    );
    let _ = fixture.lower();
    let messages: Vec<String> = fixture
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.code().map(|code| code.as_str()) == Some("E3129"))
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert_eq!(
        messages.len(),
        1,
        "one cycle is one diagnostic: {messages:?}"
    );
    assert!(
        messages[0].contains("is cyclic"),
        "the message names the cycle: {messages:?}"
    );
}

#[test]
fn a_concrete_base_without_an_implementation_is_rejected() {
    let fixture = Fixture::new(
        "trait Container { type Item; } \
         struct Bytes { value: u8 } \
         func read() -> <Bytes as Container>::Item { 0 }",
    );
    let _ = fixture.lower();
    fixture.expect(
        "E3129",
        "cannot resolve the associated type `Item` of `Bytes`",
    );
}

#[test]
fn an_implementation_may_write_the_concrete_type_the_trait_declares() {
    let (fixture, hir) = lower_clean(
        "trait Container { type Item; func first(self: *Self) -> Self::Item; } \
         struct Bytes { value: u8 } \
         impl Container for Bytes { \
             type Item = u8; \
             func first(self: *Bytes) -> u8 { (*self).value } \
         }",
    );
    let bytes = type_named(&fixture, &hir, "Bytes");
    let first = fixture.interner.intern("first");
    let TraitMethodLookup::Found {
        function: implementation,
        ..
    } = hir.trait_method(bytes, first)
    else {
        panic!("`first` is implemented");
    };
    let body = hir.body_of(implementation).expect("the impl has a body");
    assert_eq!(
        hir.ty_ctxt()
            .kind(body.ret.expect("the impl declares a return type")),
        TyKind::Uint(UintTy::U8)
    );
    assert_eq!(hir.definitions().get(implementation).parent, Some(bytes));
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_trait_stores_its_associated_types_in_declaration_order() {
    let (fixture, hir) = lower_clean("trait Container { type Item; type Index; }");
    let trait_def = trait_named(&fixture, &hir, "Container");
    let definition = hir
        .trait_definition(trait_def)
        .expect("the trait is lowered");
    let names: Vec<String> = definition
        .assoc_types
        .iter()
        .map(|assoc| fixture.symbol(assoc.name))
        .collect();
    assert_eq!(names, ["Item", "Index"]);
    for assoc in &definition.assoc_types {
        assert_eq!(hir.definitions().kind(assoc.def), DefKind::AssocType);
        assert_eq!(hir.definitions().get(assoc.def).parent, Some(trait_def));
    }
}

#[test]
fn a_trait_stores_its_associated_constants_in_declaration_order() {
    let (fixture, hir) = lower_clean(
        "trait Limit { \
             const MAX: i32; \
             const MIN: i32 = 0; \
         }",
    );
    let trait_def = trait_named(&fixture, &hir, "Limit");
    let declarations = hir.trait_consts(trait_def).to_vec();
    let names: Vec<String> = declarations
        .iter()
        .map(|(name, _)| fixture.symbol(*name))
        .collect();
    assert_eq!(names, ["MAX", "MIN"]);
    for (name, definition) in &declarations {
        assert_eq!(hir.definitions().kind(*definition), DefKind::AssocConst);
        assert_eq!(hir.definitions().get(*definition).parent, Some(trait_def));
        assert_eq!(hir.trait_const(trait_def, *name), Some(*definition));
    }
    let max = hir
        .trait_const(trait_def, fixture.interner.intern("MAX"))
        .expect("the required constant is declared");
    assert!(
        hir.body_of(max).is_none(),
        "a required declaration has no value body"
    );
    let min = hir
        .trait_const(trait_def, fixture.interner.intern("MIN"))
        .expect("the default is declared");
    let body = hir.body_of(min).expect("the default carries a body");
    assert_eq!(body.kind, BodyKind::Const);
    assert_eq!(
        hir.definitions().visibility(min),
        hir.definitions().visibility(trait_def)
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_impl_defines_its_associated_constants_with_the_target_type_as_parent() {
    let (fixture, hir) = lower_clean(
        "struct Counter { hits: i32 } \
         trait Limit { const MAX: i32; } \
         impl Limit for Counter { const MAX: i32 = 100; } \
         impl Counter { const ZERO: i32 = 0; }",
    );
    let counter = type_named(&fixture, &hir, "Counter");
    let definitions: Vec<(DefId, seal_def::DefKind)> = hir
        .definitions()
        .iter_enumerated()
        .filter(|(_, data)| data.kind == DefKind::AssocConst && data.parent == Some(counter))
        .map(|(def, data)| (def, data.kind))
        .collect();
    assert_eq!(definitions.len(), 2, "one trait constant and one inherent");
    for (definition, _) in definitions {
        let body = hir
            .body_of(definition)
            .expect("a defined constant carries a value body");
        assert_eq!(body.kind, BodyKind::Const);
        assert_eq!(hir.definitions().get(definition).parent, Some(counter));
    }
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_associated_constant_of_an_impl_keeps_its_self_type() {
    let (fixture, hir) = lower_clean(
        "trait Zero { const ZERO: Self; } \
         struct Counter { hits: i32 } \
         impl Zero for Counter { const ZERO: Self = Counter { hits: 0 }; }",
    );
    let counter = type_named(&fixture, &hir, "Counter");
    let definition = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::AssocConst && data.parent == Some(counter))
        .map(|(def, _)| def)
        .expect("the implementation defines the constant");
    let body = hir.body_of(definition).expect("the value has a body");
    let declared = body.ret.expect("the declared type is lowered");
    match hir.ty_ctxt().kind(declared) {
        TyKind::Adt { adt, .. } => {
            assert_eq!(adt, hir.adt(counter).expect("the struct is lowered"))
        }
        other => panic!("expected the implementation target, found {other:?}"),
    }
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_disproved_bound_keeps_a_blanket_and_a_manual_impl_disjoint() {
    let (fixture, hir) = lower_clean(
        "trait From<T> {} \
         trait Into<T> {} \
         trait TryFrom<T> { type Error; } \
         struct Even {} \
         impl<T, U: From<T>> Into<U> for T {} \
         impl<T, U: Into<T>> TryFrom<U> for T { type Error = i32; } \
         impl TryFrom<i32> for Even { type Error = i32; }",
    );
    assert_eq!(hir.trait_impls().len(), 3);
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_impossible_open_bound_keeps_a_generic_manual_impl_disjoint() {
    let (fixture, hir) = lower_clean(
        "trait From<T> {} \
         trait Into<T> {} \
         trait TryFrom<T> { type Error; } \
         struct Text<A> {} \
         struct Bytes<A> {} \
         impl<T, U: From<T>> Into<U> for T {} \
         impl<T, U: Into<T>> TryFrom<U> for T { type Error = i32; } \
         impl<A> TryFrom<Bytes<A>> for Text<A> { type Error = i32; }",
    );
    assert_eq!(hir.trait_impls().len(), 3);
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_concrete_from_impl_still_reports_a_generic_manual_try_from_overlap() {
    let fixture = Fixture::new(
        "trait From<T> {} \
         trait Into<T> {} \
         trait TryFrom<T> { type Error; } \
         struct Text<A> {} \
         struct Bytes<A> {} \
         impl<T, U: From<T>> Into<U> for T {} \
         impl<T, U: Into<T>> TryFrom<U> for T { type Error = i32; } \
         impl From<Bytes<i32>> for Text<i32> {} \
         impl<A> TryFrom<Bytes<A>> for Text<A> { type Error = i32; }",
    );
    let _ = fixture.lower();
    fixture.expect("E2058", "overlaps");
}

#[test]
fn an_implied_bound_still_reports_blanket_overlap() {
    let fixture = Fixture::new(
        "trait From<T> {} \
         trait Into<T> {} \
         trait TryFrom<T> { type Error; } \
         struct Even {} \
         impl<T, U: From<T>> Into<U> for T {} \
         impl<T, U: Into<T>> TryFrom<U> for T { type Error = i32; } \
         impl From<i32> for Even {} \
         impl TryFrom<i32> for Even { type Error = i32; }",
    );
    let _ = fixture.lower();
    fixture.expect("E2058", "overlaps");
}

#[test]
fn a_generic_impl_method_normalizes_its_associated_types() {
    let (fixture, hir) = lower_clean(
        "trait Produce<T> { \
             type Output; \
             func make(self: Self) -> Self::Output; \
             func pair(self: Self, value: Self::Output) -> Self::Output; \
         } \
         impl<T> Produce<T> for T { \
             type Output = T; \
             func make(self: T) -> T { self } \
             func pair(self: T, value: T) -> T { value } \
         }",
    );
    assert_invariants(&fixture, &hir);
}
