//! Behavior tests for the editor-neutral inlay hint model.

use std::sync::Arc;

use seal_ide::{
    AnalysisHost, CancellationToken, Edition, InlayHint, InlayHintCategory, InlayHints, Package,
    PackageFile, Project,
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

fn package(files: &[FileId]) -> Project {
    Project {
        packages: vec![Package {
            name: "main".to_owned(),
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
        }],
        primary: 0,
    }
}

fn host(source: &str) -> (AnalysisHost, FileId) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, "/ws/main.sl", source);
    host.set_project(package(&[file]))
        .expect("the project is valid");
    (host, file)
}

fn hints(source: &str) -> InlayHints {
    let (host, file) = host(source);
    host.snapshot()
        .inlay_hints(file, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the file has text")
}

fn has(hints: &[InlayHint], category: InlayHintCategory, label: &str) -> bool {
    hints
        .iter()
        .any(|hint| hint.category == category && hint.label == label)
}

#[test]
fn a_default_file_produces_all_four_categories() {
    let source = r#"func add(left: i32, right: i32) -> i32 { left + right }
func identity<T>(value: T) -> T { value }
func apply<F: Fn(i32) -> i32>(f: F) -> i32 { f(1) }
func unit() {}
struct Pair<T, U> { first: T, second: U }
impl<T> Pair<T, T> {
  func mixed<U>(self: *Pair<T, T>, second: U) -> Pair<T, U> {
    Pair { first: (*self).first, second: second }
  }
}
func main() -> i32 {
  let base = 1;
  let total = add(base, 2);
  let inferred = identity(base);
  let explicit: i32 = identity::<i32>(3);
  let pair = Pair { first: base, second: base };
  let combined = pair.mixed(4);
  let related = apply(|value| value + base);
  let annotated = |value: i32| -> i32 { value };
  total + inferred + explicit + combined.second + related + annotated(1)
}
"#;
    let result = hints(source);
    assert!(result.complete, "a complete package is marked complete");
    let hints = result.hints;

    assert!(has(&hints, InlayHintCategory::Type, ": i32"));
    assert!(has(&hints, InlayHintCategory::Parameter, "left:"));
    assert!(has(&hints, InlayHintCategory::Parameter, "right:"));
    assert!(has(&hints, InlayHintCategory::Parameter, "value:"));
    assert!(has(&hints, InlayHintCategory::Parameter, "second:"));
    assert!(has(&hints, InlayHintCategory::Generic, "::<i32>"));
    assert!(
        !has(&hints, InlayHintCategory::Generic, "::<i32, i32>"),
        "a generic method shows only its own arguments, not the impl arguments: {hints:?}"
    );
    assert!(has(&hints, InlayHintCategory::Return, "-> i32"));
    assert!(
        hints
            .windows(2)
            .all(|pair| pair[0].offset <= pair[1].offset),
        "hints are in source order: {hints:?}"
    );
    let mut keys = hints
        .iter()
        .map(|hint| (hint.offset, hint.label.as_str()))
        .collect::<Vec<_>>();
    keys.dedup();
    assert_eq!(keys.len(), hints.len(), "hints are unique: {hints:?}");

    let returns = hints
        .iter()
        .filter(|hint| hint.category == InlayHintCategory::Return)
        .collect::<Vec<_>>();
    assert_eq!(
        returns.len(),
        1,
        "only the inferred closure return is shown: {returns:?}"
    );

    let explicit = source.find("explicit:").expect("the binding exists") + "explicit".len();
    assert!(
        !hints
            .iter()
            .any(|hint| hint.category == InlayHintCategory::Type && hint.offset == explicit as u32),
        "an explicit binding type is not repeated"
    );
    let explicit_call = source
        .find("identity::<i32>")
        .expect("the explicit call exists")
        + "identity::<i32>".len();
    assert!(
        !hints
            .iter()
            .any(|hint| hint.category == InlayHintCategory::Generic
                && hint.offset == explicit_call as u32),
        "an explicit generic argument list is not repeated"
    );
    let annotated = source.find("annotated =").expect("the binding exists");
    assert!(
        !hints
            .iter()
            .any(|hint| hint.category == InlayHintCategory::Return
                && hint.offset >= annotated as u32),
        "an explicit closure return is not repeated"
    );
}

#[test]
fn inferred_const_generic_arguments_are_shown() {
    let source = r#"struct Buffer<const N: usize> { data: [u8; N] }
func length<const N: usize>(buffer: Buffer<N>) -> usize { N }
func caller(buffer: Buffer<3>) -> usize { length(buffer) }
"#;
    let result = hints(source);
    assert!(
        has(&result.hints, InlayHintCategory::Generic, "::<3>"),
        "the inferred const argument is shown: {:?}",
        result.hints
    );
}

#[test]
fn redundant_arguments_and_misleading_names_are_filtered() {
    let source = r#"func echo(value: i32) -> i32 { value }
func set_value(value: i32) -> i32 { value }
func f(x: i32) -> i32 { x }
func main() -> i32 {
  let value = 1;
  let a = echo(value);
  let b = set_value(1);
  let c = f(1);
  a + b + c
}
"#;
    let result = hints(source);
    assert_eq!(
        result
            .hints
            .iter()
            .filter(|hint| hint.category == InlayHintCategory::Parameter)
            .count(),
        0,
        "redundant, callee-token, and single-character parameters are skipped: {:?}",
        result.hints
    );
}

#[test]
fn pattern_bindings_get_type_hints() {
    let source = r#"func choose(values: [i32; 3]) -> i32 {
  let mut total = 0;
  for item in values {
    total = total + item;
  }
  match values[0] {
    value => value,
  }
}
"#;
    let result = hints(source);
    let type_hints = result
        .hints
        .iter()
        .filter(|hint| hint.category == InlayHintCategory::Type)
        .collect::<Vec<_>>();
    assert!(
        type_hints.len() >= 3,
        "the loop and match bindings are inferred: {type_hints:?}"
    );
}

#[test]
fn reference_pattern_bindings_get_inferred_type_hints() {
    let source = r#"func choose(value: *mut i32) -> i32 {
  match value {
    &mut ref mut alias => *alias,
  }
}
"#;
    let result = hints(source);
    assert!(
        has(&result.hints, InlayHintCategory::Type, ": *mut i32"),
        "the explicit reference binding is inferred: {:?}",
        result.hints
    );
}

#[test]
fn macro_generated_bindings_and_calls_are_not_hinted() {
    let source = r#"macro two_bindings -> stmt { () => { let left = 3; let right = 4; } }
macro run -> stmt { () => { identity(2); } }
func identity<T>(value: T) -> T { value }
func main() {
  two_bindings!();
  run!();
}
"#;
    let result = hints(source);
    assert!(
        result.hints.is_empty(),
        "generated bindings and calls do not produce hints: {:?}",
        result.hints
    );
}

#[test]
fn long_labels_and_generated_names_are_skipped() {
    let source = r#"struct ThisTypeNameIsDefinitelyLongerThanFortyThreeCharactersForSure { }
func make() -> ThisTypeNameIsDefinitelyLongerThanFortyThreeCharactersForSure {
  ThisTypeNameIsDefinitelyLongerThanFortyThreeCharactersForSure { }
}
func consume(a_parameter_name_that_is_longer_than_thirty_two_units: i32) {}
func broken(value) -> i32 { let bad = ; value }
func main() -> i32 {
  let value = make();
  consume(1);
  broken(2)
}
"#;
    let result = hints(source);
    assert!(
        !result
            .hints
            .iter()
            .any(|hint| { hint.label.contains("<error>") || hint.label.contains("TyKind") }),
        "internal or error types are not rendered: {:?}",
        result.hints
    );
    assert!(
        !result.hints.iter().any(|hint| {
            hint.label
                .contains("ThisTypeNameIsDefinitelyLongerThanFortyThreeCharactersForSure")
        }),
        "a type label over the cap is skipped: {:?}",
        result.hints
    );
    assert!(
        !result.hints.iter().any(|hint| {
            hint.category == InlayHintCategory::Parameter
                && hint
                    .label
                    .starts_with("a_parameter_name_that_is_longer_than_thirty_two_units")
        }),
        "a parameter label over the cap is skipped: {:?}",
        result.hints
    );
    assert!(
        result.hints.iter().all(|hint| {
            !hint.label.contains(['\n', '\r', '\t'])
                && match hint.category {
                    InlayHintCategory::Parameter => hint.label.encode_utf16().count() <= 32,
                    _ => hint.label.encode_utf16().count() <= 43,
                }
        }),
        "all labels are single-line and capped: {:?}",
        result.hints
    );
}

#[test]
fn the_hint_list_is_capped() {
    let mut source = String::from("func main() {\n");
    for index in 0..10_050 {
        source.push_str(&format!("  let value{index} = {index};\n"));
    }
    source.push_str("}\n");
    let result = hints(&source);
    assert_eq!(
        result.hints.len(),
        10_000,
        "the file-level hint cap bounds the answer"
    );
}

#[test]
fn a_file_outside_the_project_is_complete_with_no_hints() {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(
        &mut host,
        "/ws/loose.sl",
        "func main() -> i32 { let value = 1; value }\n",
    );
    let result = host
        .snapshot()
        .inlay_hints(file, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the file has text");
    assert!(result.complete);
    assert!(result.hints.is_empty());
}

#[test]
fn an_incomplete_package_is_not_a_transient_empty_answer() {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let present = open(&mut host, "/ws/present.sl", "func present() {}\n");
    let missing = VfsPath::parse("/ws/missing.sl").expect("path parses");
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetFile {
        path: missing.clone(),
        state: seal_vfs::FileState::Absent,
    });
    let change = host.vfs().apply(&batch);
    let missing = change
        .vfs
        .file_id(&missing)
        .expect("the absent path is registered");
    host.apply_vfs_change(&change);
    host.set_project(package(&[present, missing]))
        .expect("the project is valid");

    let result = host
        .snapshot()
        .inlay_hints(present, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the file has text");
    assert!(
        !result.complete,
        "an incomplete package must be retryable, not a complete empty answer"
    );
    assert!(result.hints.is_empty());
}

#[test]
fn an_associated_constant_read_gets_the_declared_type() {
    let result = hints(
        "public trait Limit {\n  const MAX: i32;\n}\npublic struct Counter { hits: i32 }\nimpl Limit for Counter {\n  const MAX: i32 = 42;\n}\nimpl Counter {\n  const SIZE: usize = 7;\n}\nfunc main() {\n  let limit = Counter::MAX;\n  let size = Counter::SIZE;\n}\n",
    );
    assert!(has(&result.hints, InlayHintCategory::Type, ": i32"));
    assert!(has(&result.hints, InlayHintCategory::Type, ": usize"));
}

#[test]
fn a_host_operation_declared_by_another_package_has_a_signature() {
    // A `@host` declaration has no body, so its signature comes from the
    // declaration alone; a body that calls it must find that signature even
    // though the declaration lives in another package.
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let core = open(
        &mut host,
        "/ws/core.sl",
        "@host(\"token.len\")\npublic func token_len(stream: usize) -> usize;\n",
    );
    let main = open(
        &mut host,
        "/ws/main.sl",
        "use core::token_len;\n\nfunc main() {\n  let length = token_len(3);\n  let _ = length;\n}\n",
    );
    host.set_project(Project {
        packages: vec![
            Package {
                name: "core".to_owned(),
                edition: Edition::CURRENT,
                files: vec![PackageFile {
                    file: core,
                    primary: true,
                }],
                exposed: vec![Vec::new()],
                dependencies: Vec::new(),
                cfg: Default::default(),
                prelude: None,
                stdlib: true,
            },
            Package {
                name: "main".to_owned(),
                edition: Edition::CURRENT,
                files: vec![PackageFile {
                    file: main,
                    primary: true,
                }],
                exposed: vec![Vec::new()],
                dependencies: vec![seal_ide::Dependency {
                    alias: "core".to_owned(),
                    package: 0,
                }],
                cfg: Default::default(),
                prelude: None,
                stdlib: false,
            },
        ],
        primary: 1,
    })
    .expect("the project is valid");

    let result = host
        .snapshot()
        .inlay_hints(main, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the file has text");
    assert!(result.complete);
    assert!(has(&result.hints, InlayHintCategory::Type, ": usize"));
}

#[test]
fn a_call_to_a_rejected_host_declaration_still_has_a_signature() {
    // The declaration is rejected because a package cannot add to the operation
    // set, but the call in the macro body still resolves to it. The rejection is
    // the diagnostic; the call must not also fail an internal invariant.
    let result = hints(
        "type Invocation = usize;\nstruct Expr { length: usize }\nenum Outcome<T> { Ok(T) }\n\n@host(\"token.len\")\nfunc token_len(stream: usize) -> usize;\n\n@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> {\n  let length = token_len(3);\n  let _ = input;\n  Outcome::Ok(Expr { length: length })\n}\n",
    );
    assert!(result.complete, "a complete package is marked complete");
}

#[test]
fn destructuring_let_and_let_else_get_binding_type_hints() {
    let result = hints(
        "enum Maybe { Some(i32), None }\n\
struct Point { x: i32, y: bool }\n\
func main(maybe: Maybe, point: Point) {\n\
  let Point { x, y } = point;\n\
  let Maybe::Some(value) = maybe else { return; };\n\
  let _ = value;\n\
}\n",
    );
    assert!(result.complete, "the fixture is complete");
    assert!(has(&result.hints, InlayHintCategory::Type, ": i32"));
    assert!(has(&result.hints, InlayHintCategory::Type, ": bool"));
    assert!(
        result.hints.iter().all(|hint| !hint.label.contains("_:")),
        "no synthetic parameter name is hinted: {:?}",
        result.hints
    );
}

#[test]
fn an_empty_file_has_no_result() {
    let (host, file) = host("");
    let result = host
        .snapshot()
        .inlay_hints(file, &CancellationToken::new())
        .expect("analysis succeeds");
    assert!(result.is_none());
}
