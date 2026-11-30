//! Project discovery, graph, target, and plan tests.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use seal_manifest::TargetKind;
use seal_plan::{BuildMode, PlanStdlibMode};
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
        "seal-project-test-{}-{}",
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

fn plan_options() -> PlanOptions {
    PlanOptions::default()
}

fn single_plan(files: &[(&str, &str)], target: &str) -> seal_plan::CompilePlan {
    let fixture = fixture(files);
    let project = Project::load(&fixture.root).expect("project");
    project
        .compile_plan(0, target, &plan_options())
        .expect("plan")
}

#[test]
fn a_hosted_package_selects_std_and_its_prelude() {
    let plan = single_plan(
        &[
            (
                "seal.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
            ),
            ("src/main.sl", "func main() -> i32 { 0 }\n"),
        ],
        "demo",
    );
    let info = plan.stdlib.as_ref().expect("the plan names a stdlib");
    assert_eq!(info.language, "0.1");
    assert_eq!(plan.packages[0].stdlib, PlanStdlibMode::Std);
    let prelude = plan.packages[0].prelude.as_ref().expect("std prelude");
    assert_eq!(prelude.stdlib.as_deref(), Some("std"));
    assert_eq!(prelude.module, "prelude");
    assert!(prelude.package.is_none());
}

#[test]
fn a_freestanding_target_defaults_to_core() {
    let plan = single_plan(
        &[
            (
                "seal.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
                 [targets.kernel]\nkind = \"bin\"\nentry = \"root::main\"\n\
                 runtime = \"none\"\npanic = \"trap\"\n",
            ),
            ("src/main.sl", "func main() -> i32 { 0 }\n"),
        ],
        "kernel",
    );
    assert_eq!(plan.packages[0].stdlib, PlanStdlibMode::Core);
    let prelude = plan.packages[0].prelude.as_ref().expect("core prelude");
    assert_eq!(prelude.stdlib.as_deref(), Some("core"));
}

#[test]
fn std_on_a_freestanding_target_is_e8138() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nstdlib = \"std\"\n\n\
             [targets.kernel]\nkind = \"bin\"\nentry = \"root::main\"\n\
             runtime = \"none\"\npanic = \"trap\"\n",
        ),
        ("src/main.sl", "func main() -> i32 { 0 }\n"),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let error = project
        .compile_plan(0, "kernel", &plan_options())
        .expect_err("std is rejected freestanding");
    assert_eq!(error.code(), "E8138");
}

#[test]
fn stdlib_none_needs_no_installation_metadata() {
    let plan = single_plan(
        &[
            (
                "seal.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nstdlib = \"none\"\n",
            ),
            ("src/main.sl", "func main() -> i32 { 0 }\n"),
        ],
        "demo",
    );
    assert_eq!(plan.packages[0].stdlib, PlanStdlibMode::None);
    assert!(plan.stdlib.is_none());
    assert!(plan.packages[0].prelude.is_none());
}

#[test]
fn implicit_prelude_false_keeps_the_dependency_and_drops_the_names() {
    let plan = single_plan(
        &[
            (
                "seal.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nimplicit-prelude = false\n",
            ),
            ("src/main.sl", "func main() -> i32 { 0 }\n"),
        ],
        "demo",
    );
    assert_eq!(plan.packages[0].stdlib, PlanStdlibMode::Std);
    assert!(plan.packages[0].prelude.is_none());
    assert!(plan.stdlib.is_some());
}

#[test]
fn a_package_named_core_is_e8136() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"core\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.sl", "func answer() -> i32 { 0 }\n"),
    ]);
    let error = Project::load(&fixture.root).expect_err("reserved name");
    assert_eq!(error.code(), "E8136");
}

#[test]
fn a_reserved_dependency_alias_is_e8136() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[project]\nname = \"ws\"\nmembers = [\"crates/*\"]\n",
        ),
        (
            "crates/app/seal.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\ncore = { path = \"../dep\" }\n",
        ),
        ("crates/app/src/main.sl", "func main() -> i32 { 0 }\n"),
        (
            "crates/dep/seal.toml",
            "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n",
        ),
        (
            "crates/dep/src/lib.sl",
            "public func answer() -> i32 { 0 }\n",
        ),
    ]);
    let error = Project::load(&fixture.root).expect_err("reserved alias");
    assert_eq!(error.code(), "E8136");
}

#[test]
fn a_single_package_discovers_its_default_binary() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        ),
        ("src/main.sl", "func main() -> i32 { 0 }\n"),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    assert_eq!(project.name, "demo");
    let package = project.package(0);
    assert_eq!(package.targets.len(), 1);
    assert_eq!(package.targets[0].kind, TargetKind::Bin);
    assert_eq!(package.targets[0].entry.as_deref(), Some("root::main"));
    let plan = project
        .compile_plan(0, &package.targets[0].name, &plan_options())
        .expect("plan");
    assert_eq!(plan.entry.as_deref(), Some("root::main"));
    assert_eq!(plan.primary, 0);
}

#[test]
fn an_explicit_test_table_recovers_the_conventional_library() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [targets.integration]\nkind = \"test\"\nsources = [\"tests/integration.sl\"]\n",
        ),
        ("src/lib.sl", "public func answer() -> i32 { 42 }\n"),
        (
            "tests/integration.sl",
            "test func works() { assert(true); }\n",
        ),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let package = project.package(0);
    assert!(package.library().is_some());
    assert!(
        package
            .targets
            .iter()
            .any(|target| target.kind == TargetKind::Lib)
    );
    assert!(
        package
            .targets
            .iter()
            .any(|target| target.kind == TargetKind::Test)
    );
}

#[test]
fn target_extra_sources_add_to_an_explicit_source_set() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [targets.app]\nkind = \"bin\"\nentry = \"root::main\"\n\
             sources = [\"src/main.sl\"]\n\
             extra-sources = [\"extra/helper.sl\"]\n",
        ),
        ("src/main.sl", "func main() -> i32 { 0 }\n"),
        (
            "extra/helper.sl",
            "module helper;\nfunc value() -> i32 { 1 }\n",
        ),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let target = project.package(0).target("app").expect("app");
    assert!(
        target
            .files
            .iter()
            .any(|file| file.ends_with("src/main.sl"))
    );
    assert!(
        target
            .files
            .iter()
            .any(|file| file.ends_with("extra/helper.sl"))
    );
}

#[test]
fn a_workspace_orders_path_dependencies_first() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[project]\nname = \"ws\"\nmembers = [\"crates/*\"]\n",
        ),
        (
            "crates/app/seal.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\ngreet = { path = \"../greet\" }\n",
        ),
        ("crates/app/src/main.sl", "func main() -> i32 { 0 }\n"),
        (
            "crates/greet/seal.toml",
            "[package]\nname = \"greet\"\nversion = \"0.1.0\"\n",
        ),
        (
            "crates/greet/src/lib.sl",
            "public func answer() -> i32 { 42 }\n",
        ),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    assert_eq!(project.packages.len(), 2);
    let app = project.package_by_name("app").expect("app").0;
    let plan = project
        .compile_plan(app, &project.package(app).targets[0].name, &plan_options())
        .expect("plan");
    assert_eq!(plan.packages[0].name, "greet");
    assert_eq!(plan.packages[1].name, "app");
    assert_eq!(plan.packages[1].dependencies[0].alias, "greet");
    assert_eq!(plan.packages[1].dependencies[0].package, 0);
}

#[test]
fn a_dependency_cycle_is_reported() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[project]\nname = \"ws\"\nmembers = [\"crates/*\"]\n",
        ),
        (
            "crates/a/seal.toml",
            "[package]\nname = \"a\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\nb = { path = \"../b\" }\n",
        ),
        ("crates/a/src/lib.sl", "func a() -> i32 { 0 }\n"),
        (
            "crates/b/seal.toml",
            "[package]\nname = \"b\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\na = { path = \"../a\" }\n",
        ),
        ("crates/b/src/lib.sl", "func b() -> i32 { 0 }\n"),
    ]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8006");
}

#[test]
fn duplicate_package_names_are_reported() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[project]\nname = \"ws\"\nmembers = [\"crates/*\"]\n",
        ),
        (
            "crates/a/seal.toml",
            "[package]\nname = \"same\"\nversion = \"0.1.0\"\n",
        ),
        ("crates/a/src/lib.sl", "func a() -> i32 { 0 }\n"),
        (
            "crates/b/seal.toml",
            "[package]\nname = \"same\"\nversion = \"0.2.0\"\n",
        ),
        ("crates/b/src/lib.sl", "func b() -> i32 { 0 }\n"),
    ]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8005");
}

#[test]
fn a_source_glob_without_matches_is_reported() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nsources = [\"lib/**/*.sl\"]\n",
        ),
        ("src/main.sl", "func main() -> i32 { 0 }\n"),
    ]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8004");
}

#[test]
fn an_explicit_entry_is_carried_into_the_plan() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [targets.server]\nkind = \"bin\"\nentry = \"app::main\"\n",
        ),
        ("src/main.sl", "module app;\nfunc main() -> i32 { 0 }\n"),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let plan = project
        .compile_plan(0, "server", &plan_options())
        .expect("plan");
    assert_eq!(plan.entry.as_deref(), Some("app::main"));
}

#[test]
fn two_targets_cannot_claim_the_same_explicit_source() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [targets.a]\nkind = \"bin\"\nentry = \"root::main\"\nsources = [\"src/main.sl\"]\n\n\
             [targets.b]\nkind = \"bin\"\nentry = \"root::main\"\nsources = [\"src/main.sl\"]\n",
        ),
        ("src/main.sl", "func main() -> i32 { 0 }\n"),
    ]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8003");
    assert!(error.message().contains("both claim"));
}

#[test]
fn a_library_plan_has_no_entry_and_uses_an_object_output() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.sl", "func answer() -> i32 { 42 }\n"),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let mut options = plan_options();
    options.mode = BuildMode::Build;
    let plan = project
        .compile_plan(0, &project.package(0).targets[0].name, &options)
        .expect("plan");
    assert!(plan.entry.is_none());
    assert!(
        plan.output
            .as_ref()
            .is_some_and(|path| path.extension().is_some_and(|extension| extension == "o"))
    );
}

#[test]
fn static_and_shared_libraries_use_library_output_names() {
    for (kind, name) in [
        ("staticlib", seal_plan::static_library_name("math")),
        ("cdylib", seal_plan::shared_library_name("math")),
    ] {
        let fixture = fixture(&[
            (
                "seal.toml",
                &format!(
                    "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
                     [targets.math]\nkind = \"{kind}\"\nsources = [\"src/lib.sl\"]\n"
                ),
            ),
            (
                "src/lib.sl",
                "export \"c\" func add(a: i32, b: i32) -> i32 { a + b }\n",
            ),
        ]);
        let project = Project::load(&fixture.root).expect("project");
        let target = project.package(0).target("math").expect("library target");
        let mut options = plan_options();
        options.mode = BuildMode::Build;
        let plan = project
            .compile_plan(0, &target.name, &options)
            .expect("plan");
        assert!(plan.entry.is_none());
        let output = plan.output.as_ref().expect("library output");
        assert!(output.to_string_lossy().contains(name.as_str()));
        if kind == "staticlib" {
            assert_eq!(
                output.extension(),
                Some(std::ffi::OsStr::new(
                    seal_plan::static_library_suffix().trim_start_matches('.')
                ))
            );
        } else {
            assert!(!output.extension().is_some_and(|value| value == "o"));
        }
    }
}

#[test]
fn library_targets_cannot_name_an_entry_function() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [targets.math]\nkind = \"staticlib\"\nentry = \"root::main\"\n",
        ),
        ("src/lib.sl", "func main() -> i32 { 0 }\n"),
    ]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8003");
}

#[test]
fn the_lockfile_is_deterministic_and_relative() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[project]\nname = \"ws\"\nmembers = [\"crates/*\"]\n",
        ),
        (
            "crates/app/seal.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\ngreet = { path = \"../greet\" }\n",
        ),
        ("crates/app/src/main.sl", "func main() -> i32 { 0 }\n"),
        (
            "crates/greet/seal.toml",
            "[package]\nname = \"greet\"\nversion = \"0.1.0\"\n",
        ),
        ("crates/greet/src/lib.sl", "func answer() -> i32 { 42 }\n"),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let first = project.resolve_lockfile("x86_64-unknown-linux-gnu");
    let second = project.resolve_lockfile("x86_64-unknown-linux-gnu");
    assert_eq!(first, second);
    assert!(
        first
            .packages
            .iter()
            .all(|package| package.source.starts_with("path+"))
    );
    let text = first.render().expect("render");
    assert!(!text.contains(&fixture.root.display().to_string()));
}

#[test]
fn an_empty_member_glob_is_rejected() {
    let fixture = fixture(&[("seal.toml", "[project]\nname = \"ws\"\nmembers = [\"\"]\n")]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8005");
}

#[test]
fn the_project_root_must_contain_a_manifest() {
    let fixture = fixture(&[]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8011");
}

#[test]
fn a_member_without_a_package_is_reported() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[project]\nname = \"ws\"\nmembers = [\"crates/*\"]\n",
        ),
        ("crates/empty/seal.toml", "[project]\nname = \"other\"\n"),
    ]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8005");
}

#[test]
fn generated_files_are_added_to_the_primary_plan() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [targets.gen]\nkind = \"generator\"\nentry = \"root::main\"\n\
             sources = [\"src/gen.sl\"]\ninputs = [\"data/*.txt\"]\n\
             outputs = [\"generated/table.sl\"]\n\n\
             [targets.app]\nkind = \"bin\"\nentry = \"root::main\"\n\
             sources = [\"src/main.sl\"]\ngenerated = [\"gen\"]\n",
        ),
        ("src/gen.sl", "func main() -> i32 { 0 }\n"),
        ("src/main.sl", "func main() -> i32 { value() }\n"),
        ("data/table.txt", "payload\n"),
        ("generated/table.sl", "func value() -> i32 { 0 }\n"),
    ]);
    let project = Project::load(&fixture.root).expect("project");
    let package = project.package(0);
    let generator = package.target("gen").expect("generator");
    assert_eq!(generator.generator_inputs.len(), 1);
    assert_eq!(generator.generator_outputs, vec!["generated/table.sl"]);
    let app = package.target("app").expect("app");
    assert_eq!(app.generated, vec!["gen"]);

    let generated = fixture.root.join("generated/table.sl");
    let options = PlanOptions {
        mode: BuildMode::Build,
        extra_files: vec![generated.clone()],
        ..PlanOptions::default()
    };
    let plan = project
        .compile_plan(0, "app", &options)
        .expect("the plan builds");
    assert!(
        plan.packages[0]
            .files
            .iter()
            .any(|file| file.path == generated)
    );
}

#[test]
fn output_paths_stay_under_the_project() {
    let fixture = fixture(&[
        (
            "seal.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [targets.main]\nkind = \"bin\"\nentry = \"root::main\"\noutput = \"../escape\"\n",
        ),
        ("src/main.sl", "func main() -> i32 { 0 }\n"),
    ]);
    let error = Project::load(&fixture.root).unwrap_err();
    assert_eq!(error.code(), "E8003");
}
