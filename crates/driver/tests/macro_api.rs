//! The macro surface in the API snapshot.
//!
//! A consumer compares two releases through the snapshot, so a macro has to be
//! listed with its output kind and a fingerprint that changes exactly when a
//! call could observe a difference: never for a comment, a span, or a run.

mod support;

use seal_api::{ApiItem, ApiSnapshot};
use support::SourceFile;

/// Returns the macro item named `name`.
fn macro_item<'a>(snapshot: &'a ApiSnapshot, name: &str) -> &'a ApiItem {
    snapshot
        .items
        .iter()
        .find(|item| item.name == name && item.kind == "macro")
        .unwrap_or_else(|| {
            panic!(
                "no macro `{name}` in {:?}",
                snapshot
                    .items
                    .iter()
                    .map(|item| (&item.name, &item.kind))
                    .collect::<Vec<_>>()
            )
        })
}

fn fingerprint(name: &str, source: &str) -> String {
    let snapshot = SourceFile::new(name, source).api();
    macro_item(&snapshot, "pick")
        .macro_fingerprint
        .clone()
        .expect("a macro has a fingerprint")
}

const BASE: &str = "public macro pick -> expr {\n  (a) => 1;\n  ($value:expr) => $value\n}\n\n\
                    public func choose() -> i32 { pick!(2) }\n";

#[test]
fn a_public_macro_is_listed_with_kind_macro() {
    let snapshot = SourceFile::new("macro-listed", BASE).api();
    let item = macro_item(&snapshot, "pick");

    assert_eq!(item.key(), "root::pick#macro");
    assert_eq!(item.visibility, "public");
    assert_eq!(item.macro_output.as_deref(), Some("expr"));
    assert_eq!(item.macro_rules.len(), 2, "both rules are listed");
    assert!(
        item.macro_rules[0].matcher.contains('a'),
        "the first matcher is printed: {}",
        item.macro_rules[0].matcher
    );
    assert!(
        !item.macro_rules[0].template_fingerprint.is_empty(),
        "every rule carries a fingerprint"
    );
    assert!(
        item.macro_fingerprint.is_some(),
        "the definition has a fingerprint"
    );
}

#[test]
fn an_internal_macro_is_not_listed() {
    let source = "internal macro hidden -> expr { () => 1 }\n\
                  public macro shown -> expr { () => 2 }\n\
                  public func choose() -> i32 { shown!() }\n";
    let snapshot = SourceFile::new("macro-internal", source).api();

    assert!(
        snapshot.items.iter().all(|item| item.name != "hidden"),
        "an internal macro is not part of the public API"
    );
    let _ = macro_item(&snapshot, "shown");
}

#[test]
fn a_macro_fingerprint_changes_with_a_rule() {
    let changed = "public macro pick -> expr {\n  (a) => 1;\n  ($value:expr) => $value + 0\n}\n\n\
                   public func choose() -> i32 { pick!(2) }\n";
    assert_ne!(
        fingerprint("macro-rule-changed", BASE),
        fingerprint("macro-rule-changed", changed),
        "a template change is part of the fingerprint"
    );
}

#[test]
fn a_macro_rule_signature_is_stable() {
    let first = SourceFile::new("macro-stable", BASE).api();
    let second = SourceFile::new("macro-stable", BASE).api();
    assert_eq!(
        macro_item(&first, "pick").macro_rules,
        macro_item(&second, "pick").macro_rules,
        "the same rules produce the same signatures"
    );
}

#[test]
fn a_macro_rule_signature_ignores_spans() {
    let moved = "public func choose() -> i32 { pick!(2) }\n\n\
                 public macro pick -> expr {\n    (a) => 1;\n\n\
                 \x20   ($value:expr) => $value\n}\n";
    let first = SourceFile::new("macro-spans", BASE).api();
    let second = SourceFile::new("macro-spans", moved).api();
    assert_eq!(
        macro_item(&first, "pick").macro_rules,
        macro_item(&second, "pick").macro_rules,
        "whitespace and position do not change a rule signature"
    );
}

#[test]
fn a_macro_fingerprint_ignores_a_comment() {
    let documented = "/// Picks one of the two rules.\npublic macro pick -> expr {\n  (a) => 1;\n  ($value:expr) => $value\n}\n\n\
                      public func choose() -> i32 { pick!(2) }\n";
    let first = SourceFile::new("macro-comment", BASE).api();
    let second = SourceFile::new("macro-comment", documented).api();
    assert_eq!(
        macro_item(&first, "pick").macro_fingerprint,
        macro_item(&second, "pick").macro_fingerprint,
        "a doc comment is not part of the fingerprint"
    );
    assert_ne!(
        macro_item(&first, "pick").docs,
        macro_item(&second, "pick").docs,
        "the documentation itself is recorded"
    );
}

#[test]
fn a_macro_fingerprint_ignores_a_span() {
    let moved = "public func choose() -> i32 { pick!(2) }\n\n\
                 public macro pick -> expr { (a) => 1; ($value:expr) => $value }\n";
    assert_eq!(
        fingerprint("macro-moved", BASE),
        fingerprint("macro-moved", moved),
        "moving a definition does not change its fingerprint"
    );
}

#[test]
fn the_macro_appears_once_in_the_api() {
    let snapshot = SourceFile::new("macro-once", BASE).api();
    let listed = snapshot
        .items
        .iter()
        .filter(|item| item.name == "pick")
        .count();
    assert_eq!(listed, 1, "a public macro is listed exactly once");
}

mod determinism {
    use super::{BASE, fingerprint};

    #[test]
    fn the_same_fingerprint_for_the_same_rules() {
        assert_eq!(
            fingerprint("macro-deterministic", BASE),
            fingerprint("macro-deterministic", BASE)
        );
    }

    #[test]
    fn different_rule_order_different_fingerprint() {
        let reversed = "public macro pick -> expr {\n  ($value:expr) => $value;\n  (a) => 1\n}\n\n\
                        public func choose() -> i32 { pick!(2) }\n";
        assert_ne!(
            fingerprint("macro-order", BASE),
            fingerprint("macro-order", reversed),
            "rule order is part of the meaning"
        );
    }
}
