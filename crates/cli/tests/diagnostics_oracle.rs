//! Compares the editor's frontend diagnostics with `seal check --message-format=json`.

mod diagnostics_support;

use std::path::Path;
use std::process::Command;

use diagnostics_support::Fixture;
use seal_ide::{CancellationToken, Severity};

#[derive(Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Normalized {
    file: String,
    start: u32,
    end: u32,
    severity: &'static str,
    code: Option<String>,
    message: String,
}

#[test]
fn the_editor_matches_seal_check_for_frontend_diagnostics() {
    let fixtures: &[(&str, &[(&str, &str)])] = &[
        ("clean", &[("src/main.sl", "func main() -> i32 { 0 }\n")]),
        ("syntax", &[("src/main.sl", "func broken(\n")]),
        (
            "duplicate",
            &[("src/main.sl", "func same() {}\nfunc same() {}\n")],
        ),
        (
            "import",
            &[("src/main.sl", "use missing::value;\nfunc main() {}\n")],
        ),
        ("name", &[("src/main.sl", "func main() { missing(); }\n")]),
        (
            "mismatch",
            &[(
                "src/main.sl",
                "func main() -> i32 {\n  let value: i32 = true;\n  value\n}\n",
            )],
        ),
        (
            "const",
            &[("src/main.sl", "const VALUE: i32 = true;\nfunc main() {}\n")],
        ),
        (
            "trait",
            &[(
                "src/main.sl",
                "trait Maker {\n  func make(self: *Self) -> i32 { true }\n}\nfunc main() {}\n",
            )],
        ),
        (
            "closure",
            &[(
                "src/main.sl",
                "func main() -> i32 {\n  let callback = |value: i32| value;\n  callback(true)\n}\n",
            )],
        ),
        (
            "localstatic",
            &[(
                "src/main.sl",
                "func main() {\n  static VALUE: i32 = true;\n}\n",
            )],
        ),
        (
            "method",
            &[(
                "src/main.sl",
                "struct Point { x: i32 }\nfunc main() {\n  let point = Point { x: 1 };\n  point.missing();\n}\n",
            )],
        ),
        (
            "pattern",
            &[(
                "src/main.sl",
                "func main() -> i32 {\n  match true { 0 => 1, _ => 0 }\n}\n",
            )],
        ),
        (
            "associatedmissing",
            &[(
                "src/main.sl",
                "trait Limit {\n  const MAX: i32;\n}\n\nstruct Counter { hits: i32 }\n\nimpl Limit for Counter {\n}\n\nfunc main() -> i32 { 0 }\n",
            )],
        ),
        (
            "associatedtype",
            &[(
                "src/main.sl",
                "trait Limit {\n  const MAX: i32;\n}\n\nstruct Counter { hits: i32 }\n\nimpl Limit for Counter {\n  const MAX: i64 = 1;\n}\n\nfunc main() -> i32 { 0 }\n",
            )],
        ),
        (
            "constgeneric",
            &[(
                "src/main.sl",
                "struct Buffer<const N: usize> { data: [u8; N] }\nfunc main() { let value: Buffer<true> = Buffer { data: [0; 1] }; }\n",
            )],
        ),
        (
            "signature",
            &[
                ("src/app.sl", "internal func value() -> bool { true }\n"),
                ("src/main.sl", "func main() -> i32 { value() }\n"),
            ],
        ),
    ];

    for (name, files) in fixtures {
        let fixture = Fixture::new(name);
        for (path, text) in *files {
            fixture.file(path, text);
        }
        let host = fixture.install();
        let mut editor = Vec::new();
        for &(path, _) in *files {
            let file = fixture.file_id(&host, path);
            for diagnostic in host
                .snapshot()
                .file_diagnostics(file, &CancellationToken::new())
                .expect("analysis succeeds")
            {
                let text_len = std::fs::read_to_string(fixture.root.join(path))
                    .expect("the source is readable")
                    .len() as u32;
                editor.push(Normalized {
                    file: (*path).to_owned(),
                    start: diagnostic.range.start.min(text_len),
                    end: diagnostic.range.end.min(text_len),
                    severity: severity_name(diagnostic.severity),
                    code: diagnostic.code,
                    message: diagnostic.message,
                });
            }
        }
        editor.sort();

        let output = Command::new(env!("CARGO_BIN_EXE_seal"))
            .current_dir(&fixture.root)
            .arg("check")
            .arg("--message-format=json")
            .arg("--quiet")
            .arg("--color=never")
            .arg("--project")
            .arg(&fixture.root)
            .arg("-p")
            .arg(&fixture.name)
            .output()
            .expect("the compiler runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut compiler = Vec::new();
        for line in stdout.lines() {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if value["schema_version"] != 1 {
                continue;
            }
            let Some(label) = value["labels"].as_array().and_then(|labels| {
                labels
                    .iter()
                    .find(|label| label["is_primary"] == true)
                    .or_else(|| labels.first())
            }) else {
                continue;
            };
            let Some(file) = label["file"].as_str() else {
                continue;
            };
            let Some(relative) = normalize_path(&fixture, file) else {
                continue;
            };
            if !files.iter().any(|(path, _)| *path == relative) {
                continue;
            }
            let text_len = std::fs::read_to_string(fixture.root.join(&relative))
                .expect("the source is readable")
                .len() as u32;
            let Some(start) = label["byte_start"].as_u64() else {
                continue;
            };
            let Some(end) = label["byte_end"].as_u64() else {
                continue;
            };
            compiler.push(Normalized {
                file: relative,
                start: u32::try_from(start).unwrap_or(u32::MAX).min(text_len),
                end: u32::try_from(end).unwrap_or(u32::MAX).min(text_len),
                severity: compiler_severity(value["level"].as_str().unwrap_or("error")),
                code: value["code"].as_str().map(str::to_owned),
                message: value["message"].as_str().unwrap_or_default().to_owned(),
            });
        }
        compiler.sort();
        compiler.dedup();
        assert_eq!(
            editor, compiler,
            "fixture `{name}` differs\nstderr:\n{stderr}\ncompiler stdout:\n{stdout}"
        );
    }
}

fn normalize_path(fixture: &Fixture, value: &str) -> Option<String> {
    let path = Path::new(value);
    if let Some(relative) = fixture.relative(path) {
        return Some(relative);
    }
    let value = value.replace('\\', "/");
    value
        .starts_with("src/")
        .then_some(value)
        .filter(|value| Path::new(value).extension().is_some_and(|ext| ext == "sl"))
}

fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Information => "information",
        Severity::Hint => "hint",
    }
}

fn compiler_severity(level: &str) -> &'static str {
    match level {
        "warning" => "warning",
        "note" => "information",
        "help" => "hint",
        _ => "error",
    }
}
