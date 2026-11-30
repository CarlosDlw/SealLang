//! Behavior tests for the editor-neutral completion model.
//!
//! Every fixture marks the caret with `<|>`; the helper removes the marker and
//! asks for completion at the byte offset it occupied.

use std::sync::Arc;

use seal_ide::{
    AnalysisHost, CancellationToken, CompletionItem, CompletionKind, CompletionOptions,
    CompletionOrigin, CompletionResult, Dependency, Edition, Package, PackageFile, Prelude,
    Project,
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

fn package(name: &str, files: &[FileId]) -> Package {
    Package {
        name: name.to_owned(),
        edition: Edition::CURRENT,
        files: files
            .iter()
            .enumerate()
            .map(|(index, file)| PackageFile {
                file: *file,
                primary: index == 0,
            })
            .collect(),
        exposed: vec![Vec::new()],
        dependencies: Vec::new(),
        cfg: Default::default(),
        prelude: None,
        stdlib: false,
    }
}

fn host(source: &str) -> (AnalysisHost, FileId) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, "/ws/main.sl", source);
    host.set_project(Project {
        packages: vec![package("main", &[file])],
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

fn at(source: &str) -> CompletionResult {
    at_with(source, CompletionOptions::default())
}

fn at_with(source: &str, options: CompletionOptions) -> CompletionResult {
    let (text, offset) = split(source);
    let (host, file) = host(&text);
    host.snapshot()
        .completion(file, offset, options, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the fixture has text")
}

fn labels(result: &CompletionResult) -> Vec<&str> {
    result
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect()
}

fn find<'a>(result: &'a CompletionResult, label: &str) -> &'a CompletionItem {
    result
        .items
        .iter()
        .find(|item| item.label == label)
        .unwrap_or_else(|| panic!("{label} is present: {:?}", labels(result)))
}

fn index_of(result: &CompletionResult, label: &str) -> usize {
    result
        .items
        .iter()
        .position(|item| item.label == label)
        .unwrap_or_else(|| panic!("{label} is present: {:?}", labels(result)))
}

#[test]
fn an_expression_offers_locals_parameters_names_builtins_and_keywords() {
    let result = at(r#"func helper() {}
func main(param: i32) {
  let local = 1;
  <|>
}
"#);
    let local = find(&result, "local");
    assert_eq!(local.kind, CompletionKind::Variable);
    assert_eq!(local.origin, CompletionOrigin::CurrentFile);
    assert_eq!(local.filter_text, "local");
    assert_eq!(
        local.replace.start, local.replace.end,
        "an empty prefix replaces nothing"
    );
    let parameter = find(&result, "param");
    assert_eq!(parameter.kind, CompletionKind::Variable);
    assert!(
        parameter
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("i32")),
        "the parameter type is shown: {parameter:?}"
    );
    assert_eq!(find(&result, "helper").kind, CompletionKind::Function);
    assert_eq!(find(&result, "len").kind, CompletionKind::Builtin);
    assert_eq!(find(&result, "if").kind, CompletionKind::Keyword);

    assert!(
        index_of(&result, "local") < index_of(&result, "helper"),
        "locals rank before module names"
    );
    assert!(
        index_of(&result, "helper") < index_of(&result, "if"),
        "names rank before keywords"
    );
    assert!(!result.is_incomplete);
}

#[test]
fn a_prefix_filters_and_replaces_only_the_identifier() {
    let result = at(r#"func helper() {}
func main() {
  let held = 1;
  hel<|>
}
"#);
    let text = "func helper() {}\nfunc main() {\n  let held = 1;\n  hel";
    let start = text.rfind("hel").expect("the prefix exists") as u32;
    assert_eq!(find(&result, "helper").replace.start, start);
    assert_eq!(find(&result, "helper").replace.end, start + 3);
    assert!(labels(&result).contains(&"helper"));
    assert!(!labels(&result).contains(&"length"));
    assert!(!result.is_incomplete);
}

#[test]
fn a_type_position_offers_types_and_primitives_but_not_values() {
    let result = at(r#"struct Item {}
trait Marker {}
func main() {
  let local = 1;
  let value: <|>
}
"#);
    assert_eq!(find(&result, "Item").kind, CompletionKind::Struct);
    assert_eq!(find(&result, "Marker").kind, CompletionKind::Trait);
    assert_eq!(find(&result, "i32").kind, CompletionKind::Struct);
    assert!(
        find(&result, "i32")
            .detail
            .as_deref()
            .is_some_and(|detail| detail == "primitive type")
    );
    assert!(!labels(&result).contains(&"local"));
    assert!(!labels(&result).contains(&"main"));
    assert!(!labels(&result).contains(&"len"));
    assert!(!labels(&result).contains(&"if"));
}

#[test]
fn generic_parameters_and_self_are_available_inside_their_items() {
    let source = r#"struct Pair<T> { first: T }
impl<U> Pair<U> {
  func convert<V>(self: *Pair<U>, value: V) {
    let local = value;
    <|>
  }
}
"#;
    let result = at(source);
    for label in ["U", "V", "Self", "local", "value"] {
        assert!(
            labels(&result).contains(&label),
            "{label} is offered in the method body: {:?}",
            labels(&result)
        );
    }
    assert_eq!(find(&result, "Self").kind, CompletionKind::TypeParameter);
}

#[test]
fn a_local_shadows_a_builtin_with_the_same_name() {
    let result = at(r#"func main() {
  let len = 1;
  <|>
}
"#);
    let occurrences = result
        .items
        .iter()
        .filter(|item| item.label == "len")
        .collect::<Vec<_>>();
    assert_eq!(
        occurrences.len(),
        1,
        "the builtin is suppressed: {occurrences:?}"
    );
    assert_eq!(occurrences[0].kind, CompletionKind::Variable);
    assert_eq!(find(&result, "drop").kind, CompletionKind::Builtin);
}

#[test]
fn snippets_are_offered_only_when_enabled_and_are_marked_as_snippets() {
    let source = r#"func main() {
  <|>
}
"#;
    let enabled = at(source);
    let snippet = enabled
        .items
        .iter()
        .find(|item| item.kind == CompletionKind::Snippet && item.label == "match")
        .expect("the match snippet is offered");
    assert_eq!(
        snippet.insert.text(),
        "match ${1:value} {\n\t${2:_} => $0,\n}"
    );
    let disabled = at_with(
        source,
        CompletionOptions {
            snippets: false,
            ..CompletionOptions::default()
        },
    );
    assert!(
        disabled
            .items
            .iter()
            .all(|item| item.kind != CompletionKind::Snippet),
        "no snippet is offered when disabled"
    );
    let builtin = disabled
        .items
        .iter()
        .find(|item| item.label == "len" && item.kind == CompletionKind::Builtin)
        .expect("the builtin is offered");
    assert_eq!(builtin.insert.text(), "len");
}

#[test]
fn an_item_prefix_offers_item_declarations() {
    let result = at(r#"func helper() {}
<|>
"#);
    assert_eq!(find(&result, "func").kind, CompletionKind::Keyword);
    assert_eq!(find(&result, "struct").kind, CompletionKind::Keyword);
    assert_eq!(find(&result, "public").kind, CompletionKind::Keyword);
    assert_eq!(find(&result, "func main").kind, CompletionKind::Snippet);
    assert!(!labels(&result).contains(&"if"));
    assert!(!labels(&result).contains(&"len"));
}

#[test]
fn a_parameter_list_offers_parameter_snippets() {
    let result = at(r#"func main(<|>) {}
"#);
    assert_eq!(find(&result, "self").kind, CompletionKind::Keyword);
    assert_eq!(find(&result, "name").kind, CompletionKind::Snippet);
    assert!(!labels(&result).contains(&"len"));
}

#[test]
fn a_struct_body_offers_field_snippets() {
    let result = at(r#"struct Item {
  <|>
}
"#);
    assert_eq!(find(&result, "field").kind, CompletionKind::Snippet);
    assert!(!labels(&result).contains(&"func"));
}

#[test]
fn comments_strings_numbers_and_member_access_are_suppressed() {
    for source in [
        "func main() {\n  // <|>\n}\n",
        "func main() {\n  let value = \"<|>\";\n}\n",
        "func main() {\n  let value = 1<|>;\n}\n",
        "func main() {\n  value.<|>\n}\n",
    ] {
        let result = at(source);
        assert!(
            result.items.is_empty(),
            "the position is suppressed: {source:?} -> {:?}",
            labels(&result)
        );
        assert!(!result.is_incomplete);
    }
}

#[test]
fn imports_and_their_modules_are_offered() {
    let (text, offset) = split(
        r#"module app;
use dep::Point;
func main() {
  <|>
}
"#,
    );
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let dependency = open(
        &mut host,
        "/ws/dep.sl",
        "public struct Point {\n  public x: i32,\n}\n",
    );
    let main = open(&mut host, "/ws/main.sl", &text);
    let dep = package("dep", &[dependency]);
    let mut app = package("app", &[main]);
    app.dependencies = vec![Dependency {
        alias: "dep".to_owned(),
        package: 0,
    }];
    host.set_project(Project {
        packages: vec![dep, app],
        primary: 1,
    })
    .expect("the project is valid");
    let result = host
        .snapshot()
        .completion(
            main,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the file has text");
    assert_eq!(find(&result, "Point").kind, CompletionKind::Struct);
    assert_eq!(find(&result, "Point").origin, CompletionOrigin::Dependency);
}

#[test]
fn a_broken_file_still_offers_the_recovered_expression_scope() {
    let result = at(r#"func helper() {}
func main() {
  let local = ;
  <|>
}
"#);
    assert!(labels(&result).contains(&"local"));
    assert!(labels(&result).contains(&"helper"));
}

#[test]
fn the_item_cap_marks_the_result_incomplete() {
    let result = at_with(
        r#"func main() {
  <|>
}
"#,
        CompletionOptions {
            max_items: 5,
            ..CompletionOptions::default()
        },
    );
    assert_eq!(result.items.len(), 5);
    assert!(result.is_incomplete);
}

#[test]
fn a_let_initializer_does_not_see_its_own_binding() {
    let result = at(r#"func main() {
  let value = <|>
}
"#);
    assert!(!labels(&result).contains(&"value"));
    assert!(labels(&result).contains(&"len"));
}

#[test]
fn arguments_and_return_positions_use_the_expected_namespace() {
    let argument = at(r#"func helper(value: i32) {}
func main() {
  let local = 1;
  helper(<|>)
}
"#);
    assert!(labels(&argument).contains(&"local"));
    assert!(labels(&argument).contains(&"len"));

    let returned = at(r#"struct Item {}
func main() -> <|> { }
"#);
    assert_eq!(find(&returned, "Item").kind, CompletionKind::Struct);
    assert!(labels(&returned).contains(&"i32"));
    assert!(!labels(&returned).contains(&"len"));
}

#[test]
fn a_parameter_type_offers_types_and_primitives() {
    let result = at(r#"func helper(value: <|>) {}
"#);
    assert!(labels(&result).contains(&"i32"));
    assert!(!labels(&result).contains(&"len"));
    assert!(!labels(&result).contains(&"if"));
}

#[test]
fn a_capture_is_visible_only_inside_its_closure() {
    let inside = at(r#"func main() {
  let base = 1;
  let closure = |value: i32| {
    <|>
  };
}
"#);
    assert!(labels(&inside).contains(&"base"));
    assert!(labels(&inside).contains(&"value"));
    assert!(
        !labels(&inside).contains(&"closure"),
        "a binding is not visible in its own initializer"
    );

    let outside = at(r#"func main() {
  {
    let inner = 1;
  }
  <|>
}
"#);
    assert!(!labels(&outside).contains(&"inner"));
}

#[test]
fn a_mid_identifier_caret_replaces_the_whole_identifier() {
    let result = at(r#"func helper() {}
func main() {
  h<|>elper
}
"#);
    let item = find(&result, "helper");
    assert_eq!(item.insert.text(), "helper");
    assert_eq!(item.replace.end - item.replace.start, 6);
    assert_eq!(item.filter_text, "helper");
}

#[test]
fn prelude_names_are_offered() {
    let (text, offset) = split(
        r#"func main() {
  <|>
}
"#,
    );
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let prelude = open(
        &mut host,
        "/ws/prelude.sl",
        "public func from_prelude() {}\n",
    );
    let main = open(&mut host, "/ws/main.sl", &text);
    let prelude_package = package("prelude", &[prelude]);
    let mut app = package("app", &[main]);
    app.prelude = Some(Prelude {
        package: 0,
        module: Vec::new(),
    });
    host.set_project(Project {
        packages: vec![prelude_package, app],
        primary: 1,
    })
    .expect("the project is valid");
    let result = host
        .snapshot()
        .completion(
            main,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the file has text");
    assert_eq!(find(&result, "from_prelude").kind, CompletionKind::Function);
    assert_eq!(
        find(&result, "from_prelude").origin,
        CompletionOrigin::Dependency
    );
}

#[test]
fn a_prefix_not_operator_is_not_a_macro_name() {
    let result = at(r#"func main() {
  let value = !<|>
}
"#);
    assert!(labels(&result).contains(&"len"));
    assert!(labels(&result).contains(&"true"));
}

#[test]
fn unsupported_contexts_answer_an_empty_complete_list() {
    for source in [
        "func main() {\n  let value = Point::<|>\n}\n",
        "func main() {\n  value.<|>\n}\n",
        "use app::<|>;\n",
        "@<|>\nfunc main() {}\n",
        "func main() {\n  let <|>\n}\n",
        "func main() {\n  let value = Point { <|> };\n}\n",
        "func main() {\n  run!<|>\n}\n",
    ] {
        let result = at(source);
        assert!(
            result.items.is_empty(),
            "the context is deferred to a later phase: {source:?} -> {:?}",
            labels(&result)
        );
        assert!(!result.is_incomplete);
    }
}

#[test]
fn a_file_outside_the_project_still_gets_syntactic_names() {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let source = "func main() {\n  let local = 1;\n  <|>\n}\n";
    let (text, offset) = split(source);
    let file = open(&mut host, "/ws/loose.sl", &text);
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the file has text");
    assert!(labels(&result).contains(&"local"));
    assert!(labels(&result).contains(&"len"));
    assert!(labels(&result).contains(&"if"));
    assert!(!result.is_incomplete);
}

#[test]
fn an_empty_file_offers_the_item_prefix() {
    let result = at("<|>");
    assert_eq!(find(&result, "func").kind, CompletionKind::Keyword);
    assert_eq!(find(&result, "func main").kind, CompletionKind::Snippet);
    assert!(!result.is_incomplete);
}
