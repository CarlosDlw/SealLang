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
            .any(|item| item.insert.text() == "self: *${1:Self}"),
        "the shared receiver snippet is offered"
    );
    assert!(
        result
            .items
            .iter()
            .any(|item| item.insert.text() == "self: *mut ${1:Self}"),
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
    assert!(!result.is_incomplete);
}
