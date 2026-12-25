//! Body-owned node arenas.
//!
//! A body owns its blocks, patterns, and statements, so the ids a consumer
//! receives are indices into that body alone: another body neither renumbers
//! them nor can reach them. These tests fix the ownership boundary while the
//! remaining node kinds move into the body.

use seal_index::Idx;

use crate::tests::support::{function, lower_clean};
use crate::{BodyKind, HirBlockId, HirPatternId, HirStmtId, PatternKind, StmtKind};

#[test]
fn each_body_owns_its_own_patterns() {
    let (fixture, hir) = lower_clean(
        "func first(value: i32) -> i32 { match value { whole => whole } }\n\
         func second(left: i32, right: i32) -> i32 { match (left, right) { (a, b) => a + b } }",
    );

    let (_, first) = function(&fixture, &hir, "first");
    let (_, second) = function(&fixture, &hir, "second");

    // The first body binds one value; the second lowers one tuple pattern and
    // the two bindings inside it.
    assert_eq!(first.patterns().len(), 1);
    assert_eq!(second.patterns().len(), 3);
    assert!(matches!(
        first.pattern(HirPatternId::from_usize(0)).kind,
        PatternKind::Binding { .. }
    ));
    // Patterns are lowered after their children, so the arena holds the two
    // bindings and then the tuple that owns them.
    let second_kinds: Vec<&PatternKind> = second
        .patterns()
        .iter()
        .map(|pattern| &pattern.kind)
        .collect();
    assert_eq!(
        second_kinds
            .iter()
            .filter(|kind| matches!(kind, PatternKind::Binding { .. }))
            .count(),
        2
    );
    assert_eq!(
        second_kinds
            .iter()
            .filter(|kind| matches!(kind, PatternKind::Tuple(_)))
            .count(),
        1
    );
}

#[test]
fn a_body_without_patterns_owns_nothing() {
    let (fixture, hir) = lower_clean("func plain() -> i32 { 1 + 2 }");
    let (_, body) = function(&fixture, &hir, "plain");
    assert!(body.patterns().is_empty());
}

#[test]
fn each_body_owns_its_own_blocks() {
    let (fixture, hir) = lower_clean(
        "func flat() -> i32 { 1 + 2 }\n\
         func nested(value: i32) -> i32 { if value > 0 { value } else { 0 } }",
    );

    let (_, flat) = function(&fixture, &hir, "flat");
    let (_, nested) = function(&fixture, &hir, "nested");

    assert_eq!(flat.blocks().len(), 1, "only the root block is lowered");
    assert_eq!(nested.blocks().len(), 3, "the root and both branch blocks");
    // The root is an index into the body's own arena.
    assert_eq!(flat.root, HirBlockId::from_usize(0));
    assert!(nested.block(nested.root).statements.is_empty());
    assert!(nested.block(nested.root).tail.is_some());
}

#[test]
fn a_closure_body_owns_the_blocks_it_lowers() {
    let (fixture, hir) = lower_clean(
        "func main() -> i32 {\n\
           let pick = |value: i32| if value > 0 { value } else { 0 };\n\
           pick(1)\n\
         }",
    );

    let (_, main) = function(&fixture, &hir, "main");
    assert_eq!(
        main.blocks().len(),
        1,
        "the branches inside the closure belong to the closure"
    );

    let closure = hir
        .bodies()
        .iter()
        .find(|body| body.kind == BodyKind::Closure)
        .expect("the closure lowered one body");
    assert_eq!(closure.blocks().len(), 3);
    assert!(closure.block(closure.root).tail.is_some());
}

#[test]
fn each_body_owns_its_own_statements() {
    let (fixture, hir) = lower_clean(
        "func first() -> i32 { let one = 1; one }\n\
         func second() -> i32 { let one = 1; let two = 2; one + two }",
    );

    let (_, first) = function(&fixture, &hir, "first");
    let (_, second) = function(&fixture, &hir, "second");

    assert_eq!(first.stmts().len(), 1);
    assert_eq!(second.stmts().len(), 2);
    // The id is an index into the body, so the same index names a different
    // statement in each body.
    assert!(matches!(
        first.stmt(HirStmtId::from_usize(0)).kind,
        StmtKind::Let { .. }
    ));
    assert!(matches!(
        second.stmt(HirStmtId::from_usize(0)).kind,
        StmtKind::Let { .. }
    ));
    assert!(matches!(
        second.stmt(HirStmtId::from_usize(1)).kind,
        StmtKind::Let { .. }
    ));
}

#[test]
fn a_body_without_statements_owns_nothing() {
    let (fixture, hir) = lower_clean("func plain() -> i32 { 1 + 2 }");
    let (_, body) = function(&fixture, &hir, "plain");
    assert!(body.stmts().is_empty());
}

#[test]
fn a_closure_body_owns_the_statements_it_lowers() {
    let (fixture, hir) = lower_clean(
        "func main() -> i32 {\n\
           let pick = |value: i32| { let doubled = value + value; doubled };\n\
           pick(1)\n\
         }",
    );

    let (_, main) = function(&fixture, &hir, "main");
    assert_eq!(
        main.stmts().len(),
        1,
        "the closure's let belongs to the closure"
    );

    let closure = hir
        .bodies()
        .iter()
        .find(|body| body.kind == BodyKind::Closure)
        .expect("the closure lowered one body");
    assert_eq!(closure.stmts().len(), 1);
    assert!(matches!(
        closure.stmt(HirStmtId::from_usize(0)).kind,
        StmtKind::Let { .. }
    ));
}

#[test]
fn a_closure_body_owns_the_patterns_it_lowers() {
    let (fixture, hir) = lower_clean(
        "func main() -> i32 {\n\
           let pick = |value: i32| match value { chosen => chosen };\n\
           pick(1)\n\
         }",
    );

    let (_, main) = function(&fixture, &hir, "main");
    assert_eq!(
        main.patterns().len(),
        1,
        "the binding pattern of `pick` belongs to main, not the closure"
    );

    let closure = hir
        .bodies()
        .iter()
        .find(|body| body.kind == BodyKind::Closure)
        .expect("the closure lowered one body");
    assert_eq!(closure.patterns().len(), 1);
    assert!(matches!(
        closure.pattern(HirPatternId::from_usize(0)).kind,
        PatternKind::Binding { .. }
    ));
}
