//! Documentation consistency for the variant import and glob surface.
//!
//! The language record and the specification must not describe the retired
//! qualified-only behavior, and the normative rules must remain cross-linked
//! to their conformance evidence.

const MODULES: &str = include_str!("../../../docs/language/modules.md");
const PRELUDE: &str = include_str!("../../../docs/language/prelude.md");
const ASSOCIATED_TYPES: &str = include_str!("../../../docs/language/associated-types.md");
const DEREF: &str = include_str!("../../../docs/language/deref.md");
const UNSIZING: &str = include_str!("../../../docs/language/unsizing.md");
const DST: &str = include_str!("../../../docs/language/dynamically-sized-types.md");
const RAW_POINTERS: &str = include_str!("../../../docs/language/raw-pointers.md");
const LANGUAGE_README: &str = include_str!("../../../docs/language/README.md");
const TYPES: &str = include_str!("../../../docs/types.md");
const MEMORY_MODEL: &str = include_str!("../../../docs/memory-model.md");
const ARCHITECTURE: &str = include_str!("../../../docs/architecture.md");
const GRAMMAR: &str = include_str!("../../../docs/spec/grammar.md");
const STATIC_SEMANTICS: &str = include_str!("../../../docs/spec/static-semantics.md");
const DYNAMIC_SEMANTICS: &str = include_str!("../../../docs/spec/dynamic-semantics.md");
const CONFORMANCE: &str = include_str!("../../../docs/spec/conformance.md");
const ACCEPTANCE: &str = include_str!("../../../docs/project/acceptance.md");
const EXAMPLES_README: &str = include_str!("../../../examples/README.md");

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
fn the_specification_cross_references_deref() {
    for rule in ["**S87.", "**S88.", "**S89.", "**S90."] {
        assert!(
            STATIC_SEMANTICS.contains(rule),
            "static-semantics.md is missing {rule}"
        );
    }
    assert!(STATIC_SEMANTICS.contains("## Deref protocols"));
    assert!(DYNAMIC_SEMANTICS.contains("**D39."));
    assert!(DYNAMIC_SEMANTICS.contains("Deref calls have no representation of their own"));
    assert!(CONFORMANCE.contains("S87–S90"));
    assert!(CONFORMANCE.contains("D39"));
    assert!(DEREF.contains("../spec/static-semantics.md#deref-protocols"));
    assert!(DEREF.contains("../spec/dynamic-semantics.md#deref-calls"));
    assert!(DEREF.contains("examples/074_deref.sl"));
    assert!(LANGUAGE_README.contains("[`deref.md`](deref.md)"));
    assert!(TYPES.contains("language/deref.md"));
    assert!(ACCEPTANCE.contains("A64"));
    assert!(EXAMPLES_README.contains("074_deref.sl"));
}

#[test]
fn the_specification_cross_references_owning_unsizing() {
    for rule in ["**S91.", "**S92.", "**S93."] {
        assert!(
            STATIC_SEMANTICS.contains(rule),
            "static-semantics.md is missing {rule}"
        );
    }
    assert!(STATIC_SEMANTICS.contains("## Owning unsizing"));
    assert!(DYNAMIC_SEMANTICS.contains("**D40."));
    assert!(DYNAMIC_SEMANTICS.contains("Owning unsizing rebuilds one wrapper"));
    assert!(CONFORMANCE.contains("S91–S93"));
    assert!(CONFORMANCE.contains("D40"));
    assert!(UNSIZING.contains("CoerceUnsized"));
    assert!(UNSIZING.contains("E3137"));
    assert!(UNSIZING.contains("examples/075_owning_unsizing.sl"));
    assert!(UNSIZING.contains("../spec/static-semantics.md#owning-unsizing"));
    assert!(UNSIZING.contains("../spec/dynamic-semantics.md#owning-unsizing"));
    assert!(LANGUAGE_README.contains("[`unsizing.md`](unsizing.md)"));
    assert!(TYPES.contains("language/unsizing.md"));
    assert!(DST.contains("unsizing.md"));
    assert!(MEMORY_MODEL.contains("### D29"));
    assert!(ACCEPTANCE.contains("A65"));
    assert!(EXAMPLES_README.contains("075_owning_unsizing.sl"));
}

#[test]
fn no_page_claims_that_owning_unsizing_is_absent() {
    let retired = [
        "owning unsizing is not supported",
        "owning unsizing is unsupported",
        "there is no owning unsizing",
        "unsizing is pointer-only",
        "only pointer unsizing exists",
    ];
    for (name, page) in [
        ("types.md", TYPES),
        ("memory-model.md", MEMORY_MODEL),
        ("architecture.md", ARCHITECTURE),
        ("dynamically-sized-types.md", DST),
        ("unsizing.md", UNSIZING),
        ("README.md", LANGUAGE_README),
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
fn no_page_claims_that_deref_is_absent() {
    let retired = [
        "there is no autodereference",
        "no automatic dereference",
        "does not autodereference",
        "never autodereferences",
        "str exposes no `deref` coercion",
        "no `deref`/`derefmut` for custom dsts",
    ];
    for (name, page) in [
        ("types.md", TYPES),
        ("memory-model.md", MEMORY_MODEL),
        ("architecture.md", ARCHITECTURE),
        ("dynamically-sized-types.md", DST),
        ("raw-pointers.md", RAW_POINTERS),
        ("deref.md", DEREF),
        ("README.md", LANGUAGE_README),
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
