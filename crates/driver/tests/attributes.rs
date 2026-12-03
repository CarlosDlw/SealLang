//! User-facing attribute diagnostics and normal-build gating.

mod support;

use support::{SourceFile, reject};

#[test]
fn an_unknown_attribute_is_e2119() {
    // `@derive` is a registered attribute, so the unknown one has to be a name
    // the registry does not carry at all.
    reject(
        "attribute-unknown",
        "@nonexistent(Copy)\nfunc check() {}\n\nfunc main() {}\n",
        "E2119",
        "unknown attribute `@nonexistent`",
    );
}

#[test]
fn a_test_attribute_on_a_field_is_e2120() {
    reject(
        "attribute-wrong-target",
        "@test\nfunc check() {}\n\nstruct S { @test field: i32 }\n\nfunc main() {}\n",
        "E2120",
        "`@test` is not allowed on a field",
    );
}

#[test]
fn test_arguments_are_e2121() {
    reject(
        "attribute-arguments",
        "@test(any)\nfunc check() {}\n\nfunc main() {}\n",
        "E2121",
        "expected 0 argument(s), found 1",
    );
}

#[test]
fn a_bench_attribute_is_validated_before_the_build_gate() {
    reject(
        "attribute-bench-arguments",
        "@bench(any)\nfunc measure() {}\n\nfunc main() {}\n",
        "E2121",
        "expected 0 argument(s), found 1",
    );
}

#[test]
fn bench_attribute_and_modifier_duplicate_is_e2122() {
    reject(
        "attribute-bench-duplicate",
        "@bench\nbench func measure() {}\n\nfunc main() {}\n",
        "E2122",
        "same attribute written twice",
    );
}

#[test]
fn a_duplicate_attribute_is_e2122() {
    reject(
        "attribute-duplicate",
        "@test\n@test\nfunc check() {}\n\nfunc main() {}\n",
        "E2122",
        "is written twice",
    );
}

#[test]
fn mixing_the_attribute_with_the_legacy_modifier_is_e2122() {
    reject(
        "attribute-legacy-duplicate",
        "@test\ntest func check() {}\n\nfunc main() {}\n",
        "E2122",
        "is written twice",
    );
}

#[test]
fn test_and_bench_are_e2123() {
    reject(
        "attribute-bench-conflict",
        "@test\nbench func check() {}\n\nfunc main() {}\n",
        "E2123",
        "`@test` cannot be combined with `bench func`",
    );
}

#[test]
fn normal_builds_skip_attribute_tests_before_body_checking() {
    let file = SourceFile::new(
        "attribute-normal-skip",
        "@test\nfunc check() -> i32 { missing() }\n\nfunc main() -> i32 { 0 }\n",
    );
    let output = file.check();
    assert!(
        output.status.success(),
        "a normal build must skip the test body: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "a normal build must not report the skipped test: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_valid_test_attribute_is_clean() {
    let file = SourceFile::new(
        "attribute-clean",
        "@test\nfunc check() -> i32 { 1 }\n\nfunc main() -> i32 { 0 }\n",
    );
    let output = file.check();
    assert!(
        output.status.success(),
        "the canonical attribute is accepted: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
