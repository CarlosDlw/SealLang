//! Imports and re-exports that an item expansion wrote.
//!
//! A generated `use` binds a name only for the tokens of the expansion that
//! wrote it, and a generated `public use`/`internal use` exposes a name to every
//! reader, so its spelling must come from the caller. These tests cover both
//! halves, including the diagnostics of a declaration that cannot be used.

use crate::CfgEnvironment;
use crate::tests::support::{Fixture, lower_clean};

#[test]
fn a_generated_use_is_visible_to_generated_code() {
    let source = "func source() -> i32 { 4 }\n\
                  macro make -> item { () => {\n\
                      use root::source as imported;\n\
                      func #run() -> i32 { imported() }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { run() }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_use_is_not_visible_to_callers() {
    let fixture = Fixture::new(
        "func source() -> i32 { 4 }\n\
         macro make -> item { () => {\n\
             use root::source as imported;\n\
             func #run() -> i32 { imported() }\n\
         } }\n\
         make!();\n\
         func main() -> i32 { imported() }",
    );
    let _ = fixture.lower();

    fixture.expect("E2002", "cannot find `imported` in this scope");
}

#[test]
fn a_generated_use_resolves_a_generated_type() {
    let source = "macro make -> item { () => {\n\
                      struct #Widget { x: i32 }\n\
                      use root::Widget as Alias;\n\
                      func #build() -> Alias { Alias { x: 1 } }\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { let widget = build(); widget.x }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_glob_import_is_visible_to_generated_code() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "macro use_all -> item { () => {\n\
                 use other::*;\n\
                 func #run() -> i32 { helper() }\n\
             } }\n\
             use_all!();\n\
             func main() -> i32 { run() }",
        ),
        (
            "other.sl",
            "module other;\n\
internal func helper() -> i32 { 3 }",
        ),
    ]);
    let _ = fixture.lower_package();
    fixture.assert_clean();
}

#[test]
fn a_generated_cfg_false_import_is_absent() {
    let fixture = Fixture::new(
        "macro make -> item { () => {\n\
             @cfg(feature(\"extra\")) use root::missing as absent;\n\
             func #run() -> i32 { 1 }\n\
         } }\n\
         make!();\n\
         func main() -> i32 { run() }",
    );
    let _ = fixture.lower();
    fixture.assert_clean();
}

#[test]
fn a_generated_unused_import_warns() {
    let fixture = Fixture::new(
        "func source() -> i32 { 4 }\n\
         macro make -> item { () => {\n\
             use root::source as unused_import;\n\
             func #run() -> i32 { 1 }\n\
         } }\n\
         make!();\n\
         func main() -> i32 { run() }",
    );
    let _ = fixture.lower();

    assert!(
        fixture
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message().contains("is never used")),
        "expected an unused-import warning, got {:?}",
        fixture
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.message())
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_generated_import_marks_its_target_used() {
    let fixture = Fixture::new(
        "func source() -> i32 { 4 }\n\
         macro make -> item { () => {\n\
             use root::source as imported;\n\
             func #run() -> i32 { imported() }\n\
         } }\n\
         make!();\n\
         func main() -> i32 { run() }",
    );
    let _ = fixture.lower();
    fixture.assert_clean();
}

#[test]
fn a_generated_import_used_only_as_a_macro_is_used() {
    let fixture = Fixture::new(
        "macro inner -> item { () => { func deep() -> i32 { 3 } } }\n\
         macro make -> item { () => {\n\
             use root::inner as imported_macro;\n\
             func #run() -> i32 { 0 }\n\
             imported_macro!();\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();
    fixture.assert_clean();
}

#[test]
fn a_generated_public_use_is_a_reexport() {
    let source = "public func source() -> i32 { 4 }\n\
                  macro make -> item { () => {\n\
                      public use root::source as #renamed;\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { root::renamed() }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_internal_use_is_package_visible() {
    let source = "internal func source() -> i32 { 4 }\n\
                  macro make -> item { () => {\n\
                      internal use root::source as #renamed;\n\
                  } }\n\
                  make!();\n\
                  func main() -> i32 { root::renamed() }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_public_reexport_of_a_marked_name_is_e2242() {
    let fixture = Fixture::new(
        "public func source() -> i32 { 4 }\n\
         macro make -> item { () => {\n\
             public use root::source as renamed;\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2242", "is not visible to the code around the call");
}

#[test]
fn a_generated_reexport_cycle_is_e2089() {
    let fixture = Fixture::new(
        "macro make -> item { () => {\n\
             public use root::other as #here;\n\
             public use root::here as #other;\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2089", "is part of a cycle");
}

#[test]
fn a_generated_public_alias_collides_with_a_source_import_is_e2090() {
    let fixture = Fixture::new(
        "public func source() -> i32 { 4 }\n\
         public use root::source as alias;\n\
         macro make -> item { () => {\n\
             public use root::source as #alias;\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2090", "is declared twice");
}

#[test]
fn a_generated_public_alias_collides_with_a_source_item_is_e2094() {
    let fixture = Fixture::new(
        "public func source() -> i32 { 4 }\n\
         macro make -> item { () => {\n\
             public use root::source as #source;\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2094", "conflicts with an item of this module");
}

#[test]
fn a_generated_public_glob_reexport_is_e2107() {
    let fixture = Fixture::new(
        "macro make -> item { () => {\n\
             public use root::*;\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2107", "a glob cannot be re-exported");
}

#[test]
fn a_generated_public_reexport_cannot_widen_visibility() {
    let fixture = Fixture::new(
        "func source() -> i32 { 4 }\n\
         macro make -> item { () => {\n\
             public use root::source as #leaked;\n\
         } }\n\
         make!();\n\
         func main() -> i32 { 0 }",
    );
    let _ = fixture.lower();

    fixture.expect("E2092", "targets an item that is not public");
}

#[test]
fn a_generated_import_collision_is_e2078() {
    let fixture = Fixture::new(
        "func first() -> i32 { 1 }\n\
         func second() -> i32 { 2 }\n\
         macro make -> item { () => {\n\
             use root::first as same;\n\
             use root::second as same;\n\
             func #run() -> i32 { same() }\n\
         } }\n\
         make!();\n\
         func main() -> i32 { run() }",
    );
    let _ = fixture.lower();

    fixture.expect("E2078", "is already used by another import");
}

#[test]
fn a_generated_reexport_resolves_a_later_generated_item() {
    let source = "macro first -> item { () => {\n\
                      public use root::later as #alias;\n\
                  } }\n\
                  first!();\n\
                  macro second -> item { () => { public func #later() -> i32 { 1 } } }\n\
                  second!();\n\
                  func main() -> i32 { root::alias() }";
    let _ = lower_clean(source);
}

#[test]
fn a_generated_cfg_true_import_is_present() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "func source() -> i32 { 4 }\n\
         macro make -> item { () => {\n\
             @cfg(feature(\"extra\")) use root::source as imported;\n\
             func #run() -> i32 { imported() }\n\
         } }\n\
         make!();\n\
         func main() -> i32 { run() }",
    )]);
    let cfg = CfgEnvironment {
        features: ["extra".to_owned()].into_iter().collect(),
        ..CfgEnvironment::default()
    };
    let _ = fixture.lower_package_with_cfg(cfg);
    fixture.assert_clean();
}

#[test]
fn a_generated_public_use_is_in_the_api() {
    let (fixture, hir) = lower_clean(
        "public func source() -> i32 { 4 }\n\
         macro make -> item { () => {\n\
             public use root::source as #renamed;\n\
         } }\n\
         make!();\n\
         func main() -> i32 { root::renamed() }",
    );

    let alias = fixture.interner.intern("renamed");
    assert!(
        hir.api()
            .aliases()
            .iter()
            .any(|alias_entry| alias_entry.name == alias),
        "the generated re-export joins the public API"
    );
}
