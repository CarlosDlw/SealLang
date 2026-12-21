//! Tests for the package semantic layer.

use std::cell::Cell;
use std::sync::{Arc, Barrier};

use seal_def::{DefKind, Visibility};
use seal_hir::ModulePath;
use seal_index::Idx;
use seal_vfs::{Change, ChangeBatch, FileId, FileState, Vfs, VfsPath};

use crate::project::{Dependency, Package, PackageFile, Prelude, Project};
use crate::workspace::WorkspaceInput;
use crate::{
    Db, ExpressionCategory, Imported, LocalCaptureStorage, LocalKind, Namespace, ReturnKind,
    RootDatabase,
};

thread_local! {
    static DEPENDENT_RUNS: Cell<usize> = const { Cell::new(0) };
}

/// A query that only observes the shape of the package facts.
///
/// Salsa re-executes it only when `package_facts` produces a different value,
/// which is exactly the backdating property the position-free value must have.
#[salsa::tracked]
fn dependent_module_count(db: &dyn Db, workspace: WorkspaceInput, package: usize) -> usize {
    DEPENDENT_RUNS.with(|runs| runs.set(runs.get() + 1));
    super::project_facts(db, workspace)
        .get(package)
        .map_or(0, |facts| facts.facts.modules().len())
}

/// Runs the dependent query for the installed project.
fn dependent_modules(db: &RootDatabase) -> usize {
    let input = db.workspace_input().expect("the workspace is installed");
    *dependent_module_count(db, input, 0)
}

/// Allocates `count` VFS files and returns their ids.
fn allocate(count: usize) -> Vec<FileId> {
    let mut batch = ChangeBatch::new();
    for index in 0..count {
        let path = VfsPath::parse(format!("/ws/file{index}.sl")).expect("path parses");
        batch.push(Change::SetFile {
            path,
            state: FileState::Absent,
        });
    }
    Vfs::new()
        .apply(&batch)
        .changed
        .into_iter()
        .map(|file| file.id)
        .collect()
}

/// Builds a one-package project over `files`.
fn project(files: &[FileId]) -> Project {
    Project {
        packages: vec![Package {
            name: "main".to_owned(),
            edition: seal_version::Edition::CURRENT,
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
            cfg: seal_hir::CfgEnvironment::default(),
            prelude: None,
            stdlib: false,
        }],
        primary: 0,
    }
}

/// Creates a database with one file per text and the matching project.
fn setup(texts: &[&str]) -> (RootDatabase, Vec<FileId>) {
    let files = allocate(texts.len());
    let mut db = RootDatabase::new();
    for (file, text) in files.iter().zip(texts) {
        db.set_file_text(*file, Arc::from(*text));
    }
    db.set_project(project(&files))
        .expect("the project is valid");
    (db, files)
}

/// Returns the module path named by `segments`.
fn path(db: &RootDatabase, segments: &[&str]) -> ModulePath {
    ModulePath::new(
        segments
            .iter()
            .map(|segment| db.symbols().intern(segment))
            .collect(),
    )
}

#[test]
fn a_single_file_package_has_a_root_scope() {
    let (db, files) = setup(&["public func answer() -> i32 { 42 }\n"]);
    let facts = db.package_facts(0).expect("the package lowers");
    let root = ModulePath::root();
    assert_eq!(facts.file_module(files[0]), Some(&root));
    let scope = facts.scope(&root).expect("the root declares a function");
    let answer = db.symbols().intern("answer");
    let declaration = scope
        .get(Namespace::Value, answer)
        .expect("answer is a value");
    assert_eq!(declaration.kind, DefKind::Function);
    assert_eq!(declaration.visibility, Visibility::Public);
    assert_eq!(declaration.key.file, files[0]);
    assert_eq!(declaration.key.ordinal, 0);
    assert_eq!(declaration.key.name, answer);
}

#[test]
fn two_files_declare_modules_under_one_parent() {
    let (db, files) = setup(&[
        "module geometry::shapes;\n\
         public struct Point { x: i32 }\n\
         public func area(point: Point) -> i32 { 1 }\n",
        "module geometry::sizes;\npublic const SIZE: i32 = 1;\n",
    ]);
    let facts = db.package_facts(0).expect("the package lowers");
    let shapes = path(&db, &["geometry", "shapes"]);
    let sizes = path(&db, &["geometry", "sizes"]);
    let geometry = path(&db, &["geometry"]);

    assert_eq!(facts.file_module(files[0]), Some(&shapes));
    assert_eq!(facts.file_module(files[1]), Some(&sizes));

    let scope = facts.scope(&shapes).expect("shapes declares items");
    let point = db.symbols().intern("Point");
    let area = db.symbols().intern("area");
    assert_eq!(scope.len(), 2);
    assert_eq!(
        scope.get(Namespace::Type, point).map(|item| item.kind),
        Some(DefKind::Struct)
    );
    assert_eq!(
        scope.get(Namespace::Value, area).map(|item| item.kind),
        Some(DefKind::Function)
    );

    let sizes_scope = facts.scope(&sizes).expect("sizes declares a constant");
    let size = db.symbols().intern("SIZE");
    assert_eq!(
        sizes_scope
            .get(Namespace::Value, size)
            .map(|item| item.kind),
        Some(DefKind::Const)
    );

    assert!(
        facts.scope(&geometry).is_none(),
        "the parent declares nothing"
    );
    let modules: Vec<&ModulePath> = facts.modules().iter().map(|module| &module.path).collect();
    assert_eq!(modules.len(), 4, "root, geometry, and two leaves");
    assert!(modules.contains(&&ModulePath::root()));
    assert!(modules.contains(&&geometry));
    let shapes_facts = facts
        .modules()
        .iter()
        .find(|module| module.path == shapes)
        .expect("shapes is a module");
    assert_eq!(shapes_facts.files, vec![files[0]]);
}

#[test]
fn a_file_without_a_module_declaration_belongs_to_the_root() {
    let (db, files) = setup(&["func main() {}\n"]);
    let facts = db.package_facts(0).expect("the package lowers");
    assert_eq!(facts.file_module(files[0]), Some(&ModulePath::root()));
    assert!(facts.scope(&ModulePath::root()).is_some());
}

#[test]
fn an_empty_package_has_no_facts_and_is_complete() {
    let mut db = RootDatabase::new();
    let mut project = project(&[]);
    project.packages[0].files.clear();
    db.set_project(project).expect("the project is valid");
    let facts = db.package_facts(0).expect("an empty package is answerable");
    assert!(facts.is_complete());
    assert!(facts.modules().is_empty());
    assert!(facts.scopes().next().is_none());
}

#[test]
fn a_project_without_a_primary_file_still_answers() {
    let (mut db, files) = setup(&["func main() {}\n"]);
    let mut model = project(&files);
    model.packages[0].files[0].primary = false;
    db.set_project(model).expect("the project is valid");
    assert!(db.package_facts(0).is_some());
    assert!(db.header_diagnostics(0).is_some());
}

#[test]
fn a_missing_file_degrades_to_none() {
    let files = allocate(2);
    let mut db = RootDatabase::new();
    db.set_file_text(files[0], Arc::from("func main() {}\n"));
    db.set_project(project(&files))
        .expect("the project is valid");
    assert!(db.package_facts(0).is_none());
    assert!(db.header_diagnostics(0).is_none());
}

#[test]
fn a_database_without_a_project_answers_nothing() {
    let db = RootDatabase::new();
    assert!(db.package_facts(0).is_none());
    assert!(db.header_diagnostics(0).is_none());
    assert!(db.project().is_none());
}

#[test]
fn an_invalid_project_keeps_the_previous_model() {
    let (mut db, files) = setup(&["func main() {}\n"]);
    let before = db.project().cloned().expect("a project is installed");
    let invalid = Project {
        packages: Vec::new(),
        primary: 0,
    };
    assert_eq!(db.set_project(invalid), Err(crate::ProjectError::Empty));
    assert_eq!(db.project(), Some(&before));
    assert!(db.package_facts(0).is_some());

    let mut out_of_range = project(&files);
    out_of_range.primary = 4;
    assert!(db.set_project(out_of_range).is_err());
    assert_eq!(db.project(), Some(&before));
}

#[test]
fn an_equal_project_starts_no_revision() {
    let (mut db, files) = setup(&["func main() {}\n"]);
    let model = project(&files);
    assert_eq!(db.set_project(model.clone()), Ok(false));
    let mut changed = model;
    changed.packages[0].name = "other".to_owned();
    assert_eq!(db.set_project(changed), Ok(true));
}

#[test]
fn a_body_edit_keeps_the_facts_equal() {
    let (mut db, files) = setup(&["public func answer() -> i32 { 42 }\n"]);
    DEPENDENT_RUNS.with(|runs| runs.set(0));
    let before = db.package_facts(0).expect("the package lowers");
    let count = dependent_modules(&db);
    assert_eq!(DEPENDENT_RUNS.with(Cell::get), 1);
    db.set_file_text(
        files[0],
        Arc::from("public func answer() -> i32 { 1 + 2 }\n"),
    );
    let after = db.package_facts(0).expect("the package lowers");
    assert_eq!(before, after);
    assert_eq!(dependent_modules(&db), count);
    assert_eq!(DEPENDENT_RUNS.with(Cell::get), 1);
}

#[test]
fn a_rename_changes_the_facts() {
    let (mut db, files) = setup(&["func answer() -> i32 { 42 }\n"]);
    let before = db.package_facts(0).expect("the package lowers");
    db.set_file_text(files[0], Arc::from("func renamed() -> i32 { 42 }\n"));
    let after = db.package_facts(0).expect("the package lowers");
    assert_ne!(before, after);
}

#[test]
fn a_visibility_change_changes_the_facts() {
    let (mut db, files) = setup(&["func answer() -> i32 { 42 }\n"]);
    let before = db.package_facts(0).expect("the package lowers");
    db.set_file_text(files[0], Arc::from("public func answer() -> i32 { 42 }\n"));
    let after = db.package_facts(0).expect("the package lowers");
    assert_ne!(before, after);
}

#[test]
fn an_item_insertion_changes_the_facts() {
    let (mut db, files) = setup(&["func first() {}\n"]);
    let before = db.package_facts(0).expect("the package lowers");
    db.set_file_text(files[0], Arc::from("func first() {}\nfunc second() {}\n"));
    let after = db.package_facts(0).expect("the package lowers");
    assert_ne!(before, after);
    let root = ModulePath::root();
    let second = db.symbols().intern("second");
    assert!(
        after
            .scope(&root)
            .and_then(|scope| scope.get(Namespace::Value, second))
            .is_some()
    );
}

#[test]
fn imports_are_resolved_and_position_free() {
    let (db, files) = setup(&[
        "module app;\ninternal func present() {}\n",
        "module util;\nuse app::present;\n",
    ]);
    let facts = db.package_facts(0).expect("the package lowers");
    let imports = facts.imports(files[1]).expect("util imports present");
    let present = db.symbols().intern("present");
    let binding = imports.get(present).expect("the binding exists");
    let crate::Imported::Item { namespace, key } = &binding.target else {
        panic!("a function import names an item");
    };
    assert_eq!(*namespace, Namespace::Value);
    assert_eq!(key.file, files[0]);
    assert_eq!(key.name, present);
    assert_eq!(binding.visibility, Visibility::Internal);
    let declaration = facts
        .declaration(*key)
        .expect("the key names a declaration");
    assert_eq!(declaration.kind, crate::DefKind::Function);
    assert_eq!(declaration.visibility, Visibility::Internal);

    // The import table is part of the facts: removing it changes the value.
    let mut db = db;
    db.set_file_text(files[1], Arc::from("module util;\n"));
    let after = db.package_facts(0).expect("the package lowers");
    assert!(
        after
            .imports(files[1])
            .is_none_or(|imports| imports.is_empty())
    );
    assert_ne!(facts, after);
}

#[test]
fn the_analysis_agrees_with_the_compiler_module_scopes() {
    let (db, files) = setup(&[
        "module geometry::shapes;\n\
         public struct Point { x: i32 }\n\
         public func area(point: Point) -> i32 { 1 }\n",
        "module geometry::sizes;\npublic const SIZE: i32 = 1;\n",
    ]);
    let facts = db.package_facts(0).expect("the package lowers");
    let interner = db.symbols();
    let plan = db.project().expect("a project").to_plan(interner);
    let parses: Vec<_> = files
        .iter()
        .map(|file| {
            let parse = db.parse(*file).expect("the file has an input");
            (crate::span_file(*file), parse)
        })
        .collect();
    let asts: Vec<(seal_span::FileId, &seal_ast::Ast)> = parses
        .iter()
        .map(|(file, parse)| (*file, parse.ast.as_ref()))
        .collect();
    let recorder = crate::compiler::Recording::default();
    let dcx = seal_diagnostics::DiagCtxt::new(
        Box::new(recorder.clone()),
        Arc::new(seal_span::SourceMap::new()),
    );
    let hir = seal_hir::lower_package_headers_borrowed(
        &plan,
        &asts,
        &dcx,
        interner,
        seal_ty::CAbiProperties::default(),
    )
    .finish();

    for module in hir.modules().iter() {
        if module.package != hir.primary_package() {
            continue;
        }
        let Some(compiler_scope) = hir.module_scope(module.id) else {
            assert!(
                facts.scope(&module.path).is_none(),
                "a module without a compiler scope has no facts"
            );
            continue;
        };
        let scope = facts
            .scope(&module.path)
            .expect("every module with declarations is in the facts");
        for namespace in [
            Namespace::Value,
            Namespace::Type,
            Namespace::Trait,
            Namespace::Macro,
        ] {
            for (name, def) in compiler_scope.names(namespace) {
                let declaration = scope
                    .get(namespace, name)
                    .unwrap_or_else(|| panic!("the facts mirror {name:?}"));
                let data = hir.definitions().get(def);
                assert_eq!(declaration.kind, data.kind);
                assert_eq!(declaration.visibility, data.visibility);
                assert_eq!(declaration.key.name, data.name);
            }
            assert_eq!(
                scope.names(namespace).len(),
                compiler_scope.names(namespace).count()
            );
        }
    }
}

#[test]
fn every_package_of_the_project_answers_separately() {
    let files = allocate(2);
    let mut db = RootDatabase::new();
    db.set_file_text(
        files[0],
        Arc::from("public func dep_value() -> i32 { 1 }\n"),
    );
    db.set_file_text(
        files[1],
        Arc::from("module app;\nuse dep::dep_value;\npublic func call() -> i32 { dep_value() }\n"),
    );

    let mut model = project(&files[..1]);
    model.packages[0].name = "dep".to_owned();
    model.packages[0].exposed = vec![Vec::new()];
    let mut main = project(&files[1..]).packages.remove(0);
    main.name = "main".to_owned();
    main.exposed = Vec::new();
    main.dependencies = vec![Dependency {
        alias: "dep".to_owned(),
        package: 0,
    }];
    model.packages.push(main);
    model.primary = 1;
    db.set_project(model).expect("the project is valid");

    let dep = db.package_facts(0).expect("the dependency lowers");
    let dep_value = db.symbols().intern("dep_value");
    assert!(
        dep.scope(&ModulePath::root())
            .and_then(|scope| scope.get(Namespace::Value, dep_value))
            .is_some()
    );

    let main = db.package_facts(1).expect("the main package lowers");
    let app = path(&db, &["app"]);
    let call = db.symbols().intern("call");
    assert!(
        main.scope(&app)
            .and_then(|scope| scope.get(Namespace::Value, call))
            .is_some()
    );
    let imports = main.imports(files[1]).expect("main imports the dependency");
    let binding = imports.get(dep_value).expect("the binding exists");
    let crate::Imported::Item { key, .. } = &binding.target else {
        panic!("the binding names an item");
    };
    assert_eq!(key.file, files[0], "the target lives in the dependency");

    let input = db.workspace_input().expect("the workspace is installed");
    assert_eq!(super::project_facts(&db, input).len(), 2);
    assert!(
        db.header_diagnostics(0)
            .expect("the dependency lowers")
            .is_empty()
    );
    assert!(
        db.header_diagnostics(1)
            .expect("the main package lowers")
            .is_empty()
    );
}

#[test]
fn an_import_error_is_located_in_the_importing_file() {
    let (db, files) = setup(&[
        "module app;\ninternal func present() {}\n",
        "module util;\nuse app::missing;\n",
    ]);
    let diagnostics = db.header_diagnostics(0).expect("the package lowers");
    let error = diagnostics
        .for_file(files[1])
        .find(|diagnostic| diagnostic.code.as_deref() == Some("E2073"))
        .expect("the missing item is reported in the importing file");
    assert!(error.message.contains("missing"));
    assert!(error.range.start < error.range.end);
    let text_len = db.text(files[1]).expect("text").len() as u32;
    assert!(error.range.end <= text_len);
    assert!(diagnostics.for_file(files[0]).next().is_none());
}

#[test]
fn a_duplicate_item_is_located_in_the_declaring_file() {
    let (db, files) = setup(&["func same() {}\nfunc same() {}\n"]);
    let diagnostics = db.header_diagnostics(0).expect("the package lowers");
    let error = diagnostics
        .for_file(files[0])
        .find(|diagnostic| diagnostic.code.as_deref() == Some("E2001"))
        .expect("the duplicate is reported");
    assert!(error.message.contains("same"));
}

#[test]
fn a_clean_package_has_no_header_diagnostics() {
    let (db, _) = setup(&[
        "module app;\npublic func present() {}\n",
        "module util;\nuse app::present;\n",
    ]);
    let diagnostics = db.header_diagnostics(0).expect("the package lowers");
    assert!(diagnostics.is_empty(), "{:?}", diagnostics.entries());
}

#[test]
fn broken_source_does_not_panic_the_header_phase() {
    let (mut db, files) = setup(&["func main() {}\n"]);
    db.set_file_text(files[0], Arc::from("func calculate("));
    // The parse already reports the syntax errors; the header phase must still
    // answer, with whatever the parser recovered.
    assert!(
        db.parse(files[0])
            .is_some_and(|parse| !parse.diagnostics.is_empty())
    );
    let _ = db.package_facts(0).expect("the package lowers");
    let _ = db.header_diagnostics(0).expect("the package lowers");
}

#[test]
fn a_body_edit_keeps_the_diagnostics_equal() {
    let (mut db, files) = setup(&[
        "module app;\ninternal func present() {}\n",
        "module util;\nuse app::missing;\n",
    ]);
    let before = db.header_diagnostics(0).expect("the package lowers");
    db.set_file_text(
        files[0],
        Arc::from("module app;\ninternal func present() { let x = 1; }\n"),
    );
    let after = db.header_diagnostics(0).expect("the package lowers");
    assert_eq!(before, after);
}

#[test]
fn compact_semantic_values_are_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<crate::SemanticSnapshot>();
    assert_send_sync::<crate::PackageSemantics>();
    assert_send_sync::<crate::FileSemantics>();
}

#[test]
fn body_facts_record_locals_captures_and_expressions() {
    let text = "module app;\n\
        public func compute(flag: bool) -> i32 {\n\
            const LIMIT: i32 = 2;\n\
            let base: i32 = 1;\n\
            let by_ref = |value: i32| value + base + LIMIT;\n\
            let mut total: i32 = by_ref(1);\n\
            total\n\
        }\n\
        public func cast() -> i64 { 1 as i64 }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");
    let locals = snapshot.file.locals();
    let flag = locals
        .iter()
        .find(|local| local.name == "flag")
        .expect("the parameter is recorded");
    assert_eq!(flag.kind, LocalKind::Parameter);
    assert_eq!(flag.ty.as_deref(), Some("bool"));
    assert_eq!(flag.scope, "compute");
    let base = locals
        .iter()
        .find(|local| local.name == "base" && local.kind == LocalKind::Binding)
        .expect("the binding is recorded");
    assert_eq!(base.ty.as_deref(), Some("i32"));
    assert_eq!(base.declared_ty.as_deref(), Some("i32"));
    assert!(base.initializer.is_some());
    let limit = locals
        .iter()
        .find(|local| local.name == "LIMIT")
        .expect("the block-scope constant is recorded");
    assert_eq!(limit.kind, LocalKind::Const);
    assert_eq!(limit.ty.as_deref(), Some("i32"));
    let capture = locals
        .iter()
        .find(|local| local.kind == LocalKind::Capture)
        .expect("the capture is recorded");
    assert_eq!(capture.name, "base");
    assert_eq!(capture.ty.as_deref(), Some("i32"));
    assert_eq!(capture.scope, "compute");
    assert_eq!(capture.capture_storage, Some(LocalCaptureStorage::Shared));

    let expressions = snapshot.file.expressions();
    assert!(
        expressions.iter().any(|expression| {
            expression.category == ExpressionCategory::Binary
                && expression.operation.as_deref() == Some("+")
        }),
        "{expressions:?}"
    );
    assert!(
        expressions.iter().any(|expression| {
            expression.category == ExpressionCategory::Literal
                && expression.literal.as_deref() == Some("1")
        }),
        "{expressions:?}"
    );
    let cast = expressions
        .iter()
        .find(|expression| expression.category == ExpressionCategory::Cast)
        .expect("the cast is recorded");
    assert_eq!(cast.cast_from.as_deref(), Some("i32"));
    assert_eq!(cast.ty.as_deref(), Some("i64"));
}

#[test]
fn a_snapshot_records_members_methods_and_calls() {
    let text = "module app;\n\
        public struct Point { public x: i32 }\n\
        public enum Kind { A }\n\
        impl Point { public func get(self: *Self) -> i32 { (*self).x } }\n\
        public func compute(point: *Point) -> i32 { point.get() + point.x }\n\
        public func kind() -> Kind { Kind::A }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");
    let fields = snapshot.file.fields();
    assert_eq!(fields.len(), 2, "{fields:?}");
    assert!(fields.iter().all(|field| field.owner == "Point"));
    assert!(fields.iter().all(|field| field.ty == "i32"));
    let methods = snapshot.file.methods();
    assert_eq!(methods.len(), 1, "{methods:?}");
    assert_eq!(methods[0].name, "get");
    assert_eq!(methods[0].receiver.as_deref(), Some("*Point"));
    let target = methods[0].target.expect("the method has a declaration");
    assert!(
        snapshot
            .package
            .item(&target)
            .is_some_and(|facts| facts.signature.as_deref().is_some()),
        "the member key resolves in the package"
    );
    let variants = snapshot.file.variants();
    assert_eq!(variants.len(), 1, "{variants:?}");
    assert_eq!(variants[0].name, "A");
    assert!(snapshot.package.item(&variants[0].target).is_some());
}

#[test]
fn call_facts_record_parameters_generics_and_return_omission() {
    let text = "module app;\n\
        public struct Pair<T, U> { public first: T, public second: U }\n\
        impl<T> Pair<T, T> {\n\
            public func mixed<U>(self: *Pair<T, T>, second: U) -> Pair<T, U> {\n\
                Pair { first: (*self).first, second: second }\n\
            }\n\
        }\n\
        public func identity<T>(value: T) -> T { value }\n\
        public func unit() {}\n\
        public func main() -> i32 {\n\
            let base = 1;\n\
            let inferred = identity(base);\n\
            let explicit = identity::<i32>(2);\n\
            let pair = Pair { first: base, second: base };\n\
            let combined = pair.mixed(3);\n\
            let closure = |value: i32| value + base;\n\
            inferred + explicit + combined.second + closure(1)\n\
        }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");

    let identity_calls = snapshot
        .file
        .calls()
        .iter()
        .filter(|call| call.name == "identity")
        .collect::<Vec<_>>();
    assert_eq!(identity_calls.len(), 2, "{identity_calls:?}");
    let inferred = identity_calls
        .iter()
        .find(|call| !call.explicit_generics)
        .expect("the inferred call is recorded");
    assert_eq!(inferred.parameter_names, vec!["value"]);
    assert_eq!(inferred.argument_ranges.len(), 1);
    assert_eq!(inferred.generic_arguments.len(), 1);
    assert_eq!(inferred.generic_arguments[0].parameter, "T");
    assert_eq!(inferred.generic_arguments[0].ty, "i32");
    assert!(!inferred.generated);
    let explicit = identity_calls
        .iter()
        .find(|call| call.explicit_generics)
        .expect("the explicit call is recorded");
    assert!(explicit.explicit_generics);

    let mixed = snapshot
        .file
        .methods()
        .iter()
        .find(|method| method.name == "mixed")
        .expect("the method call is recorded");
    assert_eq!(mixed.parameter_names, vec!["second"]);
    assert_eq!(mixed.argument_ranges.len(), 1);
    assert_eq!(mixed.generic_arguments.len(), 1);
    assert_eq!(mixed.generic_arguments[0].parameter, "U");
    assert_eq!(mixed.generic_arguments[0].ty, "i32");
    assert!(!mixed.explicit_generics);

    let returns = snapshot.file.returns();
    let closure = returns
        .iter()
        .find(|fact| fact.kind == ReturnKind::Closure)
        .expect("the closure return is recorded");
    assert!(!closure.declared);
    assert_eq!(closure.ty.as_deref(), Some("i32"));
    let unit = returns
        .iter()
        .find(|fact| &text[fact.range.start as usize..fact.range.end as usize] == "unit")
        .expect("the unit function return is recorded");
    assert!(!unit.declared);
    assert_eq!(unit.ty.as_deref(), Some("()"));
}

#[test]
fn semantic_identity_and_member_structure_are_recorded() {
    let text = "module app;\n\
        public struct Point { public x: i32 }\n\
        impl Point { func read(self: *Point) -> i32 { (*self).x } }\n\
        public enum Pair { Both(i32, bool), Empty }\n\
        public trait Area {\n\
            func area(self: *Self) -> i32;\n\
            func twice(self: *Self) -> i32 { self.area() * 2 }\n\
        }\n\
        impl Area for Point {\n\
            func area(self: *Point) -> i32 { (*self).x }\n\
        }\n\
        public type Alias = Point;\n\
        public struct Wrapper { public point: Point }\n\
        impl Deref for Wrapper {\n\
            type Target = Point;\n\
            func deref(self: *Wrapper) -> *Point { &(*self).point }\n\
        }\n\
        public func make() -> Point { Point { x: 1 } }\n\
        public func main(wrapper: Wrapper, point: Point) -> Point {\n\
            let result = make();\n\
            let read = point.x;\n\
            let area = point.area();\n\
            let direct = point.read();\n\
            result\n\
        }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");
    let point = snapshot
        .package
        .items()
        .find(|(_, item)| item.name == "Point")
        .map(|(key, _)| *key)
        .expect("Point has facts");
    let alias = snapshot
        .package
        .items()
        .find(|(_, item)| item.name == "Alias")
        .map(|(key, item)| (*key, item))
        .expect("Alias has facts");
    assert_eq!(alias.1.kind, DefKind::TypeAlias);
    assert_eq!(alias.1.type_target, Some(point));

    let wrapper = snapshot
        .package
        .items()
        .find(|(_, item)| item.name == "Wrapper")
        .map(|(_, item)| item)
        .expect("Wrapper has facts");
    assert_eq!(wrapper.deref_target.as_deref(), Some("Point"));
    assert_eq!(wrapper.deref_target_key, Some(point));

    let point_item = snapshot
        .package
        .item(&point)
        .expect("Point facts are addressable");
    let twice = point_item
        .members
        .iter()
        .find(|member| member.name == "twice")
        .expect("the trait default is included");
    assert!(twice.has_receiver);
    assert!(twice.has_body);
    assert_eq!(twice.return_ty.as_deref(), Some("i32"));

    let pair = snapshot
        .package
        .items()
        .find(|(_, item)| item.name == "Pair")
        .map(|(_, item)| item)
        .expect("Pair has facts");
    let both = pair
        .members
        .iter()
        .find(|member| member.name == "Both")
        .expect("the tuple variant is included");
    assert_eq!(
        both.fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        vec!["0", "1"]
    );
    assert_eq!(both.fields[0].ty.as_deref(), Some("i32"));

    let parameter = snapshot
        .file
        .locals()
        .iter()
        .find(|local| local.name == "point")
        .expect("the parameter is recorded");
    assert_eq!(parameter.ty_key, Some(point));
    assert!(
        snapshot
            .file
            .expressions()
            .iter()
            .any(|expression| expression.ty_key == Some(point)),
        "an expression keeps the nominal identity"
    );
    let field = snapshot
        .file
        .fields()
        .iter()
        .find(|field| field.name == "x")
        .expect("the field access is recorded");
    assert_eq!(field.owner_key, Some(point));
    let method = snapshot
        .file
        .methods()
        .iter()
        .find(|method| method.name == "read")
        .expect("the method call is recorded");
    assert_eq!(method.receiver_key, Some(point), "{method:?}");
    let call = snapshot
        .file
        .calls()
        .iter()
        .find(|call| call.name == "make")
        .expect("the call is recorded");
    assert_eq!(call.return_key, Some(point));
    let ret = snapshot
        .file
        .returns()
        .iter()
        .find(|ret| {
            ret.kind == ReturnKind::Function
                && ret.ty.as_deref() == Some("Point")
                && ret.ty_key == Some(point)
        })
        .unwrap_or_else(|| {
            panic!(
                "the return identity is recorded: {:?}",
                snapshot.file.returns()
            )
        });
    assert_eq!(ret.ty.as_deref(), Some("Point"));
}

#[test]
fn macro_generated_locals_are_marked_generated() {
    let text = "module app;\n\
        macro two_bindings -> stmt { () => { let left = 3; let right = 4; } }\n\
        public func main() { two_bindings!(); }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");
    let generated = snapshot
        .file
        .locals()
        .iter()
        .filter(|local| local.name == "left" || local.name == "right")
        .collect::<Vec<_>>();
    assert!(!generated.is_empty(), "the generated bindings are recorded");
    assert!(
        generated.iter().all(|local| local.generated),
        "generated bindings carry the expansion marker: {generated:?}"
    );
}

#[test]
fn a_declarative_call_reports_the_type_it_produced() {
    // The editor lowers a declarative expansion in place, so the node the call
    // became is type checked here: the type, its nominal identity, and its
    // layout all come from that node, not from a declaration.
    let text = "module app;\n\
        public struct Pair { left: i32, right: i32 }\n\
        func make_pair() -> Pair { Pair { left: 1, right: 2 } }\n\
        macro pair -> expr { () => make_pair() }\n\
        public func main() -> Pair { pair!() }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");
    let expansion = snapshot
        .file
        .expansions()
        .first()
        .unwrap_or_else(|| panic!("the call is recorded: {:?}", snapshot.file.expansions()));
    let produced = expansion
        .produced
        .as_ref()
        .unwrap_or_else(|| panic!("the call produced a value: {expansion:?}"));
    assert_eq!(produced.ty.as_deref(), Some("Pair"), "{produced:?}");
    let pair = snapshot
        .package
        .items()
        .find(|(_, item)| item.name == "Pair")
        .map(|(key, _)| *key)
        .expect("`Pair` has facts");
    assert_eq!(produced.ty_key, Some(pair), "{produced:?}");
    assert_eq!(
        produced.layout,
        Some(crate::LayoutFacts { size: 8, align: 4 }),
        "two `i32` fields lay out in eight bytes: {produced:?}"
    );
}

#[test]
fn an_annotation_the_expansion_leans_on_reaches_the_produced_type() {
    // The expansion names a variant without its argument, so the type is the one
    // the surrounding annotation inferred. The fact follows the compiler, which
    // is what a hover shows for an inferred `vec![]`.
    let text = "module app;\n\
        public enum Maybe<T> { Some(T), None }\n\
        macro nothing -> expr { () => Maybe::None }\n\
        public func main() -> Maybe<i32> { nothing!() }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");
    let production = snapshot
        .file
        .expansions()
        .first()
        .and_then(|expansion| expansion.produced.clone())
        .unwrap_or_else(|| {
            panic!(
                "the call produced a value: {:?}",
                snapshot.file.expansions()
            )
        });
    assert_eq!(
        production.ty.as_deref(),
        Some("Maybe<i32>"),
        "{production:?}"
    );
}

#[test]
fn a_call_that_never_expanded_reports_no_production() {
    // The only rule takes an argument, so no fragment exists and there is no
    // checked node to describe. Nothing is invented for the call.
    let text = "module app;\n\
        macro echoes -> expr { ($value:expr) => $value }\n\
        public func main() -> i32 { echoes!() }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");
    assert!(
        snapshot
            .file
            .expansions()
            .iter()
            .all(|expansion| expansion.produced.is_none()),
        "a call that never expanded produced nothing: {:?}",
        snapshot.file.expansions()
    );
}

#[test]
fn a_supermacro_call_reports_its_signature_and_its_production() {
    // The header phase compiles no macro program, so the editor reports the
    // declared shape of the call and says it produced nothing: the field is
    // `None` rather than a guess.
    let text = "module app;\n\
        public struct Invocation { a: u64 }\n\
        public struct Expr { a: u64 }\n\
        public struct Outcome<T> { value: T }\n\
        @supermacro(signature(message: str, args: expr*), capabilities(emit))\n\
        public func info(input: Invocation) -> Outcome<Expr> { }\n\
        @supermacro(capabilities(emit))\n\
        public func raw(input: Invocation) -> Outcome<Expr> { }\n\
        public func main() { info!(\"a\"); }\n";
    let (db, files) = setup(&[text]);
    let snapshot = db
        .semantic_snapshot(files[0])
        .expect("the snapshot is built");
    let call = snapshot.file.supermacro_calls().first().unwrap_or_else(|| {
        panic!(
            "the call is recorded: {:?}",
            snapshot.file.supermacro_calls()
        )
    });
    assert_eq!(call.macro_name, "info");
    assert!(
        call.produced.is_none(),
        "no macro ran, so nothing was produced: {call:?}"
    );
    let info = snapshot
        .package
        .items()
        .find(|(_, item)| item.name == "info")
        .map(|(key, _)| *key)
        .expect("`info` has facts");
    let macro_facts = snapshot
        .package
        .item(&info)
        .and_then(|item| item.macro_facts.clone())
        .expect("the declaration carries its contract");
    let signature = macro_facts
        .signature
        .clone()
        .unwrap_or_else(|| panic!("the declaration states a shape: {macro_facts:?}"));
    assert_eq!(signature.text, "message: str, args: expr*");
    let kinds: Vec<(&str, &str)> = signature
        .parameters
        .iter()
        .map(|parameter| {
            (
                db.symbol_name(parameter.name),
                match parameter.marker {
                    seal_attributes::SignatureMarker::Required => "",
                    seal_attributes::SignatureMarker::Repetition => "*",
                    seal_attributes::SignatureMarker::Optional => "?",
                },
            )
        })
        .collect();
    assert_eq!(kinds, vec![("message", ""), ("args", "*")]);

    // A macro that states no shape has none to render: the consumer says it
    // takes raw tokens instead of inventing a parameter list.
    let raw = snapshot
        .package
        .items()
        .find(|(_, item)| item.name == "raw")
        .map(|(key, _)| *key)
        .expect("`raw` has facts");
    let raw_facts = snapshot
        .package
        .item(&raw)
        .and_then(|item| item.macro_facts.clone())
        .expect("`raw` carries its contract");
    assert!(
        raw_facts.signature.is_none(),
        "a declaration without a signature keeps none: {raw_facts:?}"
    );
}

#[test]
fn a_prelude_supermacro_call_is_recorded() {
    // The standard library publishes its macros through the prelude, so a call
    // in a module that declares no such name still has a call fact for the
    // editor to answer from.
    let files = allocate(4);
    let mut db = RootDatabase::new();
    db.set_file_text(
        files[0],
        Arc::from(
            "module logging;\n\
             public struct Invocation { a: u64 }\n\
             public struct Expr { a: u64 }\n\
             public struct Outcome<T> { value: T }\n\
             @supermacro(signature(message: str), capabilities(emit))\n\
             public func info(input: Invocation) -> Outcome<Expr> { }\n",
        ),
    );
    db.set_file_text(
        files[1],
        Arc::from("module prelude;\npublic use logging::info;\n"),
    );
    db.set_file_text(files[2], Arc::from("func main() { info!(\"hi\"); }\n"));
    db.set_file_text(files[3], Arc::from("module unused;\n"));
    let mut core = project(&files[..2]);
    core.packages[0].name = "core".to_owned();
    core.packages[0].exposed.push(vec!["logging".to_owned()]);
    core.packages[0].exposed.push(vec!["prelude".to_owned()]);
    let mut app = project(&files[2..]);
    app.packages[0].name = "app".to_owned();
    app.packages[0].prelude = Some(Prelude {
        package: 0,
        module: vec!["prelude".to_owned()],
    });
    db.set_project(Project {
        packages: vec![core.packages.remove(0), app.packages.remove(0)],
        primary: 1,
    })
    .expect("the project is valid");

    let snapshot = db
        .semantic_snapshot(files[2])
        .expect("the snapshot is built");
    let calls = snapshot.file.supermacro_calls();
    let call = calls.first().unwrap_or_else(|| {
        panic!("the prelude call is recorded: {calls:?}");
    });
    assert_eq!(call.macro_name, "info");
    // The target is declared by the prelude's package, so its facts come from
    // that package rather than from the calling file's.
    let declaring = db
        .project()
        .and_then(|project| project.package_of_file(call.target.file))
        .expect("the declaring package is in the project");
    let signature = db
        .package_semantics(declaring)
        .and_then(|semantics| semantics.item(&call.target).cloned())
        .and_then(|item| item.macro_facts)
        .and_then(|facts| facts.signature)
        .unwrap_or_else(|| panic!("the target carries its shape: {call:?}"));
    assert_eq!(signature.text, "message: str");
}

#[test]
fn exports_merge_declarations_and_visible_reexports() {
    let (mut db, files) = setup(&[
        "public use shared::Thing;\n\
         public use shared::Choice::Some as Selected;\n\
         public struct Point { x: i32 }\n\
         private func hidden() {}\n",
        "module shared;\n\
         public struct Thing { x: i32 }\n\
         public enum Choice { Some(i32), None }\n",
    ]);
    let mut exposed = project(&files);
    exposed.packages[0].exposed.push(vec!["shared".to_owned()]);
    db.set_project(exposed).expect("the project is valid");
    let facts = db.package_facts(0).expect("the package lowers");
    let exports = facts.exports(&ModulePath::root());
    let index = |label: &str| {
        exports
            .iter()
            .position(|export| db.symbol_name(export.name) == label)
            .unwrap_or_else(|| panic!("{label}: {:?}", names(&db, &exports)))
    };
    assert!(index("Point") < index("Thing"), "declarations come first");
    assert_eq!(exports[index("Point")].visibility, Visibility::Public);
    assert_eq!(exports[index("hidden")].visibility, Visibility::Private);
    assert_eq!(exports[index("Thing")].visibility, Visibility::Public);
    let selected = &exports[index("Selected")];
    assert_eq!(selected.visibility, Visibility::Public);
    assert!(matches!(selected.target, Imported::Variant { .. }));
}

/// Returns the labels of `exports`, for failure messages.
fn names<'a>(db: &'a RootDatabase, exports: &[crate::semantic::Export]) -> Vec<&'a str> {
    exports
        .iter()
        .map(|export| db.symbol_name(export.name))
        .collect()
}

#[test]
fn a_prelude_module_can_reexport_an_item() {
    let files = allocate(3);
    let mut db = RootDatabase::new();
    db.set_file_text(
        files[0],
        Arc::from("module prelude;\npublic use support::answer;\n"),
    );
    db.set_file_text(
        files[1],
        Arc::from("module support;\npublic func answer() -> i32 { 42 }\n"),
    );
    db.set_file_text(files[2], Arc::from("func main() {}\n"));
    let mut core = project(&files[..2]);
    core.packages[0].name = "core".to_owned();
    core.packages[0].exposed.push(vec!["support".to_owned()]);
    core.packages[0].exposed.push(vec!["prelude".to_owned()]);
    let mut app = project(&files[2..]);
    app.packages[0].name = "app".to_owned();
    app.packages[0].prelude = Some(Prelude {
        package: 0,
        module: vec!["prelude".to_owned()],
    });
    db.set_project(Project {
        packages: vec![core.packages.remove(0), app.packages.remove(0)],
        primary: 1,
    })
    .expect("the project is valid");
    let facts = db.package_facts(0).expect("the prelude package lowers");
    let exports = facts.exports(&path(&db, &["prelude"]));
    assert_eq!(names(&db, &exports), vec!["answer"]);
}

#[test]
fn exports_exclude_names_a_child_module_declares() {
    let (db, _files) = setup(&[
        "module api;\npublic struct Point { x: i32 }\n",
        "module api::detail;\npublic struct Detail { x: i32 }\n",
    ]);
    let facts = db.package_facts(0).expect("the package lowers");
    let api = path(&db, &["api"]);
    let detail = path(&db, &["api", "detail"]);
    let labels = names(&db, &facts.exports(&api));
    assert_eq!(labels, vec!["Point"]);
    let children: Vec<_> = facts
        .children(&api)
        .map(|facts| facts.path.clone())
        .collect();
    assert_eq!(children, vec![detail.clone()]);
    assert_eq!(names(&db, &facts.exports(&detail)), vec!["Detail"]);
}

#[test]
fn a_supermacro_contract_error_reaches_the_snapshot() {
    // The header phase runs the engine, so a definition the compiler refuses is
    // reported by the analysis like any other error. Without a host the header
    // would be silent about it.
    let text = "@supermacro(form = derive)\nfunc marker(input: i32) -> i32 { 1 }\n\n@derive(marker)\nstruct Counter {\n  value: i32,\n}\n";
    let (db, files) = setup(&[text]);
    let diagnostics = db.header_diagnostics(0).expect("the package lowers");
    assert!(
        !diagnostics.is_empty(),
        "a derive with the wrong shape is reported: {:?}",
        diagnostics.entries()
    );
    let reported = diagnostics
        .for_file(files[0])
        .any(|diagnostic| diagnostic.code.as_deref() == Some("E2301"));
    assert!(reported, "{:?}", diagnostics.entries());
}

#[test]
fn a_revision_cancelled_by_a_write_stores_nothing() {
    // The doc comment names the two invocation markers, so the revision takes
    // the expansion path instead of the macro-free short circuit.
    let (db, files) = setup(&[
        "/// A macro is written `name!(...)` or `@name`.\npublic func answer() -> i32 { 42 }\n",
    ]);
    let before = db.expansions().expect("the package lowers");
    let files_before = db.file_count();
    let stale = db.clone();
    let mut writer = db;
    let started = Arc::new(Barrier::new(2));
    let worker_gate = Arc::clone(&started);
    let worker = std::thread::spawn(move || {
        worker_gate.wait();
        let mut cancelled = false;
        for _ in 0..1_000_000 {
            let result = salsa::Cancelled::catch(std::panic::AssertUnwindSafe(|| {
                stale.expansions().is_some()
            }));
            if result.is_err() {
                cancelled = true;
                break;
            }
        }
        (cancelled, stale.file_count())
    });
    started.wait();
    writer.set_file_text(files[0], Arc::from("public func other() -> i32 { 7 }\n"));
    let (cancelled, files_after) = worker.join().expect("the worker finishes");
    assert!(cancelled, "the write cancels the query that was running");
    assert_eq!(
        files_after, files_before,
        "the cancelled revision stores no generated input"
    );
    assert!(
        before.is_empty(),
        "the facts the earlier revision computed stay what they were"
    );
    let answer = writer.expansions().expect("the new revision lowers");
    assert!(answer.is_empty());
}

#[test]
fn packages_outside_the_lowering_closure_do_not_report_on_the_primary_file() {
    let files = allocate(2);
    let mut db = RootDatabase::new();
    db.set_file_text(files[0], Arc::from("func main() {}\n"));
    db.set_file_text(files[1], Arc::from("func unused() {}\n"));
    let mut unrelated = project(&files[1..]);
    unrelated.packages[0].name = "unrelated".to_owned();
    unrelated.packages[0].exposed = vec![vec!["missing".to_owned()]];
    let mut app = project(&files[..1]);
    app.packages[0].name = "app".to_owned();
    db.set_project(Project {
        packages: vec![unrelated.packages.remove(0), app.packages.remove(0)],
        primary: 1,
    })
    .expect("the project is valid");
    let diagnostics = db
        .file_frontend_diagnostics(files[0])
        .expect("the file lowers");
    assert!(
        diagnostics.for_file(files[0]).next().is_none(),
        "a package outside the closure must not report on the app file: {:?}",
        diagnostics.entries()
    );
}

#[test]
fn per_file_diagnostics_split_header_body_and_frontend_from_one_lowering() {
    let (db, files) =
        setup(&["func same() {}\nfunc same() {}\npublic func broken() -> i32 { true }\n"]);
    let header = db.header_diagnostics(0).expect("the package lowers");
    let file_header = db
        .file_header_diagnostics(files[0])
        .expect("the file lowers");
    assert_eq!(file_header.entries(), header.entries());
    assert!(
        file_header
            .for_file(files[0])
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E2001")),
        "the header error is located in the file"
    );
    let body = db.file_body_diagnostics(files[0]).expect("the file lowers");
    assert!(
        body.for_file(files[0])
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
        "the body error is reported: {:?}",
        body.entries()
    );
    assert!(
        !body
            .for_file(files[0])
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E2001")),
        "the body query excludes the header error: {:?}",
        body.entries()
    );
    let frontend = db
        .file_frontend_diagnostics(files[0])
        .expect("the file lowers");
    let codes: Vec<Option<&str>> = frontend
        .for_file(files[0])
        .map(|diagnostic| diagnostic.code.as_deref())
        .collect();
    assert!(codes.contains(&Some("E2001")), "{codes:?}");
    assert!(codes.contains(&Some("E3001")), "{codes:?}");
}

#[test]
fn per_file_body_diagnostics_check_the_requested_file_of_a_multi_file_package() {
    let (db, files) = setup(&[
        "module app;\npublic func broken() -> i32 { true }\n",
        "module util;\npublic func other() -> i32 { false }\n",
    ]);
    let app = db
        .file_body_diagnostics(files[0])
        .expect("the first file lowers");
    assert!(
        app.for_file(files[0])
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
        "{:?}",
        app.entries()
    );
    assert!(app.for_file(files[1]).next().is_none());
    let util = db
        .file_body_diagnostics(files[1])
        .expect("the second file lowers");
    assert!(
        util.for_file(files[1])
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
        "{:?}",
        util.entries()
    );
    assert!(util.for_file(files[0]).next().is_none());
}

#[test]
fn a_whitespace_edit_inside_a_body_rebases_its_diagnostic() {
    let (mut db, files) = setup(&["func main() -> i32 {\n  let mut map = 0;\n  let x = 1;\n}\n"]);
    let find = |db: &RootDatabase, file: FileId| -> (u32, u32) {
        let body = db.file_body_diagnostics(file).expect("the file lowers");
        let diagnostic = body
            .for_file(file)
            .find(|diagnostic| diagnostic.code.as_deref() == Some("E3001"))
            .unwrap_or_else(|| panic!("the mismatch is reported: {:?}", body.entries()));
        (diagnostic.range.start, diagnostic.range.end)
    };
    assert_eq!(find(&db, files[0]), (19, 54));
    db.set_file_text(
        files[0],
        Arc::from("func main() -> i32 {\n  let mut map = 0;\n\n    let x = 1;\n}\n"),
    );
    assert_eq!(
        find(&db, files[0]),
        (19, 57),
        "a newline and indentation move the block end"
    );
}

#[test]
fn an_import_used_by_a_test_body_is_not_unused() {
    let files = allocate(2);
    let mut db = RootDatabase::new();
    db.set_file_text(
        files[0],
        Arc::from("use util::helper;\n@test\nfunc uses_helper() { assert_eq(helper(), 2); }\n"),
    );
    db.set_file_text(
        files[1],
        Arc::from("module util;\ninternal func helper() -> i32 { 2 }\n"),
    );
    let mut model = project(&files);
    model.packages[0].cfg.test = true;
    db.set_project(model).expect("the project is valid");
    let body = db.file_body_diagnostics(files[0]).expect("the file lowers");
    assert!(
        body.for_file(files[0])
            .all(|diagnostic| !diagnostic.message.contains("never used")),
        "a test body uses the import: {:?}",
        body.entries()
    );
}

#[test]
fn a_local_constant_or_static_initializer_is_checked_like_seal_check() {
    let (db, files) =
        setup(&["func main() {\n  const LIMIT: i32 = true;\n  static VALUE: bool = 1;\n}\n"]);
    let body = db.file_body_diagnostics(files[0]).expect("the file lowers");
    let mismatches: Vec<_> = body
        .for_file(files[0])
        .filter(|diagnostic| diagnostic.code.as_deref() == Some("E3001"))
        .collect();
    assert_eq!(mismatches.len(), 2, "{:?}", body.entries());
}

#[test]
fn prepare_reuses_the_cached_parse_arcs_without_cloning_trees() {
    let (db, files) = setup(&[
        "module app;\npublic func one() -> i32 { 1 }\n",
        "module helper;\npublic func two() -> i32 { 2 }\n",
    ]);
    let workspace = db.workspace_input().expect("the workspace is installed");
    let model = db.project().expect("the project is installed");
    let prepared = super::prepare(&db, workspace, model).expect("the package prepares");
    assert_eq!(prepared.asts.len(), files.len());
    for (index, file) in files.iter().enumerate() {
        let parsed = db.parse(*file).expect("the file parses");
        assert!(
            Arc::ptr_eq(&prepared.asts[index].1, &parsed),
            "file {file} borrows its cached parse instead of cloning the AST"
        );
    }
}

#[test]
fn register_files_is_sorted_and_keeps_shared_text() {
    let files = allocate(2);
    let first_text: Arc<str> = Arc::from("module helper;\npublic func one() -> i32 { 1 }\n");
    let second_text: Arc<str> = Arc::from("module app;\npublic func two() -> i32 { 2 }\n");
    let mut db = RootDatabase::new();
    db.set_file_text(files[1], Arc::clone(&first_text));
    db.set_file_text(files[0], Arc::clone(&second_text));
    let model = Project {
        packages: vec![Package {
            name: "main".to_owned(),
            edition: seal_version::Edition::CURRENT,
            files: vec![
                PackageFile {
                    file: files[1],
                    primary: true,
                },
                PackageFile {
                    file: files[0],
                    primary: false,
                },
            ],
            exposed: vec![Vec::new()],
            dependencies: Vec::new(),
            cfg: seal_hir::CfgEnvironment::default(),
            prelude: None,
            stdlib: false,
        }],
        primary: 0,
    };
    db.set_project(model.clone()).expect("the project is valid");
    let session = seal_session::Session::with_emitter(seal_session::Options::default(), None)
        .expect("the session builds")
        .share_interner(Arc::clone(db.symbols()));
    let workspace = db.workspace_input().expect("the workspace is installed");
    super::register_files(&db, workspace, &model, &session);
    let map = session.source_map();
    assert_eq!(map.len(), 2, "every named file registers once");
    for (id, expected) in files.iter().enumerate() {
        let span_id = seal_span::FileId::from_usize(id);
        let registered = map.file(span_id).expect("the id is registered");
        let shared = db.text(*expected).expect("the input has text");
        assert!(
            Arc::ptr_eq(registered.shared_text(), &shared),
            "file {id} keeps the database text allocation"
        );
        assert_eq!(registered.len(), shared.len() as u32);
    }
}

thread_local! {
    static HEADER_STATE_RUNS: Cell<usize> = const { Cell::new(0) };
    static OWNER_BODY_RUNS: Cell<usize> = const { Cell::new(0) };
}

#[salsa::tracked]
fn counted_header_state(db: &dyn Db, workspace: WorkspaceInput, package: u32) -> u128 {
    HEADER_STATE_RUNS.with(|runs| runs.set(runs.get() + 1));
    super::package::package_header_lowering_query(db, workspace, package)
        .map_or(0, |state| state.key())
}

#[salsa::tracked]
fn counted_owner_body(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
    file: FileId,
    item: u32,
) -> u128 {
    OWNER_BODY_RUNS.with(|runs| runs.set(runs.get() + 1));
    super::owner::owner_body_query(db, workspace, package, file, item)
        .map_or(0, |result| result.key())
}

fn header_runs(db: &RootDatabase, package: u32) -> u128 {
    let workspace = db.workspace_input().expect("the workspace is installed");
    *counted_header_state(db, workspace, package)
}

fn owner_runs(db: &RootDatabase, package: u32, file: FileId, item: u32) -> u128 {
    let workspace = db.workspace_input().expect("the workspace is installed");
    *counted_owner_body(db, workspace, package, file, item)
}

#[test]
fn header_item_tree_tracks_header_tokens_and_ignores_bodies() {
    let (mut db, files) = setup(&[
        "public func answer() -> i32 { 42 }\nmacro make -> item { () => { func generated() {} } }\n",
        "public func other() {}\n",
    ]);
    let workspace = db.workspace_input().expect("the workspace is installed");
    let before = super::header_tree::header_item_tree(&db, workspace, files[0])
        .expect("the header tree exists");
    assert!(!before.is_empty());
    let layout_before = super::header_tree::header_layout_query(&db, workspace, files[0])
        .expect("the layout exists");
    for body in [
        "public func answer() -> i32 { 43 }\nmacro make -> item { () => { func generated() {} } }\n",
        "public func answer() -> i32 {\n    40 + 2\n}\nmacro make -> item { () => { func generated() {} } }\n",
    ] {
        db.set_file_text(files[0], Arc::from(body));
        let after = super::header_tree::header_item_tree(&db, workspace, files[0])
            .expect("the header tree exists");
        assert_eq!(*after, *before, "a body edit keeps the header tree equal");
        let layout_after = super::header_tree::header_layout_query(&db, workspace, files[0])
            .expect("the current layout exists");
        if body.contains("40 + 2") {
            let last = u32::try_from(layout_before.len() - 1).expect("small");
            assert_ne!(
                layout_before.lexeme(last),
                layout_after.lexeme(last),
                "the current layout moves the header tokens after the body"
            );
            assert_ne!(layout_before.text_len(), layout_after.text_len());
        }
    }
    let original = "public func answer() -> i32 { 42 }\nmacro make -> item { () => { func generated() {} } }\n";
    for header in [
        "func answer() -> i32 { 42 }\nmacro make -> item { () => { func generated() {} } }\n",
        "public func answer() -> i64 { 42 }\nmacro make -> item { () => { func generated() {} } }\n",
        "use dependency::item;\npublic func answer() -> i32 { 42 }\nmacro make -> item { () => { func generated() {} } }\n",
        "@deprecated(since: \"0.2.0\")\npublic func answer() -> i32 { 42 }\nmacro make -> item { () => { func generated() {} } }\n",
        "public func answer() -> i32 { 42 }\nmacro make -> item { () => { func renamed() {} } }\n",
    ] {
        db.set_file_text(files[0], Arc::from(header));
        let changed = super::header_tree::header_item_tree(&db, workspace, files[0])
            .expect("the header tree exists");
        assert_ne!(
            *changed, *before,
            "a header edit changes the tree: {header}"
        );
    }
    db.set_file_text(files[0], Arc::from(original));
    db.set_file_text(files[1], Arc::from("public func other() -> i32 { 1 }\n"));
    let unrelated = super::header_tree::header_item_tree(&db, workspace, files[0])
        .expect("the header tree exists");
    assert_eq!(*unrelated, *before, "another file does not change the tree");
}

#[test]
fn utf8_body_edits_keep_header_ranges_in_bytes() {
    let source = "func first() -> i32 {\n    1\n}\nfunc duplicate() {}\nfunc duplicate() {}\n";
    let (mut db, files) = setup(&[source]);
    let before = db
        .header_diagnostics(0)
        .expect("diagnostics lower")
        .entries()
        .last()
        .expect("duplicate is reported")
        .diagnostic
        .range;
    let inserted = "    // αβγ 日本\n";
    let edited = source.replace("    1\n", &format!("    1\n{inserted}"));
    db.set_file_text(files[0], Arc::from(edited));
    let after = db
        .header_diagnostics(0)
        .expect("diagnostics lower")
        .entries()
        .last()
        .expect("duplicate is reported")
        .diagnostic
        .range;
    let delta = u32::try_from(inserted.len()).expect("the insertion is small");
    assert_eq!(after.start, before.start + delta);
    assert_eq!(after.end, before.end + delta);
}

#[test]
fn body_line_shift_rebases_header_diagnostics_without_rerunning_headers() {
    let (mut db, files) = setup(&["func shift_target() -> i32 {\n    1\n}\n\
         func duplicate() {}\nfunc duplicate() {}\n"]);
    let before_facts = db.package_facts(0).expect("the package lowers");
    let before_diag = db.header_diagnostics(0).expect("diagnostics lower");
    let before_range = before_diag
        .entries()
        .last()
        .expect("duplicate is reported")
        .diagnostic
        .range;
    HEADER_STATE_RUNS.with(|runs| runs.set(0));
    let _ = header_runs(&db, 0);
    assert_eq!(HEADER_STATE_RUNS.with(Cell::get), 1);

    db.set_file_text(
        files[0],
        Arc::from(
            "func shift_target() -> i32 {\n    1\n    + 2\n    + 3\n}\n\
             func duplicate() {}\nfunc duplicate() {}\n",
        ),
    );
    let after_facts = db.package_facts(0).expect("the package lowers");
    assert_eq!(before_facts, after_facts, "header facts stay equal");
    let _ = header_runs(&db, 0);
    assert_eq!(
        HEADER_STATE_RUNS.with(Cell::get),
        1,
        "body edit with a line shift must not rerun the header state"
    );
    let after_diag = db.header_diagnostics(0).expect("diagnostics lower");
    let after_range = after_diag
        .entries()
        .last()
        .expect("duplicate is reported")
        .diagnostic
        .range;
    assert!(after_range.start > before_range.start, "diagnostic moved");
    assert_eq!(
        after_range.start - before_range.start,
        16,
        "range shifts by the inserted body text"
    );
    assert_eq!(
        after_range.end - before_range.end,
        16,
        "end shifts by the inserted body text"
    );
}

#[test]
fn header_token_changes_invalidate_the_package_state() {
    let (mut db, files) = setup(&["public func answer() -> i32 { 42 }\n"]);
    let before = db.package_facts(0).expect("the package lowers");
    HEADER_STATE_RUNS.with(|runs| runs.set(0));
    let mut key = header_runs(&db, 0);
    assert_eq!(HEADER_STATE_RUNS.with(Cell::get), 1);
    assert_ne!(key, 0);
    for text in [
        "internal func answer() -> i32 { 42 }\n",
        "public func answer(value: i32) -> i32 { 42 }\n",
        "public func answer() -> i64 { 42 }\n",
        "public func renamed() -> i32 { 42 }\n",
    ] {
        db.set_file_text(files[0], Arc::from(text));
        let next = header_runs(&db, 0);
        assert_ne!(key, next, "header change must change the state: {text}");
        key = next;
    }
    let after = db.package_facts(0).expect("the package lowers");
    assert_ne!(before, after, "renamed declaration changes the facts");
    assert!(
        HEADER_STATE_RUNS.with(Cell::get) > 1,
        "header token edits rerun the package header state"
    );
}

#[test]
fn editing_one_owner_rechecks_only_that_owner() {
    let (mut db, files) = setup(&["func first() -> i32 {\n    1\n}\n\
         func second() -> i32 {\n    2\n}\n"]);
    OWNER_BODY_RUNS.with(|runs| runs.set(0));
    let first_before = owner_runs(&db, 0, files[0], 0);
    let second_before = owner_runs(&db, 0, files[0], 1);
    assert_ne!(first_before, 0);
    assert_ne!(second_before, 0);
    assert_eq!(OWNER_BODY_RUNS.with(Cell::get), 2);
    HEADER_STATE_RUNS.with(|runs| runs.set(0));
    let _ = header_runs(&db, 0);
    let headers_before = HEADER_STATE_RUNS.with(Cell::get);

    db.set_file_text(
        files[0],
        Arc::from(
            "func first() -> i32 {\n    10\n    + 20\n}\n\
             func second() -> i32 {\n    2\n}\n",
        ),
    );
    let first_after = owner_runs(&db, 0, files[0], 0);
    assert_ne!(first_before, first_after, "edited owner reruns");
    let second_after = owner_runs(&db, 0, files[0], 1);
    assert_eq!(second_before, second_after, "other owner backdates");
    let _ = header_runs(&db, 0);
    assert_eq!(
        HEADER_STATE_RUNS.with(Cell::get),
        headers_before,
        "editing a body does not rerun package headers"
    );
    assert_eq!(
        OWNER_BODY_RUNS.with(Cell::get),
        3,
        "only the edited owner executes its body query again"
    );
}

#[test]
fn const_trait_default_and_closure_bodies_are_owners() {
    let source = "trait Shape {\n    func label(self: *Self) -> i32 { true }\n}\nconst LIMIT: i32 = 3;\nfunc with_closure(value: i32) -> i32 {\n    let add = |item: i32| item + 1;\n    add(value)\n}\n";
    let (mut db, files) = setup(&[source]);
    let diagnostics = db.file_body_diagnostics(files[0]).expect("the file lowers");
    assert!(
        diagnostics
            .for_file(files[0])
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
        "the trait default body is checked: {:?}",
        diagnostics.entries()
    );
    let snapshot = db.semantic_snapshot(files[0]).expect("snapshot builds");
    assert!(
        snapshot
            .file
            .returns()
            .iter()
            .any(|fact| fact.kind == super::ReturnKind::Closure),
        "the closure has return facts: {:?}",
        snapshot.file.returns()
    );
    assert!(
        snapshot.file.expressions().iter().any(|fact| fact
            .callable
            .as_ref()
            .is_some_and(|callable| callable.parameters.len() == 1)),
        "the closure expression keeps its callable shape: {:?}",
        snapshot.file.expressions()
    );
    HEADER_STATE_RUNS.with(|runs| runs.set(0));
    let _ = header_runs(&db, 0);
    assert_eq!(HEADER_STATE_RUNS.with(Cell::get), 1);
    let edited = source.replace("{ true }", "{ 1 }");
    db.set_file_text(files[0], Arc::from(edited));
    let after = db.file_body_diagnostics(files[0]).expect("the file lowers");
    assert!(
        !after
            .for_file(files[0])
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
        "the fixed trait default body clears the error: {:?}",
        after.entries()
    );
    let _ = header_runs(&db, 0);
    assert_eq!(
        HEADER_STATE_RUNS.with(Cell::get),
        1,
        "editing a trait default body does not rerun package headers"
    );
}

#[test]
fn multi_file_batch_edits_only_rerun_the_changed_owner() {
    let (mut db, files) = setup(&[
        "func one() -> i32 { 1 }\nfunc two() -> i32 { 2 }\n",
        "func three() -> i32 { 3 }\nfunc four() -> i32 { 4 }\n",
    ]);
    let one_before = owner_runs(&db, 0, files[0], 0);
    let two_before = owner_runs(&db, 0, files[0], 1);
    let three_before = owner_runs(&db, 0, files[1], 0);
    let four_before = owner_runs(&db, 0, files[1], 1);
    assert!(one_before != 0 && two_before != 0 && three_before != 0 && four_before != 0);
    HEADER_STATE_RUNS.with(|runs| runs.set(0));
    let _ = header_runs(&db, 0);
    let headers_before = HEADER_STATE_RUNS.with(Cell::get);
    db.set_file_text(
        files[0],
        Arc::from("func one() -> i32 { 10 }\nfunc two() -> i32 { 2 }\n"),
    );
    assert_ne!(owner_runs(&db, 0, files[0], 0), one_before);
    assert_eq!(owner_runs(&db, 0, files[0], 1), two_before);
    assert_eq!(owner_runs(&db, 0, files[1], 0), three_before);
    assert_eq!(owner_runs(&db, 0, files[1], 1), four_before);
    let _ = header_runs(&db, 0);
    assert_eq!(HEADER_STATE_RUNS.with(Cell::get), headers_before);
}

#[test]
fn transitive_export_changes_invalidate_dependent_packages() {
    let files = allocate(3);
    let mut db = RootDatabase::new();
    db.set_file_text(
        files[0],
        Arc::from("public func base() -> i32 { 1 }\nfunc hidden() -> i32 { 2 }\n"),
    );
    db.set_file_text(
        files[1],
        Arc::from("use base::base;\npublic func mid() -> i32 { base() }\n"),
    );
    db.set_file_text(
        files[2],
        Arc::from("use mid::mid;\npublic func call() -> i32 { mid() }\n"),
    );
    let mut base = project(&files[0..1]).packages.remove(0);
    base.name = "base".to_owned();
    let mut mid = project(&files[1..2]).packages.remove(0);
    mid.name = "mid".to_owned();
    mid.dependencies = vec![Dependency {
        alias: "base".to_owned(),
        package: 0,
    }];
    let mut app = project(&files[2..3]).packages.remove(0);
    app.name = "app".to_owned();
    app.exposed = Vec::new();
    app.dependencies = vec![Dependency {
        alias: "mid".to_owned(),
        package: 1,
    }];
    let model = Project {
        packages: vec![base, mid, app],
        primary: 2,
    };
    db.set_project(model).expect("the project is valid");

    HEADER_STATE_RUNS.with(|runs| runs.set(0));
    let base_before = header_runs(&db, 0);
    let mid_before = header_runs(&db, 1);
    let app_before = header_runs(&db, 2);
    assert_eq!(HEADER_STATE_RUNS.with(Cell::get), 3);
    db.set_file_text(
        files[0],
        Arc::from("public func base() -> i32 { 10 }\nfunc hidden() -> i32 { 2 }\n"),
    );
    let _ = header_runs(&db, 0);
    let _ = header_runs(&db, 1);
    let _ = header_runs(&db, 2);
    assert_eq!(
        HEADER_STATE_RUNS.with(Cell::get),
        3,
        "a private body edit in the base package reruns no header"
    );
    db.set_file_text(
        files[0],
        Arc::from("public func base() -> i64 { 10 }\nfunc hidden() -> i32 { 2 }\n"),
    );
    let base_after = header_runs(&db, 0);
    let mid_after = header_runs(&db, 1);
    let app_after = header_runs(&db, 2);
    assert_ne!(base_after, base_before);
    assert_ne!(mid_after, mid_before);
    assert_ne!(app_after, app_before);
    assert_eq!(
        HEADER_STATE_RUNS.with(Cell::get),
        6,
        "an exported signature edit reruns the package and every transitive dependent"
    );
}

#[test]
fn dependency_body_edits_and_export_changes_invalidate_by_package() {
    let files = allocate(2);
    let mut db = RootDatabase::new();
    db.set_file_text(
        files[0],
        Arc::from("public func dep_value() -> i32 { 1 }\nfunc hidden() -> i32 { 2 }\n"),
    );
    db.set_file_text(
        files[1],
        Arc::from("module app;\nuse dep::dep_value;\npublic func call() -> i32 { dep_value() }\n"),
    );
    let mut model = project(&files[..1]);
    model.packages[0].name = "dep".to_owned();
    model.packages[0].exposed = vec![Vec::new()];
    let mut main = project(&files[1..]).packages.remove(0);
    main.name = "main".to_owned();
    main.exposed = Vec::new();
    main.dependencies = vec![Dependency {
        alias: "dep".to_owned(),
        package: 0,
    }];
    model.packages.push(main);
    model.primary = 1;
    db.set_project(model).expect("the project is valid");

    HEADER_STATE_RUNS.with(|runs| runs.set(0));
    let dep_before = header_runs(&db, 0);
    let main_before = header_runs(&db, 1);
    assert_ne!(dep_before, 0);
    assert_ne!(main_before, 0);
    let runs = HEADER_STATE_RUNS.with(Cell::get);
    assert_eq!(runs, 2);

    db.set_file_text(
        files[0],
        Arc::from("public func dep_value() -> i32 { 10 }\nfunc hidden() -> i32 { 2 }\n"),
    );
    let _ = header_runs(&db, 0);
    let _ = header_runs(&db, 1);
    assert_eq!(
        HEADER_STATE_RUNS.with(Cell::get),
        runs,
        "a dependency body edit must not rerun any package header"
    );

    db.set_file_text(
        files[0],
        Arc::from("public func dep_value() -> i32 { 10 }\nfunc hidden() -> i64 { 2 }\n"),
    );
    let _ = header_runs(&db, 0);
    let main_private_before = header_runs(&db, 1);
    assert_eq!(main_private_before, main_before);
    let runs_after_private = HEADER_STATE_RUNS.with(Cell::get);
    assert_eq!(
        runs_after_private,
        runs + 1,
        "a private header edit reruns its package but not the dependent"
    );

    db.set_file_text(
        files[0],
        Arc::from("public func dep_value() -> i64 { 10 }\nfunc hidden() -> i64 { 2 }\n"),
    );
    let dep_after = header_runs(&db, 0);
    let main_after = header_runs(&db, 1);
    assert_ne!(dep_before, dep_after);
    assert_ne!(main_before, main_after);
    assert!(
        HEADER_STATE_RUNS.with(Cell::get) >= runs + 2,
        "an exported signature edit reruns the dependency and its dependent"
    );
}

#[test]
fn multi_file_macro_call_sites_follow_body_line_shifts() {
    let files = allocate(2);
    let mut db = RootDatabase::new();
    let dependency = "module dep;\nmacro inner -> expr { () => 1; }\npublic macro outer -> expr { () => inner!() }\n";
    let application = "module app;\nuse dep::outer;\nfunc first() -> i32 {\n    1\n}\nfunc main() -> i32 { outer!() }\n";
    db.set_file_text(files[0], Arc::from(dependency));
    db.set_file_text(files[1], Arc::from(application));
    db.set_project(project(&files))
        .expect("the project is valid");
    let before = db.semantic_snapshot(files[1]).expect("snapshot builds");
    let old_offset = application.find("outer!(").expect("the call");
    assert!(
        before
            .file
            .expansion_at(u32::try_from(old_offset + 1).expect("small"))
            .is_some()
    );
    let shifted = application.replace("    1\n", "    1\n    + 2\n    + 3\n");
    let delta = u32::try_from(shifted.len() - application.len()).expect("small");
    db.set_file_text(files[1], Arc::from(shifted.as_str()));
    let after = db.semantic_snapshot(files[1]).expect("snapshot rebuilds");
    let new_offset = u32::try_from(old_offset).expect("small") + delta;
    let fact = after.file.expansion_at(new_offset + 1).unwrap_or_else(|| {
        panic!(
            "the call follows the line shift at {new_offset}: {:?}",
            after.file.expansions()
        )
    });
    assert_eq!(fact.range.start, new_offset);
    assert_eq!(fact.macro_name, "outer");
}

#[test]
fn nested_macro_expansions_keep_their_source_call_sites() {
    let source = "module nested;\nmacro inner -> expr { () => 1; }\nmacro outer -> expr { () => inner!() }\nfunc main() -> i32 { outer!() }\n";
    let (db, files) = setup(&[source]);
    let snapshot = db.semantic_snapshot(files[0]).expect("snapshot builds");
    eprintln!("expansions: {:?}", snapshot.file.expansions());
    assert!(
        snapshot
            .file
            .expansions()
            .iter()
            .any(|fact| fact.macro_name == "inner" && fact.chain == vec!["outer", "inner"]),
        "nested expansion is recorded: {:?}",
        snapshot.file.expansions()
    );
    let inner_offset = source.find("inner!(").expect("the nested call");
    assert!(
        snapshot
            .file
            .expansion_at(u32::try_from(inner_offset + 1).expect("the source is small"))
            .is_some_and(|fact| fact.range.start == u32::try_from(inner_offset).expect("small")),
        "the nested call keeps its exact source range: {:?}",
        snapshot.file.expansions()
    );
}

#[test]
fn nested_macro_template_ranges_rebase_after_a_body_line_shift() {
    let source = "func first() -> i32 {\n    1\n}\n\
                  macro inner -> expr { () => 1; }\n\
                  macro outer -> expr { () => inner!() }\n\
                  func main() -> i32 { outer!() }\n";
    let (mut db, files) = setup(&[source]);
    let before = db.semantic_snapshot(files[0]).expect("snapshot builds");
    let old_offset = source.find("inner!(").expect("the nested call");
    assert!(
        before
            .file
            .expansion_at(u32::try_from(old_offset + 1).expect("small"))
            .is_some()
    );
    let shifted = source.replace("    1\n", "    1\n    + 2\n    + 3\n");
    let delta = (shifted.len() - source.len()) as u32;
    db.set_file_text(files[0], Arc::from(shifted.as_str()));
    let after = db.semantic_snapshot(files[0]).expect("snapshot rebuilds");
    let new_offset = u32::try_from(old_offset).expect("small") + delta;
    let fact = after.file.expansion_at(new_offset + 1).unwrap_or_else(|| {
        panic!(
            "the nested call follows the line shift at {new_offset}: {:?}",
            after.file.expansions()
        )
    });
    assert_eq!(fact.range.start, new_offset);
    assert_eq!(fact.macro_name, "inner");
}
