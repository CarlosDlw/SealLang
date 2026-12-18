//! Lowering of binding modifiers and reference patterns.

use seal_ast::BindingRef;
use seal_def::DefKind;

use super::support::{Fixture, function, lower_clean, tail};
use crate::pattern::{MatchArm, PatternKind};
use crate::{Body, ExprKind};

fn match_arms(body: &Body) -> &[MatchArm] {
    match &body.expr(tail(body)).kind {
        ExprKind::Match { arms, .. } => arms,
        other => panic!("expected a match expression, got {other:?}"),
    }
}

fn only_arm(body: &Body) -> &MatchArm {
    let arms = match_arms(body);
    assert!(
        !arms.is_empty(),
        "the match under test has at least one arm"
    );
    &arms[0]
}

#[test]
fn binding_modifiers_reach_hir_definitions_and_patterns() {
    let (fixture, hir) = lower_clean(
        "func main(value: i32) -> i32 { match value { mut changed => { changed = 1; changed } } }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let PatternKind::Binding {
        name, def, by_ref, ..
    } = &body.pattern(only_arm(body).pattern).kind
    else {
        panic!("expected a binding pattern");
    };
    assert_eq!(fixture.symbol(*name), "changed");
    assert_eq!(*by_ref, None);
    let definition = hir.definitions().get(*def);
    assert_eq!(definition.kind, DefKind::Binding);
    assert!(definition.mutable);

    let (fixture, hir) =
        lower_clean("func main(value: i32) -> i32 { match value { ref shared => *shared } }");
    let (_, body) = function(&fixture, &hir, "main");
    let PatternKind::Binding {
        name, def, by_ref, ..
    } = &body.pattern(only_arm(body).pattern).kind
    else {
        panic!("expected a binding pattern");
    };
    assert_eq!(fixture.symbol(*name), "shared");
    assert_eq!(*by_ref, Some(BindingRef::Shared));
    assert!(!hir.definitions().get(*def).mutable);

    let (fixture, hir) = lower_clean(
        "func main(value: *mut i32) -> i32 { match value { ref mut owned => *owned } }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let PatternKind::Binding {
        name, def, by_ref, ..
    } = &body.pattern(only_arm(body).pattern).kind
    else {
        panic!("expected a binding pattern");
    };
    assert_eq!(fixture.symbol(*name), "owned");
    assert_eq!(*by_ref, Some(BindingRef::Exclusive));
    assert!(!hir.definitions().get(*def).mutable);
}

#[test]
fn reference_patterns_lower_one_layer_per_ampersand() {
    let (fixture, hir) = lower_clean(
        "struct Point { x: i32 } \
         func main(point: *mut Point) -> i32 { match point { &mut Point { x } => x } }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let PatternKind::Reference {
        mutable: true,
        pattern,
    } = &body.pattern(only_arm(body).pattern).kind
    else {
        panic!("expected an exclusive reference pattern");
    };
    assert!(matches!(
        &body.pattern(*pattern).kind,
        PatternKind::Struct { .. }
    ));

    let (fixture, hir) =
        lower_clean("func main(value: **i32) -> i32 { match value { &&x => **x } }");
    let (_, body) = function(&fixture, &hir, "main");
    let PatternKind::Reference {
        mutable: false,
        pattern: inner,
    } = &body.pattern(only_arm(body).pattern).kind
    else {
        panic!("expected the outer shared reference pattern");
    };
    let PatternKind::Reference {
        mutable: false,
        pattern: binding,
    } = &body.pattern(*inner).kind
    else {
        panic!("expected the inner shared reference pattern");
    };
    assert!(matches!(
        &body.pattern(*binding).kind,
        PatternKind::Binding { .. }
    ));
}

#[test]
fn or_pattern_alternatives_must_agree_on_binding_mutability() {
    let fixture = Fixture::new("func main(value: i32) -> i32 { match value { mut x | x => x } }");
    let _ = fixture.lower();
    fixture.expect("E2041", "different modifiers");
}

#[test]
fn a_pattern_macro_expands_modifiers_and_reference_patterns() {
    let source = "macro borrow -> pat { () => ref mut value }\n\
                  func main(value: i32) -> i32 { match value { borrow!() => *value } }";
    let (fixture, hir) = lower_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let PatternKind::Binding { by_ref, def, .. } = &body.pattern(only_arm(body).pattern).kind
    else {
        panic!("expected the produced binding pattern");
    };
    assert_eq!(*by_ref, Some(BindingRef::Exclusive));
    assert_eq!(hir.definitions().get(*def).kind, DefKind::Binding);

    let source = "macro deref -> pat { () => &mut value }\n\
                  func main(value: *mut i32) -> i32 { match value { deref!() => value } }";
    let (fixture, hir) = lower_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    assert!(matches!(
        &body.pattern(only_arm(body).pattern).kind,
        PatternKind::Reference { mutable: true, .. }
    ));
}
