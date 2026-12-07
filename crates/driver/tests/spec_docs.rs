//! Documentation consistency for the documented language surfaces.
//!
//! The language record and the specification must not describe retired
//! behavior, and the normative rules must remain cross-linked to their
//! conformance evidence.

const MODULES: &str = include_str!("../../../docs/language/modules.md");
const PRELUDE: &str = include_str!("../../../docs/language/prelude.md");
const ASSOCIATED_TYPES: &str = include_str!("../../../docs/language/associated-types.md");
const ASSOCIATED_CONSTS: &str = include_str!("../../../docs/language/associated-consts.md");
const CONST_PAGE: &str = include_str!("../../../docs/language/const.md");
const ASSOCIATED_CONSTS_EXAMPLE: &str = include_str!("../../../examples/082_associated_consts.sl");
const DEREF: &str = include_str!("../../../docs/language/deref.md");
const UNSIZING: &str = include_str!("../../../docs/language/unsizing.md");
const DST: &str = include_str!("../../../docs/language/dynamically-sized-types.md");
const RAW_POINTERS: &str = include_str!("../../../docs/language/raw-pointers.md");
const ENTRY_RETURN: &str = include_str!("../../../docs/language/entry-return.md");
const TESTING: &str = include_str!("../../../docs/language/testing.md");
const CODEGEN: &str = include_str!("../../../docs/codegen.md");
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
const MACROS: &str = include_str!("../../../docs/language/macros.md");
const VEC_DOC: &str = include_str!("../../../docs/language/stdlib/vec.md");
const STDLIB_README: &str = include_str!("../../../docs/language/stdlib/README.md");
const LEXICAL: &str = include_str!("../../../docs/spec/lexical.md");
const LEXER_TOKENS: &str = include_str!("../../../crates/lexer/src/token.rs");
const EXPAND_LIMITS: &str = include_str!("../../../crates/expand/src/limits.rs");
const MACRO_CALLS: &str = include_str!("../../../crates/hir/src/tests/macro_calls.rs");
const ATTRIBUTES: &str = include_str!("../../../docs/language/attributes.md");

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
fn the_specification_cross_references_associated_consts() {
    for rule in ["**G62.**", "**G63.**", "**G64.**", "**G65.**"] {
        assert!(GRAMMAR.contains(rule), "grammar.md is missing {rule}");
    }
    for rule in [
        "**S105.", "**S106.", "**S107.", "**S108.", "**S109.", "**S110.", "**S111.", "**S112.",
    ] {
        assert!(
            STATIC_SEMANTICS.contains(rule),
            "static-semantics.md is missing {rule}"
        );
    }
    for rule in ["**D43.", "**D44."] {
        assert!(
            DYNAMIC_SEMANTICS.contains(rule),
            "dynamic-semantics.md is missing {rule}"
        );
    }
    for (name, page) in [
        ("grammar.md", GRAMMAR),
        ("static-semantics.md", STATIC_SEMANTICS),
        ("dynamic-semantics.md", DYNAMIC_SEMANTICS),
    ] {
        assert!(
            page.contains("## Associated constants"),
            "{name} has no associated-constants section"
        );
    }
    assert!(CONFORMANCE.contains("G62"));
    assert!(CONFORMANCE.contains("S105"));
    assert!(CONFORMANCE.contains("D43"));
    assert!(ASSOCIATED_CONSTS.contains("../spec/static-semantics.md#associated-constants"));
    assert!(ASSOCIATED_CONSTS.contains("../spec/grammar.md#associated-constants"));
    assert!(ASSOCIATED_CONSTS.contains("../spec/dynamic-semantics.md#associated-constants"));
    assert!(ASSOCIATED_CONSTS.contains("examples/082_associated_consts.sl"));
    assert!(ASSOCIATED_CONSTS.contains("It exits `42`"));
    assert!(ASSOCIATED_CONSTS.contains("const MAX: i32"));
    assert!(LANGUAGE_README.contains("[`associated-consts.md`](associated-consts.md)"));
    assert!(CONST_PAGE.contains("associated-consts.md"));
    assert!(EXAMPLES_README.contains("082_associated_consts.sl"));
    assert!(ASSOCIATED_CONSTS_EXAMPLE.contains("The documented result is 42."));
    assert!(ASSOCIATED_CONSTS_EXAMPLE.contains("const MAX: i32 = 5;"));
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
fn the_specification_cross_references_the_entry_return_contract() {
    assert!(STATIC_SEMANTICS.contains("**S94."));
    assert!(STATIC_SEMANTICS.contains("## Entry return"));
    assert!(DYNAMIC_SEMANTICS.contains("**D41."));
    assert!(DYNAMIC_SEMANTICS.contains("## Entry return"));
    assert!(CONFORMANCE.contains("S94"));
    assert!(CONFORMANCE.contains("D41"));
    assert!(ENTRY_RETURN.contains("../spec/static-semantics.md#entry-return"));
    assert!(ENTRY_RETURN.contains("../spec/dynamic-semantics.md#entry-return"));
    assert!(ENTRY_RETURN.contains("../project/acceptance.md"));
    assert!(ENTRY_RETURN.contains("examples/077_entry_return.sl"));
    assert!(ENTRY_RETURN.contains("## Selected entries"));
    assert!(LANGUAGE_README.contains("[`entry-return.md`](entry-return.md)"));
    assert!(TYPES.contains("language/entry-return.md"));
    assert!(TYPES.contains("nine compiler-owned traits"));
    assert!(MEMORY_MODEL.contains("The entry conversion adds no storage"));
    assert!(ARCHITECTURE.contains("`EntryReturn`"));
    assert!(CODEGEN.contains("`EntryReturn`"));
    assert!(TESTING.contains("`EntryReturn` contract"));
    assert!(ACCEPTANCE.contains("A67"));
    assert!(EXAMPLES_README.contains("077_entry_return.sl"));
}

#[test]
fn no_page_claims_that_the_entry_point_is_scalar_only() {
    let retired = [
        "returns `i32` or `()`",
        "return type other than `i32`/`()`",
        "must return `i32` or `()`",
        "only `i32` or `()`",
        "six compiler-owned traits",
    ];
    for (name, page) in [
        ("entry-return.md", ENTRY_RETURN),
        ("testing.md", TESTING),
        ("codegen.md", CODEGEN),
        ("architecture.md", ARCHITECTURE),
        ("types.md", TYPES),
        ("memory-model.md", MEMORY_MODEL),
        ("static-semantics.md", STATIC_SEMANTICS),
        ("dynamic-semantics.md", DYNAMIC_SEMANTICS),
        ("conformance.md", CONFORMANCE),
        ("acceptance.md", ACCEPTANCE),
    ] {
        for phrase in retired {
            assert!(
                !page.contains(phrase),
                "{name} still contains the retired phrase {phrase:?}"
            );
        }
    }
}

#[test]
fn l23_exists_and_matches_the_lexer() {
    assert!(LEXICAL.contains("**L23. Macro sigils and identifier templates.**"));
    assert!(LEXICAL.contains("`Dollar`"));
    assert!(LEXICAL.contains("`Hash`"));
    assert!(LEXICAL.contains("`Backtick`"));
    assert!(LEXER_TOKENS.contains("Dollar"));
    assert!(LEXER_TOKENS.contains("Hash"));
    assert!(LEXER_TOKENS.contains("Backtick"));
}

#[test]
fn g57_to_g61_exist() {
    for rule in ["**G57.", "**G58.", "**G59.", "**G60.", "**G61."] {
        assert!(GRAMMAR.contains(rule), "grammar.md is missing {rule}");
    }
    assert!(GRAMMAR.contains("## Declarative macros"));
}

#[test]
fn s95_to_s104_exist() {
    for rule in [
        "**S95.", "**S96.", "**S97.", "**S98.", "**S99.", "**S100.", "**S101.", "**S102.",
        "**S103.", "**S104.",
    ] {
        assert!(
            STATIC_SEMANTICS.contains(rule),
            "static-semantics.md is missing {rule}"
        );
    }
    assert!(STATIC_SEMANTICS.contains("## Declarative macros"));
}

#[test]
fn d42_exists() {
    assert!(DYNAMIC_SEMANTICS.contains("**D42. Expansion produces ordinary code.**"));
    assert!(DYNAMIC_SEMANTICS.contains("## Declarative macros"));
}

#[test]
fn every_capture_kind_is_documented_once() {
    let start = MACROS
        .find("### 2.2 Captures")
        .expect("the capture section exists");
    let end = MACROS[start..]
        .find("### 2.3 Boundaries")
        .map(|offset| start + offset)
        .expect("the boundaries section follows");
    let section = &MACROS[start..end];
    for kind in [
        "expr", "ty", "pat", "path", "ident", "literal", "block", "item", "stmt", "attr", "vis",
        "tt",
    ] {
        assert!(
            section.contains(&format!("`{kind}`")),
            "the capture table is missing {kind}"
        );
    }
    assert!(MACRO_CALLS.contains("$value:expr"));
}

#[test]
fn the_repetition_table_matches_the_engine() {
    for form in ["$( … )*", "$( … )+", "$( … )?"] {
        assert!(
            MACROS.contains(form),
            "the repetition table is missing {form}"
        );
    }
    let repeat = include_str!("../../../crates/expand/src/definition.rs");
    assert!(repeat.contains("ZeroOrMore"));
    assert!(repeat.contains("OneOrMore"));
    assert!(repeat.contains("Optional"));
}

#[test]
fn the_hygiene_example_matches_the_hir_test() {
    let example = "macro with_tmp -> expr { ($value:expr) => { let tmp = 99; $value } }";
    assert!(
        MACROS.contains(example),
        "the guide changed its hygiene example"
    );
    assert!(
        MACRO_CALLS.contains(example),
        "the HIR test no longer uses the guide's example"
    );
}

#[test]
fn the_limits_match_the_constants() {
    for (documented, code) in [
        ("256", "rules: 256"),
        ("4 096", "matcher_tokens: 4_096"),
        ("16", "repetition_depth: 16"),
        ("128", "expansion_depth: 128"),
        ("1 000 000", "emitted_tokens: 1_000_000"),
        ("10 000 000", "matcher_steps: 10_000_000"),
        ("64", "rounds: 64"),
    ] {
        assert!(
            MACROS.contains(documented),
            "the guide does not document the limit {documented}"
        );
        assert!(
            EXPAND_LIMITS.contains(code),
            "limits.rs no longer has {code}"
        );
    }
}

#[test]
fn the_chain_limits_table_matches_the_constants() {
    use seal_supermacro::BudgetLimits;

    assert_eq!(BudgetLimits::DEFAULT_DEPTH, 128);
    assert_eq!(BudgetLimits::DEFAULT_EXPANSIONS, 4_096);
    assert_eq!(BudgetLimits::DEFAULT_HEAP, 256 * 1024 * 1024);
    assert_eq!(BudgetLimits::CEILING_HEAP_BYTES, 1024 * 1024 * 1024);
    assert_eq!(BudgetLimits::DEFAULT_EMITTED_TOKENS, 1_000_000);
    assert_eq!(BudgetLimits::DEFAULT_HOST_CALLS, 1_000_000);
    assert_eq!(BudgetLimits::DEFAULT_STEPS, 10_000_000);
    assert_eq!(BudgetLimits::CEILING_STEPS, 100_000_000);

    for row in [
        "| open invocations (`depth`) | 128 | `E2326` |",
        "| invocations per chain | 4 096 | `E2326` |",
        "| logical heap, peak | 256 MiB default, 1 GiB ceiling | `E2322` |",
        "| emitted tokens | 1 000 000 | `E2324` |",
        "| host calls | 1 000 000 | `E2325` |",
        "| executed steps | 10 000 000 default, 100 000 000 ceiling | `E2321` |",
        "| item expansion rounds | 64 | `E2226` |",
    ] {
        assert!(
            ATTRIBUTES.contains(row),
            "attributes.md does not document the limit row {row:?}"
        );
    }
    assert_eq!(
        seal_expand::Limits::LANGUAGE.rounds,
        64,
        "the item rounds are one constant"
    );
    assert_eq!(
        seal_vm::Limits::CALL_DEPTH as u32,
        BudgetLimits::DEFAULT_DEPTH,
        "the interpreter's frame depth is the chain's depth"
    );
}

#[test]
fn the_spec_names_the_four_thousand_ninety_six_limit() {
    assert_eq!(seal_supermacro::BudgetLimits::DEFAULT_EXPANSIONS, 4_096);
    assert!(
        STATIC_SEMANTICS.contains("4 096 invocations per supermacro chain"),
        "static-semantics.md does not name the chain invocation limit"
    );
    assert!(
        STATIC_SEMANTICS.contains("E2326"),
        "the specification does not name the refusal code"
    );
}

#[test]
fn the_three_heaps_are_documented_with_their_codes() {
    for heap in ["logical", "physical", "retained"] {
        assert!(
            ATTRIBUTES.contains(&format!("| {heap} |")),
            "attributes.md does not document the {heap} heap"
        );
    }
    assert!(ATTRIBUTES.contains("`E2322`"), "the logical heap code");
    assert!(
        ATTRIBUTES.contains("`E2335`"),
        "the physical heap's tool-guard code"
    );
    assert!(
        ATTRIBUTES.contains("--macro-memory"),
        "the guard note names the flag that raises it"
    );
    assert!(
        ATTRIBUTES.contains("--macro-watchdog=<SECONDS>"),
        "the watchdog is documented"
    );
}

#[test]
fn every_error_code_appears_in_the_guide() {
    let codes = [
        "E2200", "E2201", "E2202", "E2203", "E2204", "E2205", "E2206", "E2207", "E2208", "E2209",
        "E2210", "E2220", "E2221", "E2222", "E2223", "E2224", "E2225", "E2226", "E2228", "E2240",
        "E2241", "E2242", "E2243", "E1018", "E1019", "E1020", "E1006", "E2079", "E2120",
    ];
    for code in codes {
        assert!(MACROS.contains(code), "macros.md does not name {code}");
    }
}

#[test]
fn every_lint_appears_in_the_guide() {
    assert!(MACROS.contains("`unused_macro_capture`"));
    assert!(MACROS.contains("`unreachable_macro_rule`"));
}

#[test]
fn the_acceptance_rows_link_existing_tests() {
    for row in ["A69", "A70", "A71", "A72"] {
        assert!(ACCEPTANCE.contains(row), "acceptance.md is missing {row}");
    }
    assert!(ACCEPTANCE.contains("stdlib_macros"));
    assert!(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/stdlib_macros.rs")
            .exists()
    );
}

#[test]
fn conformance_has_macro_rows() {
    assert!(CONFORMANCE.contains("Declarative macros"));
    assert!(CONFORMANCE.contains("S95–S104"));
    assert!(CONFORMANCE.contains("D42"));
}

#[test]
fn the_examples_are_linked_from_the_guide() {
    for file in [
        "078_macros.sl",
        "079_macro_items.sl",
        "080_macro_hygiene.sl",
        "081_macro_identifiers.sl",
    ] {
        assert!(
            EXAMPLES_README.contains(file),
            "the examples index is missing {file}"
        );
        assert!(
            ACCEPTANCE.contains(file),
            "the acceptance matrix is missing {file}"
        );
    }
    assert!(LANGUAGE_README.contains("`vec!`"));
}

#[test]
fn the_stdlib_macro_docs_link_the_prelude() {
    assert!(STDLIB_README.contains("../../language/prelude.md"));
    assert!(STDLIB_README.contains("`vec![…]`"));
    assert!(STDLIB_README.contains("`matches!(value, pattern)`"));
    assert!(VEC_DOC.contains("vec![a, b, c,]"));
    assert!(PRELUDE.contains("`matches!`"));
}

#[test]
fn the_architecture_table_lists_seal_expand() {
    assert!(ARCHITECTURE.contains("`seal-expand`"));
    assert!(ARCHITECTURE.contains("Declarative macro engine"));
}

#[test]
fn no_doc_claims_a_formatter_or_lsp() {
    for phrase in [
        "a formatter is available",
        "the formatter formats macros",
        "a language server edits macros",
        "the lsp resolves macros",
    ] {
        assert!(
            !MACROS.to_lowercase().contains(phrase),
            "macros.md claims {phrase:?}"
        );
    }
}

#[test]
fn no_doc_claims_proc_macros() {
    for phrase in [
        "procedural macros are supported",
        "proc macros are supported",
        "procedural macro system",
    ] {
        assert!(
            !MACROS.to_lowercase().contains(phrase),
            "macros.md claims {phrase:?}"
        );
    }
}

#[test]
fn the_guide_is_in_the_index() {
    assert!(LANGUAGE_README.contains("[`macros.md`](macros.md)"));
}

#[test]
fn all_internal_links_resolve() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/language");
    let mut start = 0;
    while let Some(offset) = MACROS[start..].find("](") {
        let open = start + offset + 2;
        let close = MACROS[open..]
            .find(')')
            .map(|end| open + end)
            .expect("a link has a closing parenthesis");
        let target = &MACROS[open..close];
        start = close + 1;
        let target = target.split('#').next().unwrap_or(target);
        if target.is_empty() || target.starts_with("http") || target.starts_with("mailto") {
            continue;
        }
        let resolved = base.join(target);
        assert!(
            resolved.exists(),
            "macros.md links {target:?}, which does not exist"
        );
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
