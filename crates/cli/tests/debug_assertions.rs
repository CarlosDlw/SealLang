//! `debug_assert!` follows the build's debug-assertion flag.
//!
//! The macro reads `build.debug_assertions`, so one source must stop a run in a
//! profile that enables the flag, pass in one that does not, and follow
//! `--cfg debug_assertions` when a build forces it. Each case runs the real
//! binary, so the plan, the macro, and the process status are exercised together.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn project(name: &str, source: &str) -> Project {
    let root = std::env::temp_dir().join(format!(
        "seal-debug-assertions-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("the project directory is writable");
    std::fs::write(
        root.join("seal.toml"),
        format!(
            "[project]\nname = \"{name}\"\nlanguage = \"0.1\"\n\n\
             [package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\
             stdlib = \"std\"\n"
        ),
    )
    .expect("the manifest is writable");
    std::fs::write(root.join("src/main.sl"), source).expect("the source is writable");
    Project(root)
}

impl Project {
    fn run(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_seal"))
            .arg("run")
            .arg("--project")
            .arg(&self.0)
            .args(arguments)
            .output()
            .expect("the seal binary runs")
    }
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

const SOURCE: &str = "\
func main() -> i32 {
  debug_assert!(1 > 2, \"debug assertions are on\");
  0
}
";

#[test]
fn debug_assert_follows_the_build_flag() {
    let project = project("debug-assertions", SOURCE);

    let dev = project.run(&[]);
    assert_eq!(
        dev.status.code(),
        Some(101),
        "the dev profile enables the check: {}",
        text(&dev)
    );
    assert!(
        text(&dev).contains("panic: debug assertions are on"),
        "the report names the message: {}",
        text(&dev)
    );
    assert!(
        text(&dev).contains(":2:3"),
        "the report names the caller's line: {}",
        text(&dev)
    );

    let release = project.run(&["--profile", "release"]);
    assert_eq!(
        release.status.code(),
        Some(0),
        "the release profile drops the check: {}",
        text(&release)
    );

    let forced = project.run(&["--profile", "release", "--cfg", "debug_assertions"]);
    assert_eq!(
        forced.status.code(),
        Some(101),
        "--cfg forces the check back on: {}",
        text(&forced)
    );
}
