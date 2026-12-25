//! Whole-cache accounting, verification, pruning, and budget tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use seal_build::cache::{self, CacheStats, PruneOptions};
use seal_build::{BuildOptions, Builder, CheckRequest, JobRequest};
use seal_cas::{ActionCache, ActionOutput, ActionRecord, Cas};
use seal_project::{PlanOptions, Project};
use seal_query::{DiskCache, QueryKey, QueryKind};
use seal_sandbox::Sandbox;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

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
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("fixture root");
        for (path, contents) in files {
            let path = root.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("fixture parent");
            }
            fs::write(path, contents).expect("fixture file");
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
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn basic_fixture(prefix: &str, name: &str) -> Fixture {
    Fixture::new(
        prefix,
        &[
            (
                "seal.toml",
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nstdlib = \"none\"\n"),
            ),
            ("src/main.sl", "func main() -> i32 {\n  0\n}\n"),
        ],
    )
}

fn options(cache_max_bytes: Option<u64>) -> BuildOptions {
    BuildOptions {
        jobs: 1,
        memory_budget_bytes: None,
        macro_memory_bytes: None,
        session_policy: Default::default(),
        persistent_worker: false,
        use_cache: true,
        sandbox: Sandbox::detect(),
        cache_root: None,
        cache_max_bytes,
        link_args: Vec::new(),
        progress: None,
        remote: None,
        diagnostic_color: seal_diagnostics::ColorChoice::Never,
        macro_watchdog_secs: None,
    }
}

fn job(target: &str) -> JobRequest {
    JobRequest {
        package: 0,
        target: target.to_owned(),
        options: PlanOptions {
            target: seal_target::host_triple().as_str().to_owned(),
            ..PlanOptions::default()
        },
    }
}

fn set_age(path: &Path, age: Duration) {
    let file = fs::File::open(path).expect("open for timestamp");
    let when = SystemTime::now()
        .checked_sub(age)
        .expect("timestamp in the past");
    file.set_times(fs::FileTimes::new().set_modified(when))
        .expect("set modified time");
}

fn cache_total(root: &Path) -> CacheStats {
    cache::stats(root).expect("cache stats")
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent directory");
    }
    fs::write(path, bytes).expect("cache fixture file");
}

fn walk_files(directory: &Path, files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, files);
        } else if path.is_file() {
            files.push(path);
        }
    }
}

#[test]
fn stats_cover_every_namespace_and_prune_respects_age_and_live_owners() {
    let fixture = Fixture::new("seal-cache-namespaces", &[]);
    let root = fixture.root.clone();
    let cas = Cas::new(&root).expect("CAS opens");

    let old_object = cas.put_bytes(&[b'o'; 4096]).expect("old object");
    let new_object = cas.put_bytes(b"new object bytes").expect("new object");
    let actions = ActionCache::new(cas.clone());
    let old_output = ActionOutput::data("object", old_object);
    let old_key = ActionCache::key("frontend", &[], &BTreeMap::new(), &["old".to_owned()]);
    actions
        .store(
            old_key,
            &ActionRecord::new("frontend", Vec::new(), vec![old_output])
                .with_command(vec!["old".to_owned()]),
        )
        .expect("store old action");
    let new_key = ActionCache::key("frontend", &[], &BTreeMap::new(), &["new".to_owned()]);
    actions
        .store(
            new_key,
            &ActionRecord::new(
                "frontend",
                Vec::new(),
                vec![ActionOutput::data("object", new_object)],
            )
            .with_command(vec!["new".to_owned()]),
        )
        .expect("store new action");

    let expand_old = root.join("expand/old-entry");
    let expand_new = root.join("expand/new-entry");
    write_file(&expand_old, &[b'e'; 2048]);
    write_file(&expand_new, b"new expansion");

    let query = DiskCache::new(root.join("query-payloads"));
    let query_old_key = QueryKey::new(QueryKind::Ast, "old");
    let query_new_key = QueryKey::new(QueryKind::Ast, "new");
    query
        .store(&query_old_key, b"old query")
        .expect("old query");
    query
        .store(&query_new_key, b"new query")
        .expect("new query");
    let query_old = query.path_for(&query_old_key);
    let query_new = query.path_for(&query_new_key);

    let dead_tmp = root.join("tmp/frontend-0-1/dead.bin");
    let live_tmp = root.join(format!("tmp/frontend-{}-1/live.bin", std::process::id()));
    write_file(&dead_tmp, &[b't'; 512]);
    write_file(&live_tmp, b"live work file");
    let dead_lock = root.join("locks/lease-0-1-0.lock");
    write_file(&dead_lock, b"0\n");
    let dead_staging = root.join("actions/.record.0.0.tmp");
    let live_staging = root.join(format!("actions/.record.{}.0.tmp", std::process::id()));
    write_file(&dead_staging, b"dead staging");
    write_file(&live_staging, b"live staging");
    set_age(&dead_staging, DAY * 2);
    set_age(&live_staging, DAY * 2);
    let loose_old = root.join("stray-old.bin");
    write_file(&loose_old, &[b's'; 256]);

    set_age(&cas.object_path(old_object), DAY * 2);
    set_age(&actions.record_path(old_key), DAY * 2);
    set_age(&expand_old, DAY * 2);
    set_age(&query_old, DAY * 2);
    set_age(&loose_old, DAY * 2);
    set_age(&dead_tmp, DAY * 2);
    set_age(&root.join("tmp/frontend-0-1"), DAY * 2);
    set_age(&live_tmp, DAY * 2);
    set_age(
        &root.join(format!("tmp/frontend-{}-1", std::process::id())),
        DAY * 2,
    );
    set_age(&dead_lock, DAY * 2);

    let before = cache_total(&root);
    assert!(before.objects.entries >= 2);
    assert!(before.actions.entries >= 2);
    assert_eq!(before.expand.entries, 2);
    assert_eq!(before.query_payloads.entries, 2);
    assert!(before.tmp.entries >= 2);
    assert!(before.locks.entries >= 1);
    assert_eq!(before.other.entries, 1);
    let summed = before
        .objects
        .bytes
        .saturating_add(before.actions.bytes)
        .saturating_add(before.expand.bytes)
        .saturating_add(before.query_payloads.bytes)
        .saturating_add(before.tmp.bytes)
        .saturating_add(before.locks.bytes)
        .saturating_add(before.other.bytes);
    assert_eq!(before.total.bytes, summed);
    assert_eq!(
        before.total.entries,
        before.objects.entries
            + before.actions.entries
            + before.expand.entries
            + before.query_payloads.entries
            + before.tmp.entries
            + before.locks.entries
            + before.other.entries
    );

    let report = cache::prune(
        &root,
        &PruneOptions {
            max_size: None,
            older_than: Some(DAY.as_secs()),
        },
    )
    .expect("prune");
    assert!(!report.skipped_active);
    assert!(report.objects_removed >= 1);
    assert!(report.actions_removed >= 1);
    assert_eq!(report.expand_removed, 1);
    assert_eq!(report.query_payloads_removed, 1);
    assert_eq!(report.other_removed, 1);
    assert_eq!(report.tmp_removed, 1);
    assert!(report.staging_removed >= 1);
    assert!(report.locks_removed >= 1);
    assert!(report.bytes_reclaimed > 0);

    assert!(!cas.object_path(old_object).exists());
    assert!(cas.object_path(new_object).exists());
    assert!(!actions.record_path(old_key).exists());
    assert!(actions.record_path(new_key).exists());
    assert!(!expand_old.exists());
    assert!(expand_new.exists());
    assert!(!query_old.exists());
    assert!(query_new.exists());
    assert!(!dead_tmp.exists());
    assert!(
        live_tmp.exists(),
        "a temporary entry owned by the current live process is preserved"
    );
    assert!(!dead_lock.exists());
    assert!(!dead_staging.exists());
    assert!(live_staging.exists(), "live staging files are preserved");
    assert!(!loose_old.exists());

    let after = cache_total(&root);
    assert!(after.total.bytes > 0);
    assert!(after.total.bytes < before.total.bytes);
}

#[test]
fn prune_skips_content_while_a_lease_is_active() {
    let fixture = Fixture::new("seal-cache-lease", &[]);
    let root = fixture.root.clone();
    let cas = Cas::new(&root).expect("CAS opens");
    let object = cas.put_bytes(b"leased object").expect("object");
    let expand = root.join("expand/leased");
    write_file(&expand, b"leased expansion");
    let lease = cas.lease().expect("lease");

    let report = cache::prune(
        &root,
        &PruneOptions {
            max_size: Some(0),
            older_than: None,
        },
    )
    .expect("prune with lease");
    assert!(report.skipped_active);
    assert!(cas.object_path(object).is_file());
    assert!(expand.is_file());

    drop(lease);
    let report = cache::prune(
        &root,
        &PruneOptions {
            max_size: Some(0),
            older_than: None,
        },
    )
    .expect("prune after lease");
    assert!(!report.skipped_active);
    assert!(!cas.object_path(object).exists());
    assert!(!expand.exists());
    assert_eq!(cache_total(&root).total.bytes, 0);
}

#[test]
fn prune_is_idempotent_and_enforces_the_total_budget() {
    let fixture = Fixture::new("seal-cache-budget", &[]);
    let root = fixture.root.clone();
    write_file(&root.join("expand/a"), &[b'a'; 4000]);
    write_file(&root.join("expand/b"), &[b'b'; 4000]);
    write_file(&root.join("query-payloads/c"), &[b'c'; 4000]);
    let options = PruneOptions {
        max_size: Some(4500),
        older_than: None,
    };
    let first = cache::prune(&root, &options).expect("first prune");
    assert!(!first.skipped_active);
    assert!(first.removed() > 0);
    assert!(first.bytes_reclaimed > 0);
    let remaining = cache_total(&root).total.bytes;
    assert!(
        remaining <= 4500,
        "the total across namespaces stays within budget: {remaining}"
    );
    let second = cache::prune(&root, &options).expect("second prune");
    assert_eq!(second.removed(), 0);
    assert_eq!(second.bytes_reclaimed, 0);
    assert_eq!(cache_total(&root).total.bytes, remaining);
}

#[test]
fn verify_reports_corrupt_objects_and_actions_and_discards_bad_payloads() {
    let fixture = basic_fixture("seal-cache-verify", "verifydemo");
    let project = fixture.project();
    let builder = Builder::new(&project, options(None));
    let first = builder
        .build(&[job("verifydemo")])
        .expect("first build succeeds");
    assert!(first.outputs[0].path.is_file());
    let root = fixture.path("seal/cache");

    let mut objects = Vec::new();
    walk_files(&root.join("objects"), &mut objects);
    assert!(!objects.is_empty());
    let mut corrupted_objects = 0;
    for path in &objects {
        let mut bytes = fs::read(path).expect("read object");
        let Some(last) = bytes.last_mut() else {
            continue;
        };
        *last ^= 0xff;
        fs::write(path, bytes).expect("write corrupt object");
        corrupted_objects += 1;
    }
    assert!(corrupted_objects > 0);
    let mut actions = Vec::new();
    walk_files(&root.join("actions"), &mut actions);
    assert!(!actions.is_empty());
    fs::write(&actions[0], b"{broken").expect("write corrupt action");
    let expand_corrupt = root.join("expand/corrupt-entry");
    write_file(&expand_corrupt, b"not an expansion frame");
    let query = DiskCache::new(root.join("query-payloads"));
    let old_key = QueryKey::new(QueryKind::Ast, "old");
    query
        .store(&old_key, b"old payload")
        .expect("store old query");
    let old_query = query.path_for(&old_key);
    let mut bytes = fs::read(&old_query).expect("read old query");
    bytes[8..12].copy_from_slice(&0_u32.to_le_bytes());
    fs::write(&old_query, bytes).expect("write old query");
    let current_key = QueryKey::new(QueryKind::Ast, "current");
    query
        .store(&current_key, b"current payload")
        .expect("store current query");
    let corrupt_query = query.path_for(&QueryKey::new(QueryKind::Ast, "corrupt"));
    query
        .store(&QueryKey::new(QueryKind::Ast, "corrupt"), b"bad")
        .expect("store corrupt query");
    fs::write(&corrupt_query, b"garbage").expect("write corrupt query");

    let report = cache::verify(&root).expect("verify");
    assert_eq!(report.objects.corrupt.len(), corrupted_objects);
    assert!(
        report.actions.corrupt.contains(&actions[0]),
        "corrupt action records are reported"
    );
    assert!(!report.query_payloads.corrupt.is_empty());
    assert!(!report.query_payloads.obsolete.is_empty());
    assert_eq!(report.expansion_corrupt, vec![expand_corrupt.clone()]);
    assert!(
        !expand_corrupt.exists(),
        "corrupt expansion entries are discarded"
    );
    assert!(!old_query.exists(), "obsolete query payloads are discarded");
    assert!(
        !corrupt_query.exists(),
        "corrupt query payloads are discarded"
    );
    assert!(query.path_for(&current_key).is_file());

    let second = builder
        .build(&[job("verifydemo")])
        .expect("rebuild after corruption succeeds");
    assert!(
        second.misses() >= 1,
        "corrupt records must miss and rebuild"
    );
    assert!(fixture.path("seal/target").exists());
    let verified = cache::verify(&root).expect("verify after rebuild");
    assert!(verified.objects.corrupt.is_empty());
    assert!(verified.actions.corrupt.is_empty());
    assert!(verified.expansion_corrupt.is_empty());
}

#[test]
fn build_enforces_the_total_budget_and_cleans_stale_temp_entries() {
    let fixture = basic_fixture("seal-cache-auto-prune", "budgetdemo");
    let root = fixture.path("seal/cache");
    write_file(&root.join("expand/old-a"), &[b'a'; 120_000]);
    write_file(&root.join("expand/old-b"), &[b'b'; 120_000]);
    set_age(&root.join("expand/old-a"), DAY * 2);
    set_age(&root.join("expand/old-b"), DAY * 2);
    let dead_dir = root.join("tmp/frontend-0-7");
    write_file(&dead_dir.join("dead.bin"), &[b'd'; 1024]);
    set_age(&dead_dir.join("dead.bin"), DAY * 2);
    set_age(&dead_dir, DAY * 2);
    let live_dir = root.join(format!("tmp/frontend-{}-7", std::process::id()));
    let live_file = live_dir.join("live.bin");
    write_file(&live_file, b"live temporary file");
    set_age(&live_file, DAY * 2);
    set_age(&live_dir, DAY * 2);

    let budget = 64 * 1024;
    let project = fixture.project();
    let builder = Builder::new(&project, options(Some(budget)));
    let first = builder
        .build(&[job("budgetdemo")])
        .expect("build with budget succeeds");
    assert!(first.outputs[0].path.is_file(), "the artifact is produced");
    assert!(
        !dead_dir.exists(),
        "stale temporary work from a dead process is removed at startup"
    );
    assert!(
        live_file.is_file(),
        "a temporary entry owned by a live process is preserved"
    );
    let after = cache_total(&root);
    assert!(
        after.total.bytes <= budget,
        "automatic pruning keeps the whole cache under its budget: {} > {budget}",
        after.total.bytes
    );
    let verified = cache::verify(&root).expect("verify after automatic prune");
    assert!(verified.objects.corrupt.is_empty());
    assert!(verified.actions.corrupt.is_empty());
    assert!(verified.expansion_corrupt.is_empty());

    builder
        .build(&[job("budgetdemo")])
        .expect("a build after pruning still succeeds");
}

#[test]
fn legacy_query_payloads_are_ignored_and_removed_by_verification() {
    let fixture = basic_fixture("seal-cache-legacy", "legacydemo");
    let root = fixture.path("seal/cache");
    let query = DiskCache::new(root.join("query-payloads"));
    let key = QueryKey::new(QueryKind::CodegenCgu, "legacy");
    query.store(&key, b"legacy payload").expect("store legacy");
    let legacy = query.path_for(&key);
    let mut bytes = fs::read(&legacy).expect("read legacy");
    bytes[8..12].copy_from_slice(&0_u32.to_le_bytes());
    fs::write(&legacy, bytes).expect("make legacy record");

    let project = fixture.project();
    let builder = Builder::new(&project, options(None));
    let first = builder
        .build(&[job("legacydemo")])
        .expect("build ignores legacy payloads");
    assert!(first.outputs[0].path.is_file());
    assert!(
        legacy.is_file(),
        "the build does not read or rewrite query payloads"
    );

    let report = cache::verify(&root).expect("verify");
    assert_eq!(report.query_payloads.obsolete, vec![legacy.clone()]);
    assert!(!legacy.exists());
    let second = builder
        .build(&[job("legacydemo")])
        .expect("build after legacy cleanup succeeds");
    assert_eq!(second.misses(), 0, "valid action records are reused");
}

#[test]
fn concurrent_prune_and_build_leave_valid_artifacts_and_cache() {
    let fixture = basic_fixture("seal-cache-race", "racedemo");
    let root = fixture.path("seal/cache");
    write_file(&root.join("expand/background"), &[b'x'; 64_000]);
    let build_root = fixture.root.clone();
    let done = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&done);
    let handle = thread::spawn(move || {
        let project = Project::load(&build_root).expect("project loads in build thread");
        let result = Builder::new(&project, options(None))
            .build(&[job("racedemo")])
            .expect("concurrent build succeeds");
        flag.store(true, Ordering::Release);
        result
    });
    while !done.load(Ordering::Acquire) {
        let _ = cache::prune(
            &root,
            &PruneOptions {
                max_size: Some(1),
                older_than: None,
            },
        );
        thread::sleep(Duration::from_millis(1));
    }
    let report = handle.join().expect("build thread joins");
    assert!(report.outputs[0].path.is_file());
    let verified = cache::verify(&root).expect("verify after race");
    assert!(verified.objects.corrupt.is_empty());
    assert!(verified.actions.corrupt.is_empty());
    assert!(verified.query_payloads.corrupt.is_empty());
}

#[test]
fn successful_check_auto_prunes_and_failed_check_leaves_the_cache_alone() {
    let fixture = basic_fixture("seal-cache-check-budget", "checkbudget");
    let root = fixture.path("seal/cache");
    let old = root.join("expand/old-check-entry");
    write_file(&old, &[b'q'; 200_000]);
    set_age(&old, DAY * 2);
    let budget = 64 * 1024;
    let project = fixture.project();
    let report = Builder::new(&project, options(Some(budget)))
        .check(&[CheckRequest {
            package: 0,
            target: "checkbudget".to_owned(),
            options: PlanOptions {
                target: seal_target::host_triple().as_str().to_owned(),
                ..PlanOptions::default()
            },
            arguments: vec![
                "--error-format=human".to_owned(),
                "--color=never".to_owned(),
            ],
        }])
        .expect("check succeeds");
    assert_eq!(report.targets[0].exit_code, 0);
    assert!(
        cache_total(&root).total.bytes <= budget,
        "a successful check enforces the budget"
    );
    let verified = cache::verify(&root).expect("verify after check prune");
    assert!(verified.objects.corrupt.is_empty());
    assert!(verified.actions.corrupt.is_empty());

    let failing = Fixture::new(
        "seal-cache-check-fail",
        &[
            (
                "seal.toml",
                "[package]\nname = \"checkfail\"\nversion = \"0.1.0\"\nstdlib = \"none\"\n",
            ),
            ("src/main.sl", "func main() -> i32 {\n  true\n}\n"),
        ],
    );
    let fail_root = failing.path("seal/cache");
    let old_fail = fail_root.join("expand/old-check-entry");
    write_file(&old_fail, &[b'f'; 200_000]);
    set_age(&old_fail, DAY * 2);
    let fail_project = failing.project();
    let report = Builder::new(&fail_project, options(Some(budget)))
        .check(&[CheckRequest {
            package: 0,
            target: "checkfail".to_owned(),
            options: PlanOptions {
                target: seal_target::host_triple().as_str().to_owned(),
                ..PlanOptions::default()
            },
            arguments: vec![
                "--error-format=human".to_owned(),
                "--color=never".to_owned(),
            ],
        }])
        .expect("failed check report returns");
    assert_ne!(report.targets[0].exit_code, 0);
    assert!(
        old_fail.is_file(),
        "a failing check does not trigger automatic pruning"
    );
    assert!(cache_total(&fail_root).total.bytes > budget);
}
