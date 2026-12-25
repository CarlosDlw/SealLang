//! Focused behavior tests for destructuring bindings and `let ... else`.
//!
//! Every fixture marks the caret with `<|>` when it exercises a position-based
//! feature. The helper removes the marker and asks the feature at that offset.

use std::sync::Arc;

use seal_ide::{
    Analysis, AnalysisHost, CancellationToken, CompletionKind, CompletionOptions, CompletionResult,
    Edition, FoldingKind, Hover, HoverFact, HoverKind, InlayHint, InlayHintCategory, Package,
    PackageFile, Project, SemanticTokenKind, TokenModifiers,
};
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

fn open(host: &mut AnalysisHost, path: &str, source: &str) -> FileId {
    let path = VfsPath::parse(path).expect("path parses");
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text: Arc::from(source),
        version: 1,
    });
    let change = host.vfs().apply(&batch);
    let file = change.vfs.file_id(&path).expect("the path is registered");
    host.apply_vfs_change(&change);
    file
}

fn host(source: &str) -> (AnalysisHost, FileId) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, "/ws/main.sl", source);
    host.set_project(Project {
        packages: vec![Package {
            name: "main".to_owned(),
            edition: Edition::CURRENT,
            files: vec![PackageFile {
                file,
                primary: true,
            }],
            exposed: vec![Vec::new()],
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
            stdlib: false,
        }],
        primary: 0,
    })
    .expect("the project is valid");
    (host, file)
}

fn split(source: &str) -> (String, u32) {
    let offset = source.find("<|>").expect("the fixture has a caret marker");
    let mut text = String::with_capacity(source.len() - 3);
    text.push_str(&source[..offset]);
    text.push_str(&source[offset + 3..]);
    (text, offset as u32)
}

fn offset(text: &str, needle: &str) -> u32 {
    u32::try_from(text.find(needle).expect("the needle is present")).expect("the text fits")
}

fn analysis_with(source: &str) -> (Analysis, FileId, u32) {
    let (text, offset) = split(source);
    let (host, file) = host(&text);
    (host.snapshot(), file, offset)
}

fn completion(source: &str) -> CompletionResult {
    let (analysis, file, offset) = analysis_with(source);
    analysis
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text")
}

fn completion_labels(source: &str) -> Vec<String> {
    completion(source)
        .items
        .iter()
        .map(|item| item.label.clone())
        .collect()
}

fn hover(analysis: &Analysis, file: FileId, offset: u32) -> Option<Hover> {
    analysis
        .hover(file, offset, &CancellationToken::new())
        .expect("analysis succeeds")
}

fn hover_needle(analysis: &Analysis, file: FileId, text: &str, needle: &str, nth: usize) -> Hover {
    let offset = nth_offset(text, needle, nth);
    hover(analysis, file, offset).unwrap_or_else(|| panic!("hover at `{needle}` #{nth}"))
}

fn nth_offset(text: &str, needle: &str, nth: usize) -> u32 {
    let mut start = 0usize;
    let mut found = None;
    for _ in 0..=nth {
        let position = text[start..]
            .find(needle)
            .unwrap_or_else(|| panic!("needle `{needle}` #{nth} is present"));
        found = Some(start + position);
        start += position + needle.len();
    }
    u32::try_from(found.expect("the loop ran at least once")).expect("the text fits")
}

fn has_fact(hover: &Hover, predicate: impl Fn(&HoverFact) -> bool) -> bool {
    hover.facts.iter().any(predicate)
}

fn hints(source: &str) -> Vec<InlayHint> {
    let (host, file) = host(source);
    host.snapshot()
        .inlay_hints(file, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the file has text")
        .hints
}

fn type_hints(source: &str) -> Vec<String> {
    hints(source)
        .into_iter()
        .filter(|hint| hint.category == InlayHintCategory::Type)
        .map(|hint| hint.label)
        .collect()
}

fn tokens(source: &str) -> Vec<seal_ide::SemanticToken> {
    let (text, _) = if source.contains("<|>") {
        split(source)
    } else {
        (source.to_owned(), 0)
    };
    let (host, file) = host(&text);
    host.snapshot()
        .semantic_tokens(file, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the file has text")
}

fn token_at(
    text: &str,
    tokens: &[seal_ide::SemanticToken],
    needle: &str,
    nth: usize,
) -> seal_ide::SemanticToken {
    let start = nth_offset(text, needle, nth);
    tokens
        .iter()
        .copied()
        .find(|token| token.range.start == start)
        .unwrap_or_else(|| panic!("no token starts at `{needle}` #{nth}: {tokens:?}"))
}

fn diagnostics(source: &str) -> Vec<seal_ide::Diagnostic> {
    let (host, file) = host(source);
    host.snapshot()
        .file_diagnostics(file, &CancellationToken::new())
        .expect("analysis succeeds")
}

fn has_code(diagnostics: &[seal_ide::Diagnostic], code: &str) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code.as_deref() == Some(code))
}

#[test]
fn destructured_let_bindings_are_visible_only_after_the_initializer() {
    let after = completion_labels("func main() {\n  let (left, right) = (1, true);\n  <|>\n}\n");
    assert!(after.contains(&"left".to_owned()), "{after:?}");
    assert!(after.contains(&"right".to_owned()), "{after:?}");

    let initializer = completion_labels("func main() {\n  let (left, right) = <|>\n}\n");
    assert!(!initializer.contains(&"left".to_owned()), "{initializer:?}");
    assert!(
        !initializer.contains(&"right".to_owned()),
        "{initializer:?}"
    );
}

#[test]
fn let_else_bindings_are_not_visible_inside_the_else_block() {
    let inside = completion_labels(
        "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let Maybe::Some(value) = maybe else {\n    <|>\n    return;\n  };\n}\n",
    );
    assert!(!inside.contains(&"value".to_owned()), "{inside:?}");

    let after = completion_labels(
        "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let Maybe::Some(value) = maybe else {\n    return;\n  };\n  <|>\n}\n",
    );
    assert!(after.contains(&"value".to_owned()), "{after:?}");
}

#[test]
fn parameter_and_closure_pattern_bindings_are_visible_in_their_bodies() {
    let parameters = completion_labels(
        "struct Point { x: i32, y: i32 }\nfunc use(Point { x, y }: Point) {\n  <|>\n}\n",
    );
    assert!(parameters.contains(&"x".to_owned()), "{parameters:?}");
    assert!(parameters.contains(&"y".to_owned()), "{parameters:?}");

    let closure = completion_labels(
        "func main() {\n  let base = 1;\n  let f = |(left, right): (i32, bool)| {\n    <|>\n    base\n  };\n}\n",
    );
    assert!(closure.contains(&"left".to_owned()), "{closure:?}");
    assert!(closure.contains(&"right".to_owned()), "{closure:?}");
}

#[test]
fn destructured_bindings_shadow_outer_names() {
    let source = "func main() {\n  let value: bool = true;\n  let (value, other) = (1, 'a');\n  value;\n  other;\n}\n";
    let (host, file) = host(source);
    let analysis = host.snapshot();
    let value = hover_needle(&analysis, file, source, "value", 2);
    assert!(has_fact(
        &value,
        |fact| matches!(fact, HoverFact::Type(ty) if ty == "i32")
    ));
    let target = analysis
        .definition(
            file,
            nth_offset(source, "value", 2),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the inner binding resolves");
    assert_eq!(target.selection_range.start, nth_offset(source, "value", 1));
}

#[test]
fn pattern_positions_offer_binding_forms_and_let_else_variants() {
    let plain = completion_labels("func main() {\n  let <|> = true;\n}\n");
    for label in ["_", "ref", "mut", "ref mut", "true", "false"] {
        assert!(plain.contains(&label.to_owned()), "{label}: {plain:?}");
    }

    let variants = completion_labels(
        "enum Shape { Circle, Empty }\nfunc main(shape: Shape) {\n  let <|> = shape else {\n    return;\n  };\n}\n",
    );
    assert!(variants.contains(&"Circle".to_owned()), "{variants:?}");
    assert!(variants.contains(&"Empty".to_owned()), "{variants:?}");

    let parameter = completion_labels("func plain(<|>) {}\n");
    for label in ["_", "ref", "mut"] {
        assert!(
            parameter.contains(&label.to_owned()),
            "{label}: {parameter:?}"
        );
    }

    let closure = completion_labels("func main() {\n  let f = | <|>| 1;\n}\n");
    assert!(closure.contains(&"_".to_owned()), "{closure:?}");
    assert!(closure.contains(&"ref".to_owned()), "{closure:?}");

    let parameter_fields =
        completion_labels("struct Point { x: i32, y: i32 }\nfunc use(Point { <|> }: Point) {}\n");
    assert!(
        parameter_fields.contains(&"x".to_owned()),
        "{parameter_fields:?}"
    );
    assert!(
        parameter_fields.contains(&"y".to_owned()),
        "{parameter_fields:?}"
    );

    let let_fields = completion_labels(
        "struct Point { x: i32, y: i32 }\nfunc main(point: Point) {\n  let Point { <|> }: Point = point;\n}\n",
    );
    assert!(let_fields.contains(&"x".to_owned()), "{let_fields:?}");
    assert!(let_fields.contains(&"y".to_owned()), "{let_fields:?}");

    let closure_fields = completion_labels(
        "struct Point { x: i32, y: i32 }\nfunc main() {\n  let f = |Point { <|> }: Point| 1;\n}\n",
    );
    assert!(
        closure_fields.contains(&"x".to_owned()),
        "{closure_fields:?}"
    );
    assert!(
        closure_fields.contains(&"y".to_owned()),
        "{closure_fields:?}"
    );
}

#[test]
fn destructured_let_hover_shows_type_mutability_and_binding_mode() {
    let source = "func main() {\n  let (mut left, right) = (1, true);\n  left;\n  right;\n}\n";
    let (host, file) = host(source);
    let analysis = host.snapshot();

    let left = hover_needle(&analysis, file, source, "left", 1);
    assert_eq!(left.kind, HoverKind::Local);
    assert!(has_fact(
        &left,
        |fact| matches!(fact, HoverFact::Type(ty) if ty == "i32")
    ));
    assert!(has_fact(&left, |fact| matches!(
        fact,
        HoverFact::Mutability(seal_ide::Mutability::Mutable)
    )));
    assert!(has_fact(&left, |fact| matches!(
        fact,
        HoverFact::BindingMode(mode) if mode.label() == "by value"
    )));

    let right = hover_needle(&analysis, file, source, "right", 1);
    assert_eq!(right.kind, HoverKind::Local);
    assert!(has_fact(
        &right,
        |fact| matches!(fact, HoverFact::Type(ty) if ty == "bool")
    ));
    assert!(has_fact(&right, |fact| matches!(
        fact,
        HoverFact::Mutability(seal_ide::Mutability::Immutable)
    )));
}

#[test]
fn reference_pattern_bindings_show_their_binding_mode_and_let_else_hover_works() {
    let source = "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let Maybe::Some(ref value) = maybe else {\n    return;\n  };\n  value;\n}\n";
    let (host, file) = host(source);
    let analysis = host.snapshot();

    let value = hover_needle(&analysis, file, source, "value", 1);
    assert!(has_fact(&value, |fact| matches!(
        fact,
        HoverFact::BindingMode(mode) if mode.label() == "by shared borrow"
    )));
    assert!(
        has_fact(
            &value,
            |fact| matches!(fact, HoverFact::Type(ty) if ty == "*i32")
        ),
        "{value:?}"
    );
}

#[test]
fn parameter_and_closure_pattern_bindings_hover_without_synthetic_names() {
    let source = "struct Point { x: i32, y: i32 }\nfunc use(Point { x, y }: Point) -> i32 {\n  x\n}\nfunc main() {\n  let f = |(left, right): (i32, bool)| left;\n  let g = |(left, right)| left;\n  f((1, true));\n}\n";
    let (host, file) = host(source);
    let analysis = host.snapshot();

    let x = hover_needle(&analysis, file, source, "x", 1);
    assert_eq!(x.kind, HoverKind::Local);
    assert!(has_fact(
        &x,
        |fact| matches!(fact, HoverFact::Type(ty) if ty == "i32")
    ));

    let left = hover_needle(&analysis, file, source, "left", 1);
    assert_eq!(left.kind, HoverKind::Local);
    assert!(has_fact(
        &left,
        |fact| matches!(fact, HoverFact::Type(ty) if ty == "i32")
    ));

    for position in 0..source.len() as u32 {
        if let Some(found) = hover(&analysis, file, position) {
            assert_ne!(found.headline, "_", "hidden synthetic name at {position}");
            assert!(
                !found.facts.iter().any(|fact| matches!(
                    fact,
                    HoverFact::Scope(scope) if scope.contains('_')
                )),
                "hidden synthetic scope at {position}: {found:?}"
            );
        }
    }
}

#[test]
fn go_to_definition_targets_the_matching_destructured_binding() {
    let source = "func main() {\n  let outer = 1;\n  {\n    let (outer, inner) = (2, 3);\n    outer + inner;\n  }\n  outer;\n}\n";
    let (host, file) = host(source);
    let analysis = host.snapshot();

    let inner_use = nth_offset(source, "inner", 1);
    let inner_target = analysis
        .definition(file, inner_use, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the binding resolves");
    assert_eq!(inner_target.name, "inner");
    assert_eq!(
        inner_target.selection_range.start,
        nth_offset(source, "inner", 0)
    );

    let outer_use = nth_offset(source, "outer", 3);
    let outer_target = analysis
        .definition(file, outer_use, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the outer binding resolves");
    assert_eq!(outer_target.name, "outer");
    assert_eq!(
        outer_target.selection_range.start,
        nth_offset(source, "outer", 0)
    );
}

#[test]
fn initializer_and_else_uses_resolve_the_outer_binding() {
    let source = "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let value = 1;\n  let Maybe::Some(value) = maybe else {\n    value;\n    return;\n  };\n  value;\n}\n";
    let (host, file) = host(source);
    let analysis = host.snapshot();

    let else_use = nth_offset(source, "value", 2);
    let else_target = analysis
        .definition(file, else_use, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the outer binding resolves in the else block");
    assert_eq!(
        else_target.selection_range.start,
        nth_offset(source, "value", 0)
    );

    let pattern_decl = nth_offset(source, "value", 1);
    let after = nth_offset(source, "value", 3);
    let after_target = analysis
        .definition(file, after, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the pattern binding resolves after the statement");
    assert_eq!(after_target.selection_range.start, pattern_decl);
}

#[test]
fn semantic_tokens_classify_destructured_bindings_and_parameters() {
    let source = "func main((mut left, right): (i32, bool)) {\n  left = right;\n}\n";
    let source_tokens = tokens(source);

    let left = token_at(source, &source_tokens, "left", 0);
    assert_eq!(left.kind, SemanticTokenKind::Variable);
    assert!(left.modifiers.contains(TokenModifiers::DEFINITION));
    assert!(!left.modifiers.contains(TokenModifiers::READONLY));

    let right = token_at(source, &source_tokens, "right", 0);
    assert_eq!(right.kind, SemanticTokenKind::Variable);
    assert!(right.modifiers.contains(TokenModifiers::DEFINITION));
    assert!(right.modifiers.contains(TokenModifiers::READONLY));

    let simple = "func plain(value: i32) {\n  value;\n}\n";
    let simple_tokens = tokens(simple);
    let value = token_at(simple, &simple_tokens, "value", 0);
    assert_eq!(value.kind, SemanticTokenKind::Parameter);
}

#[test]
fn semantic_tokens_cover_closures_and_let_else_scopes() {
    let source = "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let f = |(left, right): (i32, bool)| left;\n  let Maybe::Some(value) = maybe else {\n    let inner = 1;\n    return;\n  };\n  value;\n}\n";
    let tokens = tokens(source);

    let left = token_at(source, &tokens, "left", 0);
    assert_eq!(left.kind, SemanticTokenKind::Variable);
    assert!(left.modifiers.contains(TokenModifiers::DEFINITION));

    let inner_decl = token_at(source, &tokens, "inner", 0);
    assert_eq!(inner_decl.kind, SemanticTokenKind::Variable);
    assert!(inner_decl.modifiers.contains(TokenModifiers::DEFINITION));

    let value = token_at(source, &tokens, "value", 0);
    assert!(value.modifiers.contains(TokenModifiers::DEFINITION));
}

#[test]
fn signature_help_renders_written_parameter_patterns() {
    let source = "struct Point { x: i32, y: i32 }\nfunc consume((a, b): (i32, i32), Point { x, y }: Point) {}\nfunc main() {\n  consume(<|>);\n}\n";
    let (analysis, file, offset) = analysis_with(source);
    let help = analysis
        .signature_help(file, offset, None, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the call has a signature");
    assert_eq!(help.signatures.len(), 1, "{help:?}");
    let signature = &help.signatures[0];
    assert!(
        signature.label.contains("(a, b): (i32, i32)"),
        "{signature:?}"
    );
    assert!(
        signature.label.contains("Point { x, y }: Point"),
        "{signature:?}"
    );
    assert!(!signature.label.contains("_: "), "{signature:?}");
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn signature_help_keeps_simple_parameters_and_active_index() {
    let source = "func simple(value: i32, flag: bool) {}\nfunc main() {\n  simple(1, <|>);\n}\n";
    let (analysis, file, offset) = analysis_with(source);
    let help = analysis
        .signature_help(file, offset, None, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the call has a signature");
    assert_eq!(
        help.signatures[0].label,
        "func simple(value: i32, flag: bool)"
    );
    assert_eq!(help.active_parameter, Some(1));
}

#[test]
fn inlay_hints_show_per_binding_let_types_and_respect_annotations() {
    let inferred = type_hints("func main() {\n  let (left, right) = (1, true);\n}\n");
    assert!(inferred.contains(&": i32".to_owned()), "{inferred:?}");
    assert!(inferred.contains(&": bool".to_owned()), "{inferred:?}");

    let annotated = type_hints("func main() {\n  let (left, right): (i32, bool) = (1, true);\n}\n");
    assert!(
        annotated.is_empty(),
        "an annotated pattern repeats no type: {annotated:?}"
    );
}

#[test]
fn inlay_hints_show_one_closure_parameter_pattern_type_after_the_pattern() {
    let source = "func apply(f: func((i32, bool)) -> i32) -> i32 { f((1, true)) }\nfunc main() -> i32 {\n  apply(|(left, right)| left);\n}\n";
    let hints = hints(source);
    let type_hints = hints
        .iter()
        .filter(|hint| hint.category == InlayHintCategory::Type)
        .collect::<Vec<_>>();
    assert_eq!(type_hints.len(), 1, "{type_hints:?}");
    assert_eq!(type_hints[0].label, ": (i32, bool)");
    let pattern_end = source.find("|(left, right)").expect("grace") + "|(left, right)".len();
    assert_eq!(type_hints[0].offset as usize, pattern_end);
}

#[test]
fn annotated_parameter_patterns_show_no_redundant_type_hints() {
    let source = "struct Point { x: i32, y: i32 }\nfunc use((left, right): (i32, bool), Point { x, y }: Point) {}\n";
    let type_hints = type_hints(source);
    assert!(type_hints.is_empty(), "{type_hints:?}");
}

#[test]
fn structural_parameter_patterns_emit_no_call_site_parameter_name_hints() {
    let source =
        "func mix((left, right): (i32, i32), total: i32) {}\nfunc main() {\n  mix((1, 2), 3);\n}\n";
    let parameter_hints = hints(source)
        .into_iter()
        .filter(|hint| hint.category == InlayHintCategory::Parameter)
        .map(|hint| hint.label)
        .collect::<Vec<_>>();
    assert_eq!(parameter_hints, vec!["total:".to_owned()]);
}

#[test]
fn destructuring_diagnostics_report_refutable_patterns_and_missing_else() {
    let refutable = diagnostics(
        "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let Maybe::Some(value) = maybe;\n}\n",
    );
    assert!(has_code(&refutable, "E3161"), "{refutable:?}");

    let parameter =
        diagnostics("enum Maybe { Some(i32), None }\nfunc use(Maybe::Some(value): Maybe) {}\n");
    assert!(has_code(&parameter, "E3162"), "{parameter:?}");

    let closure = diagnostics(
        "enum Maybe { Some(i32), None }\nfunc apply(f: func(Maybe) -> i32) -> i32 { f(Maybe::None) }\nfunc main() -> i32 {\n  apply(|Maybe::Some(value)| value)\n}\n",
    );
    assert!(has_code(&closure, "E3163"), "{closure:?}");
}

#[test]
fn destructuring_diagnostics_report_non_diverging_else_and_initializerless_patterns() {
    let non_diverging = diagnostics(
        "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let Maybe::Some(value) = maybe else {};\n}\n",
    );
    assert!(has_code(&non_diverging, "E3164"), "{non_diverging:?}");

    let initializerless = diagnostics("func main() {\n  let (left, right): (i32, bool);\n}\n");
    assert!(has_code(&initializerless, "E3165"), "{initializerless:?}");

    let bodyless = diagnostics("trait T {\n  func take((left, right): (i32, bool));\n}\n");
    assert!(has_code(&bodyless, "E1021"), "{bodyless:?}");
}

#[test]
fn folding_selection_and_symbols_survive_let_else_blocks_and_patterns() {
    let source = "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let Maybe::Some(value) = maybe else {\n    let inner = 1;\n    return;\n  };\n  value\n}\n";
    let (host, file) = host(source);
    let analysis = host.snapshot();

    let folds = analysis
        .folding_ranges(file, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the file has text");
    let else_start = offset(source, "else {");
    assert!(
        folds
            .iter()
            .any(|fold| fold.kind == FoldingKind::Region && fold.range.start <= else_start),
        "{folds:?}"
    );

    let selection = analysis
        .selection_ranges(file, offset(source, "value"), &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the file has text");
    assert!(!selection.is_empty());

    let symbols = analysis
        .document_symbols(file, &CancellationToken::new())
        .expect("analysis succeeds");
    assert!(
        symbols.iter().any(|symbol| symbol.name == "main"),
        "{symbols:?}"
    );
}

#[test]
fn no_feature_panics_on_incomplete_destructuring_syntax() {
    for source in [
        "func main() {\n  let (\n}\n",
        "func main() {\n  let x else\n}\n",
        "func main() {\n  func f((a: \n}\n",
        "func main() {\n  let f = |(a, b|;\n}\n",
    ] {
        let (host, file) = host(source);
        let analysis = host.snapshot();
        let _ = analysis
            .semantic_tokens(file, &CancellationToken::new())
            .expect("semantic tokens do not fail");
        let _ = analysis
            .folding_ranges(file, &CancellationToken::new())
            .expect("folding does not fail");
        let _ = analysis
            .file_diagnostics(file, &CancellationToken::new())
            .expect("diagnostics do not fail");
        for position in 0..source.len() as u32 {
            let _ = analysis
                .hover(file, position, &CancellationToken::new())
                .expect("hover does not fail");
        }
    }
}

#[test]
fn keyword_and_keyword_snippets_still_work_in_receiver_parameters() {
    let labels = completion_labels("struct Point {}\nimpl Point {\n  func shift(<|>) {}\n}\n");
    assert!(labels.contains(&"self".to_owned()), "{labels:?}");
    assert!(labels.contains(&"name".to_owned()), "{labels:?}");
    let _ = CompletionKind::Keyword;
}
