//! Release measurements for the completion latency budgets.
//!
//! These tests are ignored in a normal run: they measure the IDE entry point in
//! release and print p50/p95/p99. Run them with:
//!
//! ```console
//! cargo test -p seal-ide --release --test completion_perf -- --ignored --nocapture
//! ```

use std::sync::Arc;
use std::time::{Duration, Instant};

use seal_ide::{AnalysisHost, CancellationToken, Edition, Package, PackageFile, Project};
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

const SAMPLES: usize = 100;
const COLD_SAMPLES: usize = 100;
/// The warm budget of the 5,000-line fixture.
const SMALL_WARM: Duration = Duration::from_millis(20);
/// The cold budget of the 5,000-line fixture.
const SMALL_COLD: Duration = Duration::from_millis(150);
/// The warm budget of the 20,000-line fixture.
const LARGE_WARM: Duration = Duration::from_millis(50);
/// The cold budget of the 20,000-line fixture.
const LARGE_COLD: Duration = Duration::from_millis(400);

struct Fixture {
    host: AnalysisHost,
    file: FileId,
    offset: u32,
    rebuild: Box<dyn Fn() -> AnalysisHost>,
}

fn open(host: &mut AnalysisHost, path: &str, text: &str) -> FileId {
    let path = VfsPath::parse(path).expect("path parses");
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text: Arc::from(text),
        version: 1,
    });
    let change = host.vfs().apply(&batch);
    let file = change.vfs.file_id(&path).expect("the path is registered");
    host.apply_vfs_change(&change);
    file
}

fn package(name: &str, files: Vec<FileId>) -> Package {
    Package {
        name: name.to_owned(),
        edition: Edition::CURRENT,
        files: files
            .into_iter()
            .enumerate()
            .map(|(index, file)| PackageFile {
                file,
                primary: index == 0,
            })
            .collect(),
        exposed: vec![Vec::new()],
        dependencies: Vec::new(),
        cfg: Default::default(),
        prelude: None,
        stdlib: false,
    }
}

fn single_host(path: &str, text: &str) -> (AnalysisHost, FileId) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, path, text);
    host.set_project(Project {
        packages: vec![package("perf", vec![file])],
        primary: 0,
    })
    .expect("the project is valid");
    (host, file)
}

fn single_file(path: &str, text: &str, offset: usize) -> Fixture {
    let (host, file) = single_host(path, text);
    let offset = u32::try_from(offset).expect("the source is small");
    let path = path.to_owned();
    let text = text.to_owned();
    Fixture {
        host,
        file,
        offset,
        rebuild: Box::new(move || single_host(&path, &text).0),
    }
}

/// Generates `lines` lines of module functions and a `main` with a caret line.
fn functions(lines: usize) -> (String, usize) {
    let mut text = String::with_capacity(lines * 56);
    let mut written = 0;
    let mut index = 0;
    while written < lines {
        text.push_str(&format!(
            "func f{index}(value: i32) -> i32 {{\n  let next = value + 1;\n  next\n}}\n\n"
        ));
        written += 5;
        index += 1;
    }
    text.push_str("func main() {\n  let local = 1;\n  \n}\n");
    let offset = text.len() - 3;
    (text, offset)
}

fn functions_fixture(lines: usize) -> Fixture {
    let (text, offset) = functions(lines);
    single_file("/ws/main.sl", &text, offset)
}

fn many_members() -> Fixture {
    let mut text = String::from("module members;\npublic struct Wide {\n");
    for index in 0..300 {
        text.push_str(&format!("    public field{index}: i32,\n"));
    }
    text.push_str("}\nfunc main(wide: Wide) {\n    wide.\n}\n");
    let offset = text.find("wide.\n").expect("the receiver") + "wide.".len();
    single_file("/ws/members.sl", &text, offset)
}

fn many_items() -> Fixture {
    let mut text = String::from("module items;\n");
    for index in 0..2_000 {
        text.push_str(&format!("public func item{index}() -> i32 {{ {index} }}\n"));
    }
    text.push_str("func main() {\n  \n}\n");
    let offset = text.len() - 3;
    single_file("/ws/items.sl", &text, offset)
}

fn measure(fixture: &Fixture, cold: bool) -> (Duration, Duration, Duration) {
    let cancel = CancellationToken::new();
    if !cold {
        let _ = fixture
            .host
            .snapshot()
            .completion(
                fixture.file,
                fixture.offset,
                seal_ide::CompletionOptions::default(),
                &cancel,
            )
            .expect("the warmup succeeds");
    }
    let count = if cold { COLD_SAMPLES } else { SAMPLES };
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let fresh = cold.then(|| (fixture.rebuild)());
        let host = fresh.as_ref().unwrap_or(&fixture.host);
        let started = Instant::now();
        let result = host
            .snapshot()
            .completion(
                fixture.file,
                fixture.offset,
                seal_ide::CompletionOptions::default(),
                &cancel,
            )
            .expect("analysis succeeds")
            .expect("the subject has text");
        assert!(!result.items.is_empty(), "the subject offers items");
        samples.push(started.elapsed());
        drop(fresh);
    }
    samples.sort_unstable();
    (
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100],
        samples[samples.len() * 99 / 100],
    )
}

fn report(
    label: &str,
    fixture: &Fixture,
    warm_budget: Duration,
    cold_budget: Duration,
) -> (Duration, Duration) {
    let warm = measure(fixture, false);
    let cold = measure(fixture, true);
    eprintln!(
        "{label}: warm p50 {:?}, p95 {:?}, p99 {:?}; cold p50 {:?}, p95 {:?}, p99 {:?}",
        warm.0, warm.1, warm.2, cold.0, cold.1, cold.2
    );
    assert!(
        warm.1 <= warm_budget,
        "{label} warm p95 {:?} exceeds {warm_budget:?}",
        warm.1
    );
    assert!(
        cold.1 <= cold_budget,
        "{label} cold p95 {:?} exceeds {cold_budget:?}",
        cold.1
    );
    (warm.1, cold.1)
}

#[test]
#[ignore = "performance evidence, run in release"]
fn completion_meets_the_warm_and_cold_budgets() {
    for (lines, warm, cold) in [
        (5_000usize, SMALL_WARM, SMALL_COLD),
        (20_000, LARGE_WARM, LARGE_COLD),
    ] {
        report(
            &format!("completion, {lines} lines"),
            &functions_fixture(lines),
            warm,
            cold,
        );
    }
}

#[test]
#[ignore = "performance evidence, run in release"]
fn completion_handles_wide_types_and_large_modules() {
    report(
        "completion, 300-member type",
        &many_members(),
        SMALL_WARM,
        SMALL_COLD,
    );
    report(
        "completion, 2000-item module",
        &many_items(),
        SMALL_WARM,
        SMALL_COLD,
    );
}
