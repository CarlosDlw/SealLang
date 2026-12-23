//! Item-position macro calls through the real driver.
//!
//! The HIR suites check the lowered shape of an expansion. This file runs the
//! same shapes through the pipeline a user sees: parse, expand, resolve,
//! type-check, and code generation all have to accept the program, or the
//! driver has to report the documented code.

mod support;

use support::{SourceFile, package_root, reject};

fn accept(name: &str, program: &str) {
    let output = SourceFile::new(name, program).check();
    assert!(
        output.status.success(),
        "the driver rejected a valid item-macro program:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn an_item_macro_program_runs() {
    // `check` runs the whole front end plus code generation, which is what a
    // program has to survive before it can be executed.
    let program = r#"macro make -> item {
  () => {
    func #answer() -> i32 { 42 }
  }
}

make!();

func main() -> i32 {
  answer()
}
"#;

    accept("item-macro-program", program);
}

#[test]
fn an_item_macro_generates_a_getter() {
    let program = r#"macro getter -> item {
  ($field:ident) => {
    impl Point {
      func `get_$field`(self: *Point) -> i32 { (*self).x }
    }
  }
}

struct Point { x: i32 }

getter!(x);

func main() -> i32 {
  let point = Point { x: 1 };
  point.get_x()
}
"#;

    accept("item-macro-getter", program);
}

#[test]
fn an_item_macro_generates_a_macro() {
    let program = r#"macro make -> item {
  ($name:ident) => {
    internal macro $name -> expr { () => 9 }
  }
}

make!(value);

func main() -> i32 {
  value!()
}
"#;

    accept("item-macro-macro", program);
}

#[test]
fn an_item_macro_generates_a_test() {
    let program = r#"macro make -> item {
  () => {
    @test func generated_check() -> i32 { 0 }
  }
}

make!();

func main() -> i32 {
  0
}
"#;

    accept("item-macro-test", program);
}

#[test]
fn an_item_macro_generates_a_cfg_item() {
    let program = r#"macro make -> item {
  () => {
    @cfg(feature("extra")) func #extra() -> i32 { 1 }
  }
}

make!();

func main() -> i32 {
  0
}
"#;

    accept("item-macro-cfg", program);
}

#[test]
fn a_generated_module_is_e2243() {
    let program = r#"macro make -> item {
  () => {
    module inner;
  }
}

make!();

func main() -> i32 {
  0
}
"#;

    reject("item-macro-module", program, "E2243", "module");
}

#[test]
fn a_generated_import_is_hygienic() {
    let program = r#"func source() -> i32 { 4 }

macro make -> item {
  () => {
    use root::source as imported;
    func #run() -> i32 { imported() }
  }
}

make!();

func main() -> i32 {
  run()
}
"#;

    accept("item-macro-import", program);

    let leaky = r#"func source() -> i32 { 4 }

macro make -> item {
  () => {
    use root::source as imported;
    func #run() -> i32 { imported() }
  }
}

make!();

func main() -> i32 {
  imported()
}
"#;

    reject("item-macro-import-leak", leaky, "E2002", "`imported`");
}

#[test]
fn two_packages_use_one_item_macro() {
    use seal_plan::{BuildMode, CompilePlan, PlanFile, PlanPackage, PlanProfile};

    let root = package_root("two-packages");
    let alpha = root.join("alpha.sl");
    let beta = root.join("beta.sl");
    std::fs::write(
        &alpha,
        "public macro emit -> item {\n  () => {\n    public func `alpha_fn`() -> i32 { 1 }\n  }\n}\n\nemit!();\n",
    )
    .expect("alpha writes");
    std::fs::write(
        &beta,
        "use alpha::emit;\n\nemit!();\n\npublic func beta_fn() -> i32 { alpha::alpha_fn() + 1 }\n",
    )
    .expect("beta writes");
    let plan = CompilePlan {
        version: seal_plan::FORMAT_VERSION,
        target: seal_target::host_triple().as_str().to_owned(),
        profile: PlanProfile::default(),
        mode: BuildMode::Check,
        packages: vec![
            PlanPackage {
                name: "alpha".to_owned(),
                version: "1.0.0".to_owned(),
                edition: "2026".to_owned(),
                instance: 0,
                root: root.clone(),
                files: vec![PlanFile {
                    path: alpha,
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
                name: "beta".to_owned(),
                version: "1.0.0".to_owned(),
                edition: "2026".to_owned(),
                instance: 0,
                root: root.clone(),
                files: vec![PlanFile {
                    path: beta,
                    primary: true,
                }],
                exposed: vec!["root".to_owned()],
                dependencies: vec![seal_plan::PlanDependency {
                    alias: "alpha".to_owned(),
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
        entry: None,
        metadata: seal_plan::PlanMetadata::default(),
        output: None,
        target_spec: None,
    };
    let path = root.join("plan.json");
    plan.write(&path).expect("the plan writes");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_sealc"))
        .args(["check", "--plan-file", &path.display().to_string()])
        .output()
        .expect("the compiler runs");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        output.status.success(),
        "one item macro serves two packages: {stderr}"
    );
}
