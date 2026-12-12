//! Pins the editor integration: the TextMate grammar and the snippets.
//!
//! The grammar is a JSON document consumed by VS Code, so the tests assert the
//! scopes and patterns the highlighting depends on. The snippet is inserted as
//! written, so the test type-checks its expansion instead of trusting it.

mod support;

use std::path::{Path, PathBuf};

use support::SourceFile;

fn editor_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../editors/vscode")
}

fn read(relative: &str) -> String {
    let path = editor_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} is readable: {error}", path.display()))
}

fn grammar() -> String {
    read("syntaxes/seal.tmLanguage.json")
}

fn snippets() -> serde_json::Value {
    serde_json::from_str(&read("snippets/seal.json")).expect("the snippets are valid JSON")
}

#[test]
fn grammar_highlights_macro_keyword() {
    let grammar = grammar();
    assert!(
        grammar.contains("keyword.declaration.macro.seal"),
        "the macro keyword has a scope"
    );
    assert!(
        grammar.contains(r"\\b(macro)\\s+"),
        "the declaration rule matches the macro keyword and its name"
    );
}

#[test]
fn grammar_highlights_dollar_and_hash() {
    let grammar = grammar();
    assert!(
        grammar.contains("keyword.operator.macro-sigil.seal"),
        "the capture and metavariable sigils are scoped"
    );
    assert!(
        grammar.contains("[\\\\$#]"),
        "both `$` and `#` are highlighted as sigils"
    );
}

#[test]
fn grammar_highlights_capture_kinds() {
    let grammar = grammar();
    assert!(
        grammar.contains("support.type.capture-kind.seal"),
        "a capture kind has a scope"
    );
    for kind in [
        "expr", "ty", "pat", "stmt", "item", "ident", "literal", "block", "path", "vis", "attr",
        "tt",
    ] {
        assert!(
            grammar.contains(kind),
            "the capture-kind rule names `{kind}`"
        );
    }
}

#[test]
fn grammar_highlights_repetition_operators() {
    let grammar = grammar();
    assert!(
        grammar.contains("keyword.operator.repetition.seal"),
        "the repetition operators have a scope"
    );
}

#[test]
fn grammar_highlights_backtick_templates() {
    let grammar = grammar();
    assert!(
        grammar.contains("string.interpolated.macro-template.seal"),
        "a backtick template has a scope"
    );
}

#[test]
fn grammar_highlights_fat_arrow() {
    let grammar = grammar();
    assert!(
        grammar.contains("keyword.operator.macro-rule.seal"),
        "the rule arrow has a scope"
    );
    assert!(
        grammar.contains(r"\s*(=>)"),
        "the rule arrow is matched after a matcher group"
    );
}

/// The snippet body with its placeholder replaced by a concrete name.
fn expanded_macro_snippet() -> String {
    let snippets = snippets();
    let macro_snippet = snippets
        .get("Macro definition")
        .expect("the macro snippet exists");
    let body: Vec<&str> = macro_snippet["body"]
        .as_array()
        .expect("the snippet body is a list")
        .iter()
        .map(|line| line.as_str().expect("a snippet line is a string"))
        .collect();
    let text = body.join("\n");
    assert!(
        text.contains("public macro"),
        "the snippet declares a public macro: {text}"
    );
    text.replace("${1:Document the macro.}", "Document the macro.")
        .replace("${2:name}", "once")
        .replace("$0", "")
        // The editor turns `\$` into a literal `$`; the parser sees the result.
        .replace("\\$", "$")
        .trim_end()
        .to_owned()
}

#[test]
fn the_snippet_inserts_a_valid_macro() {
    let source = expanded_macro_snippet();
    let file = SourceFile::new("macro-snippet", &source);
    let output = file.check();
    assert!(
        output.status.success(),
        "the snippet compiles: {source}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// FNV-1a over the grammar file, so any edit has to update the snapshot.
fn grammar_fingerprint(text: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[test]
fn the_grammar_snapshot_is_stable() {
    let grammar = grammar();
    let parsed: serde_json::Value =
        serde_json::from_str(&grammar).expect("the grammar is valid JSON");
    let repository = parsed["repository"]
        .as_object()
        .expect("the grammar has a repository");
    for name in parsed["patterns"]
        .as_array()
        .expect("the grammar has top-level patterns")
        .iter()
        .filter_map(|pattern| pattern["include"].as_str())
    {
        let target = name.trim_start_matches('#');
        assert!(
            repository.contains_key(target),
            "the included rule `{name}` exists"
        );
    }
    assert_eq!(
        grammar_fingerprint(&grammar),
        10189285601299641541,
        "the grammar changed; update this snapshot deliberately"
    );
}

#[test]
fn the_editor_exposes_all_inlay_hint_settings_with_true_defaults() {
    let package: serde_json::Value =
        serde_json::from_str(&read("package.json")).expect("the manifest is valid JSON");
    let properties = &package["contributes"]["configuration"]["properties"];
    for key in [
        "seal.inlayHints.enable",
        "seal.inlayHints.typeHints",
        "seal.inlayHints.parameterHints",
        "seal.inlayHints.genericHints",
        "seal.inlayHints.returnTypeHints",
    ] {
        assert_eq!(properties[key]["type"], "boolean", "{key} is a boolean");
        assert_eq!(properties[key]["default"], true, "{key} defaults to true");
        assert_eq!(properties[key]["scope"], "window", "{key} is window scoped");
    }

    let extension = read("src/extension.ts");
    assert!(
        extension.contains("'seal.inlayHints'"),
        "the client synchronizes the inlay-hint section"
    );
    for key in [
        "enable",
        "typeHints",
        "parameterHints",
        "genericHints",
        "returnTypeHints",
    ] {
        assert!(
            extension.contains(&format!("inlayHints.get<boolean>('{key}', true)")),
            "the client reads the `{key}` default"
        );
    }
}

#[test]
fn the_editor_exposes_the_completion_settings() {
    let package: serde_json::Value =
        serde_json::from_str(&read("package.json")).expect("the manifest is valid JSON");
    let properties = &package["contributes"]["configuration"]["properties"];
    for key in [
        "seal.completion.enable",
        "seal.completion.autoImport",
        "seal.completion.snippets",
    ] {
        assert_eq!(properties[key]["type"], "boolean", "{key} is a boolean");
        assert_eq!(properties[key]["default"], true, "{key} defaults to true");
        assert_eq!(properties[key]["scope"], "window", "{key} is window scoped");
    }
    assert_eq!(properties["seal.completion.maxItems"]["type"], "number");
    assert_eq!(properties["seal.completion.maxItems"]["default"], 500);
    assert_eq!(properties["seal.completion.maxItems"]["minimum"], 50);
    assert_eq!(properties["seal.completion.maxItems"]["maximum"], 2000);

    let extension = read("src/extension.ts");
    assert!(
        extension.contains("'seal.completion'"),
        "the client synchronizes the completion section"
    );
    for key in ["enable", "autoImport", "snippets"] {
        assert!(
            extension.contains(&format!("completion.get<boolean>('{key}', true)")),
            "the client reads the `{key}` default"
        );
    }
    assert!(
        extension.contains("completion.get<number>('maxItems', 500)"),
        "the client reads the maxItems default"
    );
}

#[test]
fn the_grammar_does_not_claim_proc_macros() {
    let grammar = grammar().to_lowercase();
    assert!(
        !grammar.contains("proc"),
        "the grammar leaves procedural macros to the host language"
    );
}
