//! Tests for the versioned `--plan-file` path.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use seal_plan::{BuildMode, CompilePlan, PlanFile, PlanPackage, PlanPrelude, PlanProfile};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(source: &str) -> (Fixture, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "seal-plan-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    let source_path = root.join("main.sl");
    std::fs::write(&source_path, source).expect("source");
    (Fixture { root }, source_path)
}

fn plan(
    source: &Path,
    entry: Option<&str>,
    mode: BuildMode,
    output: Option<PathBuf>,
) -> CompilePlan {
    CompilePlan {
        version: seal_plan::FORMAT_VERSION,
        target: seal_target::host_triple().as_str().to_owned(),
        profile: PlanProfile::default(),
        mode,
        packages: vec![PlanPackage {
            name: "test".to_owned(),
            version: "0.1.0".to_owned(),
            edition: "2026".to_owned(),
            instance: 0,
            root: source.parent().expect("source parent").to_path_buf(),
            files: vec![PlanFile {
                path: source.to_path_buf(),
                primary: true,
            }],
            exposed: vec!["root".to_owned()],
            dependencies: Vec::new(),
            cfg: seal_plan::CfgOptions::default(),
            prelude: None,
            stdlib: seal_plan::PlanStdlibMode::None,
            harness: None,
        }],
        primary: 0,
        stdlib: None,
        entry: entry.map(str::to_owned),
        metadata: seal_plan::PlanMetadata::default(),
        output,
        target_spec: None,
    }
}

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sealc"))
        .args(arguments)
        .output()
        .expect("sealc runs")
}

fn write_plan(root: &Path, plan: &CompilePlan) -> PathBuf {
    let path = root.join("plan.json");
    plan.write(&path).expect("plan writes");
    path
}

#[test]
fn check_reads_a_plan_file() {
    let (fixture, source) = fixture("func main() -> i32 { 3 }\n");
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let output = run(&["check", "--plan-file", &path.display().to_string()]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn an_explicit_entry_builds_and_runs() {
    let (fixture, source) = fixture("module app;\nfunc main() -> i32 { 3 }\n");
    let output_path = fixture.root.join("program");
    let plan = plan(
        &source,
        Some("app::main"),
        BuildMode::Build,
        Some(output_path.clone()),
    );
    let path = write_plan(&fixture.root, &plan);
    let output = run(&["build", "--plan-file", &path.display().to_string()]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = Command::new(&output_path).status().expect("program runs");
    assert_eq!(status.code(), Some(3));
}

#[test]
fn two_packages_with_the_same_function_name_do_not_collide() {
    let (fixture, _source) = fixture("");
    let greet = fixture.root.join("greet.sl");
    let app = fixture.root.join("app.sl");
    std::fs::write(&greet, "public func answer() -> i32 { 2 }\n").expect("greet");
    std::fs::write(
        &app,
        "use greet::answer as dependency_answer;\n\nfunc answer() -> i32 { 3 }\n\nfunc main() -> i32 {\n  answer() + dependency_answer()\n}\n",
    )
    .expect("app");
    let output_path = fixture.root.join("two-packages");
    let plan = CompilePlan {
        version: seal_plan::FORMAT_VERSION,
        target: seal_target::host_triple().as_str().to_owned(),
        profile: PlanProfile::default(),
        mode: BuildMode::Build,
        packages: vec![
            PlanPackage {
                name: "greet".to_owned(),
                version: "0.1.0".to_owned(),
                edition: "2026".to_owned(),
                instance: 0,
                root: fixture.root.clone(),
                files: vec![PlanFile {
                    path: greet,
                    primary: true,
                }],
                exposed: vec!["root".to_owned()],
                dependencies: Vec::new(),
                cfg: seal_plan::CfgOptions::default(),
                prelude: None,
                stdlib: seal_plan::PlanStdlibMode::None,
                harness: None,
            },
            PlanPackage {
                name: "app".to_owned(),
                version: "0.1.0".to_owned(),
                edition: "2026".to_owned(),
                instance: 0,
                root: fixture.root.clone(),
                files: vec![PlanFile {
                    path: app,
                    primary: true,
                }],
                exposed: vec!["root".to_owned()],
                dependencies: vec![seal_plan::PlanDependency {
                    alias: "greet".to_owned(),
                    package: 0,
                }],
                cfg: seal_plan::CfgOptions::default(),
                prelude: None,
                stdlib: seal_plan::PlanStdlibMode::None,
                harness: None,
            },
        ],
        primary: 1,
        stdlib: None,
        entry: Some("root::main".to_owned()),
        metadata: seal_plan::PlanMetadata::default(),
        output: Some(output_path.clone()),
        target_spec: None,
    };
    let path = write_plan(&fixture.root, &plan);
    let output = run(&["build", "--plan-file", &path.display().to_string()]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = Command::new(&output_path).status().expect("program runs");
    assert_eq!(status.code(), Some(5));
}

#[test]
fn a_plan_prelude_can_be_disabled_with_no_prelude() {
    let (fixture, app) = fixture("func main() -> i32 { answer() }\n");
    let core = fixture.root.join("core.sl");
    std::fs::write(&core, "public func answer() -> i32 { 3 }\n").expect("core");
    let plan = CompilePlan {
        version: seal_plan::FORMAT_VERSION,
        target: seal_target::host_triple().as_str().to_owned(),
        profile: PlanProfile::default(),
        mode: BuildMode::Check,
        packages: vec![
            PlanPackage {
                name: "core".to_owned(),
                version: "0.1.0".to_owned(),
                edition: "2026".to_owned(),
                instance: 0,
                root: fixture.root.clone(),
                files: vec![PlanFile {
                    path: core,
                    primary: true,
                }],
                exposed: vec!["root".to_owned()],
                dependencies: Vec::new(),
                cfg: seal_plan::CfgOptions::default(),
                prelude: None,
                stdlib: seal_plan::PlanStdlibMode::None,
                harness: None,
            },
            PlanPackage {
                name: "app".to_owned(),
                version: "0.1.0".to_owned(),
                edition: "2026".to_owned(),
                instance: 0,
                root: fixture.root.clone(),
                files: vec![PlanFile {
                    path: app,
                    primary: true,
                }],
                exposed: vec!["root".to_owned()],
                dependencies: vec![seal_plan::PlanDependency {
                    alias: "core".to_owned(),
                    package: 0,
                }],
                cfg: seal_plan::CfgOptions::default(),
                prelude: Some(PlanPrelude {
                    package: Some(0),
                    stdlib: None,
                    module: "root".to_owned(),
                }),
                stdlib: seal_plan::PlanStdlibMode::None,
                harness: None,
            },
        ],
        primary: 1,
        stdlib: None,
        entry: Some("root::main".to_owned()),
        metadata: seal_plan::PlanMetadata::default(),
        output: None,
        target_spec: None,
    };
    let path = write_plan(&fixture.root, &plan);
    let path = path.display().to_string();
    let enabled = run(&["check", "--plan-file", &path]);
    assert!(
        enabled.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&enabled.stderr)
    );
    let disabled = run(&["check", "--no-prelude", "--plan-file", &path]);
    assert!(!disabled.status.success());
    assert!(String::from_utf8_lossy(&disabled.stderr).contains("answer"));
}

#[test]
fn malformed_json_is_e8001_without_a_panic() {
    let (fixture, _source) = fixture("func main() -> i32 { 0 }\n");
    let path = fixture.root.join("bad.json");
    std::fs::write(&path, "{").expect("bad plan");
    let output = run(&["check", "--plan-file", &path.display().to_string()]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("E8001"), "stderr: {stderr}");
    assert!(!stderr.contains("panicked"));
}

#[test]
fn a_structurally_invalid_plan_is_e8010() {
    let (fixture, _source) = fixture("func main() -> i32 { 0 }\n");
    let path = fixture.root.join("bad.json");
    std::fs::write(
        &path,
        "{\"version\":1,\"target\":\"x86_64-unknown-linux-gnu\",\"profile\":{},\
         \"mode\":\"check\",\"packages\":[],\"primary\":0}",
    )
    .expect("bad plan");
    let output = run(&["check", "--plan-file", &path.display().to_string()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("E8010"));
}

#[test]
fn plan_mode_lists_reexports_in_the_api_snapshot() {
    let (fixture, source) = fixture("func main() -> i32 { root::api::answer() }\n");
    let api = fixture.root.join("api.sl");
    let implementation = fixture.root.join("implementation.sl");
    std::fs::write(
        &api,
        "module api;\npublic use root::implementation::answer;\npublic use root::implementation as impl_api;\n",
    )
    .expect("api");
    std::fs::write(
        &implementation,
        "module implementation;\npublic func answer() -> i32 { 7 }\n",
    )
    .expect("implementation");
    let mut plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    plan.packages[0].exposed = vec![
        "root".to_owned(),
        "api".to_owned(),
        "implementation".to_owned(),
    ];
    plan.packages[0].files = vec![
        PlanFile {
            path: source.clone(),
            primary: true,
        },
        PlanFile {
            path: api,
            primary: false,
        },
        PlanFile {
            path: implementation,
            primary: false,
        },
    ];
    let path = write_plan(&fixture.root, &plan);
    let output_path = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &output_path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output_path).expect("api file")).expect("api json");
    let modules = snapshot["modules"].as_array().expect("modules");
    assert!(
        modules
            .iter()
            .any(|module| module["path"] == "api::impl_api")
    );
    let items = snapshot["items"].as_array().expect("items");
    let alias = items
        .iter()
        .find(|item| item["module"] == "api" && item["name"] == "answer")
        .expect("the re-exported item is listed");
    assert_eq!(alias["canonical"], "implementation::answer");
}

#[test]
fn plan_mode_lists_a_builtin_protocol_implementation_in_the_api_snapshot() {
    // `EntryReturn` is compiler-provided, so the trait itself is never a package
    // item; a public implementation of it is part of the type's surface and is
    // listed with its method, which is what semver compares.
    let (fixture, source) = fixture(
        "\
public struct Outcome { value: i32 }

impl EntryReturn for Outcome {
  func into_exit_code(self: Outcome) -> i32 {
    self.value
  }
}

func main() -> Outcome {
  Outcome { value: 0 }
}
",
    );
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let output_path = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &output_path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output_path).expect("api file")).expect("api json");
    let items = snapshot["items"].as_array().expect("items");
    assert!(
        items.iter().all(|item| item["name"] != "EntryReturn"),
        "the compiler-provided trait must not become a package item"
    );
    let outcome = items
        .iter()
        .find(|item| item["name"] == "Outcome")
        .expect("the public type is listed");
    let implementation = outcome["implementations"]
        .as_array()
        .expect("implementations")
        .iter()
        .find(|implementation| implementation["trait"] == "EntryReturn")
        .expect("the protocol implementation is listed");
    assert_eq!(
        implementation["methods"],
        serde_json::json!(["into_exit_code"])
    );
}

#[test]
fn plan_mode_emits_type_aliases_in_the_api_snapshot() {
    let (fixture, source) = fixture(
        "public use root::Id as Alias;\n/// Identifier.\npublic deprecated(since: \"0.2.0\", note: \"use Id\", replacement: \"Id\") type Id = i32;\npublic type Pair<T> = (T, T);\nfunc main() -> i32 { 0 }\n",
    );
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let output_path = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &output_path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output_path).expect("api file")).expect("api json");
    let items = snapshot["items"].as_array().expect("items");
    let id = items
        .iter()
        .find(|item| item["name"] == "Id")
        .expect("the alias is listed");
    assert_eq!(id["kind"], "type-alias");
    assert_eq!(id["signature"], "= i32");
    assert_eq!(id["docs"], "Identifier.");
    assert_eq!(id["deprecated"]["since"], "0.2.0");
    assert_eq!(id["deprecated"]["note"], "use Id");
    assert_eq!(id["deprecated"]["replacement"], "Id");
    let pair = items
        .iter()
        .find(|item| item["name"] == "Pair")
        .expect("the generic alias is listed");
    assert_eq!(pair["kind"], "type-alias");
    assert_eq!(pair["signature"], "= (T, T)");
    let alias = items
        .iter()
        .find(|item| item["name"] == "Alias")
        .expect("the re-exported alias is listed");
    assert_eq!(alias["kind"], "type-alias");
    assert_eq!(alias["signature"], "= i32");
    assert_eq!(alias["canonical"], "root::Id");
    assert_eq!(id["canonical"], serde_json::Value::Null);
}

#[test]
fn plan_mode_emits_deprecation_metadata() {
    let (fixture, source) = fixture(
        "public deprecated(since: \"0.2.0\", note: \"use new\", replacement: \"new\") func old() {}\n\
         public struct S { public deprecated(since: \"0.3.0\") old_field: i32 }\n\
         public enum E { deprecated(since: \"0.4.0\") Old }\n\
         func main() {}",
    );
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let output_path = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &output_path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output_path).expect("api file")).expect("api json");
    let items = snapshot["items"].as_array().expect("items");
    let function = items
        .iter()
        .find(|item| item["name"] == "old")
        .expect("the deprecated function is listed");
    assert_eq!(function["deprecated"]["since"], "0.2.0");
    assert_eq!(function["deprecated"]["note"], "use new");
    assert_eq!(function["deprecated"]["replacement"], "new");

    let structure = items
        .iter()
        .find(|item| item["name"] == "S")
        .expect("the struct is listed");
    assert_eq!(structure["fields"][0]["deprecated"]["since"], "0.3.0");

    let enumeration = items
        .iter()
        .find(|item| item["name"] == "E")
        .expect("the enum is listed");
    assert_eq!(enumeration["variants"][0]["deprecated"]["since"], "0.4.0");
}

#[test]
fn plan_mode_emits_default_type_parameters_in_the_api_snapshot() {
    let (fixture, source) = fixture(
        "public struct Pair<T, U = i32> { public first: T, public second: U }\n\
         public enum Maybe<T, E = ()> { Some(T), None }\n\
         public trait Add<Rhs = Self> { func add(self: *Self, other: Rhs) -> Self; }\n\
         public type PairAlias<T = bool> = Pair<T>;\n\
         func main() -> i32 { 0 }\n",
    );
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let output_path = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &output_path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output_path).expect("api file")).expect("api json");
    assert_eq!(snapshot["version"], seal_api::FORMAT);
    let items = snapshot["items"].as_array().expect("items");
    let find = |name: &str| {
        items
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("the item `{name}` is listed"))
    };

    let pair = find("Pair");
    assert_eq!(pair["generics"][0]["name"], "T");
    assert_eq!(pair["generics"][0]["kind"], "type");
    assert!(pair["generics"][0].get("ty").is_none());
    assert!(pair["generics"][0].get("default").is_none());
    assert_eq!(pair["generics"][1]["name"], "U");
    assert_eq!(pair["generics"][1]["kind"], "type");
    assert_eq!(pair["generics"][1]["default"], "i32");

    let maybe = find("Maybe");
    assert_eq!(maybe["generics"][1]["name"], "E");
    assert_eq!(maybe["generics"][1]["default"], "()");

    let add = find("Add");
    assert_eq!(add["generics"].as_array().expect("generics").len(), 1);
    assert_eq!(add["generics"][0]["name"], "Rhs");
    assert_eq!(add["generics"][0]["default"], "Self");

    let alias = find("PairAlias");
    assert_eq!(alias["generics"][0]["name"], "T");
    assert_eq!(alias["generics"][0]["default"], "bool");
}

#[test]
fn plan_mode_emits_const_generic_parameters_in_the_api_snapshot() {
    let (fixture, source) = fixture(
        "public struct Buffer<const N: usize, const Flag: bool = true> { public data: [u8; N] }\n\
         public func first<const N: usize>(buffer: Buffer<N>) -> u8 { buffer.data[0] }\n\
         func main() -> i32 { 0 }\n",
    );
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let output_path = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &output_path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output_path).expect("api file")).expect("api json");
    let items = snapshot["items"].as_array().expect("items");
    let find = |name: &str| {
        items
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("the item `{name}` is listed"))
    };

    let buffer = find("Buffer");
    assert_eq!(buffer["generics"][0]["name"], "N");
    assert_eq!(buffer["generics"][0]["kind"], "const");
    assert_eq!(buffer["generics"][0]["ty"], "usize");
    assert!(buffer["generics"][0].get("default").is_none());
    assert_eq!(buffer["generics"][1]["name"], "Flag");
    assert_eq!(buffer["generics"][1]["kind"], "const");
    assert_eq!(buffer["generics"][1]["ty"], "bool");
    assert_eq!(buffer["generics"][1]["default"], "true");
    assert_eq!(buffer["fields"][0]["ty"], "[u8; N]");

    let first = find("first");
    assert_eq!(first["generics"][0]["kind"], "const");
    assert_eq!(first["generics"][0]["ty"], "usize");
    let signature = first["signature"].as_str().expect("a function signature");
    assert!(
        signature.contains("Buffer<N, true>"),
        "the signature names the const argument and applies the default: {signature}"
    );
    assert_eq!(snapshot["version"], seal_api::FORMAT);
}

#[test]
fn plan_mode_emits_associated_types_and_implementation_bindings() {
    let (fixture, source) = fixture(
        "public trait Container {\n\
           type Item;\n\
           type Target: ?Sized;\n\
           func first(self: *Self) -> Self::Item;\n\
         }\n\n\
         public struct Numbers { public value: i32 }\n\n\
         impl Container for Numbers {\n\
           type Item = i32;\n\
           type Target = i32;\n\
           func first(self: *Numbers) -> i32 { (*self).value }\n\
         }\n\n\
         func main() -> i32 { 0 }\n",
    );
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let output_path = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &output_path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output_path).expect("api file")).expect("api json");
    assert_eq!(snapshot["version"], seal_api::FORMAT);
    let items = snapshot["items"].as_array().expect("items");
    let container = items
        .iter()
        .find(|item| item["name"] == "Container")
        .expect("the trait is listed");
    assert_eq!(container["kind"], "trait");
    let associated_types = container["associated_types"]
        .as_array()
        .expect("the trait declares associated types");
    assert_eq!(associated_types.len(), 2);
    assert_eq!(associated_types[0]["name"], "Item");
    assert!(
        associated_types[0].get("bounds").is_none(),
        "an unbounded declaration omits `bounds`: {:#?}",
        associated_types[0]
    );
    assert_eq!(associated_types[1]["name"], "Target");
    assert_eq!(associated_types[1]["bounds"][0], "?Sized");

    let numbers = items
        .iter()
        .find(|item| item["name"] == "Numbers")
        .expect("the struct is listed");
    let implementation = &numbers["implementations"][0];
    assert_eq!(implementation["trait"], "Container");
    assert_eq!(implementation["methods"][0], "first");
    assert_eq!(implementation["associated_types"][0], "Item = i32");
    assert_eq!(implementation["associated_types"][1], "Target = i32");
}

#[test]
fn plan_mode_excludes_the_compiler_coerce_unsized_trait_but_keeps_public_impls() {
    let (fixture, source) = fixture(
        "public struct Ptr<T: ?Sized> { public raw: *raw mut T }\n\
         impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}\n\
         func main() -> i32 { 0 }\n",
    );
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let output_path = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &output_path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output_path).expect("api file")).expect("api json");
    let items = snapshot["items"].as_array().expect("items");
    assert!(
        !items.iter().any(|item| item["name"] == "CoerceUnsized"),
        "the compiler-owned trait is not a package item: {items:#?}"
    );
    let pointer = items
        .iter()
        .find(|item| item["name"] == "Ptr")
        .expect("the public wrapper is listed");
    assert!(
        pointer["implementations"]
            .as_array()
            .expect("implementations")
            .iter()
            .any(|implementation| implementation["trait"] == "CoerceUnsized"),
        "a public opt-in implementation is an additive API entry: {pointer:#?}"
    );
}

#[test]
fn plan_mode_emits_an_api_snapshot() {
    let (fixture, source) = fixture("func main() -> i32 { 0 }\n");
    let plan = plan(&source, Some("root::main"), BuildMode::Check, None);
    let path = write_plan(&fixture.root, &plan);
    let api = fixture.root.join("api.json");
    let output = run(&[
        "build",
        "--emit=api",
        "--plan-file",
        &path.display().to_string(),
        "-o",
        &api.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&api).expect("api file")).expect("api json");
    assert_eq!(snapshot["version"], seal_api::FORMAT);
    assert!(
        snapshot["modules"]
            .as_array()
            .is_some_and(|modules| !modules.is_empty())
    );
}
