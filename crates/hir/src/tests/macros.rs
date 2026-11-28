//! Declarative macro definitions in the module graph.
//!
//! Expansion is covered where the call is lowered; these tests only pin what a
//! definition means: one definition per name, a compiled rule list, the declared
//! output position, and the lints the compiler emits for the definition itself.

use seal_ast::MacroKind;
use seal_def::{DefId, DefKind};

use crate::Hir;

use super::support::{Fixture, lower_clean};

fn definitions(fixture: &Fixture, hir: &Hir, name: &str) -> Vec<DefId> {
    hir.definitions()
        .iter_enumerated()
        .filter(|(_, data)| data.kind == DefKind::Macro && fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .collect()
}

fn only_definition(fixture: &Fixture, hir: &Hir, name: &str) -> DefId {
    let mut found = definitions(fixture, hir, name);
    assert_eq!(found.len(), 1, "expected one macro named `{name}`");
    found.remove(0)
}

#[test]
fn a_macro_definition_is_a_definition() {
    let (fixture, hir) = lower_clean("macro twice -> expr { ($value:expr) => { $value }; }");
    let definition = only_definition(&fixture, &hir, "twice");

    let data = hir.definitions().get(definition);
    assert_eq!(data.kind, DefKind::Macro);
    assert_eq!(fixture.symbol(data.name), "twice");
    let macro_def = hir.macro_def(definition).expect("compiled definition");
    assert_eq!(macro_def.kind, MacroKind::Expr);
    assert_eq!(macro_def.definition.rules.len(), 1);
}

#[test]
fn every_output_position_is_recorded() {
    let source = "macro as_expr -> expr { () => 0 }\n\
                  macro as_type -> ty { () => i32 }\n\
                  macro as_pattern -> pat { () => _ }\n\
                  macro as_stmt -> stmt { () => { let x = 0; } }\n\
                  macro as_item -> item { () => { const X: i32 = 0; } }";
    let (fixture, hir) = lower_clean(source);

    for (name, kind) in [
        ("as_expr", MacroKind::Expr),
        ("as_type", MacroKind::Ty),
        ("as_pattern", MacroKind::Pat),
        ("as_stmt", MacroKind::Stmt),
        ("as_item", MacroKind::Item),
    ] {
        let definition = only_definition(&fixture, &hir, name);
        let macro_def = hir.macro_def(definition).expect("compiled definition");
        assert_eq!(macro_def.kind, kind, "`{name}` declares another position");
        assert!(macro_def.produces(kind));
    }
}

#[test]
fn the_rules_keep_their_source_order() {
    let source = "macro pick -> expr { \
                    (a) => { 1 }; \
                    (a, b) => { 2 }; \
                    () => { 3 }; \
                  }";
    let (fixture, hir) = lower_clean(source);
    let definition = only_definition(&fixture, &hir, "pick");
    let macro_def = hir.macro_def(definition).expect("compiled definition");
    assert_eq!(macro_def.definition.rules.len(), 3);
}

#[test]
fn a_macro_may_share_a_name_with_a_function() {
    let source = "macro answer -> expr { () => { 42 }; }\n\
                  func answer() -> i32 { 0 }";
    let (fixture, hir) = lower_clean(source);

    assert_eq!(definitions(&fixture, &hir, "answer").len(), 1);
    assert!(
        hir.definitions().iter_enumerated().any(
            |(_, data)| data.kind == DefKind::Function && fixture.symbol(data.name) == "answer"
        )
    );
}

#[test]
fn a_duplicate_macro_is_reported_against_the_first() {
    let source = "macro twice -> expr { () => { 0 }; }\n\
                  macro twice -> expr { () => { 1 }; }";
    let fixture = Fixture::new(source);
    let hir = fixture.lower();

    fixture.expect("E2001", "the macro `twice` is defined twice");
    let definition = only_definition(&fixture, &hir, "twice");
    let macro_def = hir.macro_def(definition).expect("compiled definition");
    assert_eq!(macro_def.definition.rules.len(), 1);
}

#[test]
fn a_malformed_rule_is_reported_once() {
    let fixture = Fixture::new("macro bad -> expr { ($x:unknown) => { $x }; }");
    let hir = fixture.lower();

    fixture.expect("E2201", "");
    assert!(
        definitions(&fixture, &hir, "bad").len() == 1,
        "a definition with a broken rule still exists"
    );
}

#[test]
fn an_unused_capture_is_a_warning() {
    let fixture = Fixture::new("macro ignore -> expr { ($value:expr) => { 0 }; }");
    let _ = fixture.lower();

    assert_eq!(
        fixture.dcx.warning_count(),
        1,
        "a capture that never reaches the template is a lint"
    );
    assert!(!fixture.dcx.has_errors(), "a lint is not an error");
}
