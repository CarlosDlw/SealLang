//! Documentation consistency for the variant import and glob surface.
//!
//! The language record and the specification must not describe the retired
//! qualified-only behavior, and the normative rules must remain cross-linked
//! to their conformance evidence.

const MODULES: &str = include_str!("../../../docs/language/modules.md");
const PRELUDE: &str = include_str!("../../../docs/language/prelude.md");
const ASSOCIATED_TYPES: &str = include_str!("../../../docs/language/associated-types.md");
const LANGUAGE_README: &str = include_str!("../../../docs/language/README.md");
const TYPES: &str = include_str!("../../../docs/types.md");
const GRAMMAR: &str = include_str!("../../../docs/spec/grammar.md");
const STATIC_SEMANTICS: &str = include_str!("../../../docs/spec/static-semantics.md");
const DYNAMIC_SEMANTICS: &str = include_str!("../../../docs/spec/dynamic-semantics.md");
const CONFORMANCE: &str = include_str!("../../../docs/spec/conformance.md");

#[test]
fn the_language_guide_does_not_describe_the_retired_surface() {
    let retired = [
        "no glob imports",
        "globs are rejected",
        concat!("globs are ", "unsupported"),
        "variants must always be qualified",
        "variants remain qualified",
        "there is no glob import",
    ];
    for (name, page) in [
        ("modules.md", MODULES),
        ("prelude.md", PRELUDE),
        ("grammar.md", GRAMMAR),
        ("static-semantics.md", STATIC_SEMANTICS),
    ] {
        let lower = page.to_lowercase();
        for phrase in retired {
            assert!(
                !lower.contains(phrase),
                "{name} still contains the retired phrase {phrase:?}"
            );
        }
    }
}

#[test]
fn the_specification_cross_references_variant_imports() {
    assert!(GRAMMAR.contains("**G3.**"));
    assert!(GRAMMAR.contains("A glob `*` is a single final segment"));
    assert!(GRAMMAR.contains("**G39.**"));
    assert!(GRAMMAR.contains("`Ident(...)` is a positional variant pattern"));
    assert!(STATIC_SEMANTICS.contains("**S77."));
    assert!(STATIC_SEMANTICS.contains("Variant constructors, patterns, and glob imports"));
    assert!(DYNAMIC_SEMANTICS.contains("**D37."));
    assert!(DYNAMIC_SEMANTICS.contains("no run-time representation"));
    assert!(CONFORMANCE.contains("S77"));
    assert!(CONFORMANCE.contains("D37"));
}

#[test]
fn the_specification_cross_references_associated_types() {
    for rule in ["**G52.**", "**G53.**", "**G54.**", "**G55.**", "**G56.**"] {
        assert!(GRAMMAR.contains(rule), "grammar.md is missing {rule}");
    }
    for rule in [
        "**S79.", "**S80.", "**S81.", "**S82.", "**S83.", "**S84.", "**S85.", "**S86.",
    ] {
        assert!(
            STATIC_SEMANTICS.contains(rule),
            "static-semantics.md is missing {rule}"
        );
    }
    assert!(DYNAMIC_SEMANTICS.contains("**D38."));
    assert!(CONFORMANCE.contains("S79"));
    assert!(CONFORMANCE.contains("D38"));
    assert!(ASSOCIATED_TYPES.contains("../spec/static-semantics.md#associated-types"));
    assert!(ASSOCIATED_TYPES.contains("examples/073_associated_types.sl"));
    assert!(LANGUAGE_README.contains("[`associated-types.md`](associated-types.md)"));
    assert!(TYPES.contains("language/associated-types.md"));
}

#[test]
fn no_page_claims_that_associated_types_do_not_exist() {
    let retired = [
        "no associated type",
        "no associated types",
        "associated types are not supported",
        "associated types are unsupported",
        "there is no associated type",
    ];
    for (name, page) in [
        ("grammar.md", GRAMMAR),
        ("static-semantics.md", STATIC_SEMANTICS),
        ("associated-types.md", ASSOCIATED_TYPES),
        ("types.md", TYPES),
    ] {
        let lower = page.to_lowercase();
        for phrase in retired {
            assert!(
                !lower.contains(phrase),
                "{name} still contains the retired phrase {phrase:?}"
            );
        }
    }
}
