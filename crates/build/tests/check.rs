//! Cached check action tests over real Seal projects.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use seal_build::{BuildOptions, Builder, CheckRequest};
use seal_cas::{ActionCache, ActionRecord, Digest};
use seal_project::{PlanOptions, Project};
use seal_resources::MIB;
use seal_sandbox::Sandbox;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(prefix: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("fixture root");
        for (path, contents) in files {
            let path = root.join(path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("fixture parent");
            }
            std::fs::write(path, contents).expect("fixture file");
        }
        Self { root }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    fn project(&self) -> Project {
        Project::load(&self.root).expect("the fixture project loads")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn options(jobs: usize, cache: bool, budget_mib: u64) -> BuildOptions {
    BuildOptions {
        jobs,
        memory_budget_bytes: Some(budget_mib * MIB),
        macro_memory_bytes: None,
        session_policy: Default::default(),
        persistent_worker: false,
        use_cache: cache,
        sandbox: Sandbox::detect(),
        cache_root: None,
        cache_max_bytes: None,
        link_args: Vec::new(),
        progress: None,
        remote: None,
        diagnostic_color: seal_diagnostics::ColorChoice::Never,
        macro_watchdog_secs: None,
    }
}

fn request() -> CheckRequest {
    CheckRequest {
        package: 0,
        target: "demo".to_owned(),
        options: PlanOptions {
            target: seal_target::host_triple().as_str().to_owned(),
            ..PlanOptions::default()
        },
        arguments: vec![
            "--error-format=human".to_owned(),
            "--color=never".to_owned(),
        ],
    }
}

fn warning_project() -> Fixture {
    Fixture::new(
        "seal-build-check",
        &[
            (
                "seal.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[package.features]\nextra = []\n",
            ),
            (
                "src/main.sl",
                "deprecated(since: \"0.2.0\", replacement: \"new_api\")\n\
                 func old_api() {}\n\n\
                 func main() -> i32 {\n  old_api();\n  0\n}\n",
            ),
        ],
    )
}

fn key_of(fixture: &Fixture, builder_options: BuildOptions, request: CheckRequest) -> String {
    let project = fixture.project();
    let report = Builder::new(&project, builder_options)
        .check(&[request])
        .expect("the check runs");
    report.targets[0].key.clone()
}

fn count_records(root: &Path) -> usize {
    fn walk(dir: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        entries
            .filter_map(Result::ok)
            .map(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path)
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "json")
                {
                    1
                } else {
                    0
                }
            })
            .sum()
    }
    walk(&root.join("seal/cache/actions"))
}

#[test]
fn check_replays_exact_bytes_on_a_cache_hit_without_writing_target_files() {
    let fixture = warning_project();
    let project = fixture.project();
    let builder = Builder::new(&project, options(1, true, 2048));
    let first = builder.check(&[request()]).expect("cold check");
    let target = &first.targets[0];
    assert_eq!(target.exit_code, 0);
    assert!(!target.cached);
    assert_eq!(first.hits(), 0);
    assert!(first.misses() >= 1);
    let stderr = String::from_utf8_lossy(&target.stderr);
    assert!(stderr.contains("warning[deprecated]"), "{stderr}");
    assert!(target.stdout.is_empty());
    assert!(
        !fixture.path("seal/target").exists(),
        "check must not create project target files"
    );

    let second = builder.check(&[request()]).expect("warm check");
    let cached = &second.targets[0];
    assert_eq!(cached.exit_code, target.exit_code);
    assert_eq!(cached.stdout, target.stdout);
    assert_eq!(cached.stderr, target.stderr);
    assert!(cached.cached);
    assert!(second.hits() >= 1);
    assert_eq!(second.misses(), 0);
}

#[test]
fn check_key_changes_for_every_invalidation_dimension() {
    let fixture = warning_project();
    let base = key_of(&fixture, options(1, true, 2048), request());

    let mut with_features = request();
    with_features.options.features = vec!["extra".to_owned()];
    let feature_key = key_of(&fixture, options(1, true, 2048), with_features);
    assert_ne!(base, feature_key, "features must change the key");

    let mut with_cfg = request();
    with_cfg.options.cfgs = vec!["test".to_owned()];
    let cfg_key = key_of(&fixture, options(1, true, 2048), with_cfg);
    assert_ne!(base, cfg_key, "cfg facts must change the key");

    let mut with_release = request();
    with_release.options.profile = "release".to_owned();
    with_release.options.profile_explicit = true;
    let profile_key = key_of(&fixture, options(1, true, 2048), with_release);
    assert_ne!(base, profile_key, "profile must change the key");

    let mut with_target = request();
    with_target.options.target = "aarch64-unknown-linux-gnu".to_owned();
    let target_key = key_of(&fixture, options(1, true, 2048), with_target);
    assert_ne!(base, target_key, "target must change the key");

    let mut with_toolchain = request();
    with_toolchain.options.toolchain = "9.9.9".to_owned();
    let toolchain_key = key_of(&fixture, options(1, true, 2048), with_toolchain);
    assert_ne!(base, toolchain_key, "toolchain version must change the key");

    for extra in [
        vec!["--deny-warnings".to_owned()],
        vec!["--max-errors".to_owned(), "1".to_owned()],
        vec!["--error-format=json".to_owned()],
        vec!["--color=always".to_owned()],
        vec![
            "--remap-path-prefix".to_owned(),
            "/tmp/source=<project>".to_owned(),
        ],
        vec!["--check-codegen".to_owned()],
    ] {
        let mut with_extra = request();
        with_extra.arguments.extend(extra.clone());
        let changed = key_of(&fixture, options(1, true, 2048), with_extra);
        assert_ne!(base, changed, "options {extra:?} must change the key");
    }

    let mut watchdog_options = options(1, true, 2048);
    watchdog_options.macro_watchdog_secs = Some(9);
    let watchdog_key = key_of(&fixture, watchdog_options, request());
    assert_ne!(base, watchdog_key, "watchdog must change the key");
}

#[test]
fn source_edits_change_the_key_and_rerun_the_check() {
    let fixture = warning_project();
    let project = fixture.project();
    let builder = Builder::new(&project, options(1, true, 2048));
    let first = builder.check(&[request()]).expect("first check");
    let key = first.targets[0].key.clone();

    std::fs::write(
        fixture.path("src/main.sl"),
        "deprecated(since: \"0.2.0\", replacement: \"new_api\")\n\
         func old_api() {}\n\n\
         func main() -> i32 {\n  old_api();\n  1\n}\n",
    )
    .expect("source edit");
    let second = builder.check(&[request()]).expect("second check");
    assert_ne!(key, second.targets[0].key, "source content changes the key");
    assert!(!second.targets[0].cached, "edited source reruns the check");
    assert_eq!(second.targets[0].exit_code, 0);
}

#[test]
fn corrupt_and_foreign_records_are_misses() {
    let fixture = warning_project();
    let project = fixture.project();
    let builder = Builder::new(&project, options(1, true, 2048));
    let first = builder.check(&[request()]).expect("cold check");
    let target = &first.targets[0];
    let key = Digest::parse(&target.key).expect("target key parses");
    let cache = ActionCache::open(fixture.path("seal/cache")).expect("cache opens");

    std::fs::write(cache.record_path(key), b"not a valid record").expect("corrupt record");
    let corrupt = builder.check(&[request()]).expect("check after corruption");
    assert!(!corrupt.targets[0].cached);
    assert_eq!(corrupt.targets[0].stdout, target.stdout);
    assert_eq!(corrupt.targets[0].stderr, target.stderr);

    let foreign = ActionRecord::new("frontend", Vec::new(), Vec::new());
    cache.store(key, &foreign).expect("foreign record");
    let recovered = builder
        .check(&[request()])
        .expect("check after foreign record");
    assert!(!recovered.targets[0].cached);
    assert_eq!(recovered.targets[0].stdout, target.stdout);
    assert_eq!(recovered.targets[0].stderr, target.stderr);
    assert_eq!(recovered.targets[0].exit_code, target.exit_code);
}

#[test]
fn no_cache_and_timing_flags_bypass_the_check_cache() {
    let fixture = warning_project();
    let project = fixture.project();
    let uncached = Builder::new(&project, options(1, false, 2048))
        .check(&[request()])
        .expect("no-cache check");
    assert!(!uncached.targets[0].cached);
    assert_eq!(uncached.hits(), 0);
    assert_eq!(
        count_records(&fixture.root),
        0,
        "--no-cache stores no record"
    );

    let cached = Builder::new(&project, options(1, true, 2048));
    let first = cached.check(&[request()]).expect("warm check");
    assert!(
        !first.targets[0].cached,
        "no-cache did not populate the cache"
    );
    assert!(count_records(&fixture.root) >= 1);

    let mut timing_request = request();
    timing_request.arguments.push("--time-passes".to_owned());
    let timed = cached
        .check(&[timing_request.clone()])
        .expect("timed check");
    assert!(!timed.targets[0].cached);
    assert_eq!(timed.hits(), 0);
    let timed_again = cached.check(&[timing_request]).expect("timed check again");
    assert!(
        !timed_again.targets[0].cached,
        "timing results are never cached"
    );

    let normal = cached.check(&[request()]).expect("normal warm check");
    assert!(
        normal.targets[0].cached,
        "timing runs leave the normal entry intact"
    );
}

#[test]
fn parallel_checks_match_serial_output_in_request_order() {
    let fixture = Fixture::new(
        "seal-build-check-parallel",
        &[
            (
                "seal.toml",
                "[package]\nname = \"twodemo\"\nversion = \"0.1.0\"\n\n\
                 [targets.alpha]\nkind = \"bin\"\nentry = \"root::main\"\nsources = [\"src/alpha.sl\"]\n\n\
                 [targets.beta]\nkind = \"bin\"\nentry = \"root::main\"\nsources = [\"src/beta.sl\"]\n",
            ),
            (
                "src/alpha.sl",
                "deprecated(since: \"0.2.0\")\nfunc old() {}\n\n\
                 func main() -> i32 {\n  old();\n  0\n}\n",
            ),
            (
                "src/beta.sl",
                "deprecated(since: \"0.3.0\")\nfunc old() {}\n\n\
                 func main() -> i32 {\n  old();\n  1\n}\n",
            ),
        ],
    );
    let project = fixture.project();
    let requests = vec![
        CheckRequest {
            package: 0,
            target: "alpha".to_owned(),
            options: PlanOptions {
                target: seal_target::host_triple().as_str().to_owned(),
                ..PlanOptions::default()
            },
            arguments: vec![
                "--error-format=human".to_owned(),
                "--color=never".to_owned(),
            ],
        },
        CheckRequest {
            package: 0,
            target: "beta".to_owned(),
            options: PlanOptions {
                target: seal_target::host_triple().as_str().to_owned(),
                ..PlanOptions::default()
            },
            arguments: vec![
                "--error-format=human".to_owned(),
                "--color=never".to_owned(),
            ],
        },
    ];
    let serial = Builder::new(&project, options(1, false, 4096))
        .check(&requests)
        .expect("serial check");
    let parallel = Builder::new(&project, options(4, false, 4096))
        .check(&requests)
        .expect("parallel check");
    assert_eq!(
        serial
            .targets
            .iter()
            .map(|target| (&target.package, &target.target))
            .collect::<Vec<_>>(),
        parallel
            .targets
            .iter()
            .map(|target| (&target.package, &target.target))
            .collect::<Vec<_>>()
    );
    assert_eq!(serial.targets.len(), 2);
    for (left, right) in serial.targets.iter().zip(&parallel.targets) {
        assert_eq!(left.package, right.package);
        assert_eq!(left.target, right.target);
        assert_eq!(left.exit_code, right.exit_code);
        assert_eq!(left.stdout, right.stdout);
        assert_eq!(left.stderr, right.stderr);
    }
    assert_ne!(
        serial.targets[0].stderr, serial.targets[1].stderr,
        "each target has its own diagnostics"
    );
}
