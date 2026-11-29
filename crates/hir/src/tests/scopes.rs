//! Per-module declaration scopes.
//!
//! A module scope answers what one module declares, and nothing else: a name
//! that arrives through an import, a glob, a re-export, the prelude, or an
//! expansion's own context is not part of it. These tests fix that boundary,
//! because the language server keys its per-module query by this value.

use seal_def::DefKind;

use crate::tests::support::{
    Fixture, PackageSpec, child_module, item_in_module, lower_clean, lower_package_clean,
    root_module,
};
use crate::{Hir, ModuleId, Namespace};

fn symbol(fixture: &Fixture, name: &str) -> seal_symbol::Symbol {
    fixture.interner.intern(name)
}

/// Returns the scope of `module`, asserting that it declares something.
fn scope(hir: &Hir, module: ModuleId) -> &crate::ModuleScope {
    hir.module_scope(module)
        .expect("the module declares at least one name")
}

#[test]
fn a_scope_holds_the_declarations_of_its_own_module() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use app::util::double;\n\
             func main() -> i32 { double(21) }",
        ),
        (
            "util.sl",
            "module app::util;\n\
             internal func double(value: i32) -> i32 { value * 2 }",
        ),
    ]);

    let root = root_module(&hir);
    let app = child_module(&hir, &fixture, root, "app");
    let util = child_module(&hir, &fixture, app, "util");

    let root_scope = scope(&hir, root);
    let main = item_in_module(&hir, &fixture, root, DefKind::Function, "main");
    assert_eq!(
        root_scope.get(Namespace::Value, symbol(&fixture, "main")),
        Some(main)
    );
    // `double` reaches `main.sl` through a `use`, so it is not declared here.
    assert_eq!(
        root_scope.get(Namespace::Value, symbol(&fixture, "double")),
        None
    );

    let util_scope = scope(&hir, util);
    let double = item_in_module(&hir, &fixture, util, DefKind::Function, "double");
    assert_eq!(
        util_scope.get(Namespace::Value, symbol(&fixture, "double")),
        Some(double)
    );
    assert_eq!(
        util_scope.get(Namespace::Value, symbol(&fixture, "main")),
        None
    );
}

#[test]
fn two_modules_with_the_same_name_keep_their_own_scope() {
    let (fixture, hir) = lower_package_clean(&[
        ("main.sl", "func main() -> i32 { 0 }"),
        (
            "left.sl",
            "module app::left;\n\
             internal func shared() -> i32 { 1 }",
        ),
        (
            "right.sl",
            "module app::right;\n\
             internal func shared() -> i32 { 2 }",
        ),
    ]);

    let root = root_module(&hir);
    let app = child_module(&hir, &fixture, root, "app");
    let left = child_module(&hir, &fixture, app, "left");
    let right = child_module(&hir, &fixture, app, "right");

    let name = symbol(&fixture, "shared");
    let left_shared = scope(&hir, left).get(Namespace::Value, name);
    let right_shared = scope(&hir, right).get(Namespace::Value, name);
    assert!(left_shared.is_some());
    assert!(right_shared.is_some());
    assert_ne!(left_shared, right_shared);
}

#[test]
fn a_re_export_is_not_a_declaration_of_the_re_exporting_module() {
    let fixture = Fixture::package(&[
        ("main.sl", "func main() -> i32 { 0 }"),
        ("api.sl", "module api;\npublic use app::util::double;"),
        (
            "util.sl",
            "module app::util;\n\
             public func double(value: i32) -> i32 { value * 2 }",
        ),
    ]);
    let hir = fixture.lower_package_exposing(&["api", "app", "app::util"]);
    fixture.assert_clean();

    let api = child_module(&hir, &fixture, root_module(&hir), "api");
    // The module declares nothing of its own, so it has no scope at all; the
    // re-export is recorded in the export table instead.
    assert!(hir.module_scope(api).is_none());
    assert!(
        hir.module_export(api, symbol(&fixture, "double")).is_some(),
        "the re-export lives in the export table"
    );
}

#[test]
fn a_prelude_name_is_not_a_declaration_of_the_importing_module() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: &[("core.sl", "public struct Option { public value: i32 }")],
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: &[(
                "main.sl",
                "func main() -> i32 { let option = Option { value: 1 }; option.value }",
            )],
            exposed: &[],
            dependencies: &[("core", 0)],
        },
    ]);
    let hir = fixture.lower_packages_with_prelude(1, 0, "root");
    fixture.assert_clean();

    let root = hir.package(hir.primary_package()).root;
    let root_scope = scope(&hir, root);
    assert!(
        root_scope
            .get(Namespace::Value, symbol(&fixture, "main"))
            .is_some()
    );
    assert!(
        hir.prelude(hir.primary_package()).is_some(),
        "the package has a prelude"
    );
    assert_eq!(
        root_scope.get(Namespace::Type, symbol(&fixture, "Option")),
        None,
        "a prelude name is resolved through the prelude table, not the scope"
    );
}

#[test]
fn a_module_without_declarations_has_no_scope() {
    let (fixture, hir) = lower_package_clean(&[
        ("main.sl", "func main() -> i32 { 0 }"),
        ("empty.sl", "module app::empty;"),
    ]);

    let root = root_module(&hir);
    let app = child_module(&hir, &fixture, root, "app");
    let empty = child_module(&hir, &fixture, app, "empty");
    assert!(hir.module_scope(empty).is_none());
}

#[test]
fn a_generated_private_name_does_not_enter_the_scope() {
    let (fixture, hir) = lower_clean(
        "macro make -> item { () => { func helper() -> i32 { 7 } } }\n\
         make!();\n\
         func main() -> i32 { 7 }",
    );

    let root = root_module(&hir);
    let helper = item_in_module(&hir, &fixture, root, DefKind::Function, "helper");
    assert!(
        hir.is_generated_def(helper),
        "the macro produced the declaration"
    );
    assert_eq!(
        scope(&hir, root).get(Namespace::Value, symbol(&fixture, "helper")),
        None,
        "a name only the expansion can spell stays out of the source scope"
    );
}

#[test]
fn every_namespace_is_reported_separately() {
    let (fixture, hir) = lower_clean(
        "struct Item { value: i32 }\n\
         trait Marker { func marked(self: Self) -> i32; }\n\
         const LIMIT: i32 = 3;\n\
         func main() -> i32 { 0 }",
    );

    let root = root_module(&hir);
    let root_scope = scope(&hir, root);
    assert!(
        root_scope
            .get(Namespace::Type, symbol(&fixture, "Item"))
            .is_some()
    );
    assert!(
        root_scope
            .get(Namespace::Trait, symbol(&fixture, "Marker"))
            .is_some()
    );
    assert!(
        root_scope
            .get(Namespace::Value, symbol(&fixture, "LIMIT"))
            .is_some()
    );
    // The same spelling in one namespace does not answer for another.
    assert_eq!(
        root_scope.get(Namespace::Value, symbol(&fixture, "Item")),
        None
    );
    assert_eq!(
        root_scope.names(Namespace::Value).count(),
        root_scope
            .names(Namespace::Value)
            .map(|(name, _)| name)
            .collect::<std::collections::HashSet<_>>()
            .len()
    );
}
