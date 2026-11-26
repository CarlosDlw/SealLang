//! Documentation consistency for the variant import and glob surface.
//!
//! The language record and the specification must not describe the retired
//! qualified-only behavior, and the normative rules must remain cross-linked
//! to their conformance evidence.

const MODULES: &str = include_str!("../../../docs/language/modules.md");
const PRELUDE: &str = include_str!("../../../docs/language/prelude.md");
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
