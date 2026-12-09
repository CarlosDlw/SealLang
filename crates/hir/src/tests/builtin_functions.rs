//! The compiler-backed standard-library function classifier.

use super::support::{Fixture, PackageSpec, expr_statement, function, lower_clean, tail};
use crate::{BuiltinFunction, ExprKind, Hir, StmtKind};
use seal_def::DefId;

fn function_named(hir: &Hir, interner: &seal_symbol::Interner, name: &str) -> Option<DefId> {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| interner.resolve(data.name) == name)
        .map(|(id, _)| id)
}

#[test]
fn a_user_function_named_forget_is_not_builtin() {
    let (fixture, hir) = lower_clean("func forget(value: i32) -> i32 { value }");
    let function = function_named(&hir, &fixture.interner, "forget").expect("function");
    assert_eq!(hir.builtin_function(function, &fixture.interner), None);
}

#[test]
fn a_module_named_mem_in_a_user_package_is_not_builtin() {
    let (fixture, hir) = lower_clean("module mem;\nfunc forget(value: i32) -> i32 { value }");
    let function = function_named(&hir, &fixture.interner, "forget").expect("function");
    assert_eq!(hir.builtin_function(function, &fixture.interner), None);
}

fn app_with_core(main: &'static str) -> Fixture {
    let files: &'static [(&'static str, &'static str)] = Box::leak(Box::new([("main.sl", main)]));
    Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: &[(
                "mem.sl",
                "module mem;\npublic func forget<T>(value: T) { __forget(value); }",
            )],
            exposed: &["mem"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files,
            exposed: &[],
            dependencies: &[("core", 0)],
        },
    ])
}

fn app_with_core_source(files: &'static [(&'static str, &'static str)]) -> Fixture {
    Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: &[(
                "source.sl",
                "module source;\npublic func module_path() -> *str { __module_path() }",
            )],
            exposed: &["source"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files,
            exposed: &[],
            dependencies: &[("core", 0)],
        },
    ])
}

fn app_with_core_ptr(main: &'static str) -> Fixture {
    let files: &'static [(&'static str, &'static str)] = Box::leak(Box::new([("main.sl", main)]));
    Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: &[(
                "ptr.sl",
                "module ptr;\npublic unsafe func drop_in_place<T: ?Sized>(pointer: *mut T) {\n  __drop_in_place(pointer);\n}",
            )],
            exposed: &["ptr"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files,
            exposed: &[],
            dependencies: &[("core", 0)],
        },
    ])
}

#[test]
fn module_path_names_the_package_and_the_invocation_module() {
    let fixture = app_with_core_source(&[
        (
            "main.sl",
            "use core::source::module_path;\n\
             func main() -> *str { module_path() }",
        ),
        (
            "probe.sl",
            "module inner;\n\
             use core::source::module_path;\n\
             internal func probe() -> *str { module_path() }",
        ),
    ]);
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    let (_, body) = function(&fixture, &hir, "main");
    match body.expr(tail(body)).kind.clone() {
        ExprKind::ModulePath { path } => assert_eq!(path, "app"),
        other => panic!("expected a module path, got {other:?}"),
    }

    let (_, body) = function(&fixture, &hir, "probe");
    match body.expr(tail(body)).kind.clone() {
        ExprKind::ModulePath { path } => assert_eq!(path, "app::inner"),
        other => panic!("expected a module path, got {other:?}"),
    }
}

/// Builds a fixture whose `core` package declares `source::location`.
fn app_with_core_location(main: &'static str) -> Fixture {
    let files: &'static [(&'static str, &'static str)] = Box::leak(Box::new([("main.sl", main)]));
    Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: &[(
                "source.sl",
                "module source;\n\
                 public struct Location { public file: *str, public line: u32, public column: u32 }\n\
                 public func location() -> Location {\n\
                   let parts = __location();\n\
                   Location { file: parts.0, line: parts.1, column: parts.2 }\n\
                 }",
            )],
            exposed: &["source"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files,
            exposed: &[],
            dependencies: &[("core", 0)],
        },
    ])
}

#[test]
fn a_location_a_macro_writes_names_the_call_site() {
    // The template sits on line 1, so a position on line 3 proves the call's
    // span, and not the template's, is what the record names.
    let fixture = app_with_core_location(
        "use core::source::location;\n\
         macro here -> expr { () => location() }\n\
         func main() -> i32 {\n\
           let spot = here!();\n\
           0\n\
         }",
    );
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    let (_, body) = function(&fixture, &hir, "main");
    let statement = *body
        .block(body.root)
        .statements
        .first()
        .expect("the body starts with a statement");
    let StmtKind::Let { init, .. } = &body.stmt(statement).kind else {
        panic!("the statement is a let");
    };
    match body.expr(init.expect("an initializer")).kind.clone() {
        ExprKind::CallerLocation {
            file, line, column, ..
        } => {
            assert!(file.contains("main.sl"), "the file is `{file}`");
            assert_eq!((line, column), (4, 12), "the call site is named");
        }
        other => panic!("expected a caller location, got {other:?}"),
    }
}

#[test]
fn the_core_drop_in_place_wrapper_uses_the_private_builtin() {
    let fixture = app_with_core_ptr("func main() {}");
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let wrapper = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == seal_def::DefKind::Function && fixture.symbol(data.name) == "drop_in_place"
        })
        .map(|(id, _)| id)
        .expect("the core wrapper exists");
    let body = hir.body_of(wrapper).expect("the wrapper has a body");
    let call = expr_statement(body, body.block(body.root).statements[0]);
    assert!(matches!(body.expr(call).kind, ExprKind::DropInPlace { .. }));
}

#[test]
fn a_user_package_cannot_name_the_private_drop_in_place_builtin() {
    let fixture = app_with_core_ptr("func main() { __drop_in_place(1); }");
    let _ = fixture.lower_packages();
    fixture.expect("E2002", "cannot find `__drop_in_place`");
}

#[test]
fn a_direct_core_mem_forget_call_lowers_to_a_dedicated_node() {
    let fixture = app_with_core(
        "use core::mem::forget;\n\
         struct Pair { value: i32 }\n\
         func main() { let pair = Pair { value: 1 }; forget(pair); }",
    );
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let (_, body) = function(&fixture, &hir, "main");
    let call = expr_statement(body, body.block(body.root).statements[1]);
    assert!(matches!(body.expr(call).kind, ExprKind::Forget { .. }));
}

#[test]
fn an_imported_alias_lowers_to_the_same_node() {
    let fixture = app_with_core(
        "use core::mem::forget as release;\n\
         struct Pair { value: i32 }\n\
         func main() { let pair = Pair { value: 1 }; release(pair); }",
    );
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let (_, body) = function(&fixture, &hir, "main");
    let call = expr_statement(body, body.block(body.root).statements[1]);
    assert!(matches!(body.expr(call).kind, ExprKind::Forget { .. }));
}

#[test]
fn a_forget_call_with_explicit_type_arguments_stays_a_call() {
    let fixture = app_with_core(
        "use core::mem::forget;\n\
         struct Pair { value: i32 }\n\
         func main() { let pair = Pair { value: 1 }; forget::<Pair>(pair); }",
    );
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let (_, body) = function(&fixture, &hir, "main");
    let call = expr_statement(body, body.block(body.root).statements[1]);
    assert!(matches!(body.expr(call).kind, ExprKind::Call { .. }));
}

#[test]
fn forget_used_as_a_value_stays_a_function_item() {
    let fixture = app_with_core(
        "use core::mem::forget;\n\
         func main() { let consume = forget::<i32>; consume(1); }",
    );
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let (_, body) = function(&fixture, &hir, "main");
    let value = match body.stmt(body.block(body.root).statements[0]).kind {
        StmtKind::Let {
            init: Some(value), ..
        } => value,
        ref other => panic!("expected a let with an initializer, got {other:?}"),
    };
    assert!(matches!(body.expr(value).kind, ExprKind::Path { .. }));
    let call = expr_statement(body, body.block(body.root).statements[1]);
    assert!(matches!(body.expr(call).kind, ExprKind::Call { .. }));
}

#[test]
fn the_core_wrapper_body_uses_the_private_builtin() {
    let fixture = app_with_core("func main() {}");
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let wrapper = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == seal_def::DefKind::Function && fixture.symbol(data.name) == "forget"
        })
        .map(|(id, _)| id)
        .expect("the core wrapper exists");
    let body = hir.body_of(wrapper).expect("the wrapper has a body");
    let call = expr_statement(body, body.block(body.root).statements[0]);
    assert!(matches!(body.expr(call).kind, ExprKind::Forget { .. }));
}

#[test]
fn a_direct_forget_call_requires_exactly_one_argument() {
    let fixture = app_with_core("use core::mem::forget;\nfunc main() { forget(); }");
    let _ = fixture.lower_packages();
    fixture.expect("E3008", "takes exactly one argument");
}

#[test]
fn the_canonical_core_mem_forget_is_builtin() {
    let fixture = Fixture::from_packages(&[PackageSpec {
        name: "core",
        files: &[(
            "mem.sl",
            "module mem;\npublic func forget(value: i32) -> i32 { value }",
        )],
        exposed: &["mem"],
        dependencies: &[],
    }]);
    let hir = fixture.lower_packages();
    let function = function_named(&hir, &fixture.interner, "forget").expect("function");
    assert_eq!(
        hir.builtin_function(function, &fixture.interner),
        Some(BuiltinFunction::Forget)
    );
}
