//! Whole-cache CLI behavior: accounting, pruning, verification, budgets, and clean.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    config: PathBuf,
}

impl Fixture {
    fn new(name: &str, manifest: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-cache-hygiene-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("fixture src");
        fs::write(root.join("seal.toml"), manifest).expect("fixture manifest");
        fs::write(root.join("src/main.sl"), "func main() -> i32 {\n  0\n}\n")
            .expect("fixture source");
        let config = root.join("user-config.toml");
        Self { root, config }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn basic_fixture(name: &str, extra: &str) -> Fixture {
    let manifest =
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nstdlib = \"none\"\n{extra}");
    Fixture::new(name, &manifest)
}

impl Fixture {
    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_seal"));
        command
            .arg("--project")
            .arg(&self.root)
            .args(arguments)
            .env("SEAL_CONFIG", &self.config)
            .env_remove("SEAL_CACHE_MAX_SIZE")
            .env_remove("SEAL_CACHE_DIR")
            .env_remove("SEAL_MACRO_CACHE_DIR");
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().expect("seal runs")
    }

    fn run_with_cache_env(&self, arguments: &[&str], value: &str) -> Output {
        let mut command = self.command(arguments);
        command.env("SEAL_CACHE_MAX_SIZE", value);
        command.output().expect("seal runs")
    }

    fn cache_root(&self) -> PathBuf {
        self.root.join("seal/cache")
    }
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, bytes).expect("write");
}

fn set_age(path: &Path, age: Duration) {
    let file = fs::File::open(path).expect("open for timestamp");
    let when = SystemTime::now()
        .checked_sub(age)
        .expect("timestamp in the past");
    file.set_times(fs::FileTimes::new().set_modified(when))
        .expect("set modified time");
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

fn stats_total_bytes(output: &Output) -> u64 {
    text(output)
        .lines()
        .find(|line| line.starts_with("total:"))
        .and_then(|line| line.split_once('('))
        .and_then(|(_, rest)| rest.split_once(" bytes"))
        .and_then(|(value, _)| value.parse::<u64>().ok())
        .expect("stats print a total in bytes")
}

#[test]
fn cache_commands_account_prune_verify_explain_doctor_and_clean() {
    let fixture = basic_fixture("cachecli", "");
    let build = fixture.run(&["build"]);
    assert_success(&build);
    let root = fixture.cache_root();
    assert!(!root.join("query-payloads").exists());

    let stats = fixture.run(&["cache", "stats"]);
    assert_success(&stats);
    let stats_text = text(&stats);
    for key in [
        "objects:",
        "actions:",
        "expand:",
        "query-payloads:",
        "tmp:",
        "locks:",
        "other:",
        "total:",
    ] {
        assert!(
            stats_text.contains(key),
            "missing `{key}` in:\n{stats_text}"
        );
    }
    assert!(stats_total_bytes(&stats) > 0);

    let mut actions = Vec::new();
    walk_files(&root.join("actions"), &mut actions);
    assert!(!actions.is_empty());
    let relative = actions[0]
        .strip_prefix(root.join("actions"))
        .expect("action path");
    let shard = relative
        .components()
        .next()
        .expect("shard")
        .as_os_str()
        .to_string_lossy();
    let file = relative
        .components()
        .nth(1)
        .expect("record file")
        .as_os_str()
        .to_string_lossy();
    let key = format!(
        "{shard}{}",
        file.strip_suffix(".json").expect("json suffix")
    );
    let explain = fixture.run(&["cache", "explain", &key]);
    assert_success(&explain);
    let explain_text = text(&explain);
    assert!(explain_text.contains("kind:"), "{explain_text}");
    assert!(explain_text.contains("outputs:"), "{explain_text}");

    let doctor = fixture.run(&["doctor", "--json"]);
    assert_success(&doctor);
    let report: serde_json::Value = serde_json::from_slice(&doctor.stdout).expect("doctor JSON");
    let detail = report["cache"]["detail"].as_str().expect("cache detail");
    assert!(detail.contains("seal/cache"), "{detail}");
    assert!(detail.contains("budget"), "{detail}");

    let old_expand = root.join("expand/old-expand");
    write_file(&old_expand, &[b'e'; 2048]);
    set_age(&old_expand, Duration::from_secs(30 * 24 * 60 * 60));
    let old_query = root.join("query-payloads/old-query");
    write_file(&old_query, b"legacy bytes");
    set_age(&old_query, Duration::from_secs(30 * 24 * 60 * 60));
    let prune = fixture.run(&[
        "cache",
        "prune",
        "--max-size",
        "100000000",
        "--older-than",
        "60",
    ]);
    assert_success(&prune);
    assert!(!old_expand.exists(), "old expansion entries are pruned");
    assert!(!old_query.exists(), "old legacy payloads are pruned");
    assert!(
        text(&prune).contains("removed"),
        "prune reports what it removed: {}",
        text(&prune)
    );

    let before_clean_stats = fixture.run(&["cache", "stats"]);
    assert_success(&before_clean_stats);
    let mut objects = Vec::new();
    walk_files(&root.join("objects"), &mut objects);
    assert!(!objects.is_empty());
    let mut corrupted = false;
    for path in &objects {
        let mut bytes = fs::read(path).expect("read object");
        if let Some(last) = bytes.last_mut() {
            *last ^= 0xff;
            fs::write(path, bytes).expect("corrupt object");
            corrupted = true;
        }
    }
    assert!(corrupted);
    let bad_expand = root.join("expand/corrupt-expand");
    write_file(&bad_expand, b"bad expansion");
    let legacy_query = root.join("query-payloads/legacy-query");
    write_file(&legacy_query, b"legacy query payload");
    let verify = fixture.run(&["cache", "verify"]);
    assert!(!verify.status.success(), "corrupt cache verification fails");
    let verify_text = text(&verify);
    assert!(verify_text.contains("corrupt"), "{verify_text}");
    assert!(verify_text.contains("E8040"), "{verify_text}");
    assert!(
        !bad_expand.exists(),
        "corrupt expansion entries are discarded"
    );
    assert!(
        !legacy_query.exists(),
        "corrupt legacy query payloads are discarded"
    );

    let rebuild = fixture.run(&["build"]);
    assert_success(&rebuild);
    let clean_verify = fixture.run(&["cache", "verify"]);
    assert_success(&clean_verify);

    let clean = fixture.run(&["clean"]);
    assert_success(&clean);
    assert!(!root.exists(), "seal clean removes seal/cache");
    assert!(
        !fixture.root.join("seal/target").exists(),
        "seal clean removes seal/target"
    );
    assert!(text(&clean).contains("removed"), "{}", text(&clean));
}

#[test]
fn cache_budget_follows_manifest_environment_and_user_config() {
    let fixture = basic_fixture("budgetcli", "\n[cache]\nmax-size = 150\n");
    let root = fixture.cache_root();
    write_file(&root.join("expand/a"), &[b'a'; 100]);
    write_file(&root.join("expand/b"), &[b'b'; 100]);
    let config = fixture.run(&["config", "--key", "cache.max-size"]);
    assert_success(&config);
    assert_eq!(String::from_utf8_lossy(&config.stdout).trim(), "150");

    let prune = fixture.run(&["cache", "prune"]);
    assert_success(&prune);
    let stats = fixture.run(&["cache", "stats"]);
    assert_success(&stats);
    assert!(
        stats_total_bytes(&stats) <= 150,
        "the manifest budget is enforced: {}",
        text(&stats)
    );

    write_file(&root.join("expand/c"), &[b'c'; 100]);
    write_file(&root.join("expand/d"), &[b'd'; 100]);
    let env_config = fixture.run_with_cache_env(&["config", "--key", "cache.max-size"], "60");
    assert_success(&env_config);
    assert_eq!(String::from_utf8_lossy(&env_config.stdout).trim(), "60");
    let env_prune = fixture.run_with_cache_env(&["cache", "prune"], "60");
    assert_success(&env_prune);
    let stats = fixture.run(&["cache", "stats"]);
    assert_success(&stats);
    assert!(
        stats_total_bytes(&stats) <= 60,
        "the environment budget wins over the manifest: {}",
        text(&stats)
    );

    let invalid = fixture.run_with_cache_env(&["cache", "prune"], "0");
    assert!(!invalid.status.success());
    assert!(
        text(&invalid).contains("E8110"),
        "invalid budgets are rejected: {}",
        text(&invalid)
    );

    let user_fixture = basic_fixture("userbudget", "");
    fs::write(&user_fixture.config, "cache-max-size = 75\n").expect("user config");
    let user_cache = user_fixture.cache_root();
    write_file(&user_cache.join("expand/u1"), &[b'u'; 60]);
    write_file(&user_cache.join("expand/u2"), &[b'u'; 60]);
    let user_config = user_fixture.run(&["config", "--key", "cache.max-size"]);
    assert_success(&user_config);
    assert_eq!(String::from_utf8_lossy(&user_config.stdout).trim(), "75");
    let user_prune = user_fixture.run(&["cache", "prune"]);
    assert_success(&user_prune);
    let stats = user_fixture.run(&["cache", "stats"]);
    assert_success(&stats);
    assert!(
        stats_total_bytes(&stats) <= 75,
        "the user configuration budget is enforced: {}",
        text(&stats)
    );

    let invalid_manifest = basic_fixture("badbudget", "\n[cache]\nmax-size = 0\n");
    let invalid = invalid_manifest.run(&["cache", "stats"]);
    assert!(!invalid.status.success());
    let invalid_text = text(&invalid);
    assert!(
        invalid_text.contains("E8005") && invalid_text.contains("cache budget"),
        "zero manifest budgets are rejected: {invalid_text}"
    );
    let default_fixture = basic_fixture("defaultbudget", "");
    let default_config = default_fixture.run(&["config", "--key", "cache.max-size"]);
    assert_success(&default_config);
    assert_eq!(
        String::from_utf8_lossy(&default_config.stdout).trim(),
        (4_u64 * 1024 * 1024 * 1024).to_string()
    );
}

#[test]
fn build_test_and_check_reuse_the_new_cache_and_ignore_legacy_payloads() {
    let fixture = basic_fixture("format4", "");
    fs::remove_file(fixture.root.join("src/main.sl")).expect("remove binary source");
    write_file(&fixture.root.join("src/lib.sl"), b"test func ok() {}\n");
    let legacy = fixture.cache_root().join("query-payloads/legacy");
    write_file(&legacy, b"SEALQC01 legacy bytes");

    let build = fixture.run(&["build"]);
    assert_success(&build);
    let first_test = fixture.run(&["test"]);
    assert_success(&first_test);
    assert!(text(&first_test).contains("PASS"), "{}", text(&first_test));
    let second_test = fixture.run(&["test"]);
    assert_success(&second_test);
    let second_text = text(&second_test);
    assert!(second_text.contains("Cached"), "{second_text}");
    assert!(second_text.contains("PASS"), "{second_text}");
    let check = fixture.run(&["check"]);
    assert_success(&check);
    assert!(
        legacy.is_file(),
        "the build path does not touch legacy payloads"
    );
    let stats = fixture.run(&["cache", "stats"]);
    assert_success(&stats);
    let stats_text = text(&stats);
    assert!(stats_text.contains("actions:"), "{stats_text}");
    assert!(
        stats_total_bytes(&stats) > 0,
        "the new action cache stores artifacts: {stats_text}"
    );
}
