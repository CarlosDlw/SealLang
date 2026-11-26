//! Typed attributes, their configuration gates, and attribute diagnostics.

use seal_attributes::AttributeKind;
use seal_def::{DefKind, Visibility};

use crate::CfgEnvironment;
use crate::tests::support::{Fixture, function, item_in_module, lower_clean, root_module};

fn test_build() -> CfgEnvironment {
    CfgEnvironment {
        test: true,
        ..CfgEnvironment::default()
    }
}

fn has_function(fixture: &Fixture, hir: &crate::Hir, name: &str) -> bool {
    hir.definitions().iter().any(|definition| {
        definition.kind == DefKind::Function && fixture.symbol(definition.name) == name
    })
}

#[test]
fn a_test_attribute_is_absent_from_a_normal_build() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@test\nfunc check() -> i32 { missing() }\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(CfgEnvironment::default());
    fixture.assert_clean();
    assert!(!has_function(&fixture, &hir, "check"));
    assert!(has_function(&fixture, &hir, "main"));
}

#[test]
fn a_test_attribute_is_lowered_in_a_test_build() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@test\nfunc check() -> i32 { 1 }\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(test_build());
    fixture.assert_clean();
    let (definition, body) = function(&fixture, &hir, "check");
    assert_eq!(hir.attributes(definition).len(), 1);
    assert_eq!(hir.attributes(definition)[0].kind, AttributeKind::Test);
    assert!(hir.has_attribute(definition, AttributeKind::Test));
    assert!(hir.is_test(definition));
    assert_eq!(
        hir.definitions().get(definition).visibility,
        Visibility::Internal
    );
    assert_eq!(body.owner, definition);
}

#[test]
fn both_test_spellings_produce_the_same_harness_entry() {
    for source in [
        "@test\nfunc check() {}\nfunc main() -> i32 { 0 }",
        "test func check() {}\nfunc main() -> i32 { 0 }",
    ] {
        let fixture = Fixture::package(&[("main.sl", source)]);
        let hir = fixture.lower_package_with_cfg(test_build());
        fixture.assert_clean();
        let (definition, _) = function(&fixture, &hir, "check");
        assert!(hir.is_test(definition), "source: {source}");
        assert_eq!(hir.attributes(definition).len(), 1, "source: {source}");
        assert_eq!(
            hir.attributes(definition)[0].kind,
            AttributeKind::Test,
            "source: {source}"
        );
    }
}

#[test]
fn a_function_without_attributes_has_an_empty_attribute_list() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let (definition, _) = function(&fixture, &hir, "main");
    assert!(hir.attributes(definition).is_empty());
    assert!(!hir.is_test(definition));
    assert!(!hir.has_attribute(definition, AttributeKind::Test));
}

#[test]
fn test_is_rejected_on_impl_and_trait_methods() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "struct S {}\n\
         impl S { @test func inherent() {} }\n\
         trait T { @test func required(); }\n\
         func main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    assert_eq!(fixture.codes(), ["E2120", "E2120"]);
    fixture.expect("E2120", "not allowed on an impl function");
    fixture.expect("E2120", "not allowed on a trait method");
}

#[test]
fn test_is_rejected_on_fields_variants_and_every_other_declaration() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@test module nested;\n\
         @test use root::nested;\n\
         @test struct S { @test field: i32 }\n\
         @test union U { @test field: i32 }\n\
         @test enum E { @test Variant }\n\
         @test trait T {}\n\
         @test impl S {}\n\
         @test const VALUE: i32 = 0;\n\
         @test static GLOBAL: i32 = 0;\n\
         @test type Alias = i32;\n\
         @test extern type Opaque;\n\
         @test extern \"c\" { @test func external(); @test static EXTERNAL: i32; }\n\
         func main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    let codes = fixture
        .codes()
        .into_iter()
        .filter(|code| code.starts_with('E'))
        .collect::<Vec<_>>();
    assert_eq!(codes, vec!["E2120"; 17]);
    for message in [
        "a module declaration",
        "an import",
        "a struct",
        "a union",
        "an enum",
        "an enum variant",
        "a field",
        "a trait",
        "an impl block",
        "a constant",
        "a static",
        "a type alias",
        "an opaque type",
        "an extern block",
        "an extern block member",
    ] {
        fixture.expect("E2120", message);
    }
}

#[test]
fn legacy_test_on_non_function_targets_is_e2120() {
    for (source, target) in [
        (
            "test module nested;\nfunc main() -> i32 { 0 }",
            "a module declaration",
        ),
        (
            "module nested;\ntest use root::nested;\nfunc main() -> i32 { 0 }",
            "an import",
        ),
        ("test struct S {}\nfunc main() -> i32 { 0 }", "a struct"),
        (
            "struct S { test field: i32 }\nfunc main() -> i32 { 0 }",
            "a field",
        ),
        (
            "enum E { test Variant }\nfunc main() -> i32 { 0 }",
            "an enum variant",
        ),
        (
            "struct S {}\nimpl S { test func method() {} }\nfunc main() -> i32 { 0 }",
            "an impl function",
        ),
        (
            "trait T { test func method(); }\nfunc main() -> i32 { 0 }",
            "a trait method",
        ),
    ] {
        let fixture = Fixture::package(&[("main.sl", source)]);
        let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
        let codes = fixture
            .codes()
            .into_iter()
            .filter(|code| code.starts_with('E'))
            .collect::<Vec<_>>();
        assert_eq!(codes, ["E2120"], "source: {source}");
        fixture.expect("E2120", target);
    }
}

#[test]
fn an_unknown_attribute_is_e2119_even_in_an_inactive_declaration() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(feature(\"off\")) @unknown func hidden() -> i32 { missing() }\n\
         func main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    assert_eq!(fixture.codes(), ["E2119"]);
    fixture.expect("E2119", "unknown attribute `@unknown`");
}

#[test]
fn a_misplaced_attribute_is_validated_before_cfg_removes_the_item() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(feature(\"off\")) @test struct Hidden { @test field: i32 }\n\
         func main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    assert_eq!(fixture.codes(), ["E2120", "E2120"]);
}

#[test]
fn test_arguments_are_e2121() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@test()\nfunc empty() {}\n@test(any)\nfunc positional() {}\nfunc main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    assert_eq!(fixture.codes(), ["E2121", "E2121"]);
    fixture.expect("E2121", "expected 0 argument(s), found 0");
    fixture.expect("E2121", "expected 0 argument(s), found 1");
}

#[test]
fn duplicate_test_attributes_are_e2122_and_the_first_is_kept() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@test\n@test\nfunc check() {}\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(test_build());
    assert_eq!(fixture.codes(), ["E2122"]);
    fixture.expect("E2122", "written twice");
    let (definition, _) = function(&fixture, &hir, "check");
    assert_eq!(hir.attributes(definition).len(), 1);
    assert!(hir.is_test(definition));
}

#[test]
fn a_duplicate_is_reported_in_a_normal_build() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@test\n@test\nfunc check() {}\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(CfgEnvironment::default());
    assert_eq!(fixture.codes(), ["E2122"]);
    assert!(!has_function(&fixture, &hir, "check"));
}

#[test]
fn mixing_the_attribute_with_the_legacy_modifier_is_e2122() {
    for source in [
        "@test\ntest func check() {}\nfunc main() -> i32 { 0 }",
        "test\n@test\nfunc check() {}\nfunc main() -> i32 { 0 }",
    ] {
        let fixture = Fixture::package(&[("main.sl", source)]);
        let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
        assert_eq!(fixture.codes(), ["E2122"], "source: {source}");
        fixture.expect("E2122", "is written twice");
    }
}

#[test]
fn a_bench_attribute_is_gated_by_the_benchmark_build() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@bench\nfunc measure() {}\nfunc main() -> i32 { 0 }",
    )]);
    let normal = fixture.lower_package_with_cfg(CfgEnvironment::default());
    fixture.assert_clean();
    assert!(!has_function(&fixture, &normal, "measure"));

    let bench = fixture.lower_package_with_cfg(CfgEnvironment {
        bench: true,
        ..CfgEnvironment::default()
    });
    fixture.assert_clean();
    let (definition, _) = function(&fixture, &bench, "measure");
    assert!(bench.has_attribute(definition, AttributeKind::Bench));
    assert!(bench.definitions().is_bench(definition));
    assert_eq!(
        bench.definitions().get(definition).visibility,
        Visibility::Internal
    );
}

#[test]
fn a_cfg_attribute_selects_items_with_the_same_environment_as_the_modifier() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@cfg(target.os == \"linux\")\nfunc linux_only() -> i32 { 1 }\n\
         cfg(target.os == \"windows\")\nfunc windows_only() -> i32 { 2 }\n\
         func main() -> i32 { 0 }",
    )]);
    let linux = fixture.lower_package_with_cfg(CfgEnvironment {
        target_os: "linux".to_owned(),
        ..CfgEnvironment::default()
    });
    fixture.assert_clean();
    assert!(has_function(&fixture, &linux, "linux_only"));
    assert!(!has_function(&fixture, &linux, "windows_only"));
    let (definition, _) = function(&fixture, &linux, "linux_only");
    assert!(matches!(
        linux.attributes(definition)[0].kind,
        AttributeKind::Cfg(_)
    ));
}

#[test]
fn a_deprecated_attribute_records_the_same_metadata_as_the_modifier() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@deprecated(since: \"0.2.0\", note: \"use new_api\")\n\
         func old() {}\n\
         struct S { @deprecated(since: \"0.3.0\") old: i32 }\n\
         enum E { @deprecated(since: \"0.4.0\") Old }\n\
         trait T { @deprecated(since: \"0.5.0\") func old_trait(); }\n\
         func main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(CfgEnvironment::default());
    fixture.assert_clean();
    let (function, _) = function(&fixture, &hir, "old");
    let deprecation = hir
        .definitions()
        .get(function)
        .deprecated
        .expect("the function is deprecated");
    assert_eq!(fixture.symbol(deprecation.since), "0.2.0");
    assert_eq!(
        fixture.symbol(deprecation.note.expect("the note is recorded")),
        "use new_api"
    );

    let field = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, definition)| {
            definition.kind == DefKind::Field && fixture.symbol(definition.name) == "old"
        })
        .map(|(definition, _)| definition)
        .expect("the field is defined");
    assert_eq!(
        fixture.symbol(
            hir.definitions()
                .get(field)
                .deprecated
                .expect("the field is deprecated")
                .since
        ),
        "0.3.0"
    );
}

#[test]
fn attribute_and_legacy_alias_duplicates_are_e2122() {
    for source in [
        "@bench\nbench func measure() {}\nfunc main() -> i32 { 0 }",
        "@cfg(test)\ncfg(test)\nfunc gated() {}\nfunc main() -> i32 { 0 }",
        "@deprecated(since: \"0.2.0\")\ndeprecated(since: \"0.3.0\")\nfunc old() {}\nfunc main() -> i32 { 0 }",
        "struct S { @deprecated(since: \"0.2.0\") deprecated(since: \"0.3.0\") old: i32 }\nfunc main() -> i32 { 0 }",
        "enum E { @deprecated(since: \"0.2.0\") deprecated(since: \"0.3.0\") Old }\nfunc main() -> i32 { 0 }",
        "trait T { @deprecated(since: \"0.2.0\") deprecated(since: \"0.3.0\") func old(); }\nfunc main() -> i32 { 0 }",
    ] {
        let fixture = Fixture::package(&[("main.sl", source)]);
        let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
        assert_eq!(fixture.codes(), ["E2122"], "source: {source}");
    }
}

#[test]
fn test_and_bench_attributes_conflict_with_e2123() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@bench\n@test\nfunc check() {}\nfunc main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    assert_eq!(fixture.codes(), ["E2123"]);
    fixture.expect("E2123", "cannot be combined with `@test`");
}

#[test]
fn test_and_bench_conflict_even_when_the_attribute_comes_first() {
    for source in [
        "@test\nbench func check() {}\nfunc main() -> i32 { 0 }",
        "bench\n@test\nfunc check() {}\nfunc main() -> i32 { 0 }",
        "test\nbench func check() {}\nfunc main() -> i32 { 0 }",
        "bench\ntest func check() {}\nfunc main() -> i32 { 0 }",
    ] {
        let fixture = Fixture::package(&[("main.sl", source)]);
        let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
        assert_eq!(fixture.codes(), ["E2123"], "source: {source}");
        fixture.expect("E2123", "cannot be combined with `bench func`");
    }
}

#[test]
fn track_caller_is_accepted_on_a_free_function_and_an_inherent_method() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@track_caller\n\
         func report() {}\n\
         struct S {}\n\
         impl S { @track_caller func report(self: *S) {} }\n\
         func main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(CfgEnvironment::default());
    fixture.assert_clean();
    let (free, _) = function(&fixture, &hir, "report");
    assert!(hir.is_track_caller(free));
    assert!(hir.has_attribute(free, AttributeKind::TrackCaller));
    let method = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, definition)| {
            definition.kind == DefKind::Function
                && definition.parent.is_some()
                && fixture.symbol(definition.name) == "report"
        })
        .map(|(id, _)| id)
        .expect("the inherent method is defined");
    assert!(hir.is_track_caller(method));
}

#[test]
fn track_caller_is_rejected_on_a_trait_implementation() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "struct S {}\n\
         trait T { func report(); }\n\
         impl T for S { @track_caller func report() {} }\n\
         func main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    assert_eq!(fixture.codes(), ["E2120"]);
    fixture.expect("E2120", "not allowed on a trait method");
}

#[test]
fn track_caller_is_rejected_on_const_and_exported_functions() {
    for (source, message) in [
        (
            "@track_caller\nconst func value() -> i32 { 1 }\nfunc main() -> i32 { 0 }",
            "not allowed on a `const func`",
        ),
        (
            "@track_caller\nexport \"c\" func report() {}\nfunc main() -> i32 { 0 }",
            "not allowed on an exported function",
        ),
        (
            "struct S {}\nimpl S { @track_caller const func value() -> i32 { 1 } }\nfunc main() -> i32 { 0 }",
            "not allowed on a `const func`",
        ),
    ] {
        let fixture = Fixture::package(&[("main.sl", source)]);
        let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
        assert_eq!(fixture.codes(), ["E2120"], "source: {source}");
        fixture.expect("E2120", message);
    }
}

#[test]
fn track_caller_conflicts_with_test_and_bench_entry_points() {
    for (source, message) in [
        (
            "@test\n@track_caller\nfunc check() {}\nfunc main() -> i32 { 0 }",
            "cannot be combined with `@test`",
        ),
        (
            "@bench\n@track_caller\nfunc check() {}\nfunc main() -> i32 { 0 }",
            "cannot be combined with a benchmark entry point",
        ),
        (
            "@track_caller\nbench func check() {}\nfunc main() -> i32 { 0 }",
            "cannot be combined with a benchmark entry point",
        ),
    ] {
        let fixture = Fixture::package(&[("main.sl", source)]);
        let _ = fixture.lower_package_with_cfg(test_build());
        assert_eq!(fixture.codes(), ["E2123"], "source: {source}");
        fixture.expect("E2123", message);
    }
}

#[test]
fn a_duplicate_track_caller_attribute_is_e2122() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@track_caller\n@track_caller\nfunc report() {}\nfunc main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    assert_eq!(fixture.codes(), ["E2122"]);
}

#[test]
fn an_inactive_test_function_is_not_lowered() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(feature(\"off\"))\n@test\nfunc check() -> i32 { missing() }\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(test_build());
    fixture.assert_clean();
    assert!(!has_function(&fixture, &hir, "check"));
}

#[test]
fn a_legacy_test_in_an_inactive_declaration_is_not_lowered() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(feature(\"off\"))\ntest func check() -> i32 { missing() }\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(test_build());
    fixture.assert_clean();
    assert!(!has_function(&fixture, &hir, "check"));
}

#[test]
fn a_test_attribute_in_a_nested_module_is_gated_and_attached() {
    let fixture = Fixture::package(&[
        ("main.sl", "module tests;\nfunc main() -> i32 { 0 }"),
        ("tests.sl", "module tests;\n@test\nfunc check() {}"),
    ]);
    let hir = fixture.lower_package_with_cfg(test_build());
    fixture.assert_clean();
    let root = root_module(&hir);
    let tests = hir
        .child_module(root, fixture.interner.intern("tests"))
        .expect("the nested module exists");
    let definition = item_in_module(&hir, &fixture, tests, DefKind::Function, "check");
    assert!(hir.is_test(definition));
    assert_eq!(hir.attributes(definition).len(), 1);
    assert_eq!(
        hir.definitions().get(definition).visibility,
        Visibility::Internal
    );
}

#[test]
fn attributes_are_recorded_on_extern_and_impl_declarations_that_accept_them() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "struct S {}\n\
         impl S { @impl_attribute func method() {} }\n\
         extern \"c\" { @extern_function func external(); @extern_static static VALUE: i32; }\n\
         func main() -> i32 { 0 }",
    )]);
    let _ = fixture.lower_package_with_cfg(CfgEnvironment::default());
    // Only `test` exists in this phase, so every other name is unknown. This
    // test protects the validation walk over nested declarations: all three
    // attributes must be reported, even though only `test` has a typed form.
    assert_eq!(fixture.codes(), ["E2119", "E2119", "E2119"]);
    fixture.expect("E2119", "`@impl_attribute`");
    fixture.expect("E2119", "`@extern_function`");
    fixture.expect("E2119", "`@extern_static`");
}

#[test]
fn an_invalid_attribute_does_not_hide_a_valid_sibling() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "@unknown\n@test\nfunc check() {}\nfunc main() -> i32 { 0 }",
    )]);
    let hir = fixture.lower_package_with_cfg(test_build());
    assert_eq!(fixture.codes(), ["E2119"]);
    let (definition, _) = function(&fixture, &hir, "check");
    assert!(hir.is_test(definition));
    assert_eq!(hir.attributes(definition).len(), 1);
}
