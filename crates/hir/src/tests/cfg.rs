//! `cfg(...)` filtering and environment validation.

use std::collections::BTreeMap;

use seal_def::DefKind;

use crate::CfgEnvironment;
use crate::tests::support::{Fixture, item_in_module, root_module};

fn environment(features: &[&str]) -> CfgEnvironment {
    CfgEnvironment {
        features: features
            .iter()
            .map(|feature| (*feature).to_owned())
            .collect(),
        target_os: "linux".to_owned(),
        target_arch: "x86_64".to_owned(),
        pointer_width: 64,
        debug_assertions: true,
        env: BTreeMap::new(),
        ..CfgEnvironment::default()
    }
}

#[test]
fn an_inactive_function_is_not_lowered() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(feature(\"extra\")) func hidden() -> i32 { missing() }\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(environment(&[]));
    fixture.assert_clean();
    let root = root_module(&hir);
    assert!(
        hir.definitions()
            .iter()
            .all(|definition| definition.kind != DefKind::Function
                || fixture.symbol(definition.name) != "hidden")
    );
    let _ = item_in_module(&hir, &fixture, root, DefKind::Function, "main");
}

#[test]
fn an_active_function_is_lowered() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(feature(\"extra\")) func hidden() -> i32 { 1 }\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(environment(&["extra"]));
    fixture.assert_clean();
    let root = root_module(&hir);
    let definition = item_in_module(&hir, &fixture, root, DefKind::Function, "hidden");
    assert!(hir.definitions().get(definition).cfg.is_some());
}

#[test]
fn an_inactive_module_is_not_created() {
    let fixture = Fixture::package(&[
        ("main.sl", "func main() -> i32 { 0 }"),
        (
            "hidden.sl",
            "cfg(feature(\"extra\")) module app::hidden;\npublic func hidden() -> i32 { 1 }",
        ),
    ]);
    let hir = fixture.lower_package_with_cfg(environment(&[]));
    fixture.assert_clean();
    assert_eq!(hir.modules().len(), 1);
}

#[test]
fn an_inactive_import_is_ignored() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(feature(\"extra\")) use absent::Thing;\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(environment(&[]));
    fixture.assert_clean();
    let root = root_module(&hir);
    item_in_module(&hir, &fixture, root, DefKind::Function, "main");
}

#[test]
fn an_inactive_cfg_attribute_on_a_module_is_not_created() {
    let fixture = Fixture::package(&[
        ("main.sl", "func main() -> i32 { 0 }"),
        (
            "hidden.sl",
            "@cfg(feature(\"extra\")) module app::hidden;\npublic func hidden() -> i32 { 1 }",
        ),
    ]);
    let hir = fixture.lower_package_with_cfg(environment(&[]));
    fixture.assert_clean();
    assert_eq!(hir.modules().len(), 1);
}

#[test]
fn an_inactive_cfg_attribute_on_an_import_is_ignored() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@cfg(feature(\"extra\")) use absent::Thing;\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(environment(&[]));
    fixture.assert_clean();
    let root = root_module(&hir);
    item_in_module(&hir, &fixture, root, DefKind::Function, "main");
}

#[test]
fn pointer_width_comparisons_use_numeric_values() {
    let source = "cfg(target.pointer_width == 64) func wide() -> i32 { 1 }\ncfg(target.pointer_width == 32) func narrow() -> i32 { 2 }\nfunc main() -> i32 { 0 }";
    for (width, present, absent) in [(64, "wide", "narrow"), (32, "narrow", "wide")] {
        let fixture = Fixture::package(&[("main.sl", source)]);
        let mut cfg = environment(&[]);
        cfg.pointer_width = width;
        let hir = fixture.lower_package_with_cfg(cfg);
        fixture.assert_clean();
        let root = root_module(&hir);
        let _ = item_in_module(&hir, &fixture, root, DefKind::Function, present);
        assert!(
            hir.definitions()
                .iter()
                .all(|definition| definition.kind != DefKind::Function
                    || fixture.symbol(definition.name) != absent),
            "the {absent} function is absent for pointer width {width}"
        );
    }
}

#[test]
fn cfg_attributes_on_impl_methods_filter_each_method() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "struct S {}\n\
         impl S {\n\
           @cfg(feature(\"extra\")) func present(self: *S) {}\n\
           @cfg(feature(\"off\")) func hidden(self: *S) {}\n\
         }\n\
         func main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(environment(&["extra"]));
    fixture.assert_clean();
    let present = hir
        .definitions()
        .iter()
        .any(|definition| fixture.symbol(definition.name) == "present");
    let hidden = hir
        .definitions()
        .iter()
        .any(|definition| fixture.symbol(definition.name) == "hidden");
    assert!(present, "the active method is lowered");
    assert!(!hidden, "the inactive method is omitted");
}

#[test]
fn cfg_attributes_on_associated_types_filter_each_declaration() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "trait Container {\n\
           @cfg(feature(\"extra\")) type Present;\n\
           @cfg(feature(\"off\")) type Hidden;\n\
         }\n\
         struct Value {}\n\
         impl Container for Value { type Present = u8; }\n\
         func main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(environment(&["extra"]));
    fixture.assert_clean();
    let declared = hir
        .definitions()
        .iter_enumerated()
        .filter(|(def, data)| data.kind == DefKind::AssocType && !hir.is_builtin_def(*def))
        .map(|(_, data)| fixture.symbol(data.name))
        .collect::<Vec<_>>();
    assert_eq!(
        declared,
        vec!["Present"],
        "only the active declaration exists, so only it needs a definition"
    );
}

#[test]
fn an_inactive_associated_type_definition_does_not_satisfy_a_declaration() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "trait Container { type Item; }\n\
         struct Value {}\n\
         impl Container for Value {\n\
           @cfg(feature(\"off\")) type Item = u8;\n\
         }\n\
         func main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(environment(&[]));
    fixture.expect("E3126", "requires the associated type `Item`");
}

#[test]
fn cfg_attributes_on_associated_constants_filter_each_declaration() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "trait Limit {\n\
           @cfg(feature(\"extra\")) const PRESENT: i32;\n\
           @cfg(feature(\"off\")) const HIDDEN: i32;\n\
         }\n\
         struct Value {}\n\
         impl Limit for Value { const PRESENT: i32 = 1; }\n\
         func main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(environment(&["extra"]));
    fixture.assert_clean();
    let declarations = hir
        .definitions()
        .iter_enumerated()
        .filter(|(def, data)| data.kind == DefKind::AssocConst && !hir.is_builtin_def(*def))
        .map(|(_, data)| fixture.symbol(data.name))
        .collect::<Vec<_>>();
    assert_eq!(
        declarations,
        vec!["PRESENT", "PRESENT"],
        "only the active declaration exists, next to the definition"
    );
    let trait_def = hir
        .definitions()
        .iter_enumerated()
        .find(|(def, data)| {
            data.kind == DefKind::Trait
                && !hir.is_builtin_def(*def)
                && fixture.symbol(data.name) == "Limit"
        })
        .map(|(def, _)| def)
        .expect("the trait is lowered");
    let names: Vec<String> = hir
        .trait_consts(trait_def)
        .iter()
        .map(|(name, _)| fixture.symbol(*name))
        .collect();
    assert_eq!(names, ["PRESENT"]);
}

#[test]
fn an_undeclared_environment_value_is_reported() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(env(\"CHANNEL\") == \"nightly\") func nightly() {}\nfunc main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(environment(&[]));
    assert_eq!(fixture.codes(), ["E2084"]);
}

#[test]
fn a_declared_environment_value_can_be_compared() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(env(\"CHANNEL\") == \"nightly\") func nightly() {}\nfunc main() -> i32 { 0 }",
    )]);
    let mut cfg = environment(&[]);
    cfg.env.insert("CHANNEL".to_owned(), "nightly".to_owned());
    let hir = fixture.lower_package_with_cfg(cfg);
    fixture.assert_clean();
    let root = root_module(&hir);
    item_in_module(&hir, &fixture, root, DefKind::Function, "nightly");
}

#[test]
fn target_and_boolean_conditions_are_evaluated() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(target.os == \"linux\" && debug_assertions) func linux() {}\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(environment(&[]));
    fixture.assert_clean();
    let root = root_module(&hir);
    item_in_module(&hir, &fixture, root, DefKind::Function, "linux");
}
