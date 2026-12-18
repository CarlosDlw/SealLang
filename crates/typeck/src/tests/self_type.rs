//! Type checking of shorthand receivers and concrete `Self` uses.

use seal_hir::ReceiverKind;

use crate::{MethodKind, ReceiverAdjust};

use super::support::{
    check_clean, check_errors, expr_statement, expr_ty, function, statements, tail, ty_text_with,
};

#[test]
fn shorthand_receivers_resolve_with_the_declared_receiver_kinds() {
    let source = "\
        struct Counter { hits: i32 } \
        impl Counter { \
            func new() -> Self { Self { hits: 0 } } \
            func peek(*self) -> i32 { (*self).hits } \
            func bump(*mut self) { (*self).hits += 1; } \
            func into_hits(self) -> i32 { self.hits } \
        } \
        func probe(counter: *Counter) -> i32 { counter.peek() } \
        func mutate(counter: *mut Counter) { counter.bump(); } \
        func consume(counter: Counter) -> i32 { counter.into_hits() }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "probe");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "i32"
    );
    let resolved = results.method(body, tail(body)).expect("peek resolves");
    assert!(matches!(
        resolved.kind,
        MethodKind::User {
            receiver: ReceiverKind::Shared,
            ..
        }
    ));
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::None);

    let (_, body) = function(&fixture, &hir, "mutate");
    let call = expr_statement(body, statements(body)[0]);
    let resolved = results.method(body, call).expect("bump resolves");
    assert!(matches!(
        resolved.kind,
        MethodKind::User {
            receiver: ReceiverKind::Exclusive,
            ..
        }
    ));
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::None);

    let (_, body) = function(&fixture, &hir, "consume");
    let resolved = results
        .method(body, tail(body))
        .expect("into_hits resolves");
    assert!(matches!(
        resolved.kind,
        MethodKind::User {
            receiver: ReceiverKind::Value,
            ..
        }
    ));
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::None);
}

#[test]
fn self_constructs_checks_and_matches_each_nominal_form() {
    let source = "\
        struct Pair<T> { left: T, right: T } \
        union Slot { integer: u32, float: f32 } \
        enum Mode { Idle, Code(i32), Named { value: i32 } } \
        impl<T> Pair<T> { \
            func make(left: T, right: T) -> Self { \
                Self { left: left, right: right } \
            } \
        } \
        impl Pair<i32> { \
            func total(*self) -> i32 { (*self).left + (*self).right } \
        } \
        impl Slot { \
            func from_int(value: u32) -> Self { Self { integer: value } } \
        } \
        impl Mode { \
            func idle() -> Self { Self::Idle } \
            func code(value: i32) -> Self { Self::Code(value) } \
            func named(value: i32) -> Self { Self::Named { value: value } } \
            func label(self) -> i32 { \
                match self { \
                    Self::Idle => 0, \
                    Self::Code(value) => value, \
                    Self::Named { value } => value, \
                } \
            } \
        } \
        func make_slot() -> Slot { Slot::from_int(3u32) } \
        func main() -> i32 { \
            let pair: Pair<i32> = Pair::make(20, 22); \
            let mode = Mode::code(pair.total()); \
            mode.label() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "i32"
    );
    let (_, body) = function(&fixture, &hir, "make_slot");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "Slot"
    );
}

#[test]
fn self_reaches_inherent_and_trait_associated_items() {
    let source = "\
        struct Counter { hits: i32 } \
        trait Limit { const MAX: i32; func base() -> i32; } \
        impl Limit for Counter { \
            const MAX: i32 = 5; \
            func base() -> i32 { 1 } \
        } \
        impl Counter { \
            const ZERO: i32 = 0; \
            func make() -> Self { Self { hits: Self::ZERO } } \
            func from() -> Self { Self::make() } \
            func factor() -> i32 { Self::base() + Self::MAX } \
        } \
        func main() -> i32 { \
            let made = Counter::from(); \
            let base = Counter::make(); \
            made.hits + base.hits + Counter::factor() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, tail(body))),
        "i32"
    );
}

#[test]
fn self_reports_type_errors_in_the_constructed_context() {
    let (fixture, _, _) = check_errors(
        "struct Point { x: i32 } \
         impl Point { func bad() -> Self { Self { x: true } } }",
    );
    fixture.expect("E3001", "mismatched types");

    let (fixture, _, _) = check_errors(
        "enum Mode { On, Off } \
         impl Mode { \
             func value(self) -> i32 { match self { Self::On => 1 } } \
         }",
    );
    fixture.expect("E3032", "non-exhaustive match");
}
