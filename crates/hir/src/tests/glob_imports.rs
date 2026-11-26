//! Glob imports: expansion, visibility, precedence, ambiguity, and warnings.

use seal_diagnostics::{Level, UNUSED_IMPORT};
use seal_span::FileId;

use crate::tests::support::{
    Fixture, PackageSpec, child_module, function, lower_clean, lower_package_clean, root_module,
    tail,
};
use crate::{ExprKind, Hir, ImportTarget, Namespace};

fn candidates_in(fixture: &Fixture, hir: &Hir, file: FileId, name: &str) -> Vec<ImportTarget> {
    hir.imports(file)
        .expect("the file has an import table")
        .glob_candidates(fixture.interner.intern(name))
        .iter()
        .map(|candidate| candidate.target)
        .collect()
}

fn candidates(fixture: &Fixture, hir: &Hir, name: &str) -> Vec<ImportTarget> {
    candidates_in(fixture, hir, fixture.file_id(), name)
}

fn primary_candidates(fixture: &Fixture, hir: &Hir, name: &str) -> Vec<ImportTarget> {
    let file = *hir
        .source_files()
        .last()
        .expect("the primary package has a file");
    candidates_in(fixture, hir, file, name)
}

fn assert_item_target(
    fixture: &Fixture,
    hir: &Hir,
    name: &str,
    namespace: Namespace,
    expected: &str,
) {
    let candidates = candidates(fixture, hir, name);
    assert_eq!(candidates.len(), 1, "`{name}` must have one candidate");
    let ImportTarget::Item {
        module,
        name: target,
        namespace: target_namespace,
    } = candidates[0]
    else {
        panic!("`{name}` is not an item target");
    };
    assert_eq!(target_namespace, namespace, "`{name}` namespace");
    assert_eq!(fixture.symbol(target), expected, "`{name}` target");
    assert_eq!(
        hir.module(module).path.display(&fixture.interner),
        "app",
        "`{name}` is declared in `app`"
    );
}

#[test]
fn a_module_glob_imports_every_visible_item_kind() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use app::*;\n\
             func bound<T: Marker>() {}\n\
             func main() -> i32 {\n\
               let point = Point { x: 1 };\n\
               let alias: PointAlias = PointAlias { x: 2 };\n\
               let choice: Choice = Choice::A;\n\
               let chosen = match choice { Choice::A => 1, Choice::B => 2 };\n\
               public_fn() + VALUE + STATIC_VALUE + point.x + alias.x + chosen\n\
             }",
        ),
        (
            "app.sl",
            "module app;\n\
             internal use root::app::Point as PointAlias;\n\
             internal func public_fn() -> i32 { 1 }\n\
             internal const VALUE: i32 = 2;\n\
             internal static STATIC_VALUE: i32 = 3;\n\
             internal struct Point { x: i32 }\n\
             internal enum Choice { A, B }\n\
             internal trait Marker {}",
        ),
    ]);

    assert_item_target(&fixture, &hir, "public_fn", Namespace::Value, "public_fn");
    assert_item_target(&fixture, &hir, "VALUE", Namespace::Value, "VALUE");
    assert_item_target(
        &fixture,
        &hir,
        "STATIC_VALUE",
        Namespace::Value,
        "STATIC_VALUE",
    );
    assert_item_target(&fixture, &hir, "Point", Namespace::Type, "Point");
    assert_item_target(&fixture, &hir, "Choice", Namespace::Type, "Choice");
    assert_item_target(&fixture, &hir, "Marker", Namespace::Trait, "Marker");
    assert_item_target(&fixture, &hir, "PointAlias", Namespace::Type, "Point");

    let (_, body) = function(&fixture, &hir, "main");
    assert!(matches!(
        hir.expr(tail(&hir, body)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn a_module_glob_imports_a_reachable_child_module() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use app::*;\n\
             func main() -> i32 {\n\
               let point = nested::Point { x: 1 };\n\
               nested::helper() + nested::VALUE + point.x\n\
             }",
        ),
        ("app.sl", "module app;"),
        (
            "nested.sl",
            "module app::nested;\n\
             internal func helper() -> i32 { 7 }\n\
             internal const VALUE: i32 = 2;\n\
             internal struct Point { internal x: i32 }",
        ),
    ]);

    let root = root_module(&hir);
    let app = child_module(&hir, &fixture, root, "app");
    let nested = child_module(&hir, &fixture, app, "nested");
    assert_eq!(
        candidates(&fixture, &hir, "nested"),
        vec![ImportTarget::Module { module: nested }]
    );
}

#[test]
fn a_module_glob_skips_private_members() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use app::*;\nfunc main() -> i32 { internal_fn() }",
        ),
        (
            "app.sl",
            "module app;\n\
             internal func internal_fn() -> i32 { 1 }\n\
             func private_fn() -> i32 { 2 }\n\
             internal func other_fn() -> i32 { 3 }",
        ),
    ]);

    let visible: Vec<String> = ["internal_fn", "private_fn", "other_fn"]
        .into_iter()
        .filter(|name| !candidates(&fixture, &hir, name).is_empty())
        .map(str::to_owned)
        .collect();
    assert_eq!(visible, ["internal_fn", "other_fn"]);
}

#[test]
fn a_cross_package_glob_imports_only_public_members() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "dep",
            files: &[(
                "dep.sl",
                "public func public_fn() -> i32 { 1 }\n\
                 internal func internal_fn() -> i32 { 2 }\n\
                 func private_fn() -> i32 { 3 }",
            )],
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "main",
            files: &[("main.sl", "use dep::*;\nfunc main() -> i32 { public_fn() }")],
            exposed: &[],
            dependencies: &[("dep", 0)],
        },
    ]);
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    assert_eq!(primary_candidates(&fixture, &hir, "public_fn").len(), 1);
    assert!(primary_candidates(&fixture, &hir, "internal_fn").is_empty());
    assert!(primary_candidates(&fixture, &hir, "private_fn").is_empty());
}

#[test]
fn a_cross_package_glob_skips_a_non_exposed_child_module() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "dep",
            files: &[
                ("dep.sl", "public func public_fn() -> i32 { 1 }"),
                (
                    "nested.sl",
                    "module nested;\ninternal func hidden() -> i32 { 2 }",
                ),
            ],
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "main",
            files: &[("main.sl", "use dep::*;\nfunc main() -> i32 { public_fn() }")],
            exposed: &[],
            dependencies: &[("dep", 0)],
        },
    ]);
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    assert_eq!(primary_candidates(&fixture, &hir, "public_fn").len(), 1);
    assert!(primary_candidates(&fixture, &hir, "nested").is_empty());
}

#[test]
fn a_glob_into_an_exposed_module_imports_its_public_members() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "dep",
            files: &[
                ("dep.sl", "internal func unused() -> i32 { 1 }"),
                (
                    "nested.sl",
                    "module nested;\npublic func hidden() -> i32 { 2 }",
                ),
            ],
            exposed: &["nested"],
            dependencies: &[],
        },
        PackageSpec {
            name: "main",
            files: &[(
                "main.sl",
                "use dep::nested::*;\nfunc main() -> i32 { hidden() }",
            )],
            exposed: &[],
            dependencies: &[("dep", 0)],
        },
    ]);
    let hir = fixture.lower_packages();
    fixture.assert_clean();

    assert_eq!(primary_candidates(&fixture, &hir, "hidden").len(), 1);
}

#[test]
fn a_glob_into_a_non_exposed_module_is_rejected() {
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "dep",
            files: &[
                ("dep.sl", "public func public_fn() -> i32 { 1 }"),
                (
                    "nested.sl",
                    "module nested;\ninternal func hidden() -> i32 { 2 }",
                ),
            ],
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "main",
            files: &[("main.sl", "use dep::nested::*;\nfunc main() {}")],
            exposed: &[],
            dependencies: &[("dep", 0)],
        },
    ]);
    let _ = fixture.lower_packages();
    fixture.expect("E2080", "not part of the public API");
}

#[test]
fn an_enum_glob_imports_every_variant() {
    let (fixture, hir) = lower_clean(
        "use root::Option::*;\n\
         enum Option { Some(i32), None }\n\
         func main(value: Option) -> i32 {\n\
           match value { Some(inner) => inner, None => 0 }\n\
         }",
    );

    let variant_names: Vec<String> = ["Some", "None"]
        .into_iter()
        .map(|name| {
            let candidates = candidates(&fixture, &hir, name);
            assert_eq!(candidates.len(), 1);
            match candidates[0] {
                ImportTarget::Variant { variant_name, .. } => fixture.symbol(variant_name),
                other => panic!("`{name}` is not a variant target: {other:?}"),
            }
        })
        .collect();
    assert_eq!(variant_names, ["Some", "None"]);
}

#[test]
fn an_empty_enum_glob_imports_nothing_and_is_unused() {
    let fixture = Fixture::new("use root::Empty::*;\nenum Empty {}\nfunc main() {}");
    let _ = fixture.lower();
    let warning = fixture
        .diagnostics()
        .into_iter()
        .find(|diagnostic| diagnostic.message().contains("never used"))
        .expect("the unused glob is reported");
    assert_eq!(warning.level(), Level::Warning);
    assert_eq!(warning.lint(), Some(UNUSED_IMPORT));
}

#[test]
fn a_glob_over_a_non_module_non_enum_target_is_rejected() {
    let fixture = Fixture::new("use root::Point::*;\nstruct Point { x: i32 }\nfunc main() {}");
    let _ = fixture.lower();
    fixture.expect("E2104", "does not expose any names to a glob");
}

#[test]
fn an_explicit_item_shadows_a_glob_name() {
    let (fixture, hir) = lower_package_clean(&[
        (
            "main.sl",
            "use app::*;\n\
             internal func helper() -> i32 { 1 }\n\
             func main() -> i32 { helper() + other() }",
        ),
        (
            "app.sl",
            "module app;\ninternal struct helper { x: i32 }\ninternal func other() -> i32 { 2 }",
        ),
    ]);

    let (_, body) = function(&fixture, &hir, "main");
    assert!(matches!(
        hir.expr(tail(&hir, body)).kind,
        ExprKind::Binary { .. }
    ));
}

#[test]
fn an_explicit_import_shadows_a_glob_name_without_ambiguity() {
    lower_package_clean(&[
        (
            "main.sl",
            "use a::helper;\nuse b::*;\nfunc main() -> i32 { helper() + other() }",
        ),
        ("a.sl", "module a;\ninternal func helper() -> i32 { 1 }"),
        (
            "b.sl",
            "module b;\ninternal func helper() -> i32 { 2 }\ninternal func other() -> i32 { 3 }",
        ),
    ]);
}

#[test]
fn a_local_module_shadows_a_glob_name() {
    lower_package_clean(&[
        (
            "main.sl",
            "use app::*;\nfunc main() -> i32 { target::helper() + other() }",
        ),
        (
            "app.sl",
            "module app;\ninternal func target() -> i32 { 1 }\ninternal func other() -> i32 { 2 }",
        ),
        (
            "target.sl",
            "module target;\ninternal func helper() -> i32 { 2 }",
        ),
    ]);
}

#[test]
fn a_glob_shadows_a_prelude_name() {
    lower_package_clean(&[
        (
            "main.sl",
            "use app::*;\nfunc main() { let value: Option = Option { x: 1 }; }",
        ),
        ("app.sl", "module app;\ninternal struct Option { x: i32 }"),
    ]);
}

#[test]
fn glob_candidates_are_compared_within_their_namespace() {
    lower_package_clean(&[
        (
            "main.sl",
            "use a::*;\nuse b::*;\n\
             func main() -> i32 {\n\
               let item: Thing = Thing { x: 1 };\n\
               Thing() + item.x\n\
             }",
        ),
        ("a.sl", "module a;\ninternal func Thing() -> i32 { 1 }"),
        ("b.sl", "module b;\ninternal struct Thing { x: i32 }"),
    ]);
}

#[test]
fn two_globs_with_the_same_canonical_target_are_not_ambiguous() {
    lower_package_clean(&[
        (
            "main.sl",
            "use left::*;\nuse right::*;\nfunc main() -> i32 { shared_fn() }",
        ),
        (
            "left.sl",
            "module left;\ninternal use root::shared::value as shared_fn;",
        ),
        (
            "right.sl",
            "module right;\ninternal use root::shared::value as shared_fn;",
        ),
        (
            "shared.sl",
            "module shared;\ninternal func value() -> i32 { 1 }",
        ),
    ]);
}

#[test]
fn two_globs_with_distinct_types_are_ambiguous_at_the_type_use_site() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use a::*;\nuse b::*;\nfunc main() { let value: Thing = Thing { x: 1 }; }",
        ),
        ("a.sl", "module a;\ninternal struct Thing { x: i32 }"),
        ("b.sl", "module b;\ninternal struct Thing { x: i32 }"),
    ]);
    let _ = fixture.lower_package();
    fixture.expect("E2105", "ambiguous");
}

#[test]
fn two_globs_with_distinct_traits_are_ambiguous_at_the_trait_use_site() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use a::*;\nuse b::*;\nfunc main() { let value = 1; let _ = value; }\n\
             func bound<T: Marker>() {}",
        ),
        ("a.sl", "module a;\ninternal trait Marker {}"),
        ("b.sl", "module b;\ninternal trait Marker {}"),
    ]);
    let _ = fixture.lower_package();
    fixture.expect("E2105", "ambiguous");
}

#[test]
fn two_globs_with_distinct_targets_are_ambiguous_at_the_use_site() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use a::*;\nuse b::*;\nfunc main() -> i32 { value() }",
        ),
        ("a.sl", "module a;\ninternal func value() -> i32 { 1 }"),
        ("b.sl", "module b;\ninternal func value() -> i32 { 2 }"),
    ]);
    let _ = fixture.lower_package();

    let ambiguity = fixture
        .diagnostics()
        .into_iter()
        .find(|diagnostic| {
            diagnostic
                .code()
                .is_some_and(|code| code.as_str() == "E2105")
        })
        .expect("the ambiguous glob name is reported");
    assert_eq!(ambiguity.labels().len(), 3);
    assert_eq!(
        fixture
            .codes()
            .iter()
            .filter(|code| *code == "E2105")
            .count(),
        1
    );
    assert!(!fixture.codes().iter().any(|code| code == "E2002"));
}

#[test]
fn a_deprecated_glob_variant_warns_at_its_use_site() {
    let fixture = Fixture::new(
        "use root::Option::*;\n\
         enum Option { deprecated(since: \"0.4.0\") Some(i32), None }\n\
         func main() -> Option { Some(1) }",
    );
    let _ = fixture.lower();
    let warnings: Vec<_> = fixture
        .diagnostics()
        .into_iter()
        .filter(|diagnostic| diagnostic.lint() == Some(seal_diagnostics::DEPRECATED))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].message().contains("`Some` is deprecated"));
}

#[test]
fn an_unused_glob_is_reported_once() {
    let fixture = Fixture::package(&[
        ("main.sl", "use app::*;\nfunc main() {}"),
        ("app.sl", "module app;\ninternal func value() -> i32 { 1 }"),
    ]);
    let _ = fixture.lower_package();
    let warnings: Vec<_> = fixture
        .diagnostics()
        .into_iter()
        .filter(|diagnostic| diagnostic.message().contains("never used"))
        .collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].level(), Level::Warning);
    assert_eq!(warnings[0].lint(), Some(UNUSED_IMPORT));
}

#[test]
fn a_glob_used_only_by_a_pattern_is_not_unused() {
    let fixture = Fixture::package(&[
        (
            "main.sl",
            "use kinds::Option::*;\n\
             func main(value: kinds::Option) -> i32 {\n\
               match value { Some(inner) => inner, None => 0 }\n\
             }",
        ),
        (
            "kinds.sl",
            "module kinds;\ninternal enum Option { Some(i32), None }",
        ),
    ]);
    let hir = fixture.lower_package();
    fixture.assert_clean();
    assert!(
        hir.imports(fixture.file_id())
            .expect("the entry file has an import table")
            .globs()
            .next()
            .is_some()
    );
}

#[test]
fn a_glob_re_export_is_rejected_but_a_plain_glob_is_allowed() {
    let fixture = Fixture::new("public use app::*;\nfunc main() {}");
    let _ = fixture.lower();
    fixture.expect("E2107", "cannot be re-exported");

    lower_package_clean(&[
        ("main.sl", "use app::*;\nfunc main() -> i32 { value() }"),
        ("app.sl", "module app;\ninternal func value() -> i32 { 1 }"),
    ]);
}

#[test]
fn a_glob_expansion_is_deterministic() {
    let fixture = Fixture::package(&[
        ("main.sl", "use app::*;\nfunc main() -> i32 { first() }"),
        (
            "app.sl",
            "module app;\n\
             internal func first() -> i32 { 1 }\n\
             internal func second() -> i32 { 2 }",
        ),
    ]);
    let first = fixture.lower_package();
    fixture.assert_clean();
    let second = fixture.lower_package();
    fixture.assert_clean();

    let names = |hir: &Hir| {
        let table = hir
            .imports(fixture.file_id())
            .expect("the entry file has an import table");
        ["first", "second"]
            .into_iter()
            .map(|name| {
                table
                    .glob_candidates(fixture.interner.intern(name))
                    .iter()
                    .map(|candidate| candidate.declaration_span)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&first), names(&second));

    let diagnostics = || {
        let fixture = Fixture::package(&[
            (
                "main.sl",
                "use a::*;\nuse b::*;\nfunc main() -> i32 { value() }",
            ),
            ("a.sl", "module a;\ninternal func value() -> i32 { 1 }"),
            ("b.sl", "module b;\ninternal func value() -> i32 { 2 }"),
        ]);
        let _ = fixture.lower_package();
        fixture
            .diagnostics()
            .into_iter()
            .map(|diagnostic| {
                format!(
                    "{:?} {:?} {} {:?}",
                    diagnostic.level(),
                    diagnostic.code(),
                    diagnostic.message(),
                    diagnostic.helps()
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(diagnostics(), diagnostics());
}
