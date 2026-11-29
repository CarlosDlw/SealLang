//! Release measurements for the syntax-family budgets.
//!
//! These tests are ignored in a normal run: they measure the latency lane in
//! release and print p50/p95/p99. Run them with:
//!
//! ```console
//! cargo test -p seal-ide --release --test syntax_perf -- --ignored --nocapture
//! ```

use std::sync::Arc;
use std::time::{Duration, Instant};

use seal_ide::{AnalysisHost, CancellationToken, Edition, Package, PackageFile, Project};
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

const SAMPLES: usize = 100;
const FULL_TOKEN_BUDGET: Duration = Duration::from_millis(100);
const FOLDING_BUDGET: Duration = Duration::from_millis(20);
const SELECTION_BUDGET: Duration = Duration::from_millis(10);

fn source(lines: usize) -> String {
    let mut text = String::with_capacity(lines * 48);
    let mut written = 0;
    let mut index = 0;
    while written < lines {
        text.push_str(&format!(
            "func f{index}(value: i32) -> i32 {{\n  let next = value + 1;\n  next\n}}\n"
        ));
        written += 4;
        index += 1;
    }
    let mut trimmed = text.lines().take(lines).collect::<Vec<_>>().join("\n");
    trimmed.push('\n');
    trimmed
}

fn host(text: &str) -> (AnalysisHost, FileId) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let path = VfsPath::parse("/ws/main.sl").expect("path parses");
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text: Arc::from(text),
        version: 1,
    });
    let change = host.vfs().apply(&batch);
    let file = change.vfs.file_id(&path).expect("the path is registered");
    host.apply_vfs_change(&change);
    host.set_project(Project {
        packages: vec![Package {
            name: "perf".to_owned(),
            edition: Edition::CURRENT,
            files: vec![PackageFile {
                file,
                primary: true,
            }],
            exposed: vec![Vec::new()],
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
            stdlib: false,
        }],
        primary: 0,
    })
    .expect("the project is valid");
    (host, file)
}

fn stats(label: &str, samples: &mut [Duration], budget: Duration) {
    samples.sort_unstable();
    let p50 = samples[samples.len() / 2];
    let p95 = samples[samples.len() * 95 / 100];
    let p99 = samples[samples.len() * 99 / 100];
    eprintln!("{label}: p50 {p50:?}, p95 {p95:?}, p99 {p99:?}");
    assert!(p95 <= budget, "{label} p95 {p95:?} exceeds {budget:?}");
}

#[test]
#[ignore = "performance evidence, run in release"]
fn full_tokens_meet_the_latency_budget() {
    for lines in [5_000usize, 20_000] {
        let text = source(lines);
        let (host, file) = host(&text);
        let cancel = CancellationToken::new();
        let _ = host
            .snapshot()
            .semantic_tokens(file, &cancel)
            .expect("the warmup succeeds");
        let mut samples = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let started = Instant::now();
            let tokens = host
                .snapshot()
                .semantic_tokens(file, &cancel)
                .expect("analysis succeeds")
                .expect("the file has text");
            assert!(!tokens.is_empty());
            samples.push(started.elapsed());
        }
        stats(
            &format!("full tokens, {lines} lines"),
            &mut samples,
            FULL_TOKEN_BUDGET,
        );
    }
}

#[test]
#[ignore = "performance evidence, run in release"]
fn folding_and_selection_meet_the_latency_budget() {
    let text = source(5_000);
    let (host, file) = host(&text);
    let cancel = CancellationToken::new();
    let offset = u32::try_from(text.len() / 2).expect("the text fits u32");
    let _ = host
        .snapshot()
        .folding_ranges(file, &cancel)
        .expect("the warmup succeeds");
    let _ = host
        .snapshot()
        .selection_ranges(file, offset, &cancel)
        .expect("the warmup succeeds");

    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        let ranges = host
            .snapshot()
            .folding_ranges(file, &cancel)
            .expect("analysis succeeds")
            .expect("the file has text");
        assert!(!ranges.is_empty());
        samples.push(started.elapsed());
    }
    stats("folding, 5k lines", &mut samples, FOLDING_BUDGET);

    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        let ranges = host
            .snapshot()
            .selection_ranges(file, offset, &cancel)
            .expect("analysis succeeds")
            .expect("the file has text");
        assert!(!ranges.is_empty());
        samples.push(started.elapsed());
    }
    stats("selection, 5k lines", &mut samples, SELECTION_BUDGET);
}
