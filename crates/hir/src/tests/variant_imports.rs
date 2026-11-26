//! Imported enum variants: bindings, visibility, aliases, and construction.

use seal_def::DefKind;
use seal_diagnostics::Level;

use crate::tests::support::{
    Fixture, PackageSpec, child_module, function, item_in_module, lower_clean, lower_package_clean,
    root_module, tail,
};
use crate::{ExprKind, Hir, ImportTarget};

fn import(fixture: &Fixture, hir: &Hir, name: &str) -> ImportTarget {
    hir.imports(fixture.file_id())
        .expect("the entry file has an import table")
        .get(fixture.interner.intern(name))
        .unwrap_or_else(|| panic!("no import named `{name}`"))
        .target
}

fn enum_def(fixture: &Fixture, hir: &Hir, name: &str) -> seal_def::DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Enum && fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no enum named `{name}`"))
}

#[test]
fn a_single_variant_import_binds_a_variant_target() {
    let (fixture, hir) = lower_clean(
        "use root::Option::Some; \
         enum Option { Some(i32), None } \
         func main() -> Option { Some(1) }",
    );

    let ImportTarget::Variant {
        enum_name,
        variant_name,
        ..
    } = import(&fixture, &hir, "Some")
    else {
        panic!("the import is not a variant target");
    };
    assert_eq!(fixture.symbol(enum_name), "Option");
    assert_eq!(fixture.symbol(variant_name), "Some");

    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Variant {
        adt,
        fields,
        args: None,
        ..
    } = hir.expr(tail(&hir, body)).kind.clone()
    else {
        panic!("the constructor did not lower to a variant");
    };
    assert_eq!(adt, enum_def(&fixture, &hir, "Option"));
    assert_eq!(fields.len(), 1);
}

#[test]
fn importing_a_variant_does_not_bind_the_enum_as_a_value() {
    let (fixture, hir) = lower_clean(
        "use root::Option::Some; \
         enum Option { Some(i32), None } \
         func main() -> Option { Some(1) }",
    );
    let table = hir
        .imports(fixture.file_id())
        .expect("the entry file has an import table");
    assert!(table.get(fixture.interner.intern("Some")).is_some());
    assert!(table.get(fixture.interner.intern("Option")).is_none());
}

#[test]
fn a_group_binds_every_variant_and_aliases_only_its_leaf() {
    let (fixture, hir) = lower_clean(
        "use root::Option::{Some as Present, None}; \
         enum Option { Some(i32), None } \
         func main() -> Option { \
           let absent: Option = None; \
           Present(1) \
         }",
    );
    assert!(matches!(
        import(&fixture, &hir, "Present"),
        ImportTarget::Variant { .. }
    ));
    assert!(matches!(
        import(&fixture, &hir, "None"),
        ImportTarget::Variant { .. }
    ));
    assert!(
        hir.imports(fixture.file_id())
            .expect("the entry file has an import table")
            .get(fixture.interner.intern("Some"))
            .is_none()
    );
}

#[test]
fn a_whole_path_alias_renames_the_variant() {
    let (fixture, hir) = lower_clean(
        "use root::Option::Some as Present; \
         enum Option { Some(i32), None } \
         func main() -> Option { Present(1) }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert!(matches!(
        hir.expr(tail(&hir, body)).kind,
        ExprKind::Variant { .. }
    ));
}

#[test]
fn a_variant_is_importable_through_a_public_enum_re_export() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use facade::Option::Some;\nfunc main() -> kinds::Option { Some(1) }",
        ),
        (
            "facade.sl",
            "module facade;\npublic use root::kinds::Option;",
        ),
        (
            "kinds.sl",
            "module kinds;\npublic enum Option { Some(i32), None }",
        ),
    ]);
    let hir = fixture.lower_package_exposing(&["kinds", "facade"]);
    fixture.assert_clean();
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Variant { adt, .. } = hir.expr(tail(&hir, body)).kind.clone() else {
        panic!("the constructor did not lower to a variant");
    };
    let root = root_module(&hir);
    let kinds = child_module(&hir, &fixture, root, "kinds");
    let option = item_in_module(&hir, &fixture, kinds, DefKind::Enum, "Option");
    assert_eq!(adt, option);
}

#[test]
fn a_variant_is_importable_through_a_public_module_re_export() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use facade::kinds::Option::Some;\nfunc main() -> kinds::Option { Some(1) }",
        ),
        ("facade.sl", "module facade;\npublic use root::kinds;"),
        (
            "kinds.sl",
            "module kinds;\npublic enum Option { Some(i32), None }",
        ),
    ]);
    let hir = fixture.lower_package_exposing(&["kinds", "facade"]);
    fixture.assert_clean();
    let (_, body) = function(&fixture, &hir, "main");
    assert!(matches!(
        hir.expr(tail(&hir, body)).kind,
        ExprKind::Variant { .. }
    ));
}

#[test]
fn an_unknown_variant_names_the_declared_variants() {
    let fixture = Fixture::package(&[
        ("main.sl", "use option::Option::Nope;\nfunc main() {}"),
        (
            "option.sl",
            "module option;\ninternal enum Option { Some(i32), None }",
        ),
    ]);
    let _ = fixture.lower_package();
    fixture.expect("E2032", "has no variant `Nope`");
    let diagnostic = fixture
        .diagnostics()
        .into_iter()
        .find(|diagnostic| {
            diagnostic
                .code()
                .is_some_and(|code| code.as_str() == "E2032")
        })
        .expect("the unknown variant is reported");
    let helps = diagnostic.helps().join(" ");
    assert!(helps.contains("`Some`"));
    assert!(helps.contains("`None`"));
}

#[test]
fn a_struct_prefix_is_not_an_enum() {
    let fixture = Fixture::new(
        "struct Point { x: i32 } \
         use root::Point::Origin; \
         func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2108", "is not an enum");
}

#[test]
fn a_type_alias_prefix_is_rejected_as_transparent() {
    let fixture = Fixture::new(
        "use root::Alias::Some; \
         enum Option { Some(i32), None } \
         type Alias = Option; \
         func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2097", "type alias");
}

#[test]
fn a_private_enum_variant_is_visible_only_inside_its_module_tree() {
    let fixture = Fixture::package(&[
        ("main.sl", "use kinds::Option::Some;\nfunc main() {}"),
        ("kinds.sl", "module kinds;\nenum Option { Some(i32), None }"),
    ]);
    let _ = fixture.lower_package();
    fixture.expect("E2072", "private");

    let (fixture, hir) = lower_package_clean(&[
        (
            "inner.sl",
            "module kinds::inner;\n\
             use root::kinds::Option::Some;\n\
             func inner() -> root::kinds::Option { Some(1) }",
        ),
        ("kinds.sl", "module kinds;\nenum Option { Some(i32), None }"),
    ]);
    let (_, body) = function(&fixture, &hir, "inner");
    assert!(matches!(
        hir.expr(tail(&hir, body)).kind,
        ExprKind::Variant { .. }
    ));
}

#[test]
fn an_internal_enum_variant_is_importable_inside_its_package_only() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use kinds::Option::Some;\nfunc main() -> kinds::Option { Some(1) }",
        ),
        (
            "kinds.sl",
            "module kinds;\ninternal enum Option { Some(i32), None }",
        ),
    ]);
    let (_, body) = function(&fixture, &hir, "main");
    assert!(matches!(
        hir.expr(tail(&hir, body)).kind,
        ExprKind::Variant { .. }
    ));

    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "dep",
            files: &[(
                "dep.sl",
                "module dep;\ninternal enum Option { Some(i32), None }",
            )],
            exposed: &["dep"],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: &[("main.sl", "use dep::dep::Option::Some;\nfunc main() {}")],
            exposed: &[],
            dependencies: &[("dep", 0)],
        },
    ]);
    let _ = fixture.lower_packages();
    fixture.expect("E2072", "not visible outside its package");
}

#[test]
fn a_public_enum_in_a_non_exposed_module_is_not_importable() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "dep",
            files: &[(
                "dep.sl",
                "module dep;\npublic enum Option { Some(i32), None }",
            )],
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: &[("main.sl", "use dep::dep::Option::Some;\nfunc main() {}")],
            exposed: &[],
            dependencies: &[("dep", 0)],
        },
    ]);
    let _ = fixture.lower_packages();
    fixture.expect("E2080", "is not exposed");
}

#[test]
fn an_unused_variant_import_is_a_warning() {
    let fixture = Fixture::package(&[
        ("main.sl", "use kinds::Option::Some;\nfunc main() {}"),
        (
            "kinds.sl",
            "module kinds;\ninternal enum Option { Some(i32), None }",
        ),
    ]);
    let _ = fixture.lower_package();
    let warning = fixture
        .diagnostics()
        .into_iter()
        .find(|diagnostic| diagnostic.message().contains("never used"))
        .expect("the unused variant import is reported");
    assert_eq!(warning.level(), Level::Warning);
    assert_eq!(warning.lint(), Some(seal_diagnostics::UNUSED_IMPORT));
}

#[test]
fn a_deprecated_variant_warns_at_the_import_and_the_use() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use kinds::Option::Some;\nfunc main() -> kinds::Option { Some(1) }",
        ),
        (
            "kinds.sl",
            "module kinds;\n\
             internal enum Option { deprecated(since: \"0.2.0\") Some(i32), None }",
        ),
    ]);
    let _ = fixture.lower_package();
    let warnings: Vec<_> = fixture
        .diagnostics()
        .into_iter()
        .filter(|diagnostic| {
            diagnostic.level() == Level::Warning && diagnostic.message().contains("deprecated")
        })
        .collect();
    assert!(
        warnings.len() >= 2,
        "the import and the use each warn: {:?}",
        fixture
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.message())
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_duplicate_variant_import_is_rejected() {
    let fixture = Fixture::new(
        "use root::First::Some; \
         use root::Second::Some; \
         enum First { Some(i32), None } \
         enum Second { Some(i32), None } \
         func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2078", "already used by another import");
}

#[test]
fn a_variant_import_name_cannot_replace_an_item() {
    let fixture = Fixture::new(
        "use root::Option::Some; \
         func Some() -> i32 { 0 } \
         enum Option { Some(i32), None } \
         func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2077", "conflicts with an item of this module");
}

#[test]
fn a_fielded_variant_used_as_a_value_is_rejected() {
    let fixture = Fixture::new(
        "use root::Option::Some; \
         enum Option { Some(i32), None } \
         func main() { let constructor = Some; }",
    );
    let _ = fixture.lower();
    fixture.expect("E2106", "has fields");
}

#[test]
fn explicit_type_arguments_on_a_bare_variant_are_rejected() {
    let fixture = Fixture::new(
        "use root::Option::Some; \
         enum Option<T> { Some(T), None } \
         func main() { let value = Some::<i32>(1); }",
    );
    let _ = fixture.lower();
    fixture.expect("E2109", "cannot take type arguments");
}

#[test]
fn a_unit_variant_without_a_call_is_a_value() {
    let (fixture, hir) = lower_clean(
        "use root::Option::None; \
         enum Option { Some(i32), None } \
         func main() -> Option { None }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Variant {
        variant, fields, ..
    } = hir.expr(tail(&hir, body)).kind.clone()
    else {
        panic!("the unit variant did not lower to a variant");
    };
    assert_eq!(
        variant,
        seal_ty::VariantIdx::from_u32(1).expect("small index")
    );
    assert!(fields.is_empty());
}

#[test]
fn a_qualified_variant_path_still_resolves() {
    let (fixture, hir) = lower_clean(
        "enum Option { Some(i32), None } \
         func main() -> Option { Option::Some(1) }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    assert!(matches!(
        hir.expr(tail(&hir, body)).kind,
        ExprKind::Variant { .. }
    ));
}
