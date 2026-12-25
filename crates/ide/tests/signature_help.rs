//! Behavior tests for the editor-neutral signature help model.
//!
//! Every fixture marks the caret with `<|>`; the helper removes the marker and
//! asks for help at the byte offset it occupied.

use std::sync::Arc;

use seal_ide::{
    AnalysisHost, CancellationToken, Dependency, Edition, Package, PackageFile, Prelude, Project,
    SignatureHelp,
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

fn split(source: &str) -> (String, u32) {
    let offset = source.find("<|>").expect("the fixture has a caret marker");
    let mut text = String::with_capacity(source.len() - 3);
    text.push_str(&source[..offset]);
    text.push_str(&source[offset + 3..]);
    (text, offset as u32)
}

fn help_at(host: &AnalysisHost, file: FileId, offset: u32) -> Option<SignatureHelp> {
    retriggered_at(host, file, offset, None)
}

/// Asks again with the label the client had selected.
fn retriggered_at(
    host: &AnalysisHost,
    file: FileId,
    offset: u32,
    previous: Option<&str>,
) -> Option<SignatureHelp> {
    host.snapshot()
        .signature_help(file, offset, previous, &CancellationToken::new())
        .expect("analysis succeeds")
}

/// Builds a one-file project and returns the host, the file, and the offset.
fn project(source: &str) -> (AnalysisHost, FileId, u32) {
    let (text, offset) = split(source);
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, "/ws/main.sl", &text);
    host.set_project(Project {
        packages: vec![package("main", &[file])],
        primary: 0,
    })
    .expect("the project is valid");
    (host, file, offset)
}

fn help(source: &str) -> Option<SignatureHelp> {
    let (host, file, offset) = project(source);
    help_at(&host, file, offset)
}

/// Opens several files of one package, one of which carries the caret.
fn in_package(sources: &[&str]) -> Option<SignatureHelp> {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let mut files = Vec::new();
    let mut caret = None;
    for (index, source) in sources.iter().enumerate() {
        let path = format!("/ws/file{index}.sl");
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
    host.set_project(Project {
        packages: vec![package("app", &files)],
        primary: 0,
    })
    .expect("the project is valid");
    let (file, offset) = caret.expect("one source carries the caret");
    help_at(&host, file, offset)
}

fn labels(help: &SignatureHelp) -> Vec<&str> {
    help.signatures
        .iter()
        .map(|signature| signature.label.as_str())
        .collect()
}

fn only(help: Option<SignatureHelp>) -> seal_ide::Signature {
    let help = help.expect("the call has a signature");
    assert_eq!(help.signatures.len(), 1, "{:?}", labels(&help));
    help.signatures[0].clone()
}

#[test]
fn const_generic_parameters_appear_in_the_signature_header() {
    let help = help(
        r#"struct Buffer<const N: usize> { data: [u8; N] }
func length<const N: usize>(buffer: Buffer<N>) -> usize { N }

func main() {
    length(<|>)
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(
        labels(&help),
        vec!["func length<const N: usize>(buffer: Buffer<N>) -> usize"]
    );
}

#[test]
fn a_free_function_shows_its_parameters_and_the_active_one() {
    let help = help(
        r#"func add(left: i32, right: i32) -> i32 {
    left
}

func main() {
    add(<|>) 
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(
        labels(&help),
        vec!["func add(left: i32, right: i32) -> i32"]
    );
    assert_eq!(help.active_signature, Some(0));
    assert_eq!(help.active_parameter, Some(0));
    let parameters: Vec<&str> = help.signatures[0]
        .parameters
        .iter()
        .map(|parameter| parameter.label.as_str())
        .collect();
    assert_eq!(parameters, vec!["left: i32", "right: i32"]);
}

#[test]
fn the_second_parameter_is_active_after_a_comma() {
    let help = help(
        r#"func add(left: i32, right: i32) -> i32 {
    left
}

func main() {
    add(1, <|>)
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(help.active_parameter, Some(1));
}

#[test]
fn a_method_omits_the_receiver_from_its_call_site_parameters() {
    let help = help(
        r#"struct Point { x: i32 }

impl Point {
    func move_to(self: *Point, x: i32) {}
}

func main() {
    let mut point = Point { x: 0 };
    point.move_to(<|>1);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["func move_to(x: i32)"]);
    assert_eq!(help.signatures[0].parameters.len(), 1);
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn an_associated_function_shows_every_parameter() {
    let help = help(
        r#"struct Point { x: i32 }

impl Point {
    func at(x: i32, y: i32) -> Point {
        Point { x: 0 }
    }
}

func main() {
    let point = Point::at(<|>1, 2);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["func at(x: i32, y: i32) -> Point"]);
    assert_eq!(help.signatures[0].parameters.len(), 2);
}

#[test]
fn a_self_associated_function_shows_its_parameters() {
    let complete = help(
        r#"struct Point { x: i32 }

impl Point {
    func at(x: i32, y: i32) -> Self {
        Self { x: x + y }
    }
    func make() -> Self {
        Self::at(1, <|>2)
    }
}
"#,
    )
    .expect("the call has a signature");
    let label = labels(&complete)[0].to_owned();
    assert!(label.contains("at(x: i32, y: i32)"), "{label}");
    assert_eq!(complete.signatures[0].parameters.len(), 2);

    let truncated = help(
        r#"struct Point { x: i32 }

impl Point {
    func at(x: i32, y: i32) -> Self {
        Self { x: x + y }
    }
    func make() -> Self {
        Self::at(1, <|>
"#,
    )
    .expect("the truncated call has a signature");
    let label = labels(&truncated)[0].to_owned();
    assert!(label.contains("at(x: i32, y: i32)"), "{label}");
    assert_eq!(truncated.signatures[0].parameters.len(), 2);
    assert_eq!(truncated.active_parameter, Some(1));
}

#[test]
fn a_self_associated_function_in_a_trait_default_shows_its_parameters() {
    let help = help(
        r#"trait Build {
    func build(scale: i32) -> Self;
    func twice(scale: i32) -> Self {
        Self::build(<|>scale)
    }
}
"#,
    )
    .expect("the call has a signature");
    let label = labels(&help)[0].to_owned();
    assert!(label.contains("build(scale: i32)"), "{label}");
    assert_eq!(help.signatures[0].parameters.len(), 1);
}

#[test]
fn a_trait_method_with_a_default_body_shows_its_written_parameter_names() {
    let help = help(
        r#"trait Shape {
    func area(self: *Self, scale: i32) -> i32 { scale }
}

struct Square { side: i32 }

impl Shape for Square {}

func measure<T: Shape>(value: *T) {
    value.area(<|>1);
}
"#,
    )
    .expect("the call has a signature");
    let label = labels(&help)[0].to_owned();
    assert!(label.contains("(scale: i32)"), "{label}");
    assert!(!label.contains("self"), "{label}");
}

#[test]
fn an_extern_function_shows_its_written_parameter_names() {
    let help = help(
        r#"extern "c" {
    func puts(text: *u8) -> i32;
}

func main() {
    puts(<|>);
}
"#,
    )
    .expect("the call has a signature");
    let label = labels(&help)[0].to_owned();
    assert!(label.contains("puts(text: *u8)"), "{label}");
}

#[test]
fn a_trait_bound_call_picks_the_bound_traits_method() {
    let help = help(
        r#"trait Draw {
    func draw(self: *Self, paint: i32) -> i32 { paint }
}

trait Paint {
    func draw(self: *Self, colour: i32) -> i32 { colour }
}

struct Shape { side: i32 }

impl Draw for Shape {}

impl Paint for Shape {}

func use_draw<T: Draw>(value: *T) {
    value.draw(<|>1);
}
"#,
    )
    .expect("the call has a signature");
    let label = labels(&help)[0].to_owned();
    assert!(label.contains("(paint: i32)"), "{label}");
    assert!(!label.contains("colour"), "{label}");
}

#[test]
fn a_call_from_another_module_resolves_through_its_path() {
    let help = in_package(&[
        "module app;\nfunc main() {\n    app::util::helper(<|>);\n}\n",
        "module app::util;\npublic func helper(value: i32) -> i32 { value }\n",
    ])
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["public func helper(value: i32) -> i32"]);
}

#[test]
fn an_imported_function_is_resolved_through_its_import() {
    let help = in_package(&[
        "module app;\nuse app::util::helper;\nfunc main() {\n    helper(<|>);\n}\n",
        "module app::util;\npublic func helper(value: i32) -> i32 { value }\n",
    ])
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["public func helper(value: i32) -> i32"]);
}

#[test]
fn a_prelude_function_is_resolved() {
    let (text, offset) = split("module app;\nfunc main() {\n    from_prelude(<|>);\n}\n");
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let prelude = open(
        &mut host,
        "/ws/prelude.sl",
        "public func from_prelude(value: i32) -> i32 { value }\n",
    );
    let main = open(&mut host, "/ws/main.sl", &text);
    let mut prelude_package = package("prelude", &[prelude]);
    prelude_package.stdlib = false;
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
    let help = help_at(&host, main, offset).expect("the call has a signature");
    assert_eq!(
        labels(&help),
        vec!["public func from_prelude(value: i32) -> i32"]
    );
}

#[test]
fn the_documentation_of_the_declaration_is_attached() {
    let signature = only(help(
        r#"/// Adds the two values.
///
/// The result saturates.
func add(left: i32, right: i32) -> i32 {
    left
}

func main() {
    add(<|>);
}
"#,
    ));
    let docs = signature
        .documentation
        .expect("the documentation is attached");
    assert!(docs.contains("Adds the two values."), "{docs}");
    assert!(docs.contains("The result saturates."), "{docs}");
}

#[test]
fn no_signature_outside_a_call_argument_list() {
    assert!(help("func main() {\n    let value = <|>1;\n}\n").is_none());
    assert!(help("func main() {\n    add(1)<|>;\n}\n").is_none());
    assert!(help("func main() {\n    unknown(<|>);\n}\n").is_none());
}

#[test]
fn an_attribute_is_not_a_call() {
    assert!(help("#[inline(<|>always)]\nfunc main() {}\n").is_none());
}

#[test]
fn a_macro_invocation_is_not_a_call() {
    assert!(help("func main() {\n    log!(<|>\"value\");\n}\n").is_none());
}

#[test]
fn a_dependency_function_reports_its_origin() {
    let (text, offset) = split("module app;\nfunc main() {\n    dep::add(<|>);\n}\n");
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let dependency = open(
        &mut host,
        "/dep/add.sl",
        "public func add(value: i32) -> i32 { value }\n",
    );
    let main = open(&mut host, "/ws/main.sl", &text);
    let mut dependency_package = package("dep", &[dependency]);
    dependency_package.exposed = vec![Vec::new()];
    let mut app = package("app", &[main]);
    app.dependencies = vec![Dependency {
        alias: "dep".to_owned(),
        package: 0,
    }];
    host.set_project(Project {
        packages: vec![dependency_package, app],
        primary: 1,
    })
    .expect("the project is valid");
    let help = help_at(&host, main, offset).expect("the call has a signature");
    assert_eq!(labels(&help), vec!["public func add(value: i32) -> i32"]);
    assert_eq!(help.signatures[0].origin, seal_ide::Origin::Dependency);
}

#[test]
fn a_required_trait_method_shows_its_written_parameter_names() {
    let help = help(
        r#"trait Shape {
    func area(self: *Self, scale: i32) -> i32;
}

struct Square { side: i32 }

impl Shape for Square {
    func area(self: *Square, scale: i32) -> i32 { scale }
}

func measure<T: Shape>(value: *T) {
    value.area(<|>1);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["func area(scale: i32) -> i32"]);
    assert_eq!(help.signatures[0].parameters.len(), 1);
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn an_unclosed_call_still_shows_the_signature() {
    let help = help(
        r#"func add(left: i32, right: i32) -> i32 { left }

func main() {
    add(1, <|>
"#,
    )
    .expect("the call has a signature");
    assert_eq!(
        labels(&help),
        vec!["func add(left: i32, right: i32) -> i32"]
    );
    assert_eq!(help.signatures[0].parameters.len(), 2);
}

#[test]
fn a_partial_argument_list_keeps_the_active_parameter() {
    let help = help(
        r#"func add(left: i32, right: i32) -> i32 { left }

func main() {
    add(1, <|>
"#,
    )
    .expect("the call has a signature");
    assert_eq!(help.active_parameter, Some(1));
}

#[test]
fn a_broken_statement_before_the_call_does_not_lose_the_signature() {
    let help = help(
        r#"func add(left: i32, right: i32) -> i32 { left }

func main() {
    let broken = ;
    add(<|>1, 2);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(
        labels(&help),
        vec!["func add(left: i32, right: i32) -> i32"]
    );
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn a_declaration_being_typed_ends_with_an_ellipsis() {
    let signature = only(help(
        r#"func add(left: Missing, right: i32 {
    left
}

func main() {
    add(<|>1, 2);
}
"#,
    ));
    assert!(signature.partial, "{}", signature.label);
    assert!(signature.label.ends_with("...)"), "{}", signature.label);
    assert!(!signature.label.contains("<error>"), "{}", signature.label);
}

#[test]
fn a_declaration_with_an_error_type_falls_back_to_the_source() {
    let signature = only(help(
        r#"func scale(factor: Missing) -> i32 { 0 }

func main() {
    scale(<|>1);
}
"#,
    ));
    assert!(
        signature.label.contains("factor: Missing"),
        "{}",
        signature.label
    );
    assert!(!signature.label.contains("<error>"), "{}", signature.label);
    assert!(!signature.partial, "{}", signature.label);
}

#[test]
fn an_unknown_receiver_lists_every_candidate() {
    let help = help(
        r#"trait Draw {
    func draw(self: *Self, paint: i32) -> i32 { paint }
}

trait Paint {
    func draw(self: *Self, colour: i32) -> i32 { colour }
}

func use<T>(value: *T) {
    value.draw(<|>1);
}
"#,
    )
    .expect("the call has candidates");
    assert_eq!(
        labels(&help),
        vec![
            "func draw(paint: i32) -> i32",
            "func draw(colour: i32) -> i32",
        ]
    );
    assert_eq!(help.active_signature, Some(0));
}

#[test]
fn candidates_are_ordered_by_arity_then_declaration() {
    let help = help(
        r#"trait Narrow {
    func draw(self: *Self, one: i32) -> i32 { one }
}

trait Wide {
    func draw(self: *Self, one: i32, two: i32) -> i32 { two }
}

func use<T>(value: *T) {
    value.draw(1, <|>2);
}
"#,
    )
    .expect("the call has candidates");
    assert_eq!(
        labels(&help),
        vec![
            "func draw(one: i32, two: i32) -> i32",
            "func draw(one: i32) -> i32",
        ]
    );
    assert_eq!(help.active_signature, Some(0));
    assert_eq!(help.active_parameter, Some(1));
}

#[test]
fn a_method_receiver_resolves_from_a_local_with_a_written_type() {
    let help = help(
        r#"struct Point { x: i32 }

impl Point {
    func move_to(self: *Point, x: i32) {}
}

func use(value: Missing) {
    let point: Point = Point { x: 1 };
    point.move_to(<|>2);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["func move_to(x: i32)"]);
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn a_chained_call_receiver_resolves_through_its_return_type() {
    let help = help(
        r#"struct Point { x: i32 }

impl Point {
    func origin() -> Point { Point { x: 0 } }
    func move_to(self: *Point, x: i32) {}
}

func use(value: Missing) {
    Point::origin().move_to(<|>2);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["func move_to(x: i32)"]);
}

#[test]
fn a_known_receiver_without_the_method_answers_nothing() {
    let signature = help(
        r#"struct Point { x: i32 }
struct Other { y: i32 }

impl Point {
    func move_to(self: *Point, x: i32) {}
}

impl Other {
    func scale(self: *Other, by: i32) {}
}

func main() {
    let point = Point { x: 0 };
    point.scale(<|>1);
}
"#,
    );
    assert!(signature.is_none(), "{signature:?}");
}

#[test]
fn a_primitive_receiver_without_the_method_answers_nothing() {
    let signature = help(
        r#"struct List { len: i32 }

impl List {
    func push(self: *List, value: i32) {}
}

func main() {
    let mut values: [i32; 2] = [1, 2];
    values.push(<|>1);
}
"#,
    );
    assert!(signature.is_none(), "{signature:?}");
}

#[test]
fn a_non_callable_local_shadows_the_module_function() {
    let signature = help(
        r#"func add(left: i32) -> i32 { left }

func main() {
    let add = 3;
    add(<|>);
}
"#,
    );
    assert!(signature.is_none(), "{signature:?}");
}

#[test]
fn a_retrigger_keeps_the_active_signature() {
    let (host, file, offset) = project(
        r#"trait Draw {
    func draw(self: *Self, paint: i32) -> i32 { paint }
}

trait Paint {
    func draw(self: *Self, colour: i32) -> i32 { colour }
}

func use<T>(value: *T) {
    value.draw(<|>1);
}
"#,
    );
    let first = help_at(&host, file, offset).expect("the call has candidates");
    assert_eq!(first.active_signature, Some(0));
    let previous = first.signatures[1].label.clone();
    let retriggered =
        retriggered_at(&host, file, offset, Some(&previous)).expect("the retrigger has candidates");
    assert_eq!(retriggered.active_signature, Some(1));
    let stale = retriggered_at(&host, file, offset, Some("func gone()"))
        .expect("the retrigger has candidates");
    assert_eq!(stale.active_signature, Some(0));
}

#[test]
fn an_enum_variant_constructor_is_not_a_signature() {
    let signature = help(
        r#"enum Shape {
    Circle(i32),
    Empty,
}

use Shape::Circle;

func main() {
    let shape = Circle(<|>1);
}
"#,
    );
    assert!(signature.is_none(), "{signature:?}");
}

#[test]
fn a_call_inside_a_macro_invocation_is_not_signature_help() {
    assert!(
        help(
            r#"func add(left: i32, right: i32) -> i32 { left }

func main() {
    log!(add(<|>1, 2));
}
"#,
        )
        .is_none()
    );
}

#[test]
fn an_auto_closed_argument_list_still_shows_the_signature() {
    // An editor that closes brackets for the user leaves the caret after the
    // `)` it inserted, with nothing typed between the pair.
    let signature = help(
        r#"func add(left: i32, right: i32) -> i32 { left }

func main() {
    add()<|>
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(
        labels(&signature),
        vec!["func add(left: i32, right: i32) -> i32"]
    );
    assert_eq!(signature.active_parameter, Some(0));
    let method = help(
        r#"struct Point { x: i32 }

impl Point {
    func move_to(self: *Point, x: i32) {}
}

func main() {
    let mut point = Point { x: 0 };
    point.move_to()<|>;
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&method), vec!["func move_to(x: i32)"]);
}

#[test]
fn a_builtin_shows_its_named_parameters() {
    let help = help(
        r#"func main() {
    assert(<|>true);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["assert(condition: bool)"]);
    let parameters: Vec<&str> = help.signatures[0]
        .parameters
        .iter()
        .map(|parameter| parameter.label.as_str())
        .collect();
    assert_eq!(parameters, vec!["condition: bool"]);
    assert_eq!(help.active_parameter, Some(0));
    assert_eq!(help.signatures[0].origin, seal_ide::Origin::Intrinsic);
}

#[test]
fn a_builtin_without_parameters_has_no_active_parameter() {
    let help = help(
        r#"func main() -> usize {
    size_of::<i32>(<|>)
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["size_of<T>() -> usize"]);
    assert!(help.signatures[0].parameters.is_empty());
    assert_eq!(help.active_parameter, None);
}

#[test]
fn an_intrinsic_method_shows_its_parameter_types() {
    let help = help(
        r#"func main() {
    let mut values: [i32; 2] = [1, 2];
    values.swap(<|>0, 1);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["func swap(usize, usize)"]);
    let parameters: Vec<&str> = help.signatures[0]
        .parameters
        .iter()
        .map(|parameter| parameter.label.as_str())
        .collect();
    assert_eq!(parameters, vec!["usize", "usize"]);
    assert_eq!(help.active_parameter, Some(0));
    assert_eq!(help.signatures[0].origin, seal_ide::Origin::Intrinsic);
}

#[test]
fn a_function_pointer_local_shows_its_signature() {
    let help = help(
        r#"func add(a: i32, b: i32) -> i32 { a + b }

func main() {
    let sum: func(i32, i32) -> i32 = add;
    sum(<|>1, 2);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["func(i32, i32) -> i32"]);
    let parameters: Vec<&str> = help.signatures[0]
        .parameters
        .iter()
        .map(|parameter| parameter.label.as_str())
        .collect();
    assert_eq!(parameters, vec!["i32", "i32"]);
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn an_unsafe_function_pointer_keeps_unsafe_in_the_label() {
    let help = help(
        r#"unsafe func bump(value: i32) -> i32 { value }

func main() -> i32 {
    let callback: unsafe func(i32) -> i32 = bump;
    unsafe { callback(<|>1) }
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["unsafe func(i32) -> i32"]);
    assert_eq!(help.signatures[0].parameters.len(), 1);
}

#[test]
fn a_closure_local_shows_its_parameters_and_return() {
    let help = help(
        r#"func main() -> i32 {
    let base = 10;
    let by_ref = |value: i32| value + base;
    by_ref(<|>5)
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["|value: i32| -> i32"]);
    let parameter = &help.signatures[0].parameters[0];
    assert_eq!(parameter.label, "value: i32");
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn a_closure_literal_can_be_called_and_shows_its_parameters() {
    let help = help(
        r#"func main() -> i32 {
    let base = 10;
    (|value: i32| value + base)(<|>5)
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(labels(&help), vec!["|value: i32| -> i32"]);
    assert_eq!(help.signatures[0].parameters.len(), 1);
}

#[test]
fn a_callable_local_without_a_signature_answers_null() {
    let signature = help(
        r#"func main() {
    let broken = missing_function();
    broken(<|>1);
}
"#,
    );
    assert!(signature.is_none(), "{signature:?}");
}

#[test]
fn a_caret_inside_an_array_argument_answers_for_the_enclosing_call() {
    let help = help(
        r#"func add(left: [i32; 2], right: i32) -> i32 { right }

func main() {
    add([1, <|>2], 3);
}
"#,
    )
    .expect("the call has a signature");
    assert_eq!(
        labels(&help),
        vec!["func add(left: [i32; 2], right: i32) -> i32"]
    );
    assert_eq!(help.active_parameter, Some(0));
}

/// The declarations a supermacro fixture needs, so the only diagnostics are the
/// ones under test.
const MACRO_TYPES: &str = "\
public struct Invocation { a: u64 }
public struct Expr { a: u64 }
public struct Outcome<T> { value: T }
";

#[test]
fn a_supermacro_shows_the_shape_its_declaration_states() {
    let source = format!(
        "{MACRO_TYPES}\
/// Logs one message.
@supermacro(signature(target: keyword?, message: format, args: expr*), capabilities(emit))
public func info(input: Invocation) -> Outcome<Expr> {{ }}

public func main() {{
    info!(\"hi\", <|>)
}}
"
    );
    let help = help(&source).expect("the call has a signature");
    assert_eq!(
        labels(&help),
        vec!["info!(target: keyword?, message: format, args: expr*)"]
    );
    let parameters: Vec<&str> = help.signatures[0]
        .parameters
        .iter()
        .map(|parameter| parameter.label.as_str())
        .collect();
    assert_eq!(
        parameters,
        vec!["target: keyword?", "message: format", "args: expr*"]
    );
    assert_eq!(
        help.active_parameter,
        Some(2),
        "the caret starts the repetition"
    );
    let documentation = help.signatures[0]
        .documentation
        .as_deref()
        .expect("the declaration's documentation is attached");
    assert!(
        documentation.contains("Logs one message."),
        "{documentation}"
    );
}

#[test]
fn the_caret_inside_the_message_selects_the_message() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(signature(target: keyword?, message: format, args: expr*), capabilities(emit))
public func info(input: Invocation) -> Outcome<Expr> {{ }}

public func main() {{
    info!(<|>\"hi\")
}}
"
    );
    let help = help(&source).expect("the call has a signature");
    assert_eq!(
        help.active_parameter,
        Some(1),
        "a string is not a keyword pair, so the optional prefix is skipped"
    );
}

#[test]
fn a_written_keyword_selects_the_keyword_entry() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(signature(target: keyword?, message: format, args: expr*), capabilities(emit))
public func info(input: Invocation) -> Outcome<Expr> {{ }}

public func main() {{
    info!(target: <|>\"db\", \"hi\")
}}
"
    );
    let help = help(&source).expect("the call has a signature");
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn a_supermacro_without_a_signature_takes_raw_tokens() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(capabilities(emit))
public func raw(input: Invocation) -> Outcome<Expr> {{ }}

public func main() {{
    raw!(<|>1, 2)
}}
"
    );
    let help = help(&source).expect("the call has a signature");
    assert_eq!(labels(&help), vec!["raw!(tokens)"]);
    assert_eq!(help.active_parameter, Some(0));
    assert_eq!(help.signatures[0].parameters.len(), 1);
}

#[test]
fn a_method_of_what_a_macro_call_produced_shows_its_signature() {
    let help = help(
        r#"public struct Pair { left: i32, right: i32 }
impl Pair {
    func sum(self: *Pair, extra: i32) -> i32 { extra }
}
func make_pair() -> Pair { Pair { left: 1, right: 2 } }
macro pair -> expr { () => make_pair() }
public func main() {
    pair!().sum(<|>)
}
"#,
    )
    .expect("the produced receiver resolves");
    assert_eq!(labels(&help), vec!["func sum(extra: i32) -> i32"]);
    assert_eq!(help.active_parameter, Some(0));
}

#[test]
fn an_unknown_receiver_answers_every_method_with_the_name() {
    let source = "trait Draw {\n    func draw(self: *Self, paint: i32) -> i32 { paint }\n}\n\ntrait Paint {\n    func draw(self: *Self, colour: i32) -> i32 { colour }\n}\n\nfunc use<T>(value: *T) {\n    value.draw(1, <|>)\n}\n";
    let help = help(source).expect("the call has signatures");
    assert_eq!(help.signatures.len(), 2, "{help:?}");
}

#[test]
fn parameter_patterns_show_their_written_text_and_active_index() {
    let source = "struct Point { x: i32, y: bool }\n\
func consume((left, right): (i32, bool), Point { x, y }: Point) {}\n\
public func main() {\n\
    consume((1, true), <|>);\n\
}\n";
    let help = help(source).expect("the call has a signature");
    assert_eq!(
        labels(&help),
        vec!["func consume((left, right): (i32, bool), Point { x, y }: Point)"]
    );
    assert_eq!(help.active_parameter, Some(1));
    assert!(!help.signatures[0].label.contains("_:"));
}

#[test]
fn a_trailing_comma_starts_the_next_argument() {
    let source = format!(
        "{MACRO_TYPES}\
@supermacro(signature(target: keyword?, message: format, args: expr*))
public func info(input: Invocation) -> Outcome<Expr> {{ }}

public func main() {{
    info!(\"hi\",<|>)
}}
"
    );
    let help = help(&source).expect("the call has a signature");
    assert_eq!(
        help.active_parameter,
        Some(2),
        "the comma starts the repetition"
    );
}
