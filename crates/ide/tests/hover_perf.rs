//! Release measurements for the hover latency budgets.
//!
//! These tests are ignored in a normal run: they measure the latency lane in
//! release and print p50/p95/p99. Run them with:
//!
//! ```console
//! cargo test -p seal-ide --release --test hover_perf -- --ignored --nocapture
//! ```

use std::sync::Arc;
use std::time::{Duration, Instant};

use seal_ide::{AnalysisHost, CancellationToken, Edition, Package, PackageFile, Project};
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

const SAMPLES: usize = 100;
const COLD_SAMPLES: usize = 100;
const WARM_BUDGET: Duration = Duration::from_millis(30);
const COLD_BUDGET: Duration = Duration::from_millis(100);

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

fn single_file(path: &str, text: &str, needle: &str) -> Fixture {
    let (host, file) = single_host(path, text);
    let offset = u32::try_from(
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle} exists")),
    )
    .expect("the source is small");
    let path = path.to_owned();
    let text = text.to_owned();
    Fixture {
        host,
        file,
        offset,
        rebuild: Box::new(move || single_host(&path, &text).0),
    }
}

fn cross_host() -> (AnalysisHost, FileId) {
    const DEP: &str = "module dep;\npublic struct Point {\n    public x: i32,\n}\n";
    const MAIN: &str = "module app;\nuse dep::Point;\nfunc main() -> i32 { 1 }\n";
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let dependency = open(&mut host, "/ws/dep.sl", DEP);
    let main = open(&mut host, "/ws/main.sl", MAIN);
    let mut dep = package("dep", vec![dependency]);
    dep.exposed = vec![vec!["dep".to_owned()]];
    let mut app = package("app", vec![main]);
    app.dependencies = vec![seal_ide::Dependency {
        alias: "dep".to_owned(),
        package: 0,
    }];
    host.set_project(Project {
        packages: vec![dep, app],
        primary: 1,
    })
    .expect("the project is valid");
    (host, main)
}

fn cross_package() -> Fixture {
    const MAIN: &str = "module app;\nuse dep::Point;\nfunc main() -> i32 { 1 }\n";
    let (host, file) = cross_host();
    let offset =
        u32::try_from(MAIN.find("Point").expect("the import target")).expect("small source");
    Fixture {
        host,
        file,
        offset,
        rebuild: Box::new(|| cross_host().0),
    }
}

fn functions(lines: usize) -> String {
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
    let mut trimmed = text.lines().take(lines).collect::<Vec<_>>().join("\n");
    trimmed.push('\n');
    trimmed
}

fn large_docs() -> Fixture {
    let mut text = String::from("module docs;\n");
    for index in 0..2_000 {
        text.push_str(&format!(
            "/// Documentation line {index} with `code` and [a link](https://example.com).\n"
        ));
    }
    text.push_str("public func documented() -> i32 { 1 }\n");
    single_file("/ws/docs.sl", &text, "documented")
}

fn many_members() -> Fixture {
    let mut text = String::from("module members;\npublic struct Wide<T> {\n");
    for index in 0..300 {
        text.push_str(&format!("    public field{index}: T,\n"));
    }
    text.push_str("}\nfunc main() -> i32 { 1 }\n");
    single_file("/ws/members.sl", &text, "Wide")
}

fn measure(fixture: &Fixture, cold: bool) -> (Duration, Duration, Duration) {
    let cancel = CancellationToken::new();
    if !cold {
        let _ = fixture
            .host
            .snapshot()
            .hover(fixture.file, fixture.offset, &cancel)
            .expect("the warmup succeeds");
    }
    let count = if cold { COLD_SAMPLES } else { SAMPLES };
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let fresh = cold.then(|| (fixture.rebuild)());
        let host = fresh.as_ref().unwrap_or(&fixture.host);
        let started = Instant::now();
        let hover = host
            .snapshot()
            .hover(fixture.file, fixture.offset, &cancel)
            .expect("analysis succeeds")
            .expect("the subject has hover");
        assert_eq!(hover.range.start, fixture.offset);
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

fn report(label: &str, fixture: &Fixture, cold_budget: Duration) {
    let warm = measure(fixture, false);
    let cold = measure(fixture, true);
    eprintln!(
        "{label}: warm p50 {:?}, p95 {:?}, p99 {:?}; cold p50 {:?}, p95 {:?}, p99 {:?}",
        warm.0, warm.1, warm.2, cold.0, cold.1, cold.2
    );
    assert!(
        warm.1 <= WARM_BUDGET,
        "{label} warm p95 {:?} exceeds {WARM_BUDGET:?}",
        warm.1
    );
    assert!(
        cold.1 <= cold_budget,
        "{label} cold p95 {:?} exceeds {cold_budget:?}",
        cold.1
    );
}

#[test]
#[ignore = "performance evidence, run in release"]
fn hover_meets_the_warm_and_cold_budgets() {
    for lines in [5_000usize, 20_000] {
        let text = functions(lines);
        report(
            &format!("hover, {lines} lines"),
            &single_file("/ws/main.sl", &text, "f1("),
            COLD_BUDGET,
        );
    }
}

#[test]
#[ignore = "performance evidence, run in release"]
fn hover_handles_cross_package_docs_members_and_generics() {
    report("hover, cross package", &cross_package(), COLD_BUDGET);
    report("hover, large docs", &large_docs(), COLD_BUDGET);
    report(
        "hover, generic with 300 members",
        &many_members(),
        COLD_BUDGET,
    );
}
