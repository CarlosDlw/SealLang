//! Release measurements for the whole-file inlay-hint latency budgets.
//!
//! These tests are ignored in a normal run: they measure the latency lane in
//! release and print p50/p95/p99. Run them with:
//!
//! ```console
//! cargo test -p seal-ide --release --test inlay_hints_perf -- --ignored --nocapture
//! ```

use std::sync::Arc;
use std::time::{Duration, Instant};

use seal_ide::{AnalysisHost, CancellationToken, Edition, Package, PackageFile, Project};
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

const SAMPLES: usize = 100;
const COLD_SAMPLES: usize = 100;
const WARM_BUDGET_5K: Duration = Duration::from_millis(20);
// The first measured cold p95 at 5k lines was 58 ms, with a second run at
// 60 ms. Cold includes the once-per-package lowering and type check, so the
// gate keeps a margin over the measured cost.
const COLD_BUDGET_5K: Duration = Duration::from_millis(80);
const WARM_BUDGET_20K: Duration = Duration::from_millis(40);
// The first measured cold p95 at 20k lines was 329 ms. A cold run lowers and
// type-checks the whole package once; the interactive server keeps its 100 ms
// attempt budget, answers `ContentModified` after the retry, and asks the
// client to refresh once analysis settles. The gate keeps a 20% margin over
// the measured cost instead of pretending the one-shot cold pass is cheaper.
const COLD_BUDGET_20K: Duration = Duration::from_millis(400);

struct Fixture {
    host: AnalysisHost,
    file: FileId,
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

/// Builds a file with one hint of every category in every group.
///
/// Names are unique per group so the calls resolve to a single declaration and
/// the hint list stays large enough to exercise ordering and label caps.
fn functions(lines: usize) -> String {
    let mut text = String::with_capacity(lines * 96);
    let mut written = 0;
    let mut index = 0;
    while written < lines {
        text.push_str(&format!(
            "func add{index}(left: i32, right: i32) -> i32 {{ left + right }}\n\
             func identity{index}<T>(value: T) -> T {{ value }}\n\
             func compute{index}() -> i32 {{\n\
             \x20 let base = 1;\n\
             \x20 let total = add{index}(base, 2);\n\
             \x20 let copy = identity{index}(base);\n\
             \x20 total + copy\n\
             }}\n\n"
        ));
        written += 9;
        index += 1;
    }
    text
}

fn fixture(lines: usize) -> Fixture {
    let text = functions(lines);
    let (host, file) = single_host("/ws/main.sl", &text);
    Fixture {
        host,
        file,
        rebuild: Box::new(move || single_host("/ws/main.sl", &text).0),
    }
}

fn measure(fixture: &Fixture, cold: bool) -> (Duration, Duration, Duration) {
    let cancel = CancellationToken::new();
    if !cold {
        let _ = fixture
            .host
            .snapshot()
            .inlay_hints(fixture.file, &cancel)
            .expect("the warmup succeeds")
            .expect("the file has text");
    }
    let count = if cold { COLD_SAMPLES } else { SAMPLES };
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let fresh = cold.then(|| (fixture.rebuild)());
        let host = fresh.as_ref().unwrap_or(&fixture.host);
        let started = Instant::now();
        let hints = host
            .snapshot()
            .inlay_hints(fixture.file, &cancel)
            .expect("analysis succeeds")
            .expect("the file has text");
        samples.push(started.elapsed());
        assert!(hints.complete, "the package must be complete");
        assert!(!hints.hints.is_empty(), "the fixture must produce hints");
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
fn inlay_hints_meet_the_whole_file_budgets() {
    let five = fixture(5_000);
    report(
        "inlay hints, 5k lines",
        &five,
        WARM_BUDGET_5K,
        COLD_BUDGET_5K,
    );
    let twenty = fixture(20_000);
    report(
        "inlay hints, 20k lines",
        &twenty,
        WARM_BUDGET_20K,
        COLD_BUDGET_20K,
    );
}
