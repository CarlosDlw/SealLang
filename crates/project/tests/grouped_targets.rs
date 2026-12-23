//! Grouped integration harness planning and target origin tests.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_manifest::TargetKind;
use seal_plan::{FORMAT_VERSION, PlanStdlibMode};
use seal_project::{PlanOptions, Project};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(files: &[(&str, &str)]) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "seal-grouped-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temporary root");
    for (path, contents) in files {
        let path = root.join(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::write(path, contents).expect("fixture file");
    }
    Fixture { root }
}

fn library_fixture() -> Fixture {
    fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/lib.sl",
            "public func double(value: i32) -> i32 { value * 2 }\n\ntest func unit_entry() { assert_eq!(double(2), 4); }\n",
        ),
        (
            "tests/foundation.sl",
            "use demo::double;\n\ntest func alpha() { assert_eq!(double(1), 2); }\n",
        ),
        (
            "tests/runtime.sl",
            "use demo::double;\n\ntest func beta() { assert_eq!(double(2), 4); }\n",
        ),
        (
            "benches/loops.sl",
            "bench func first_loop() { assert_eq!(1, 1); }\n",
        ),
        (
            "benches/memory.sl",
            "bench func second_loop() { assert_eq!(2, 2); }\n",
        ),
    ])
}

#[test]
fn automatic_targets_carry_origin_and_group_execution_targets() {
    let fixture = library_fixture();
    let project = Project::load(&fixture.root).expect("project");
    let package = project.package(0);
    let base = package.library().expect("library target");
    assert!(base.auto);
    assert!(!base.group);

    let unit = package.target("unit").expect("unit target");
    assert_eq!(unit.kind, TargetKind::Test);
    assert!(unit.auto);
    assert!(!unit.group);
    assert!(unit.reuse.is_some());

    for name in ["foundation", "runtime"] {
        let target = package.target(name).expect("integration target");
        assert_eq!(target.kind, TargetKind::Test);
        assert!(target.auto);
        assert!(!target.group);
        assert!(target.reuse.is_none());
    }
    for name in ["loops", "memory"] {
        let target = package.target(name).expect("bench target");
        assert_eq!(target.kind, TargetKind::Bench);
        assert!(target.auto);
        assert!(!target.group);
    }

    let groups = package.group_targets(None);
    assert_eq!(groups.len(), 2);
    let tests = package
        .group_target_named("tests", None)
        .expect("test group target");
    assert_eq!(tests.kind, TargetKind::Test);
    assert!(tests.auto);
    assert!(tests.group);
    assert_eq!(tests.files.len(), 2);
    assert!(tests.files[0].ends_with("tests/foundation.sl"));
    assert!(tests.files[1].ends_with("tests/runtime.sl"));
    let benches = package
        .group_target_named("benches", None)
        .expect("bench group target");
    assert_eq!(benches.kind, TargetKind::Bench);
    assert!(benches.group);
    assert_eq!(benches.files.len(), 2);
}

#[test]
fn a_group_plan_builds_one_harness_package_per_file_with_distinct_labels() {
    let fixture = library_fixture();
    let project = Project::load(&fixture.root).expect("project");
    let options = PlanOptions {
        group: true,
        ..Default::default()
    };
    let plan = project
        .compile_plan(0, "tests", &options)
        .expect("group plan");
    assert_eq!(plan.version, FORMAT_VERSION);
    assert_eq!(plan.metadata.target, "tests");
    assert_eq!(plan.metadata.kind, "test");
    assert_eq!(plan.packages.len(), 3);
    let library = &plan.packages[0];
    assert!(library.harness.is_none());
    assert!(!library.cfg.test);
    assert!(!library.cfg.bench);
    let first = &plan.packages[1];
    let second = &plan.packages[2];
    assert_eq!(first.harness.as_deref(), Some("foundation"));
    assert_eq!(second.harness.as_deref(), Some("runtime"));
    assert_eq!(plan.primary, 1);
    assert!(first.cfg.test && !first.cfg.bench);
    assert!(second.cfg.test && !second.cfg.bench);
    assert_ne!(first.instance, second.instance);
    assert_eq!(first.dependencies.len(), 1);
    assert_eq!(first.dependencies[0].package, 0);
    assert_eq!(second.dependencies[0].package, 0);
    assert!(
        first
            .files
            .iter()
            .all(|file| file.path.ends_with("tests/foundation.sl"))
    );
    assert!(
        second
            .files
            .iter()
            .all(|file| file.path.ends_with("tests/runtime.sl"))
    );

    let bench_plan = project
        .compile_plan(0, "benches", &options)
        .expect("bench group plan");
    assert_eq!(bench_plan.metadata.target, "benches");
    assert_eq!(bench_plan.metadata.kind, "bench");
    assert_eq!(bench_plan.packages.len(), 3);
    assert!(!bench_plan.packages[0].cfg.test);
    assert!(!bench_plan.packages[0].cfg.bench);
    assert_eq!(bench_plan.packages[1].harness.as_deref(), Some("loops"));
    assert_eq!(bench_plan.packages[2].harness.as_deref(), Some("memory"));
    for harness in &bench_plan.packages[1..] {
        assert!(!harness.cfg.test);
        assert!(harness.cfg.bench);
    }

    let explicit = project
        .compile_plan(0, "foundation", &PlanOptions::default())
        .expect("single integration plan");
    assert_eq!(explicit.metadata.target, "foundation");
    assert_eq!(explicit.packages.len(), 2);
    assert_eq!(explicit.packages[1].harness.as_deref(), Some("foundation"));
    assert!(explicit.packages[1].cfg.test);
    assert_eq!(explicit.primary, 1);
}

#[test]
fn a_unit_plan_and_forced_cfg_keep_their_configuration() {
    let fixture = library_fixture();
    let project = Project::load(&fixture.root).expect("project");
    let unit = project
        .compile_plan(0, "unit", &PlanOptions::default())
        .expect("unit plan");
    assert!(
        unit.packages
            .iter()
            .all(|package| package.harness.is_none())
    );
    assert!(unit.primary_package().cfg.test);
    assert!(!unit.primary_package().cfg.bench);

    let options = PlanOptions {
        group: true,
        cfgs: vec!["test".to_owned()],
        ..Default::default()
    };
    let forced = project
        .compile_plan(0, "tests", &options)
        .expect("forced cfg test group plan");
    assert!(forced.packages[0].cfg.test);
    for harness in &forced.packages[1..] {
        assert!(harness.cfg.test);
    }
}

#[test]
fn a_binary_group_plan_uses_one_harness_package_per_file() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"tool\"\nversion = \"0.1.0\"\n",
        ),
        ("src/main.sl", "func main() -> i32 { 0 }\n"),
        ("tests/a.sl", "test func first() { assert_eq!(1, 1); }\n"),
        ("tests/b.sl", "test func second() { assert_eq!(2, 2); }\n"),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    assert!(project.package(0).target("unit").is_none());
    let options = PlanOptions {
        group: true,
        ..Default::default()
    };
    let plan = project
        .compile_plan(0, "tests", &options)
        .expect("binary group plan");
    assert_eq!(plan.packages.len(), 2);
    assert_eq!(plan.packages[0].harness.as_deref(), Some("a"));
    assert_eq!(plan.packages[1].harness.as_deref(), Some("b"));
    assert_eq!(plan.primary, 0);
    assert!(plan.packages[0].cfg.test);
    assert!(plan.packages[1].cfg.test);
    assert_ne!(plan.packages[0].instance, plan.packages[1].instance);
    assert!(
        plan.packages[0]
            .files
            .iter()
            .all(|file| file.path.ends_with("tests/a.sl"))
    );
    assert!(
        plan.packages[1]
            .files
            .iter()
            .all(|file| file.path.ends_with("tests/b.sl"))
    );
}

#[test]
fn explicit_targets_are_not_grouped_and_keep_their_label() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"explicit\"\nversion = \"0.1.0\"\n\n[targets.foundation]\nkind = \"test\"\n",
        ),
        ("src/lib.sl", "public func value() -> i32 { 1 }\n"),
        (
            "tests/foundation.sl",
            "use explicit::value;\n\ntest func explicit_entry() { assert_eq!(value(), 1); }\n",
        ),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let package = project.package(0);
    let target = package.target("foundation").expect("explicit test");
    assert!(!target.auto);
    assert!(!target.group);
    assert!(package.group_targets(None).is_empty());
    let plan = project
        .compile_plan(0, "foundation", &PlanOptions::default())
        .expect("explicit plan");
    assert_eq!(plan.metadata.target, "foundation");
    assert_eq!(plan.packages[1].harness.as_deref(), Some("foundation"));
    assert_eq!(plan.packages.len(), 2);
}

#[test]
fn group_plans_preserve_the_stdlib_mode_and_prelude() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"coredemo\"\nversion = \"0.1.0\"\nstdlib = \"core\"\n",
        ),
        ("src/lib.sl", "public func value() -> i32 { 1 }\n"),
        (
            "tests/only.sl",
            "use coredemo::value;\ntest func only() { assert_eq!(value(), 1); }\n",
        ),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let options = PlanOptions {
        group: true,
        ..Default::default()
    };
    let plan = project
        .compile_plan(0, "tests", &options)
        .expect("core group plan");
    assert_eq!(plan.packages[0].stdlib, PlanStdlibMode::Core);
    assert_eq!(plan.packages[1].stdlib, PlanStdlibMode::Core);
    assert_eq!(plan.packages[1].prelude, plan.packages[0].prelude);
    assert!(!plan.packages[0].cfg.test);
    assert!(plan.packages[1].cfg.test);
}

#[test]
fn auto_integration_collisions_are_reported_instead_of_skipped() {
    let reserved = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.sl", "public func value() -> i32 { 1 }\n"),
        ("tests/tests.sl", "test func hidden() {}\n"),
    ]);
    let error = Project::load(&reserved.root).expect_err("reserved name is rejected");
    assert_eq!(error.code(), "E8003");
    assert!(
        error
            .message()
            .contains("reserved harness group name `tests`")
    );

    let package_collision = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.sl", "public func value() -> i32 { 1 }\n"),
        ("tests/demo.sl", "test func hidden() {}\n"),
    ]);
    let error =
        Project::load(&package_collision.root).expect_err("base name collision is reported");
    assert_eq!(error.code(), "E8003");
    assert!(error.message().contains("already taken"));

    let unit_collision = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.sl", "public func value() -> i32 { 1 }\n"),
        ("tests/unit.sl", "test func hidden() {}\n"),
    ]);
    let error = Project::load(&unit_collision.root).expect_err("unit name collision is reported");
    assert_eq!(error.code(), "E8003");
    assert!(error.message().contains("already taken"));

    let package_named_tests = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"tests\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.sl", "public func value() -> i32 { 1 }\n"),
    ]);
    let project = Project::load(&package_named_tests.root).expect("package named tests loads");
    assert!(project.package(0).group_targets(None).is_empty());
    assert!(project.package(0).target("tests").is_some());
}
