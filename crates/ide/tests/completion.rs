//! Behavior tests for the editor-neutral completion model.
//!
//! Every fixture marks the caret with `<|>`; the helper removes the marker and
//! asks for completion at the byte offset it occupied.

use std::sync::Arc;

use seal_attributes::Capability;
use seal_ide::{
    AnalysisHost, CancellationToken, CompletionItem, CompletionKind, CompletionOptions,
    CompletionOrigin, CompletionResult, Dependency, Edition, Package, PackageFile, Prelude,
    Project,
};
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

#[test]
fn a_region_list_offers_the_names_in_scope() {
    let result = at("func f<'a, 'b, T>(value: *'<|>) -> i32 {\n  0\n}");
    let labels = labels(&result);
    assert!(
        labels.contains(&"'a"),
        "the item's region is offered: {labels:?}"
    );
    assert!(labels.contains(&"'b"));
    assert!(labels.contains(&"'static"));
    assert!(labels.contains(&"'_"));
}

#[test]
fn a_value_position_offers_no_region() {
    let result = at("func f<'a>(value: i32) -> i32 {\n  <|>\n}");
    let labels = labels(&result);
    assert!(
        !labels.contains(&"'a"),
        "a value takes no region: {labels:?}"
    );
    assert!(!labels.contains(&"'static"));
}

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

fn find_kind<'a>(
    result: &'a CompletionResult,
    label: &str,
    kind: CompletionKind,
) -> &'a CompletionItem {
    result
        .items
        .iter()
        .find(|item| item.label == label && item.kind == kind)
        .unwrap_or_else(|| panic!("{label} ({kind:?}) is present: {:?}", labels(result)))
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
fn const_parameters_are_values_but_not_types() {
    let value = at(r#"struct Buffer<const N: usize> { data: [u8; N] }
func read<const N: usize>(buffer: Buffer<N>) -> usize {
  let local = N;
  <|>
}
"#);
    let parameter = find_kind(&value, "N", CompletionKind::Constant);
    assert_eq!(parameter.detail.as_deref(), Some("const parameter: usize"));
    assert!(labels(&value).contains(&"local"));

    let ty = at(
        "struct Buffer<const N: usize> { data: [u8; N] }\nfunc read<const N: usize>(buffer: <|>) -> usize { N }\n",
    );
    assert!(
        !labels(&ty).contains(&"N"),
        "a const parameter is not offered in type position: {:?}",
        labels(&ty)
    );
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
    let result = at(r#"struct Point {}
impl Point {
  func shift(<|>) {}
}
"#);
    assert_eq!(find(&result, "self").kind, CompletionKind::Keyword);
    assert_eq!(find(&result, "name").kind, CompletionKind::Snippet);
    assert!(
        result
            .items
            .iter()
            .any(|item| item.insert.text() == "*${1:self}"),
        "the shared receiver snippet is offered"
    );
    assert!(
        result
            .items
            .iter()
            .any(|item| item.insert.text() == "*mut ${1:self}"),
        "the exclusive receiver snippet is offered"
    );
    assert!(!labels(&result).contains(&"len"));

    let free = at(r#"func plain(<|>) {}
"#);
    assert!(!labels(&free).contains(&"self"));
    assert_eq!(find(&free, "name").kind, CompletionKind::Snippet);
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
    assert_eq!(item.insert.text(), "helper($0)");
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
fn a_struct_receiver_offers_its_fields_and_receiver_methods() {
    let result = at(r#"struct Point {
  x: i32,
  y: i32,
}
impl Point {
  func sum(self: *Point, delta: i32) -> i32 { (*self).x + delta }
  func origin() -> i32 { 0 }
}
func main(point: *Point) {
  point.<|>
}
"#);
    assert_eq!(find(&result, "x").kind, CompletionKind::Field);
    assert_eq!(find(&result, "y").kind, CompletionKind::Field);
    assert_eq!(find(&result, "sum").kind, CompletionKind::Method);
    assert!(
        !labels(&result).contains(&"origin"),
        "an associated function is not offered after `.`: {:?}",
        labels(&result)
    );
    assert!(!labels(&result).contains(&"main"));
    let field = find(&result, "x");
    assert_eq!(field.insert.text(), "x");
    assert_eq!(field.detail.as_deref(), Some("x: i32"));
    let method = find(&result, "sum");
    assert!(
        method
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("delta: i32")),
        "the method signature is shown: {method:?}"
    );
    assert!(
        index_of(&result, "x") < index_of(&result, "sum"),
        "fields rank before methods"
    );
}

#[test]
fn a_generic_receiver_substitutes_its_arguments_but_not_the_members_own_generics() {
    let result = at(r#"struct Pair<T, U> {
  first: T,
  second: U,
}
impl<T, U> Pair<T, U> {
  func combine<V>(self: *Pair<T, U>, extra: V) -> Pair<U, T> {
    Pair { first: (*self).first, second: (*self).second }
  }
}
func main(pair: Pair<i32, bool>) {
  pair.<|>
}
"#);
    assert_eq!(find(&result, "first").detail.as_deref(), Some("first: i32"));
    assert_eq!(
        find(&result, "second").detail.as_deref(),
        Some("second: bool")
    );
    let method = find(&result, "combine");
    let detail = method.detail.as_deref().expect("the method has a detail");
    assert!(detail.contains("extra: V"), "{detail}");
    assert!(detail.contains("Pair<bool, i32>"), "{detail}");
}

#[test]
fn tuple_receivers_offer_numeric_fields() {
    let result = at(r#"func main(value: (i32, bool)) {
  value.<|>
}
"#);
    assert_eq!(find(&result, "0").kind, CompletionKind::Field);
    assert_eq!(find(&result, "1").kind, CompletionKind::Field);
    assert_eq!(find(&result, "1").detail.as_deref(), Some("1: bool"));
}

#[test]
fn stdlib_impl_methods_on_a_primitive_appear_after_the_dot() {
    let (host, file, offset) = stdlib_str_host("func main(text: *str) {\n  text.<|>\n}\n");
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let method = find(&result, "is_blank");
    assert_eq!(method.kind, CompletionKind::Method);
    assert_eq!(method.origin, CompletionOrigin::Stdlib);
    assert!(
        method
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("is_blank")),
        "the method keeps its signature: {:?}",
        method.detail
    );
    assert!(
        !labels(&result).contains(&"hidden"),
        "a private impl method is not offered: {:?}",
        labels(&result)
    );
    assert_eq!(
        find(&result, "len").kind,
        CompletionKind::Method,
        "the intrinsic catalog still applies"
    );
}

#[test]
fn stdlib_trait_impl_associated_function_appears_after_the_colons() {
    let (host, file, offset) = stdlib_default_host("func main() {\n  i32::<|>\n}\n");
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let function = find(&result, "default");
    assert_eq!(function.kind, CompletionKind::Function);
    assert_eq!(function.origin, CompletionOrigin::Stdlib);
    assert_eq!(function.insert.text(), "default($0)");
    assert_eq!(function.filter_text, "default");
    assert!(
        function
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("default") && detail.contains("i32")),
        "the associated function keeps its signature: {:?}",
        function.detail
    );
    assert!(
        !labels(&result).contains(&"increment"),
        "a method with a receiver is not an associated function: {:?}",
        labels(&result)
    );
}

#[test]
fn a_trait_impl_method_appears_after_the_dot() {
    let result = at(r#"trait Copyable {
  func duplicate(self: *Self) -> Self;
}
struct Point {
  x: i32,
}
impl Copyable for Point {
  func duplicate(self: *Point) -> Point { *self }
}
func main(point: *Point) {
  point.<|>
}
"#);
    let method = find(&result, "duplicate");
    assert_eq!(method.kind, CompletionKind::Method);
}

#[test]
fn a_core_generic_trait_impl_method_appears_after_the_dot() {
    let (host, file, offset) = stdlib_core_host(
        "vec",
        "module vec;\n\npublic trait Clone {\n  func clone(self: *Self) -> Self;\n}\n\npublic struct Vec<T> {\n  length: usize,\n}\n\nimpl<T> Vec<T> {\n  public func len(self: *Vec<T>) -> usize { (*self).length }\n}\n\nimpl<T: Clone> Clone for Vec<T> {\n  public func clone(self: *Vec<T>) -> Vec<T> { Vec { length: (*self).length } }\n}\n",
        "module app;\nuse core::vec::Vec;\n\nfunc main(values: *Vec<i32>) {\n  values.<|>\n}\n",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let labels = labels(&result);
    assert!(
        labels.contains(&"len"),
        "the inherent method is offered: {labels:?}"
    );
    assert!(
        labels.contains(&"clone"),
        "the generic trait method is offered: {labels:?}"
    );
}

#[test]
fn a_core_primitive_trait_impl_method_appears_after_the_dot() {
    let (host, file, offset) = stdlib_core_host(
        "default",
        "module default;\n\npublic trait Clone {\n  func clone(self: *Self) -> Self;\n}\n\nimpl Clone for i32 {\n  func clone(self: *i32) -> i32 { *self }\n}\n",
        "module app;\nuse core::default::Clone;\n\nfunc main(value: i32) {\n  value.<|>\n}\n",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let labels = labels(&result);
    assert!(
        labels.contains(&"clone"),
        "the primitive trait method is offered: {labels:?}"
    );
}

#[test]
fn a_core_text_trait_impl_method_appears_after_the_dot() {
    let (host, file, offset) = stdlib_core_host(
        "str",
        "module str;\n\npublic trait Clone {\n  func clone(self: *Self) -> Self;\n}\n\nimpl Clone for *str {\n  func clone(self: **str) -> *str { *self }\n}\n",
        "module app;\nuse core::str::Clone;\n\nfunc main(text: *str) {\n  text.<|>\n}\n",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let labels = labels(&result);
    assert!(
        labels.contains(&"clone"),
        "the text trait method is offered: {labels:?}"
    );
}

#[test]
fn a_core_slice_trait_impl_method_appears_after_the_dot() {
    let (host, file, offset) = stdlib_core_host(
        "hash",
        "module hash;\n\npublic trait Hash {\n  func hash(self: *Self) -> u64;\n}\n\nimpl<T: Hash> Hash for *[T] {\n  func hash(self: **[T]) -> u64 { 0u64 }\n}\n",
        "module app;\nuse core::hash::Hash;\n\nfunc main(values: *[i32]) {\n  values.<|>\n}\n",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let method = find(&result, "hash");
    assert_eq!(method.kind, CompletionKind::Method);
    assert_eq!(
        method.detail.as_deref(),
        Some("func hash(self: **[i32]) -> u64"),
        "the element type replaces the parameter"
    );
}

#[test]
fn a_slice_impl_does_not_match_a_different_pointer() {
    let (host, file, offset) = stdlib_core_host(
        "hash",
        "module hash;\n\npublic trait Hash {\n  func hash(self: *Self) -> u64;\n}\n\nimpl<T: Hash> Hash for *[T] {\n  func hash(self: **[T]) -> u64 { 0u64 }\n}\n",
        "module app;\nuse core::hash::Hash;\n\nfunc main(values: *mut [i32]) {\n  values.<|>\n}\n",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let labels = labels(&result);
    assert!(
        !labels.contains(&"hash"),
        "a shared-slice impl is not offered on an exclusive slice pointer: {labels:?}"
    );
}

#[test]
fn a_binding_from_a_match_arm_keeps_its_type() {
    let result = at(r#"enum Slot {
  Empty,
  Full(i32),
}

struct Point {
  x: i32,
}

func read(slot: Slot, point: Point) {
  match slot {
    Slot::Full(value) => point.<|>
    Slot::Empty => ()
  }
}
"#);
    let labels = labels(&result);
    assert!(
        labels.contains(&"x"),
        "a parameter keeps its type in an arm body: {labels:?}"
    );
}

#[test]
fn a_chain_after_a_stdlib_method_keeps_its_type() {
    let (host, file, offset) = stdlib_core_host(
        "text",
        "module text;\n\npublic trait Clone {\n  func clone(self: *Self) -> Self;\n}\n\npublic struct String {\n  length: usize,\n}\n\nimpl String {\n  public func len(self: *String) -> usize { (*self).length }\n  public func push_str(self: *String, other: *str) { }\n}\n\nimpl Clone for String {\n  public func clone(self: *String) -> String { String { length: (*self).length } }\n}\n",
        "module app;\nuse core::text::String;\nuse core::text::Clone;\n\nfunc main(text: String) {\n  let copy = text.clone();\n  copy.<|>\n}\n",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let labels = labels(&result);
    assert!(
        labels.contains(&"len") && labels.contains(&"push_str"),
        "a cloned String keeps its members: {labels:?}"
    );
}

#[test]
fn a_self_path_offers_associated_items() {
    let result = at(r#"struct Counter {
  value: i32,
}
impl Counter {
  func zero() -> Counter {
    Counter { value: 0 }
  }
  func read(self: *Self) -> i32 {
    Self::<|>
  }
}
"#);
    let labels = labels(&result);
    assert!(
        labels.contains(&"zero"),
        "Self names the implementing type: {labels:?}"
    );
    assert!(
        !labels.contains(&"value"),
        "a field is not an associated item: {labels:?}"
    );
}

#[test]
fn an_associated_type_value_offers_types() {
    let result = at(r#"trait Producer {
  type Item;
}
struct Numbers {
  total: i32,
}
impl Producer for Numbers {
  type Item = <|>
}
"#);
    assert_eq!(find(&result, "Numbers").kind, CompletionKind::Struct);
    assert!(
        !labels(&result).contains(&"true"),
        "a value keyword is not a type: {:?}",
        labels(&result)
    );
}

#[test]
fn an_impl_header_offers_types_and_no_values() {
    let result = at(r#"struct Point {
  x: i32,
}
impl <|> {
}
"#);
    assert_eq!(find(&result, "Point").kind, CompletionKind::Struct);
    assert!(
        !labels(&result).contains(&"true"),
        "a value keyword is not a type: {:?}",
        labels(&result)
    );
}

#[test]
fn a_self_receiver_offers_its_members() {
    let result = at(r#"struct Counter {
  value: i32,
}
impl Counter {
  func read(self: *Self) -> i32 {
    self.<|>
  }
}
"#);
    let labels = labels(&result);
    assert!(
        labels.contains(&"value") && labels.contains(&"read"),
        "Self names the implementing type: {labels:?}"
    );
}

#[test]
fn a_member_access_after_a_broken_one_still_answers() {
    let result = at("func main(text: *str, values: *[i32]) {\n  text.\n  values.<|>\n}\n");
    let labels = labels(&result);
    assert!(
        labels.contains(&"len"),
        "the next receiver still answers: {labels:?}"
    );
}

#[test]
fn a_where_clause_offers_types() {
    let result = at(r#"struct Point {
  x: i32,
}
func main<T>(value: T) where <|> {
}
"#);
    assert_eq!(find(&result, "Point").kind, CompletionKind::Struct);
    assert_eq!(find(&result, "T").kind, CompletionKind::TypeParameter);
    assert!(
        !labels(&result).contains(&"true"),
        "a value keyword is not offered in a bound: {:?}",
        labels(&result)
    );
}

#[test]
fn a_union_receiver_offers_its_fields() {
    let result = at(r#"union Number {
  integer: i32,
  float: f64,
}
func main(value: Number) {
  value.<|>
}
"#);
    assert_eq!(find(&result, "integer").kind, CompletionKind::Field);
    assert_eq!(find(&result, "float").kind, CompletionKind::Field);
}

#[test]
fn a_qualified_struct_literal_offers_its_fields() {
    let result = at(r#"mod point {
  public struct Point {
    public x: i32,
    public y: i32,
  }
}
func main() {
  let value = point::Point { <|> }
}
"#);
    let labels = labels(&result);
    assert!(
        labels.contains(&"x") && labels.contains(&"y"),
        "a qualified literal names its own struct: {labels:?}"
    );
}

#[test]
fn a_declarationless_associated_call_keeps_its_result_type() {
    let (host, file, offset) = stdlib_default_host("func main() {\n  i32::default().<|>\n}\n");
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let labels = labels(&result);
    assert!(
        labels.contains(&"clamp"),
        "the call result is the receiver: {labels:?}"
    );
}

#[test]
fn a_trait_method_call_keeps_its_result_type() {
    let (host, file, offset) = stdlib_core_host(
        "clone",
        "module clone;\n\npublic trait Clone {\n  func clone(self: *Self) -> Self;\n}\n\npublic struct Counter {\n  value: i32,\n}\n\nimpl Counter {\n  public func value(self: *Counter) -> i32 { (*self).value }\n}\n\nimpl Clone for Counter {\n  func clone(self: *Counter) -> Counter { Counter { value: (*self).value } }\n}\n",
        "module app;\nuse core::clone::Clone;\nuse core::clone::Counter;\n\nfunc main(counter: Counter) {\n  counter.clone().<|>\n}\n",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let labels = labels(&result);
    assert!(
        labels.contains(&"value"),
        "the clone result is the receiver: {labels:?}"
    );
}

#[test]
fn a_where_bound_method_appears_after_the_dot() {
    let result = at(r#"trait Cloneable {
  func duplicate(self: *Self) -> Self;
}
func main<T>(value: T) where T: Cloneable {
  value.<|>
}
"#);
    let method = find(&result, "duplicate");
    assert_eq!(method.kind, CompletionKind::Method);
}

#[test]
fn a_supertrait_method_appears_after_the_dot() {
    let result = at(r#"trait Base {
  func base(self: *Self) -> i32;
}
trait Derived: Base {
  func derived(self: *Self) -> i32;
}
func main<T: Derived>(value: T) {
  value.<|>
}
"#);
    assert_eq!(find(&result, "derived").kind, CompletionKind::Method);
    assert_eq!(
        find(&result, "base").kind,
        CompletionKind::Method,
        "a supertrait method is reachable: {:?}",
        labels(&result)
    );
}

#[test]
fn a_trait_object_offers_its_supertrait_methods() {
    let result = at(r#"trait Readable {
  func read(self: *Self) -> i32;
}
trait Writable: Readable {
  func write(self: *Self) -> i32;
}
func main(value: *dyn Writable) {
  value.<|>
}
"#);
    assert_eq!(find(&result, "write").kind, CompletionKind::Method);
    assert_eq!(
        find(&result, "read").kind,
        CompletionKind::Method,
        "a supertrait of the object is reachable: {:?}",
        labels(&result)
    );
}

#[test]
fn a_trait_bound_method_appears_after_the_dot() {
    let result = at(r#"trait Copyable {
  func duplicate(self: *Self) -> Self;
}
func main<T: Copyable>(value: T) {
  value.<|>
}
"#);
    let method = find(&result, "duplicate");
    assert_eq!(method.kind, CompletionKind::Method);
}

#[test]
fn a_core_trait_impl_method_appears_after_the_dot() {
    let (host, file, offset) = stdlib_core_host(
        "vec",
        "module vec;\n\npublic trait Clone {\n  func clone(self: *Self) -> Self;\n}\n\npublic struct Counter {\n  length: usize,\n}\n\nimpl Counter {\n  public func len(self: *Counter) -> usize { (*self).length }\n}\n\nimpl Clone for Counter {\n  public func clone(self: *Counter) -> Counter { Counter { length: (*self).length } }\n}\n",
        "module app;\nuse core::vec::Counter;\n\nfunc main(values: *Counter) {\n  values.<|>\n}\n",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let labels = labels(&result);
    assert!(
        labels.contains(&"len"),
        "the inherent method is offered: {labels:?}"
    );
    assert!(
        labels.contains(&"clone"),
        "the trait method is offered: {labels:?}"
    );
}

/// Opens a project whose core package implements several methods on `str`.
fn stdlib_str_host(source: &str) -> (AnalysisHost, FileId, u32) {
    stdlib_core_host(
        "str",
        "module str;\n\nimpl str {\n  /// Reports whether the text is blank.\n  public func is_blank(self: *str) -> bool { true }\n  func hidden(self: *str) -> bool { false }\n}\n",
        source,
    )
}

/// Opens a project whose core package parses text into a generic result.
fn stdlib_parse_host(source: &str) -> (AnalysisHost, FileId, u32) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let result = open(
        &mut host,
        "/core/result.sl",
        "module result;\npublic enum Result<T, E> { Ok(T), Err(E) }\nimpl<T, E> Result<T, E> {\n  public func unwrap(self: Result<T, E>) -> T {\n    match self { Result::Ok(value) => value, Result::Err(_) => panic(\"unreachable\") }\n  }\n}\n",
    );
    let str = open(
        &mut host,
        "/core/str.sl",
        "module str;\nuse result::Result;\npublic struct ParseError {}\nimpl str {\n  public func parse<T>(self: *str) -> Result<T, ParseError> { panic(\"unreachable\") }\n}\n",
    );
    let prelude = open(
        &mut host,
        "/core/prelude.sl",
        "module prelude;\npublic use result::Result;\n",
    );
    let mut core = package("core", &[result, str, prelude]);
    for module in ["result", "str", "prelude"] {
        core.exposed.push(vec![module.to_owned()]);
    }
    core.stdlib = true;
    let (text, offset) = split(source);
    let main = open(&mut host, "/ws/main.sl", &text);
    let mut app = package("app", &[main]);
    app.prelude = Some(Prelude {
        package: 0,
        module: vec!["prelude".to_owned()],
    });
    host.set_project(Project {
        packages: vec![core, app],
        primary: 1,
    })
    .expect("the project is valid");
    (host, main, offset)
}

/// Opens a facade package that re-exports core modules and items.
fn stdlib_facade_host(source: &str) -> (AnalysisHost, FileId, u32) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let cmp = open(
        &mut host,
        "/core/cmp.sl",
        "module cmp;\npublic enum Ordering { Less, Equal, Greater }\n",
    );
    let io = open(
        &mut host,
        "/core/io.sl",
        "module io;\npublic struct ErrorKind { public code: u16 }\nimpl ErrorKind {\n  const NOT_FOUND: ErrorKind = ErrorKind { code: 1 };\n}\n",
    );
    let mut core = package("core", &[cmp, io]);
    for module in ["cmp", "io"] {
        core.exposed.push(vec![module.to_owned()]);
    }
    core.stdlib = true;
    let facade = open(
        &mut host,
        "/std/lib.sl",
        "public use core::cmp as cmp;\npublic use core::io as io;\n",
    );
    let mut std = package("std", &[facade]);
    std.dependencies = vec![Dependency {
        alias: "core".to_owned(),
        package: 0,
    }];
    std.stdlib = true;
    let (text, offset) = split(source);
    let main = open(&mut host, "/ws/main.sl", &text);
    let mut app = package("app", &[main]);
    app.dependencies = vec![Dependency {
        alias: "std".to_owned(),
        package: 1,
    }];
    host.set_project(Project {
        packages: vec![core, std, app],
        primary: 2,
    })
    .expect("the project is valid");
    (host, main, offset)
}

/// Opens a project whose core package implements `Default` for primitives.
fn stdlib_default_host(source: &str) -> (AnalysisHost, FileId, u32) {
    stdlib_core_host(
        "default",
        "module default;\n\npublic trait Default {\n  func default() -> Self;\n}\n\nimpl Default for i32 {\n  func default() -> i32 { 0 }\n}\n\npublic trait Increment {\n  func increment(self: i32, by: i32) -> i32;\n}\n\nimpl Increment for i32 {\n  func increment(self: i32, by: i32) -> i32 { self + by }\n}\n",
        source,
    )
}

/// Opens `source` in a new package next to a core package that declares
/// `module` with `module_source`.
fn stdlib_core_host(
    module: &str,
    module_source: &str,
    source: &str,
) -> (AnalysisHost, FileId, u32) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let path = format!("/core/{module}.sl");
    let declaration = open(&mut host, &path, module_source);
    let mut core = package("core", &[declaration]);
    core.exposed.push(vec![module.to_owned()]);
    core.stdlib = true;
    let (text, offset) = split(source);
    let main = open(&mut host, "/ws/main.sl", &text);
    let mut app = package("app", &[main]);
    // `use core::..` resolves through a dependency, exactly as the real
    // manifest declares it.
    app.dependencies = vec![Dependency {
        alias: "core".to_owned(),
        package: 0,
    }];
    host.set_project(Project {
        packages: vec![core, app],
        primary: 1,
    })
    .expect("the project is valid");
    (host, main, offset)
}

#[test]
fn primitive_array_slice_string_and_raw_pointer_receivers_use_the_intrinsic_catalog() {
    let array = at(r#"func main(value: [i32; 3]) {
  value.<|>
}
"#);
    assert_eq!(find(&array, "len").kind, CompletionKind::Method);
    assert_eq!(find(&array, "reverse").kind, CompletionKind::Method);

    let slice = at(r#"func main(value: *[i32]) {
  value.<|>
}
"#);
    assert_eq!(find(&slice, "is_empty").kind, CompletionKind::Method);

    let text = at(r#"func main(value: *str) {
  value.<|>
}
"#);
    assert_eq!(find(&text, "len").origin, CompletionOrigin::Intrinsic);

    let raw = at(r#"func main(value: *raw i32) {
  value.<|>
}
"#);
    assert_eq!(find(&raw, "add").kind, CompletionKind::Method);
    assert!(
        find(&raw, "add")
            .detail
            .as_deref()
            .is_some_and(|detail| detail.starts_with("unsafe")),
        "an unsafe intrinsic keeps its contract"
    );
}

const CORE_NUMERIC_CONSTANTS: &str = "module numeric;\n\
impl u8 {\n\
  const MIN: u8 = 0;\n\
  const MAX: u8 = 255;\n\
  const BITS: u32 = 8;\n\
  public const func min_value() -> u8 { Self::MIN }\n\
  public const func max_value() -> u8 { Self::MAX }\n\
}\n";

#[test]
fn primitive_associated_constants_complete_after_type_path() {
    let (host, file, offset) = stdlib_core_host(
        "numeric",
        CORE_NUMERIC_CONSTANTS,
        "func main() -> u8 { u8::<|> }",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let names = labels(&result);
    for expected in ["MIN", "MAX", "BITS", "min_value", "max_value"] {
        assert!(names.contains(&expected), "missing {expected}: {names:?}");
    }
    let constant = find_kind(&result, "MIN", CompletionKind::Constant);
    assert!(
        constant
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("u8")),
        "the constant keeps its type: {constant:?}"
    );
}

#[test]
fn primitive_associated_constant_keeps_its_type_in_a_chain() {
    let (host, file, offset) = stdlib_core_host(
        "numeric",
        CORE_NUMERIC_CONSTANTS,
        "func main() { u8::MAX.<|> }",
    );
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let names = labels(&result);
    assert!(names.contains(&"to_be_bytes"), "{names:?}");
}

#[test]
fn numeric_method_completion_filters_by_width_and_renders_new_shapes() {
    let u8_result = at("func main(value: u8) {\n  value.<|>\n}\n");
    let u8_labels = labels(&u8_result);
    assert!(u8_labels.contains(&"is_ascii_uppercase"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"overflowing_add"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"to_be_bytes"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"widening_mul"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"carrying_mul"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"make_ascii_lowercase"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"eq_ignore_ascii_case"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"isqrt"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"strict_add"), "{u8_labels:?}");
    assert!(u8_labels.contains(&"unchecked_add"), "{u8_labels:?}");
    let overflowing = find(&u8_result, "overflowing_add");
    assert!(
        overflowing
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("(u8, bool)")),
        "tuple result is rendered: {overflowing:?}"
    );
    let bytes = find(&u8_result, "to_be_bytes");
    assert!(
        bytes
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("[u8; 1]")),
        "byte array result is rendered: {bytes:?}"
    );
    let widened = find(&u8_result, "widening_mul");
    assert!(
        widened
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("u16")),
        "widened result is rendered: {widened:?}"
    );
    let carrying = find(&u8_result, "carrying_mul");
    assert!(
        carrying
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("(u8, u8)")),
        "wide pair result is rendered: {carrying:?}"
    );
    let u16_result = at("func main(value: u16) {\n  value.<|>\n}\n");
    let u16_labels = labels(&u16_result);
    assert!(
        !u16_labels.contains(&"is_ascii_uppercase"),
        "{u16_labels:?}"
    );
    assert!(
        !u16_labels.contains(&"as_ascii_unchecked"),
        "{u16_labels:?}"
    );
    assert!(
        !u16_labels.contains(&"eq_ignore_ascii_case"),
        "{u16_labels:?}"
    );
    assert!(u16_labels.contains(&"overflowing_add"), "{u16_labels:?}");
    assert!(
        u16_labels.contains(&"wrapping_add_signed"),
        "{u16_labels:?}"
    );
    let signed_rhs = find(&u16_result, "wrapping_add_signed");
    assert!(
        signed_rhs
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("i16")),
        "signed rhs parameter is rendered: {signed_rhs:?}"
    );
    let int_result = at("func main(value: i8) {\n  value.<|>\n}\n");
    let int_labels = labels(&int_result);
    assert!(int_labels.contains(&"isqrt"), "{int_labels:?}");
    assert!(int_labels.contains(&"abs_diff"), "{int_labels:?}");
    assert!(!int_labels.contains(&"is_ascii"), "{int_labels:?}");
    assert!(!int_labels.contains(&"next_power_of_two"), "{int_labels:?}");
    assert!(
        !int_labels.contains(&"wrapping_add_signed"),
        "{int_labels:?}"
    );
    let abs_diff = find(&int_result, "abs_diff");
    assert!(
        abs_diff
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("u8")),
        "signed abs_diff result is rendered: {abs_diff:?}"
    );
    let u128_result = at("func main(value: u128) {\n  value.<|>\n}\n");
    assert!(!labels(&u128_result).contains(&"widening_mul"));
    assert!(labels(&u128_result).contains(&"carrying_add"));
}

#[test]
fn a_call_result_and_a_deref_target_expose_their_members() {
    let result = at(r#"struct Point {
  x: i32,
}
impl Point {
  func make() -> Point { Point { x: 1 } }
}
func main() {
  Point::make().<|>
}
"#);
    assert_eq!(find(&result, "x").kind, CompletionKind::Field);

    let method = at(r#"struct Point {
  x: i32,
}
impl Point {
  func duplicate(self: *Point) -> Point { *self }
}
func main(point: *Point) {
  point.duplicate().<|>
}
"#);
    assert_eq!(find(&method, "x").kind, CompletionKind::Field);

    let deref = at(r#"struct Content {
  value: i32,
}
impl Content {
  func read(self: *Content) -> i32 { (*self).value }
}
struct Wrapper {
  content: Content,
}
impl Deref for Wrapper {
  type Target = Content;
  func deref(self: *Wrapper) -> *Content { &(*self).content }
}
func main(wrapper: Wrapper) {
  wrapper.<|>
}
"#);
    assert_eq!(find(&deref, "content").kind, CompletionKind::Field);
    assert_eq!(find(&deref, "read").kind, CompletionKind::Method);
}

#[test]
fn a_shorthand_receiver_offers_self_fields_and_methods_inside_an_impl() {
    let result = at(r#"struct Person {
  name: *str,
  age: u8
}

impl Person {
  func new(name: *str) -> Self {
    Self { name, age: 0 }
  }

  func birthday(*mut self) {
    (*self).<|>
  }
}
"#);
    assert_eq!(find(&result, "name").kind, CompletionKind::Field);
    assert_eq!(find(&result, "age").kind, CompletionKind::Field);
    assert_eq!(find(&result, "birthday").kind, CompletionKind::Method);
    assert!(!labels(&result).contains(&"new"));
}

#[test]
fn a_field_access_on_a_dereferenced_reference_offers_fields_and_methods() {
    let result = at(r#"struct Point {
  x: i32,
  y: i32,
}
impl Point {
  func shift(self: *Point, dx: i32) -> Point { Point { x: (*self).x + dx, y: (*self).y } }
}
func main(instance: *Point) {
  (*instance).<|>
}
"#);
    assert_eq!(find(&result, "x").kind, CompletionKind::Field);
    assert_eq!(find(&result, "y").kind, CompletionKind::Field);
    assert_eq!(find(&result, "shift").kind, CompletionKind::Method);

    let generic = at(r#"struct Point {
  x: i32,
}
impl Point {
  func get(self: *Point) -> i32 { (*self).x }
}
struct Wrapper<T> {
  inner: T,
}
impl<T> Wrapper<T> {
  func show(self: *Wrapper<T>) {
    (*self).<|>
  }
}
"#);
    assert_eq!(find(&generic, "inner").kind, CompletionKind::Field);
    assert_eq!(find(&generic, "show").kind, CompletionKind::Method);

    let local = at(r#"struct Point {
  x: i32,
}
func make() -> *Point { panic("none") }
func main() {
  let instance = make();
  (*instance).<|>
}
"#);
    assert_eq!(find(&local, "x").kind, CompletionKind::Field, "{local:?}");

    let field = at(r#"struct Point {
  x: i32,
}
struct Holder {
  point: *Point,
}
func main(holder: *Holder) {
  (*holder.point).<|>
}
"#);
    assert_eq!(find(&field, "x").kind, CompletionKind::Field, "{field:?}");

    let field_chain = at(r#"struct Point {
  x: i32,
}
struct Holder {
  point: *Point,
}
func main(holder: *Holder) {
  (*holder).point.<|>
}
"#);
    assert_eq!(
        find(&field_chain, "x").kind,
        CompletionKind::Field,
        "{field_chain:?}"
    );

    let method_chain = at(r#"struct Point {
  x: i32,
}
struct Holder {
  marker: i32,
}
impl Holder {
  func point(self: *Holder) -> *Point { panic("none") }
}
func main(holder: *Holder) {
  (*holder).point().<|>
}
"#);
    assert_eq!(
        find(&method_chain, "x").kind,
        CompletionKind::Field,
        "{method_chain:?}"
    );

    let exclusive = at(r#"struct Point {
  x: i32,
}
func main(instance: *mut Point) {
  (*instance).<|>
}
"#);
    assert_eq!(
        find(&exclusive, "x").kind,
        CompletionKind::Field,
        "{exclusive:?}"
    );

    let generic_method = at(r#"struct Point {
  x: i32,
}
struct Holder<T> {
  marker: i32,
  value: T,
}
impl<T> Holder<T> {
  func point(self: *Holder<T>) -> *T { &(*self).value }
}
func main(holder: *Holder<Point>) {
  (*holder).point().<|>
}
"#);
    assert_eq!(
        find(&generic_method, "x").kind,
        CompletionKind::Field,
        "{generic_method:?}"
    );

    let deref = at(r#"struct Content {
  value: i32,
}
impl Content {
  func read(self: *Content) -> i32 { (*self).value }
}
struct Wrapper {
  content: Content,
}
impl Deref for Wrapper {
  type Target = Content;
  func deref(self: *Wrapper) -> *Content { &(*self).content }
}
func main(wrapper: *Wrapper) {
  (*wrapper).<|>
}
"#);
    assert_eq!(
        find(&deref, "content").kind,
        CompletionKind::Field,
        "{deref:?}"
    );
    assert_eq!(
        find(&deref, "read").kind,
        CompletionKind::Method,
        "{deref:?}"
    );

    let typed = at(r#"struct Point {
  x: i32,
  y: i32,
}
func main(instance: *Point) {
  (*instance).y<|>
}
"#);
    assert_eq!(find(&typed, "y").kind, CompletionKind::Field, "{typed:?}");

    let self_alias = at(r#"struct Point {
  x: i32,
}
trait Show {
  func show(self: *Self) -> i32;
}
impl Show for Point {
  func show(self: *Self) -> i32 {
    (*self).<|>
  }
}
"#);
    assert_eq!(
        find(&self_alias, "x").kind,
        CompletionKind::Field,
        "{self_alias:?}"
    );

    let borrowed = at(r#"struct Point {
  x: i32,
}
func main() {
  let point = Point { x: 1 };
  let instance = &point;
  (*instance).<|>
}
"#);
    assert!(
        labels(&borrowed).contains(&"x"),
        "the borrowed local offers the pointee fields: {borrowed:?}"
    );

    let field_local = at(r#"struct Point {
  x: i32,
}
struct Holder {
  point: *Point,
}
func main(holder: *Holder) {
  let instance = (*holder).point;
  (*instance).<|>
}
"#);
    assert!(
        labels(&field_local).contains(&"x"),
        "the field local offers the pointee fields: {field_local:?}"
    );

    let looped = at(r#"struct Point {
  x: i32,
}
func main(values: *[*Point]) {
  for instance in values {
    (*instance).<|>
  }
}
"#);
    assert!(
        labels(&looped).contains(&"x"),
        "the loop binding offers the pointee fields: {looped:?}"
    );

    let call_receiver = at(r#"struct Point {
  x: i32,
}
func make() -> *Point { panic("none") }
func main() {
  (*make()).<|>
}
"#);
    assert!(
        labels(&call_receiver).contains(&"x"),
        "the call result offers the pointee fields: {call_receiver:?}"
    );

    let raw_pointer = at(r#"struct Point {
  x: i32,
}
func main(instance: *raw Point) {
  (*instance).<|>
}
"#);
    assert!(
        labels(&raw_pointer).contains(&"x"),
        "the raw pointer offers the pointee fields: {raw_pointer:?}"
    );

    let matched = at(r#"struct Point {
  x: i32,
}
enum Holder {
  Point(*Point),
  Empty,
}
func main(holder: Holder) {
  match holder {
    Holder::Point(instance) => (*instance).<|>,
    Holder::Empty => 0,
  }
}
"#);
    assert!(
        labels(&matched).contains(&"x"),
        "the match binding offers the pointee fields: {matched:?}"
    );

    let static_ref = at(r#"struct Point {
  x: i32,
}
static INSTANCE: *Point = null;
func main() {
  (*INSTANCE).<|>
}
"#);
    assert!(
        labels(&static_ref).contains(&"x"),
        "the static reference offers the pointee fields: {static_ref:?}"
    );
}

#[test]
fn a_trait_object_and_a_bounded_type_parameter_offer_their_bound_methods() {
    let object = at(r#"trait Area {
  func area(self: *Self) -> i32;
}
func main(shape: *dyn Area) {
  shape.<|>
}
"#);
    assert_eq!(find(&object, "area").kind, CompletionKind::Method);
    assert!(!labels(&object).contains(&"len"));

    let bounded = at(r#"trait Area {
  func area(self: *Self) -> i32;
}
func read<T: Area>(value: *T) {
  value.<|>
}
"#);
    assert_eq!(find(&bounded, "area").kind, CompletionKind::Method);
}

#[test]
fn a_trait_default_is_present_and_an_override_wins_once() {
    let result = at(r#"trait Area {
  func area(self: *Self) -> i32;
  func twice(self: *Self) -> i32 { self.area() * 2 }
  func name(self: *Self) -> i32 { 1 }
}
struct Square { side: i32 }
impl Area for Square {
  func area(self: *Square) -> i32 { (*self).side }
  func name(self: *Square) -> i32 { 9 }
}
func main(square: Square) {
  square.<|>
}
"#);
    assert_eq!(find(&result, "twice").kind, CompletionKind::Method);
    assert_eq!(
        result
            .items
            .iter()
            .filter(|item| item.label == "name")
            .count(),
        1,
        "the override replaces the default: {:?}",
        labels(&result)
    );
}

#[test]
fn associated_functions_and_types_follow_a_type_alias() {
    let result = at(r#"struct Point { x: i32 }
impl Point {
  func origin() -> Point { Point { x: 0 } }
  func get(self: *Point) -> i32 { (*self).x }
}
type Alias = Point;
func main() {
  Alias::<|>
}
"#);
    assert_eq!(find(&result, "origin").kind, CompletionKind::Function);
    assert!(!labels(&result).contains(&"get"));
    assert!(!labels(&result).contains(&"x"));
}

#[test]
fn associated_constants_complete_after_a_type_path() {
    let result = at(r#"public trait Limit {
  const MAX: i32;
  const MIN: i32 = 0;
}
public struct Counter { hits: i32 }
impl Limit for Counter {
  const MAX: i32 = 42;
}
impl Counter {
  const SIZE: usize = 7;
}
func main() -> i32 {
  Counter::<|>
}
"#);
    assert_eq!(find(&result, "MAX").kind, CompletionKind::Constant);
    assert_eq!(find(&result, "SIZE").kind, CompletionKind::Constant);
    assert_eq!(find(&result, "MIN").kind, CompletionKind::Constant);
}

#[test]
fn associated_constants_complete_after_a_qualified_trait_path() {
    let result = at(r#"trait Limit {
  const MAX: i32;
}
struct Counter { hits: i32 }
impl Limit for Counter {
  const MAX: i32 = 5;
}
func main() -> i32 {
  <Counter as Limit>::<|>
}
"#);
    assert_eq!(find(&result, "MAX").kind, CompletionKind::Constant);
}

#[test]
fn associated_constants_complete_after_self_inside_an_implementation() {
    let result = at(r#"struct Counter { hits: i32 }
impl Counter {
  const SIZE: usize = 7;
  func size() -> usize { Self::<|> }
}
"#);
    let item = find(&result, "SIZE");
    assert_eq!(item.kind, CompletionKind::Constant);
    assert_eq!(find(&result, "size").kind, CompletionKind::Function);
}

#[test]
fn a_struct_literal_offers_only_fields_not_already_written() {
    let empty = at(r#"struct Point {
  x: i32,
  y: i32,
}
func main() {
  let point = Point { <|> };
}
"#);
    assert_eq!(find(&empty, "x").kind, CompletionKind::Field);
    assert_eq!(find(&empty, "y").kind, CompletionKind::Field);
    assert_eq!(find(&empty, "x").insert.text(), "x: $0");

    let partial = at(r#"struct Point {
  x: i32,
  y: i32,
}
func main() {
  let point = Point { x: 1, <|> };
}
"#);
    assert!(!labels(&partial).contains(&"x"));
    assert_eq!(find(&partial, "y").kind, CompletionKind::Field);
}

#[test]
fn a_shorthand_field_counts_as_written_for_literal_completion() {
    let result = at(r#"struct Point {
  x: i32,
  y: i32,
}
func main(x: i32) {
  let point = Point { x, <|> };
}
"#);
    assert!(!labels(&result).contains(&"x"));
    assert_eq!(find(&result, "y").kind, CompletionKind::Field);
}

#[test]
fn reference_pattern_bindings_bind_locals_in_scope() {
    let result = at(r#"func main(value: *mut i32) -> i32 {
  match value {
    &mut ref mut alias => *alias + <|>
  }
}
"#);
    assert_eq!(find(&result, "alias").kind, CompletionKind::Variable);
}

#[test]
fn a_match_pattern_offers_the_scrutinee_variants() {
    let result = at(r#"enum Shape {
  Circle { radius: i32 },
  Empty,
}
func main(shape: Shape) {
  match shape {
    <|>
  }
}
"#);
    assert_eq!(find(&result, "Circle").kind, CompletionKind::Variant);
    assert_eq!(find(&result, "Empty").kind, CompletionKind::Variant);
    assert_eq!(find(&result, "_").kind, CompletionKind::Keyword);
    assert_eq!(find(&result, "true").kind, CompletionKind::Keyword);
}

#[test]
fn a_variant_pattern_offers_its_unwritten_fields() {
    let result = at(r#"enum Shape {
  Circle { radius: i32, label: bool },
  Empty,
}
func main(shape: Shape) {
  match shape {
    Shape::Circle { radius: 1, <|> } => {}
    Shape::Empty => {}
  }
}
"#);
    assert!(!labels(&result).contains(&"radius"));
    assert_eq!(find(&result, "label").kind, CompletionKind::Field);
    assert_eq!(find(&result, "label").insert.text(), "label: $0");
}

#[test]
fn if_let_and_while_let_patterns_offer_the_scrutinee_variants() {
    for source in [
        r#"enum Shape { Circle, Empty }
func main(shape: Shape) {
  if let <|> = shape {}
}
"#,
        r#"enum Shape { Circle, Empty }
func main(shape: Shape) {
  while let <|> = shape {}
}
"#,
    ] {
        let result = at(source);
        assert!(
            labels(&result).contains(&"Circle") && labels(&result).contains(&"Empty"),
            "the variants are offered: {:?}",
            labels(&result)
        );
    }
}

#[test]
fn a_let_offers_only_the_irrefutable_patterns() {
    let result = at(r#"func main() {
  let <|> = true;
}
"#);
    assert!(labels(&result).contains(&"_"));
    assert!(labels(&result).contains(&"true"));
    assert!(labels(&result).contains(&"false"));
}

#[test]
fn a_tuple_variant_is_offered_in_a_pattern() {
    let result = at(r#"enum Shape {
  Circle(i32),
  Empty,
}
func main(shape: Shape) {
  match shape {
    <|>
  }
}
"#);
    assert_eq!(find(&result, "Circle").kind, CompletionKind::Variant);
    assert_eq!(find(&result, "Empty").kind, CompletionKind::Variant);
}

#[test]
fn a_variant_literal_offers_its_unwritten_fields() {
    let result = at(r#"enum Shape {
  Circle { radius: i32, label: bool },
  Empty,
}
func main() {
  let shape = Shape::Circle { radius: 1, <|> };
}
"#);
    assert!(!labels(&result).contains(&"radius"));
    assert_eq!(find(&result, "label").kind, CompletionKind::Field);
}

#[test]
fn every_scalar_family_uses_the_intrinsic_catalog() {
    for ty in [
        "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
        "f32", "f64", "bool", "char",
    ] {
        let source = format!("func main(value: {ty}) {{\n  value.<|>\n}}\n");
        let result = at(&source);
        assert!(
            result
                .items
                .iter()
                .any(|item| item.kind == CompletionKind::Method),
            "{ty} has intrinsic methods: {:?}",
            labels(&result)
        );
    }
}

#[test]
fn a_private_member_from_another_module_is_absent() {
    let (main_text, offset) = split(
        r#"module app;
use other::Point;
func main(point: Point) {
  point.<|>
}
"#,
    );
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let main = open(&mut host, "/ws/main.sl", &main_text);
    let other = open(
        &mut host,
        "/ws/other.sl",
        "module other;\npublic struct Point {\n  public x: i32,\n  internal y: i32,\n  secret: i32,\n}\npublic trait Area { func area(self: *Self) -> i32; }\nimpl Area for Point { func area(self: *Point) -> i32 { (*self).x } }\n",
    );
    host.set_project(Project {
        packages: vec![package("app", &[main, other])],
        primary: 0,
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
    assert_eq!(find(&result, "x").kind, CompletionKind::Field);
    assert_eq!(find(&result, "y").kind, CompletionKind::Field);
    assert_eq!(find(&result, "area").kind, CompletionKind::Method);
    assert!(
        !labels(&result).contains(&"secret"),
        "a private member of another module is hidden: {:?}",
        labels(&result)
    );
}

#[test]
fn an_unknown_pattern_scrutinee_offers_no_variants() {
    let result = at(r#"func main() {
  match unknown {
    <|>
  }
}
"#);
    assert!(
        !result
            .items
            .iter()
            .any(|item| item.kind == CompletionKind::Variant)
    );
    assert_eq!(find(&result, "_").kind, CompletionKind::Keyword);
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
fn a_chained_method_call_keeps_the_receiver_type() {
    let first = at(r#"func main(x: u8) {
  x.max(1).<|>
}
"#);
    assert_eq!(find(&first, "clamp").kind, CompletionKind::Method);
    assert!(
        find(&first, "clamp")
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("u8")),
        "the next receiver is the call's result"
    );
    assert!(!labels(&first).contains(&"0"));

    let second = at(r#"func main(x: u8) {
  x.max(1).clamp(0, 2).<|>
}
"#);
    assert_eq!(find(&second, "wrapping_add").kind, CompletionKind::Method);

    let parenthesized = at(r#"func main(x: u8) {
  (x.max(1)).<|>
}
"#);
    assert_eq!(
        find(&parenthesized, "wrapping_add").kind,
        CompletionKind::Method
    );
}

#[test]
fn a_tuple_variant_constructor_result_offers_the_enum_members() {
    let result = at(r#"use root::Option::Some;

enum Option<T> {
  None,
  Some(T),
}
impl<T> Option<T> {
  public func is_some(self: *Option<T>) -> bool { true }
}
func main() {
  Some(10).<|>
}
"#);
    let method = find(&result, "is_some");
    assert_eq!(method.kind, CompletionKind::Method);
    assert!(
        method
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Option<i32>")),
        "the payload argument instantiates the enum: {:?}",
        method.detail
    );
    assert!(
        !labels(&result).contains(&"0"),
        "the receiver is not a tuple"
    );

    let qualified = at(r#"enum Option<T> {
  None,
  Some(T),
}
impl<T> Option<T> {
  public func is_some(self: *Option<T>) -> bool { true }
}
func main() {
  Option::Some("text").<|>
}
"#);
    let method = find(&qualified, "is_some");
    assert!(
        method
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("Option<*str>")),
        "a literal payload instantiates the enum: {:?}",
        method.detail
    );
}

#[test]
fn a_prelude_variant_constructor_result_offers_the_enum_members() {
    let (host, file, offset) = in_prelude_option_host("func main() {\n  Some(10).<|>\n}\n");
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let method = find(&result, "is_some");
    assert_eq!(method.kind, CompletionKind::Method);
    assert_eq!(method.origin, CompletionOrigin::Stdlib);
}

/// Opens a project whose prelude re-exports an enum variant as a value.
fn in_prelude_option_host(source: &str) -> (AnalysisHost, FileId, u32) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let prelude = open(
        &mut host,
        "/core/prelude.sl",
        "module prelude;\npublic use option::Option;\npublic use option::Option::{Some, None};\n",
    );
    let option = open(
        &mut host,
        "/core/option.sl",
        "module option;\npublic enum Option<T> { None, Some(T) }\nimpl<T> Option<T> {\n  public func is_some(self: *Option<T>) -> bool { true }\n}\n",
    );
    let mut core = package("core", &[prelude, option]);
    for module in ["prelude", "option"] {
        core.exposed.push(vec![module.to_owned()]);
    }
    core.stdlib = true;
    let (text, offset) = split(source);
    let main = open(&mut host, "/ws/main.sl", &text);
    let mut app = package("app", &[main]);
    app.prelude = Some(Prelude {
        package: 0,
        module: vec!["prelude".to_owned()],
    });
    host.set_project(Project {
        packages: vec![core, app],
        primary: 1,
    })
    .expect("the project is valid");
    (host, main, offset)
}

#[test]
fn a_chained_field_read_keeps_its_type() {
    let result = at(r#"struct Address { city: *str }
struct User { address: Address }
func main(user: User) {
  user.address.<|>
}
"#);
    assert_eq!(find(&result, "city").kind, CompletionKind::Field);
}

#[test]
fn a_chained_user_method_call_keeps_the_receiver_type() {
    let result = at(r#"struct Counter { value: i32 }
impl Counter {
  func bump(self: *Counter) -> Counter { *self }
  func read(self: *Counter) -> i32 { (*self).value }
}
func main(counter: Counter) {
  counter.bump().bump().<|>
}
"#);
    assert_eq!(find(&result, "read").kind, CompletionKind::Method);
    assert_eq!(find(&result, "value").kind, CompletionKind::Field);
}

#[test]
fn a_free_function_call_result_offers_its_members() {
    let result = at(r#"func make() -> u8 { 1 }
func main() {
  make().<|>
}
"#);
    assert_eq!(find(&result, "max").kind, CompletionKind::Method);
}

#[test]
fn a_single_colon_after_a_type_completes_the_path_separator() {
    let source = r#"enum Color { Red, Green }
func main() {
  let color = Color:<|>
}
"#;
    let result = at(source);
    let item = find(&result, "Red");
    assert_eq!(item.kind, CompletionKind::Variant);
    assert_eq!(item.insert.text(), "::Red");
    assert_eq!(
        item.replace.end as usize,
        source.find("<|>").expect("caret")
    );
    assert_eq!(
        item.replace.start as usize,
        source.find("Color:").expect("path") + "Color".len()
    );

    let prefixed = at(r#"enum Color { Red, Green }
func main() {
  let color = Color:Re<|>
}
"#);
    assert_eq!(find(&prefixed, "Red").insert.text(), "::Red");

    let pattern = at(r#"enum Color { Red, Green }
func main(color: Color) {
  match color {
    Color:<|>
  }
}
"#);
    assert_eq!(find(&pattern, "Red").insert.text(), "::Red");
    assert!(!labels(&pattern).contains(&"i32"));

    let mid_identifier = at(r#"enum Color { Red, Green }
func main() {
  let color = Color:Re<|>d;
}
"#);
    let item = find(&mid_identifier, "Red");
    assert_eq!(item.insert.text(), "::Red");
    let text = "enum Color { Red, Green }\nfunc main() {\n  let color = Color:Red;\n}\n";
    assert_eq!(
        item.replace.end as usize,
        text.find("Color:Red").expect("path") + "Color:Red".len()
    );
}

#[test]
fn a_single_colon_declaration_still_offers_types() {
    let result = at(r#"func main() {
  let value:<|>
}
"#);
    assert!(labels(&result).contains(&"i32"));
    assert!(!labels(&result).contains(&"len"));
}

#[test]
fn a_struct_literal_field_value_is_an_expression() {
    let spaced = at(r#"struct Point { x: i32 }
func main(local: i32) {
  let point = Point { x: <|> };
}
"#);
    assert!(labels(&spaced).contains(&"local"));
    assert!(labels(&spaced).contains(&"len"));
    assert!(!labels(&spaced).contains(&"i32"));
    assert!(!labels(&spaced).contains(&"bool"));

    let attached = at(r#"struct Point { x: i32 }
func main(local: i32) {
  let point = Point { x:<|> };
}
"#);
    assert!(labels(&attached).contains(&"local"));
    assert!(!labels(&attached).contains(&"i32"));
}

#[test]
fn a_parenthesized_integer_offers_its_methods_and_no_tuple_field() {
    let integer = at(r#"func main() {
  let value = (1).<|>
}
"#);
    assert_eq!(find(&integer, "clamp").kind, CompletionKind::Method);
    assert!(!labels(&integer).contains(&"0"));

    let float = at(r#"func main() {
  let value = (1.0).<|>
}
"#);
    assert_eq!(find(&float, "ceil").kind, CompletionKind::Method);

    let suffixed = at(r#"func main() {
  let value = (1u8).<|>
}
"#);
    assert_eq!(find(&suffixed, "max").kind, CompletionKind::Method);
}

#[test]
fn literal_receivers_offer_their_methods() {
    for (expression, method) in [
        ("1u8", "max"),
        ("1.0", "ceil"),
        ("'a'", "is_ascii"),
        ("\"text\"", "char_at"),
        ("true", "not"),
    ] {
        let source = format!("func main() {{\n  let value = {expression}.<|>\n}}\n");
        let result = at(&source);
        assert_eq!(
            find(&result, method).kind,
            CompletionKind::Method,
            "{expression} offers {method}"
        );
    }
}

#[test]
fn a_receiver_unwrapped_by_the_try_operator_offers_members() {
    // The fixture spells the propagation protocol, so the walk reads the
    // payload from the carrier's own `branch` instead of a standard name.
    const PROTOCOL: &str = "public enum Carrier<T> { One(T) }\n\
                            public enum Residual { Empty }\n\
                            public enum ControlFlow<R, T> { Continue(T), Break(R) }\n\
                            public trait Try<T, R> { func branch(self: Self) -> ControlFlow<R, T>; }\n\
                            impl<T> Try<T, Residual> for Carrier<T> {\n\
                              func branch(self: Carrier<T>) -> ControlFlow<Residual, T> {\n\
                                match self {\n\
                                  Carrier::One(value) => ControlFlow::Continue(value),\n\
                                }\n\
                              }\n\
                            }\n\
                            struct Point { x: i32 }\n\
                            impl Point {\n\
                              public func unit() -> Carrier<Point> { Carrier::One(Point { x: 0 }) }\n\
                              public func touch(self: *Point) {}\n\
                            }\n";

    let local = in_package(&[
        PROTOCOL,
        "func main() {\n  let point = Point::unit()?;\n  point.<|>\n}\n",
    ]);
    let names = labels(&local);
    assert!(names.contains(&"x"), "{names:?}");
    assert!(names.contains(&"touch"), "{names:?}");

    let chain = in_package(&[PROTOCOL, "func main() {\n  Point::unit()?.<|>\n}\n"]);
    let names = labels(&chain);
    assert!(names.contains(&"x"), "{names:?}");
    assert!(names.contains(&"touch"), "{names:?}");

    // Without the protocol facts, the two carriers the language ships are still
    // unwrapped by name: the payload is their first argument.
    const OPTION: &str = "public enum Option<T> { Some(T), None }\n\
                          struct Point { x: i32 }\n\
                          impl Point {\n\
                            public func unit() -> Option<Point> { Option::Some(Point { x: 0 }) }\n\
                          }\n";
    let named = in_package(&[
        OPTION,
        "func main() {\n  let point = Point::unit()?;\n  point.<|>\n}\n",
    ]);
    assert!(labels(&named).contains(&"x"), "{:?}", labels(&named));
}

#[test]
fn only_a_tuple_type_offers_positional_fields() {
    let tuple = at(r#"func main(value: (i32,)) {
  value.<|>
}
"#);
    assert_eq!(find(&tuple, "0").kind, CompletionKind::Field);

    let grouped = at(r#"func main(value: (i32)) {
  value.<|>
}
"#);
    assert!(
        !labels(&grouped).contains(&"0"),
        "a grouped type is not a tuple: {:?}",
        labels(&grouped)
    );

    let literal = at(r#"func main() {
  let value = (1,).<|>
}
"#);
    assert_eq!(find(&literal, "0").kind, CompletionKind::Field);
}

#[test]
fn an_empty_file_offers_the_item_prefix() {
    let result = at("<|>");
    assert_eq!(find(&result, "func").kind, CompletionKind::Keyword);
    assert_eq!(find(&result, "func main").kind, CompletionKind::Snippet);
    assert!(labels(&result).contains(&"const func"));
    assert!(!result.is_incomplete);
}

/// Opens several sources as one package and completes in the file with `<|>`.
fn in_package(sources: &[&str]) -> CompletionResult {
    in_package_with(sources, &[])
}

/// Opens several sources as one package with `exposed` module names, then
/// completes in the file with `<|>`.
fn in_package_with(sources: &[&str], exposed: &[&str]) -> CompletionResult {
    in_package_full(sources, exposed, CompletionOptions::default())
}

/// Opens several sources as one package and completes with explicit options.
fn in_package_full(
    sources: &[&str],
    exposed: &[&str],
    options: CompletionOptions,
) -> CompletionResult {
    let (host, file, offset) = in_package_host(sources, exposed);
    host.snapshot()
        .completion(file, offset, options, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the fixture has text")
}

/// Opens several sources as one package and returns the host and caret.
fn in_package_host(sources: &[&str], exposed: &[&str]) -> (AnalysisHost, FileId, u32) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let mut files = Vec::new();
    let mut caret = None;
    for (index, source) in sources.iter().enumerate() {
        let path = format!("/ws/module{index}.sl");
        let file = if source.contains("<|>") {
            let (text, offset) = split(source);
            let file = open(&mut host, &path, &text);
            caret = Some((file, offset));
            file
        } else {
            open(&mut host, &path, source)
        };
        files.push(file);
    }
    let mut package = package("app", &files);
    for module in exposed {
        package.exposed.push(vec![(*module).to_owned()]);
    }
    host.set_project(Project {
        packages: vec![package],
        primary: 0,
    })
    .expect("the project is valid");
    let (file, offset) = caret.expect("one source carries the caret");
    (host, file, offset)
}

#[test]
fn a_use_path_offers_child_modules_and_exports() {
    let result = in_package(&[
        "module app;\npublic struct Point { x: i32 }\npublic func build() -> Point { Point { x: 0 } }\npublic const LIMIT: i32 = 1;\n",
        "module app::util;\npublic func helper() {}\n",
        "use app::<|>;\n",
    ]);
    let names = labels(&result);
    for expected in ["util", "Point", "build", "LIMIT"] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }
    assert_eq!(find(&result, "util").kind, CompletionKind::Module);
    assert_eq!(find(&result, "Point").kind, CompletionKind::Struct);
}

#[test]
fn a_use_group_offers_members_and_a_glob() {
    let result = in_package(&[
        "module app::util;\npublic func helper() {}\npublic struct Data { x: i32 }\nprivate func hidden() {}\n",
        "use app::util::{<|>};\n",
    ]);
    let names = labels(&result);
    assert!(names.contains(&"helper"), "{names:?}");
    assert!(names.contains(&"Data"), "{names:?}");
    assert!(names.contains(&"*"), "{names:?}");
    assert!(!names.contains(&"hidden"), "{names:?}");
}

#[test]
fn a_use_segment_offers_the_same_names_without_a_glob() {
    let result = in_package(&[
        "module app::util;\npublic func helper() {}\n",
        "use app::util::<|>;\n",
    ]);
    let names = labels(&result);
    assert!(names.contains(&"helper"), "{names:?}");
    assert!(!names.contains(&"*"), "{names:?}");
}

#[test]
fn a_use_alias_offers_nothing() {
    let result = in_package(&[
        "module app::util;\npublic func helper() {}\n",
        "use app::util as <|>;\n",
    ]);
    assert!(result.items.is_empty(), "{:?}", labels(&result));
}

#[test]
fn a_module_path_filters_namespaces() {
    const APP: &str = "module app;\npublic struct Point { x: i32 }\npublic enum Shape { Circle }\npublic func build() {}\npublic trait Draw {}\n";
    // A module path in an expression position is not a value yet: the type name
    // is the head of the `::` item or the struct literal written after it, so
    // `std::log::Terminal::new()` needs `Terminal` offered here.
    let expression = in_package(&[APP, "func main() {\n  app::<|>\n}\n"]);
    let names = labels(&expression);
    assert!(names.contains(&"build"), "{names:?}");
    assert!(names.contains(&"Point"), "{names:?}");
    assert!(names.contains(&"Shape"), "{names:?}");
    assert!(names.contains(&"Draw"), "{names:?}");

    let annotation = in_package(&[APP, "func main() {\n  let value: app::<|>\n}\n"]);
    let names = labels(&annotation);
    assert!(names.contains(&"Point"), "{names:?}");
    assert!(names.contains(&"Shape"), "{names:?}");
    assert!(names.contains(&"Draw"), "{names:?}");
    assert!(!names.contains(&"build"), "{names:?}");
}

#[test]
fn a_private_import_is_not_a_module_export() {
    // `Hidden` is imported privately: the file that wrote the `use` names it,
    // but `app::util::Hidden` is not a path the compiler resolves.
    let result = in_package(&[
        "module app::other;\npublic struct Hidden { x: i32 }\n",
        "module app::util;\nuse app::other::Hidden;\npublic struct Shown { x: i32 }\n",
        "func main() {\n  let value: app::util::<|>\n}\n",
    ]);
    let names = labels(&result);
    assert!(names.contains(&"Shown"), "{names:?}");
    assert!(!names.contains(&"Hidden"), "{names:?}");
}

#[test]
fn an_associated_path_filters_variants_and_items() {
    let body = "func main() {\n  let value = Shape::<|>\n}\n";
    let result = at(&format!(
        "enum Shape {{ Circle, Square }}\nimpl Shape {{\n  public func unit() -> Shape {{ Shape::Circle }}\n}}\n{body}"
    ));
    let names = labels(&result);
    assert!(names.contains(&"Circle"), "{names:?}");
    assert!(names.contains(&"unit"), "{names:?}");

    let pattern =
        at("enum Shape { Circle, Square }\nfunc main() {\n  match 1 {\n    Shape::<|>\n  }\n}\n");
    let names = labels(&pattern);
    assert!(names.contains(&"Circle"), "{names:?}");
    assert!(!names.contains(&"unit"), "{names:?}");
}

#[test]
fn self_in_an_impl_offers_associated_items() {
    let result = at(
        "struct Point { x: i32 }\nimpl Point {\n  public func unit() -> Point { Point { x: 0 } }\n  public func make() -> Point { Self::<|> }\n}\n",
    );
    assert!(labels(&result).contains(&"unit"), "{:?}", labels(&result));
}

#[test]
fn self_literals_offer_struct_and_variant_fields() {
    let structure = at(
        "struct Counter { hits: i32, limit: i32 }\nimpl Counter {\n  func make() -> Self { Self { <|> } }\n}\n",
    );
    let names = labels(&structure);
    assert!(names.contains(&"hits"), "{names:?}");
    assert!(names.contains(&"limit"), "{names:?}");

    let variant = at(
        "enum Mode { Idle, Busy { code: i32 } }\nimpl Mode {\n  func busy() -> Self { Self::Busy { <|> } }\n}\n",
    );
    let names = labels(&variant);
    assert!(names.contains(&"code"), "{names:?}");
    assert!(!names.contains(&"Idle"), "{names:?}");
}

#[test]
fn self_patterns_offer_only_variants() {
    let result = at(
        "enum Mode { Idle, Busy(i32) }\nimpl Mode {\n  func unit() -> Self { Self::Idle }\n  func is_idle(self: *Self) -> bool { match *self { Self::<|> } }\n}\n",
    );
    let names = labels(&result);
    assert!(names.contains(&"Idle"), "{names:?}");
    assert!(names.contains(&"Busy"), "{names:?}");
    assert!(!names.contains(&"unit"), "{names:?}");
}

#[test]
fn a_truncated_self_impl_still_offers_associated_items() {
    let result = at(
        "enum Mode { Idle, Busy }\nimpl Mode {\n  func idle() -> Self { Self::Idle }\n  func other() -> bool { Self::<|>\n",
    );
    let names = labels(&result);
    assert!(names.contains(&"Idle"), "{names:?}");
    assert!(names.contains(&"idle"), "{names:?}");
}

#[test]
fn a_prelude_macro_is_offered_in_expression_position() {
    let result = in_stdlib_prelude("func main() {\n  matc<|>\n}\n");
    let item = find(&result, "matches");
    assert_eq!(item.kind, CompletionKind::Macro);
    assert_eq!(item.insert.text(), "matches!($0)");
}

#[test]
fn macros_are_offered_only_where_their_output_position_is_valid() {
    const DECLARATIONS: &str = "macro expression_only -> expr { () => 1 }\nmacro type_only -> ty { () => i32 }\nmacro statement_only -> stmt { () => { let inner = 1; } }\nmacro item_only -> item { () => func generated() {} }\n";

    let statement = at(&format!("{DECLARATIONS}func main() {{\n  <|>\n}}\n"));
    assert!(
        labels(&statement).contains(&"expression_only"),
        "{:?}",
        labels(&statement)
    );
    assert!(
        labels(&statement).contains(&"statement_only"),
        "{:?}",
        labels(&statement)
    );
    assert!(!labels(&statement).contains(&"type_only"));
    assert!(!labels(&statement).contains(&"item_only"));

    let value = at(&format!(
        "{DECLARATIONS}func main() {{\n  let value = <|>\n}}\n"
    ));
    assert!(labels(&value).contains(&"expression_only"));
    assert!(!labels(&value).contains(&"statement_only"));

    let annotation = at(&format!(
        "{DECLARATIONS}func main() {{\n  let value: <|>\n}}\n"
    ));
    assert!(labels(&annotation).contains(&"type_only"));
    assert!(!labels(&annotation).contains(&"expression_only"));

    let item = at(&format!("{DECLARATIONS}<|>\n"));
    assert!(labels(&item).contains(&"item_only"));
    assert!(!labels(&item).contains(&"expression_only"));
}

#[test]
fn a_macro_invocation_offers_macro_names() {
    let result = at("macro log -> expr { () => {} }\nfunc main() {\n  log!<|>\n}\n");
    assert!(labels(&result).contains(&"log"), "{:?}", labels(&result));
}

#[test]
fn an_attribute_position_offers_its_names() {
    let result = at("@<|>\nfunc main() {}\n");
    let names = labels(&result);
    for expected in ["test", "bench", "cfg", "track_caller", "deprecated"] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }
}

#[test]
fn a_cfg_attribute_offers_atoms_keys_and_arguments() {
    let atoms = at("@cfg(<|>)\nfunc main() {}\n");
    let names = labels(&atoms);
    for expected in [
        "feature",
        "env",
        "target",
        "debug_assertions",
        "test",
        "bench",
    ] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }

    let keys = at("@cfg(target.<|>)\nfunc main() {}\n");
    let names = labels(&keys);
    for expected in ["os", "arch", "env", "pointer_width"] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }

    let arguments = at("@deprecated(<|>)\nfunc main() {}\n");
    let names = labels(&arguments);
    for expected in ["since", "note", "replacement"] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }
}

#[test]
fn at_the_start_of_a_supermacro_argument_list_offers_every_key() {
    let result = at("@supermacro(<|>)\nfunc answer() {}\n");
    let names = labels(&result);
    for expected in [
        "api",
        "capabilities",
        "budget",
        "form",
        "signature",
        "helper",
    ] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }
}

#[test]
fn inside_capabilities_offers_every_capability_and_hides_duplicates() {
    let result = at("@supermacro(capabilities(query, <|>))\nfunc answer() {}\n");
    let names = labels(&result);
    for capability in Capability::ALL {
        if capability.name() == "query" {
            continue;
        }
        assert!(
            names.contains(&capability.name()),
            "{}: {names:?}",
            capability.name()
        );
    }
    assert!(
        !names.contains(&"query"),
        "an already written capability is hidden: {names:?}"
    );
}

#[test]
fn inside_budget_offers_steps_and_heap_bytes() {
    let result = at("@supermacro(budget(<|>))\nfunc answer() {}\n");
    let names = labels(&result);
    for expected in ["steps", "heap_bytes"] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }
}

#[test]
fn after_form_equals_offers_bang_attribute_and_derive() {
    let result = at("@supermacro(form = <|>)\nfunc answer() {}\n");
    let names = labels(&result);
    for expected in ["bang", "attribute", "derive"] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }
}

#[test]
fn inside_helper_offers_the_helper_snippet() {
    let result = at("@supermacro(helper(<|>))\nfunc answer() {}\n");
    let helper = find_kind(&result, "helper", CompletionKind::Snippet);
    assert_eq!(helper.insert.text(), "@$0");
}

#[test]
fn a_closed_supermacro_attribute_does_not_offer_argument_keys() {
    let result = at("@supermacro(form = bang)\nfunc answer() {}\n<|>");
    let names = labels(&result);
    for unexpected in ["api", "capabilities", "budget", "form", "helper"] {
        assert!(
            !names.contains(&unexpected),
            "{unexpected} is not offered after the attribute closes: {names:?}"
        );
    }
}

#[test]
fn an_unfinished_supermacro_signature_sees_the_macro_prelude() {
    let result = in_macro_prelude("@supermacro\nfunc answer(input: Invocation) -> <|>\n");
    let names = labels(&result);
    for expected in ["Invocation", "Outcome", "Expr", "Decl", "Ty"] {
        assert!(names.contains(&expected), "{expected}: {names:?}");
    }
}

#[test]
fn a_completed_supermacro_does_not_leak_into_the_next_item() {
    let result = in_macro_prelude(
        "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  Outcome::Ok(Expansion::of(quote_text(\"42\")))\n}\n<|>",
    );
    let names = labels(&result);
    for unexpected in ["Invocation", "Outcome", "Expr", "Decl", "Ty"] {
        assert!(
            !names.contains(&unexpected),
            "{unexpected} does not leak past the macro: {names:?}"
        );
    }
}

/// Completes `source` next to a standard-library macro prelude.
fn in_macro_prelude(source: &str) -> CompletionResult {
    let (text, offset) = split(source);
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let supermacro = open(&mut host, "/core/supermacro.sl", "module supermacro;\n");
    let prelude = open(
        &mut host,
        "/core/prelude.sl",
        "module supermacro::prelude;\npublic struct Invocation { a: usize }\npublic struct Outcome<T> { value: T }\npublic struct Expr { a: usize }\npublic struct Decl { kind: usize }\npublic struct Ty { name: usize }\n",
    );
    let mut core = package("core", &[supermacro, prelude]);
    core.exposed.push(vec!["supermacro".to_owned()]);
    core.exposed
        .push(vec!["supermacro".to_owned(), "prelude".to_owned()]);
    core.stdlib = true;
    let main = open(&mut host, "/ws/main.sl", &text);
    let mut app = package("app", &[main]);
    // `use core::..` resolves through a dependency, exactly as the real
    // manifest declares it.
    app.dependencies = vec![Dependency {
        alias: "core".to_owned(),
        package: 0,
    }];
    host.set_project(Project {
        packages: vec![core, app],
        primary: 1,
    })
    .expect("the project is valid");
    host.snapshot()
        .completion(
            main,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text")
}

/// Completes `source` in a package whose configuration `configure` edits.
fn with_cfg(source: &str, configure: impl FnOnce(&mut Package)) -> CompletionResult {
    let (text, offset) = split(source);
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, "/ws/main.sl", &text);
    let mut package = package("app", &[file]);
    configure(&mut package);
    host.set_project(Project {
        packages: vec![package],
        primary: 0,
    })
    .expect("the project is valid");
    host.snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text")
}

#[test]
fn cfg_values_come_from_the_package() {
    let os = with_cfg("@cfg(target.os == \"<|>\")\nfunc main() {}\n", |package| {
        package.cfg.target_os = "linux".to_owned();
    });
    assert!(labels(&os).contains(&"linux"), "{:?}", labels(&os));

    let arch = with_cfg(
        "@cfg(target.arch == \"<|>\")\nfunc main() {}\n",
        |package| {
            package.cfg.target_arch = "x86_64".to_owned();
        },
    );
    assert!(labels(&arch).contains(&"x86_64"), "{:?}", labels(&arch));

    let target_env = with_cfg("@cfg(target.env == \"<|>\")\nfunc main() {}\n", |package| {
        package.cfg.target_env = "musl".to_owned();
    });
    assert!(
        labels(&target_env).contains(&"musl"),
        "{:?}",
        labels(&target_env)
    );

    let width = with_cfg(
        "@cfg(target.pointer_width == <|>)\nfunc main() {}\n",
        |package| {
            package.cfg.pointer_width = 64;
        },
    );
    assert!(labels(&width).contains(&"64"), "{:?}", labels(&width));

    let features = with_cfg("@cfg(feature(\"<|>\"))\nfunc main() {}\n", |package| {
        package.cfg.features.insert("std".to_owned());
    });
    assert!(
        labels(&features).contains(&"std"),
        "{:?}",
        labels(&features)
    );

    let names = with_cfg("@cfg(env(\"<|>\"))\nfunc main() {}\n", |package| {
        package.cfg.env.insert("HOME".to_owned(), "any".to_owned());
    });
    assert!(labels(&names).contains(&"HOME"), "{:?}", labels(&names));
}

#[test]
fn a_generic_parameter_and_self_are_types() {
    let generic = at("func identity<T>(value: <|>) -> T { value }\n");
    assert!(labels(&generic).contains(&"T"), "{:?}", labels(&generic));

    let self_type =
        at("struct Point { x: i32 }\nimpl Point {\n  func make() -> <|> { Point { x: 0 } }\n}\n");
    assert!(
        labels(&self_type).contains(&"Self"),
        "{:?}",
        labels(&self_type)
    );
}

#[test]
fn generic_arguments_offer_types() {
    for annotation in ["Holder::<i<|>>", "Holder<i<|>>"] {
        let source = format!(
            "struct Holder<T> {{ value: T }}\nfunc main() {{\n  let holder: {annotation}\n}}\n"
        );
        let result = at(&source);
        assert!(
            labels(&result).contains(&"i32"),
            "{annotation}: {:?}",
            labels(&result)
        );
    }
}

#[test]
fn self_offers_a_trait_associated_type() {
    let result = at("trait HasItem {\n  type Item;\n  func get() -> Self::<|>\n}\n");
    assert!(labels(&result).contains(&"Item"), "{:?}", labels(&result));
}

#[test]
fn root_names_the_current_package() {
    let result = in_package(&[
        "module app;\npublic func build() {}\n",
        "func main() {\n  root::<|>\n}\n",
    ]);
    assert!(labels(&result).contains(&"app"), "{:?}", labels(&result));
}

#[test]
fn a_dependency_alias_and_a_reexported_module_alias_resolve() {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let (text, offset) = split("func main() {\n  dep::<|>\n}\n");
    let main = open(&mut host, "/ws/main.sl", &text);
    let dependency = open(&mut host, "/dep/lib.sl", "public func remote() {}\n");
    let mut main_package = package("app", &[main]);
    main_package.dependencies.push(Dependency {
        alias: "dep".to_owned(),
        package: 0,
    });
    host.set_project(Project {
        packages: vec![package("dep", &[dependency]), main_package],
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
        .expect("the fixture has text");
    assert!(labels(&result).contains(&"remote"), "{:?}", labels(&result));

    let reexported = in_package(&[
        "module app::util;\npublic func helper() {}\n",
        "use app::util as tools;\nfunc main() {\n  tools::<|>\n}\n",
    ]);
    assert!(
        labels(&reexported).contains(&"helper"),
        "{:?}",
        labels(&reexported)
    );
}

#[test]
fn a_macro_invocation_in_item_position_offers_macro_names() {
    let result = at("macro emit -> item { () => {} }\nemit!<|>\n");
    assert!(labels(&result).contains(&"emit"), "{:?}", labels(&result));
}

#[test]
fn a_reexport_appears_in_a_module_path() {
    let result = in_package_with(
        &[
            "module shared;\npublic struct Thing { x: i32 }\n",
            "module api;\npublic use shared::Thing as Alias;\n",
            "use api::<|>;\n",
        ],
        &["api", "shared"],
    );
    assert_eq!(find(&result, "Alias").kind, CompletionKind::Struct);
}

#[test]
fn a_prelude_reexport_is_in_scope() {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let (text, offset) = split("func main() {\n  <|>\n}\n");
    let main = open(&mut host, "/ws/main.sl", &text);
    let prelude = open(
        &mut host,
        "/core/prelude.sl",
        "module prelude;\npublic use support::answer;\n",
    );
    let support = open(
        &mut host,
        "/core/support.sl",
        "module support;\npublic func answer() -> i32 { 42 }\n",
    );
    let mut core = package("core", &[prelude, support]);
    core.exposed.push(vec!["support".to_owned()]);
    core.exposed.push(vec!["prelude".to_owned()]);
    let mut app = package("app", &[main]);
    app.prelude = Some(Prelude {
        package: 0,
        module: vec!["prelude".to_owned()],
    });
    host.set_project(Project {
        packages: vec![core, app],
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
        .expect("the fixture has text");
    assert!(labels(&result).contains(&"answer"), "{:?}", labels(&result));
}

/// Completes `source` in a package whose prelude re-exports a `String` type
/// with an inherent constructor and a macro.
fn in_stdlib_prelude(source: &str) -> CompletionResult {
    in_stdlib_prelude_full(source, CompletionOptions::default())
}

/// Completes `source` in the standard-library prelude fixture.
fn in_stdlib_prelude_full(source: &str, options: CompletionOptions) -> CompletionResult {
    let (host, main, offset) = in_stdlib_prelude_host(source);
    host.snapshot()
        .completion(main, offset, options, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the fixture has text")
}

/// Opens the standard-library prelude fixture and returns the host and caret.
fn in_stdlib_prelude_host(source: &str) -> (AnalysisHost, FileId, u32) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let prelude = open(
        &mut host,
        "/core/prelude.sl",
        "module prelude;\npublic use string::String;\npublic use matches::matches;\npublic use io::println;\n",
    );
    let io = open(
        &mut host,
        "/core/io.sl",
        "module io;\n@supermacro(budget(steps = 1000))\npublic func println(input: Invocation) -> Outcome<Expr> {\n  Outcome::Err(FormatError::Unsupported)\n}\n",
    );
    let string = open(
        &mut host,
        "/core/string.sl",
        "module string;\n/// The string type.\npublic struct String { bytes: usize }\nimpl String {\n  public func new() -> String { String { bytes: 0 } }\n}\n",
    );
    let matches = open(
        &mut host,
        "/core/matches.sl",
        "module matches;\npublic macro matches -> expr {\n  ($value:expr, $pattern:pat) => match $value { $pattern => true, _ => false };\n}\n",
    );
    let mut core = package("core", &[prelude, string, matches, io]);
    for module in ["prelude", "string", "matches", "io"] {
        core.exposed.push(vec![module.to_owned()]);
    }
    core.stdlib = true;
    let (text, offset) = split(source);
    let main = open(&mut host, "/ws/main.sl", &text);
    let mut app = package("app", &[main]);
    app.prelude = Some(Prelude {
        package: 0,
        module: vec!["prelude".to_owned()],
    });
    host.set_project(Project {
        packages: vec![core, app],
        primary: 1,
    })
    .expect("the project is valid");
    (host, main, offset)
}

#[test]
fn a_prelude_type_offers_the_associated_functions_of_its_impls() {
    let result = in_stdlib_prelude("func main() {\n  String::<|>\n}\n");
    assert_eq!(find(&result, "new").kind, CompletionKind::Function);
}

#[test]
fn a_prelude_supermacro_is_offered_with_its_bang() {
    let result = in_stdlib_prelude("func main() {\n  printl<|>\n}\n");
    let item = find(&result, "println");
    assert_eq!(item.kind, CompletionKind::Macro);
    assert_eq!(item.insert.text(), "println!($0)");
    assert_eq!(
        labels(&result)
            .iter()
            .filter(|label| **label == "println")
            .count(),
        1,
        "the plain call form is not offered: {:?}",
        labels(&result)
    );
}

#[test]
fn an_imported_supermacro_is_offered_with_its_bang() {
    let result = in_stdlib_prelude("use io::println;\nfunc main() {\n  printl<|>\n}\n");
    let item = find(&result, "println");
    assert_eq!(item.kind, CompletionKind::Macro);
    assert_eq!(item.insert.text(), "println!($0)");
}

#[test]
fn a_prelude_macro_is_offered_at_an_invocation() {
    let result = in_stdlib_prelude("func main() {\n  matches!<|>\n}\n");
    assert!(
        labels(&result).contains(&"matches"),
        "{:?}",
        labels(&result)
    );
}

#[test]
fn a_callable_inserts_a_call_snippet() {
    let free = at("func helper() {}\nfunc main() {\n  hel<|>\n}\n");
    assert_eq!(find(&free, "helper").insert.text(), "helper($0)");

    let associated = at(
        "struct Point { x: i32 }\nimpl Point {\n  func origin() -> Point { Point { x: 0 } }\n}\nfunc main() {\n  Point::or<|>\n}\n",
    );
    assert_eq!(find(&associated, "origin").insert.text(), "origin($0)");

    let method = at(
        "struct Point { x: i32 }\nimpl Point {\n  func get(self: *Point) -> i32 { (*self).x }\n}\nfunc main(point: *Point) {\n  point.get<|>\n}\n",
    );
    assert_eq!(find(&method, "get").insert.text(), "get($0)");

    let intrinsic = at("func main(value: *str) {\n  value.len<|>\n}\n");
    assert_eq!(find(&intrinsic, "len").insert.text(), "len($0)");

    let separator = at(
        "struct Point { x: i32 }\nimpl Point {\n  func origin() -> Point { Point { x: 0 } }\n}\nfunc main() {\n  let point = Point:or<|>\n}\n",
    );
    assert_eq!(find(&separator, "origin").insert.text(), "::origin($0)");

    let plain = at_with(
        "func helper() {}\nfunc main() {\n  <|>\n}\n",
        CompletionOptions {
            snippets: false,
            ..CompletionOptions::default()
        },
    );
    assert_eq!(find(&plain, "helper").insert.text(), "helper");
}

#[test]
fn keywords_follow_their_positions() {
    let otherwise = at("func main() {\n  if true { }\n  <|>\n}\n");
    assert!(
        labels(&otherwise).contains(&"else"),
        "{:?}",
        labels(&otherwise)
    );
    let iteration = at("func main() {\n  for item <|>\n}\n");
    assert!(
        labels(&iteration).contains(&"in"),
        "{:?}",
        labels(&iteration)
    );
    let cast = at("func main() {\n  let value = item <|>\n}\n");
    assert!(labels(&cast).contains(&"as"), "{:?}", labels(&cast));
}

/// Opens one source and returns the host, the caret file, and the offset.
fn at_host(source: &str) -> (AnalysisHost, FileId, u32) {
    let (text, offset) = split(source);
    let (host, file) = host(&text);
    (host, file, offset)
}

#[test]
fn a_declaration_carries_detail_label_details_and_a_target() {
    let source =
        "/// Adds one.\nfunc helper(value: i32) -> i32 { value }\nfunc main() {\n  <|>\n}\n";
    let (host, file, offset) = at_host(source);
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let helper = find(&result, "helper");
    let detail = helper.detail.as_deref().expect("a signature is shown");
    assert!(detail.starts_with("func helper"), "{detail}");
    let label = helper
        .label_detail
        .as_ref()
        .expect("label details are populated");
    assert_eq!(label.detail.as_deref(), Some(detail));
    assert_eq!(label.description.as_deref(), Some("function · root"));
    let target = helper.target.as_ref().expect("resolve has a target");
    assert!(target.path.ends_with("main.sl"), "{}", target.path);
    let start = target.range.start as usize;
    let end = target.range.end as usize;
    assert_eq!(&source[start..end], "helper");
    assert_eq!(helper.origin, CompletionOrigin::CurrentFile);
}

#[test]
fn a_deprecated_declaration_is_marked_and_its_detail_names_the_release() {
    let result =
        at("@deprecated(since: \"1.0\")\npublic func old() {}\nfunc main() {\n  ol<|>\n}\n");
    let item = find(&result, "old");
    assert!(item.deprecated);
    assert!(
        item.detail
            .as_deref()
            .is_some_and(|detail| detail.starts_with("deprecated since 1.0")),
        "{:?}",
        item.detail
    );
}

#[test]
fn keywords_snippets_and_builtins_carry_their_kind_description() {
    let result = at("func main() {\n  <|>\n}\n");
    assert_eq!(
        find(&result, "if")
            .label_detail
            .as_ref()
            .and_then(|detail| detail.description.as_deref()),
        Some("keyword")
    );
    assert_eq!(
        find_kind(&result, "match", CompletionKind::Snippet)
            .label_detail
            .as_ref()
            .and_then(|detail| detail.description.as_deref()),
        Some("snippet")
    );
    assert_eq!(
        find(&result, "len")
            .label_detail
            .as_ref()
            .and_then(|detail| detail.description.as_deref()),
        Some("builtin")
    );
}

#[test]
fn origins_distinguish_the_current_file_and_the_stdlib() {
    let local = at("func helper() {}\nfunc main() {\n  <|>\n}\n");
    assert_eq!(find(&local, "helper").origin, CompletionOrigin::CurrentFile);

    let stdlib = in_stdlib_prelude("func main() {\n  Str<|>\n}\n");
    assert_eq!(find(&stdlib, "String").origin, CompletionOrigin::Stdlib);
}

#[test]
fn inline_docs_cover_the_current_file_only() {
    let options = CompletionOptions {
        inline_docs: true,
        ..CompletionOptions::default()
    };
    let local = at_with(
        "/// The local docs.\nfunc helper() {}\nfunc main() {\n  <|>\n}\n",
        options,
    );
    assert!(
        find(&local, "helper")
            .documentation
            .as_deref()
            .is_some_and(|docs| docs.contains("The local docs."))
    );

    let stdlib = in_stdlib_prelude_full("func main() {\n  Str<|>\n}\n", options);
    assert!(
        find(&stdlib, "String").documentation.is_none(),
        "a declaration outside the file is resolved, not embedded"
    );
}

#[test]
fn a_completion_target_resolves_the_declaration_docs() {
    let (host, file, offset) = in_package_host(
        &[
            "module app::util;\n/// Adds one.\npublic func helper() -> i32 { 1 }\n",
            "func main() {\n  hel<|>\n}\n",
        ],
        &[],
    );
    let snapshot = host.snapshot();
    let result = snapshot
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let target = find(&result, "helper")
        .target
        .clone()
        .expect("resolve has a target");
    let docs = snapshot
        .resolve_completion(&target, &CancellationToken::new())
        .expect("resolve succeeds")
        .expect("the declaration has docs");
    assert!(docs.contains("Adds one."), "{docs}");

    let mut wrong = target.clone();
    wrong.range.start += 1;
    assert!(
        snapshot
            .resolve_completion(&wrong, &CancellationToken::new())
            .expect("resolve succeeds")
            .is_none()
    );
}

#[test]
fn a_field_target_resolves_its_docs() {
    let (host, file, offset) = at_host(
        "struct Point {\n  /// The x coordinate.\n  public x: i32,\n}\nfunc main() {\n  let point = Point { <|> }\n}\n",
    );
    let snapshot = host.snapshot();
    let result = snapshot
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let target = find(&result, "x")
        .target
        .clone()
        .expect("resolve has a target");
    let docs = snapshot
        .resolve_completion(&target, &CancellationToken::new())
        .expect("resolve succeeds")
        .expect("the field has docs");
    assert!(docs.contains("The x coordinate."), "{docs}");
}

#[test]
fn an_unknown_resolve_target_answers_nothing() {
    let (host, _file, _) = at_host("func main() {\n  <|>\n}\n");
    let snapshot = host.snapshot();
    let missing = seal_ide::CompletionTarget {
        path: "/ws/missing.sl".to_owned(),
        range: seal_vfs::TextRange::new(0, 1),
    };
    assert!(
        snapshot
            .resolve_completion(&missing, &CancellationToken::new())
            .expect("resolve succeeds")
            .is_none()
    );
    let unknown_path = seal_ide::CompletionTarget {
        path: "not an absolute path".to_owned(),
        range: seal_vfs::TextRange::new(0, 1),
    };
    assert!(
        snapshot
            .resolve_completion(&unknown_path, &CancellationToken::new())
            .expect("resolve succeeds")
            .is_none()
    );
}

#[test]
fn an_unimported_name_adds_the_shortest_import_edit() {
    let result = in_package(&[
        "module app::util;\npublic func helper() {}\n",
        "func main() {\n  hel<|>\n}\n",
    ]);
    let item = find(&result, "helper");
    assert_eq!(item.origin, CompletionOrigin::Workspace);
    assert_eq!(item.filter_text, "app::util::helper");
    assert_eq!(
        item.label_detail
            .as_ref()
            .and_then(|detail| detail.description.as_deref()),
        Some("function · app::util")
    );
    let edit = item
        .additional_edits
        .first()
        .expect("the item imports the name");
    assert_eq!(edit.text, "use app::util::helper;\n");
    assert_eq!(edit.range.start, 0);
}

#[test]
fn a_shortest_and_lexicographic_path_wins() {
    let shortest = in_package(&[
        "module app::alpha;\npublic func helper() {}\n",
        "module app::alpha::nested;\npublic func helper() {}\n",
        "func main() {\n  hel<|>\n}\n",
    ]);
    assert_eq!(
        find(&shortest, "helper")
            .additional_edits
            .first()
            .map(|edit| edit.text.as_str()),
        Some("use app::alpha::helper;\n")
    );

    let tie = in_package(&[
        "module app::beta;\npublic func helper() {}\n",
        "module app::alpha;\npublic func helper() {}\n",
        "func main() {\n  hel<|>\n}\n",
    ]);
    assert_eq!(
        find(&tie, "helper")
            .additional_edits
            .first()
            .map(|edit| edit.text.as_str()),
        Some("use app::alpha::helper;\n")
    );
}

#[test]
fn an_unimported_variant_adds_an_import_and_keeps_the_enum_qualifier() {
    let result = in_package(&[
        "module app::shape;\npublic enum Shape { Circle, Square }\n",
        "func main() {\n  Circ<|>\n}\n",
    ]);
    let item = find(&result, "Circle");
    assert_eq!(item.kind, CompletionKind::Variant);
    assert_eq!(item.insert.text(), "Shape::Circle");
    assert_eq!(item.filter_text, "app::shape::Circle");
    assert_eq!(
        item.additional_edits.first().map(|edit| edit.text.as_str()),
        Some("use app::shape::Circle;\n"),
        "{item:?}"
    );
}

#[test]
fn a_bound_name_does_not_produce_an_import_edit() {
    let result = in_package(&[
        "module app::util;\npublic func helper() {}\n",
        "func main() {\n  let helper = 1;\n  hel<|>\n}\n",
    ]);
    let item = find(&result, "helper");
    assert_eq!(item.origin, CompletionOrigin::CurrentFile);
    assert!(item.additional_edits.is_empty(), "{item:?}");
}

#[test]
fn private_names_are_not_auto_imported_and_internal_ones_are() {
    let private = in_package(&[
        "module app::util;\nprivate func hidden() {}\n",
        "func main() {\n  hid<|>\n}\n",
    ]);
    assert!(
        !labels(&private).contains(&"hidden"),
        "{:?}",
        labels(&private)
    );

    let internal = in_package(&[
        "module app::util;\ninternal func shared() {}\n",
        "func main() {\n  sha<|>\n}\n",
    ]);
    assert!(
        labels(&internal).contains(&"shared"),
        "{:?}",
        labels(&internal)
    );
}

#[test]
fn a_dependency_name_uses_its_alias() {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let (text, offset) = split("func main() {\n  rem<|>\n}\n");
    let main = open(&mut host, "/ws/main.sl", &text);
    let dependency = open(&mut host, "/dep/lib.sl", "public func remote() {}\n");
    let mut main_package = package("app", &[main]);
    main_package.dependencies.push(Dependency {
        alias: "dep".to_owned(),
        package: 0,
    });
    host.set_project(Project {
        packages: vec![package("dep", &[dependency]), main_package],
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
        .expect("the fixture has text");
    let item = find(&result, "remote");
    assert_eq!(item.origin, CompletionOrigin::Dependency);
    assert_eq!(
        item.additional_edits.first().map(|edit| edit.text.as_str()),
        Some("use dep::remote;\n")
    );
}

#[test]
fn an_imported_name_has_no_auto_import_edit() {
    let result = in_package(&[
        "module app::util;\npublic func helper() {}\n",
        "use app::util::helper;\nfunc main() {\n  hel<|>\n}\n",
    ]);
    let item = find(&result, "helper");
    assert!(item.additional_edits.is_empty(), "{item:?}");
}

#[test]
fn the_import_lands_after_a_module_declaration() {
    let source = "module app::main;\nfunc main() {\n  hel<|>\n}\n";
    let result = in_package(&["module app::util;\npublic func helper() {}\n", source]);
    let item = find(&result, "helper");
    let edit = item
        .additional_edits
        .first()
        .expect("the item imports the name");
    let semicolon = source.find(';').expect("the module ends in a semicolon") as u32;
    assert_eq!(edit.range.start, semicolon + 1);
    assert_eq!(edit.text, "\nuse app::util::helper;");
}

#[test]
fn crlf_imports_keep_the_file_newline() {
    let result = in_package(&[
        "module app::util;\npublic func helper() {}\n",
        "func main() {\r\n  hel<|>\r\n}\r\n",
    ]);
    let item = find(&result, "helper");
    assert_eq!(
        item.additional_edits.first().map(|edit| edit.text.as_str()),
        Some("use app::util::helper;\r\n")
    );
}

/// Returns the docs a completion item resolves to.
fn resolve_docs(source: &str, label: &str) -> Option<String> {
    let (host, file, offset) = at_host(source);
    let snapshot = host.snapshot();
    let result = snapshot
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let target = find(&result, label).target.clone()?;
    snapshot
        .resolve_completion(&target, &CancellationToken::new())
        .expect("resolve succeeds")
}

#[test]
fn resolve_covers_every_declaration_shape() {
    let method = resolve_docs(
        "struct Point { x: i32 }\nimpl Point {\n  /// Reads x.\n  public func get(self: *Point) -> i32 { (*self).x }\n}\nfunc main(point: *Point) {\n  point.<|>\n}\n",
        "get",
    );
    assert!(method.is_some_and(|docs| docs.contains("Reads x.")));

    let variant = resolve_docs(
        "enum Shape {\n  /// A circle.\n  Circle,\n}\nfunc main() {\n  let value = Shape::<|>\n}\n",
        "Circle",
    );
    assert!(variant.is_some_and(|docs| docs.contains("A circle.")));

    let trait_docs = resolve_docs(
        "/// Draws shapes.\ntrait Draw {\n  func draw(self: *Self);\n}\nfunc main() {\n  <|>\n}\n",
        "Draw",
    );
    assert!(trait_docs.is_some_and(|docs| docs.contains("Draws shapes.")));

    let alias = resolve_docs(
        "struct Point { x: i32 }\n/// A point alias.\ntype Alias = Point;\nfunc main() {\n  <|>\n}\n",
        "Alias",
    );
    assert!(alias.is_some_and(|docs| docs.contains("A point alias.")));

    let constant = resolve_docs(
        "/// The limit.\nconst LIMIT: i32 = 3;\nfunc main() {\n  <|>\n}\n",
        "LIMIT",
    );
    assert!(constant.is_some_and(|docs| docs.contains("The limit.")));

    let stat = resolve_docs(
        "/// The count.\nstatic COUNT: i32 = 0;\nfunc main() {\n  <|>\n}\n",
        "COUNT",
    );
    assert!(stat.is_some_and(|docs| docs.contains("The count.")));

    let macro_docs = resolve_docs(
        "/// Emits.\nmacro emit -> expr { () => 1 }\nfunc main() {\n  <|>\n}\n",
        "emit",
    );
    assert!(macro_docs.is_some_and(|docs| docs.contains("Emits.")));

    let (host, file, offset) = in_stdlib_prelude_host("func main() {\n  Str<|>\n}\n");
    let snapshot = host.snapshot();
    let result = snapshot
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let target = find(&result, "String")
        .target
        .clone()
        .expect("resolve has a target");
    let docs = snapshot
        .resolve_completion(&target, &CancellationToken::new())
        .expect("resolve succeeds")
        .expect("the stdlib declaration has docs");
    assert!(docs.contains("The string type."), "{docs}");
}

#[test]
fn an_undocumented_declaration_resolves_to_nothing() {
    let docs = resolve_docs("func silent() {}\nfunc main() {\n  <|>\n}\n", "silent");
    assert!(docs.is_none(), "{docs:?}");
}

#[test]
fn an_unclosed_block_still_offers_its_locals() {
    let result = at(r#"func main() {
  let local = 1;
  <|>
"#);
    assert!(labels(&result).contains(&"local"), "{:?}", labels(&result));
    assert!(labels(&result).contains(&"if"), "{:?}", labels(&result));
}

#[test]
fn an_incomplete_package_keeps_the_syntactic_names_and_marks_the_list_incomplete() {
    let (text, offset) = split("func main() {\n  let local = 1;\n  <|>\n}\n");
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, "/ws/main.sl", &text);
    let missing = open(&mut host, "/ws/missing.sl", "func gone() {}\n");
    host.set_project(Project {
        packages: vec![package("main", &[file, missing])],
        primary: 0,
    })
    .expect("the project is valid");
    let path = VfsPath::parse("/ws/missing.sl").expect("the path parses");
    let mut batch = ChangeBatch::new();
    batch.push(Change::CloseOverlay { path });
    let change = host.vfs().apply(&batch);
    host.apply_vfs_change(&change);

    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    assert!(labels(&result).contains(&"local"), "{:?}", labels(&result));
    assert!(labels(&result).contains(&"if"), "{:?}", labels(&result));
    assert!(
        result.is_incomplete,
        "a package with a missing input is incomplete"
    );
}

#[test]
fn an_unfinished_use_uses_the_token_scan() {
    let result = in_package(&[
        "module app::util;\npublic func helper() {}\n",
        "use app::util::<|>\n",
    ]);
    assert!(
        labels(&result).contains(&"helper"),
        "the unfinished import still resolves: {:?}",
        labels(&result)
    );
}

#[test]
fn an_unfinished_field_access_offers_the_receiver_members() {
    let result = at(r#"struct Point {
  x: i32,
}
func main() {
  let point = Point { x: 1 };
  point.<|>
}
"#);
    let field = find_kind(&result, "x", CompletionKind::Field);
    assert_eq!(field.insert.text(), "x");
    assert!(!labels(&result).contains(&"local"));
}

#[test]
fn an_unclosed_match_still_offers_the_scrutinee_variants() {
    let result = at(r#"enum Shape {
  Circle,
  Empty,
}
func main(shape: Shape) {
  match shape {
    <|>
"#);
    assert_eq!(find(&result, "Circle").kind, CompletionKind::Variant);
    assert_eq!(find(&result, "Empty").kind, CompletionKind::Variant);
}

#[test]
fn an_unterminated_string_is_suppressed() {
    let result = at("func main() {\n  let value = \"abc<|>");
    assert!(result.items.is_empty(), "{:?}", labels(&result));
    assert!(!result.is_incomplete);
}

#[test]
fn crlf_input_keeps_the_prefix_and_replacement() {
    let source = "func helper() {}\r\nfunc main() {\r\n  let local = 1;\r\n  hel<|>\r\n}\r\n";
    let result = at(source);
    let (text, offset) = split(source);
    let start = text.rfind("hel").expect("the prefix exists") as u32;
    let helper = find(&result, "helper");
    assert_eq!(helper.replace, seal_vfs::TextRange::new(start, offset));
    assert!(helper.insert.text().starts_with("helper"));
}

#[test]
fn astral_characters_keep_the_byte_replacement_range() {
    let source = "func create() {}\nfunc main() {\n  let crab = \"🦀\";\n  cr<|>\n}\n";
    let result = at(source);
    let (text, offset) = split(source);
    let start = text.rfind("cr").expect("the prefix exists") as u32;
    let create = find(&result, "create");
    assert_eq!(create.replace, seal_vfs::TextRange::new(start, offset));
    assert!(create.insert.text().starts_with("create"));
}

#[test]
fn completion_at_eof_uses_the_enclosing_scope() {
    let result = at("func helper() {}\nfunc main() {\n  let local = 1;\n<|>");
    assert!(labels(&result).contains(&"local"), "{:?}", labels(&result));
    assert!(labels(&result).contains(&"helper"), "{:?}", labels(&result));
}

#[test]
fn a_module_with_more_than_the_item_cap_is_truncated() {
    let mut source = String::new();
    for index in 0..600 {
        source.push_str(&format!("func item{index}() {{}}\n"));
    }
    source.push_str("func main() {\n  <|>\n}\n");
    let result = at(&source);
    assert_eq!(result.items.len(), seal_ide::DEFAULT_MAX_ITEMS);
    assert!(result.is_incomplete);
}

#[test]
fn the_candidate_limit_marks_a_small_result_incomplete() {
    let mut source = String::from("func only() {}\n");
    for index in 0..seal_ide::CANDIDATE_LIMIT + 100 {
        source.push_str(&format!("func item{index}() {{}}\n"));
    }
    source.push_str("func main() {\n  onl<|>\n}\n");
    let result = at_with(
        &source,
        CompletionOptions {
            max_items: seal_ide::MAX_ITEMS,
            ..CompletionOptions::default()
        },
    );
    assert!(labels(&result).contains(&"only"), "{:?}", labels(&result));
    assert_eq!(result.items.len(), 1, "the prefix filters the list");
    assert!(
        result.is_incomplete,
        "the candidate cap was reached before filtering"
    );
}

#[test]
fn an_expired_deadline_answers_a_partial_list() {
    let (text, offset) = split("func main() {\n  let local = 1;\n  <|>\n}\n");
    let (host, file) = host(&text);
    let now = std::time::Instant::now();
    let cancel = CancellationToken::new().with_deadlines(
        now.checked_sub(std::time::Duration::from_millis(1)),
        now.checked_add(std::time::Duration::from_secs(60)),
    );
    let result = host
        .snapshot()
        .completion(file, offset, CompletionOptions::default(), &cancel)
        .expect("a deadline is a partial answer, not an error")
        .expect("the fixture has text");
    assert!(result.items.is_empty(), "nothing ran before the deadline");
    assert!(result.is_incomplete);
}

#[test]
fn a_client_cancellation_stops_the_request() {
    let (text, offset) = split("func main() {\n  <|>\n}\n");
    let (host, file) = host(&text);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = host
        .snapshot()
        .completion(file, offset, CompletionOptions::default(), &cancel);
    assert_eq!(result, Err(seal_ide::Cancelled::Requested));
}

#[test]
fn associated_members_complete_after_a_turbofish_base() {
    let result = at(r#"struct Pair<T> { first: T }
impl<T> Pair<T> {
  func make(value: T) -> Pair<T> { Pair { first: value } }
}
func main() {
  Pair::<u8>::<|>
}
"#);
    assert_eq!(find(&result, "make").kind, CompletionKind::Function);
}

#[test]
fn an_expression_after_a_local_offers_names_and_types() {
    let source = r#"struct CString { data: u8 }
impl CString {
  func new() -> CString { CString { data: 0 } }
}
func main() {
  let first = CString::new();
  let second = <|>
}
"#;
    let first = at(source);
    let offered = labels(&first);
    assert!(offered.contains(&"CString"), "types: {offered:?}");
    assert!(offered.contains(&"first"), "locals: {offered:?}");
    // An implementation function is reached through its type, so it is not a
    // free name at a statement start; the caller sees it after `CString::`.
    assert!(!offered.contains(&"new"), "impl functions: {offered:?}");
    // The same position answers the same set every time; a request that loses
    // part of the catalog makes the editor flicker.
    let repeated = at(source);
    assert_eq!(labels(&repeated), offered);
}

#[test]
fn members_complete_after_a_call_of_a_turbofish_associated_function() {
    let result = at(r#"struct Pair<T> { first: T }
impl<T> Pair<T> {
  func make(value: T) -> Pair<T> { Pair { first: value } }
  func get(self: *Pair<T>) -> T { (*self).first }
}
func main() {
  let value = Pair::<i32>::make(1).<|>
}
"#);
    let offered = labels(&result);
    assert!(offered.contains(&"get"), "members: {offered:?}");
}

#[test]
fn members_complete_after_a_plain_associated_call() {
    let result = at(r#"struct Pair { first: i32 }
impl Pair {
  func make(value: i32) -> Pair { Pair { first: value } }
  func get(self: *Pair) -> i32 { (*self).first }
}
func main() {
  let value = Pair::make(1).<|>
}
"#);
    let offered = labels(&result);
    assert!(offered.contains(&"get"), "members: {offered:?}");
}

/// The declarations a supermacro fixture needs, so the only diagnostics are the
/// ones under test.
const MACRO_TYPES: &str = "\
public struct Invocation { a: u64 }
public struct Expr { a: u64 }
public struct Outcome<T> { value: T }
";

#[test]
fn after_the_colon_of_a_signature_entry_offers_every_kind() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(signature(message: <|>))\nfunc info(input: Invocation) -> Outcome<Expr> {{ }}\n"
    );
    let result = at(&source);
    let names = labels(&result);
    for kind in seal_attributes::SignatureKind::ALL {
        assert!(names.contains(&kind.name()), "{}: {names:?}", kind.name());
    }
}

#[test]
fn after_a_signature_kind_offers_the_two_markers() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(signature(args: expr<|>))\nfunc info(input: Invocation) -> Outcome<Expr> {{ }}\n"
    );
    let result = at(&source);
    let names = labels(&result);
    assert!(names.contains(&"*"), "{names:?}");
    assert!(names.contains(&"?"), "{names:?}");
}

#[test]
fn a_type_entry_offers_types_and_not_values() {
    let source = format!(
        "{MACRO_TYPES}\
public struct Widget {{ a: u64 }}
@supermacro(signature(kind: ty))\nfunc build(input: Invocation) -> Outcome<Expr> {{ }}\n\
public func main() {{ build!(<|>) }}\n"
    );
    let result = at(&source);
    let widget = find(&result, "Widget");
    assert_eq!(widget.kind, CompletionKind::Struct);
    assert!(
        !labels(&result).contains(&"main"),
        "a type position offers no values: {:?}",
        labels(&result)
    );
}

#[test]
fn a_pattern_entry_offers_patterns_and_not_values() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(signature(shape: pat))\nfunc pick(input: Invocation) -> Outcome<Expr> {{ }}\n\
public func main() {{\n  let answer = 1;\n  pick!(<|>)\n}}\n"
    );
    let result = at(&source);
    let names = labels(&result);
    assert!(names.contains(&"_"), "{names:?}");
    assert!(
        !names.contains(&"answer"),
        "a pattern position offers no values: {names:?}"
    );
}

#[test]
fn an_expression_entry_offers_values() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(signature(value: expr))\nfunc show(input: Invocation) -> Outcome<Expr> {{ }}\n\
public func main() {{\n  let answer = 1;\n  show!(<|>)\n}}\n"
    );
    let result = at(&source);
    let answer = find(&result, "answer");
    assert_eq!(answer.kind, CompletionKind::Variable);
}

#[test]
fn a_facade_module_reexport_offers_its_items() {
    let (host, file, offset) = stdlib_facade_host("use std::cmp::<|>");
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let names = labels(&result);
    assert!(names.contains(&"Ordering"), "{names:?}");
}

#[test]
fn a_facade_item_reexport_offers_its_items() {
    let (host, file, offset) = stdlib_facade_host("std::io::<|>");
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let names = labels(&result);
    assert!(names.contains(&"ErrorKind"), "{names:?}");
}

#[test]
fn a_facade_associated_constant_keeps_its_type() {
    let (host, file, offset) = stdlib_facade_host("std::io::ErrorKind::NOT_FOUND.<|>");
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    assert_eq!(find(&result, "code").kind, CompletionKind::Field);
}

#[test]
fn an_associated_constant_path_keeps_its_type() {
    let result = at(
        "struct Kind { code: u16 }\nimpl Kind {\n  const NOT_FOUND: Kind = Kind { code: 1 };\n}\nfunc main() { Kind::NOT_FOUND.<|> }",
    );
    assert_eq!(find(&result, "code").kind, CompletionKind::Field);
}

#[test]
fn a_method_return_keeps_its_declaration() {
    let result = at(
        "struct Inner { value: i32 }\nstruct Outer {}\nimpl Outer {\n  public func inner(self: *Outer) -> Inner { Inner { value: 1 } }\n}\nfunc main() {\n  let outer = Outer {};\n  outer.inner().<|>\n}",
    );
    assert_eq!(find(&result, "value").kind, CompletionKind::Field);
}

#[test]
fn a_glob_import_offers_its_variants() {
    let result = in_package(&[
        "module app;\npublic enum Shape { Circle, Square }\n",
        "use app::Shape::*;\nfunc main() {\n  let shape = <|>\n}\n",
    ]);
    let names = labels(&result);
    assert!(names.contains(&"Circle"), "{names:?}");
    assert!(names.contains(&"Square"), "{names:?}");
}

#[test]
fn a_qualified_trait_path_offers_its_associated_types() {
    let result = at(
        "trait Container { type Item; func get(self: *Self) -> Self::Item; }\nfunc read<T: Container>(value: *T) -> <T as Container>::<|>",
    );
    assert!(labels(&result).contains(&"Item"), "{:?}", labels(&result));
}

#[test]
fn a_qualified_generic_trait_path_offers_its_associated_types() {
    let result = at(
        "trait Container<T> { type Item; }\nfunc read<U: Container<i32>>(value: *U) -> <U as Container<i32>>::<|>",
    );
    assert!(labels(&result).contains(&"Item"), "{:?}", labels(&result));
}

#[test]
fn a_literal_chain_keeps_its_result_type() {
    let (host, file, offset) =
        stdlib_parse_host("func main() { \"42\".parse::<u128>().unwrap().<|> }");
    let result = host
        .snapshot()
        .completion(
            file,
            offset,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the fixture has text");
    let names = labels(&result);
    assert!(names.contains(&"count_ones"), "{names:?}");
    assert!(!names.contains(&"as_bytes"), "{names:?}");
}

#[test]
fn a_format_hole_offers_the_calls_field_labels() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(signature(message: format, args: expr*, fields: field*))\n\
func format(input: Invocation) -> Outcome<Expr> {{ }}\n\
public func main() {{\n  format!(\"{{<|>}}\", 1, count = 2, name = 3)\n}}\n"
    );
    let result = at(&source);
    let names = labels(&result);
    assert!(names.contains(&"count"), "{names:?}");
    assert!(names.contains(&"name"), "{names:?}");
    assert!(
        !names.contains(&"args"),
        "only the written fields are offered: {names:?}"
    );
}

#[test]
fn destructuring_patterns_offer_variants_and_destructured_locals() {
    let variants_result = at(
        "enum Shape { Circle, Empty }\nfunc main(shape: Shape) {\n  let <|> = shape else { return; };\n}\n",
    );
    let variants = labels(&variants_result);
    assert!(variants.contains(&"Circle"), "{variants:?}");
    assert!(variants.contains(&"Empty"), "{variants:?}");

    let locals_result = at(
        "enum Maybe { Some(i32), None }\nfunc main(maybe: Maybe) {\n  let Maybe::Some(value) = maybe else { return; };\n  let Point { left, right } = point;\n  <|>\n}\n",
    );
    let locals = labels(&locals_result);
    assert!(locals.contains(&"value"), "{locals:?}");
    assert!(locals.contains(&"left"), "{locals:?}");
    assert!(locals.contains(&"right"), "{locals:?}");
}
