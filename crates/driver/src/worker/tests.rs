//! Protocol, lifecycle, and persistent-session tests for the worker.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use seal_query::QueryKind;
use seal_session::Session;

use crate::cli::{Cli, CliCommand};
use crate::{CapturedRun, SessionPolicy};

use super::protocol::{self, FrameError, Request};
use super::{PROTOCOL_VERSION, STATE_FILE, run_captured_with_program, serve, state_dir_for};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempTree(PathBuf);

impl TempTree {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-worker-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");
        Self(root)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn check_argv(path: &Path) -> Vec<String> {
    vec![
        "sealc".to_owned(),
        "check".to_owned(),
        "--no-stdlib".to_owned(),
        "--color=never".to_owned(),
        "--error-format=human".to_owned(),
        path.display().to_string(),
    ]
}

/// Returns the persistent session a worker request for `argv` uses.
fn session_for(argv: &[String]) -> Arc<Mutex<Session>> {
    let cli = Cli::parse_from(argv.iter().cloned()).expect("valid compiler arguments");
    let CliCommand::Check(args) = cli.command else {
        panic!("the test requests a check");
    };
    let options =
        crate::options::session_options(&args.compile, None).expect("the options resolve");
    let unit = crate::pipeline::compile_unit_key(&args.compile, None);
    crate::session_cache::acquire(&options, &unit).expect("the session exists")
}

#[test]
fn protocol_round_trips_and_rejects_invalid_frames() {
    let request = Request {
        protocol: PROTOCOL_VERSION,
        token: "owner-token".to_owned(),
        argv: vec!["sealc".to_owned(), "check".to_owned()],
    };
    let mut wire = Vec::new();
    protocol::write_request(&mut wire, &request).expect("request encodes");
    let decoded = protocol::read_request(&mut Cursor::new(wire)).expect("request decodes");
    assert_eq!(decoded.protocol, request.protocol);
    assert_eq!(decoded.token, request.token);
    assert_eq!(decoded.argv, request.argv);
    assert!(protocol::token_matches("secret", "secret"));
    assert!(!protocol::token_matches("secret", "secreX"));
    assert!(!protocol::token_matches("secret", "secre"));

    let empty = Request {
        protocol: PROTOCOL_VERSION,
        token: "owner-token".to_owned(),
        argv: Vec::new(),
    };
    assert!(matches!(
        protocol::write_request(&mut Vec::new(), &empty),
        Err(FrameError::Invalid(_))
    ));

    let run = CapturedRun {
        exit_code: 1,
        stdout: b"out".to_vec(),
        stderr: b"err".to_vec(),
    };
    let mut wire = Vec::new();
    protocol::write_response(&mut wire, &run).expect("response encodes");
    let decoded =
        protocol::read_response(&mut Cursor::new(wire.clone())).expect("response decodes");
    assert_eq!(decoded.exit_code, run.exit_code);
    assert_eq!(decoded.stdout, run.stdout);
    assert_eq!(decoded.stderr, run.stderr);
    wire[0] ^= 0xff;
    assert!(matches!(
        protocol::read_response(&mut Cursor::new(wire)),
        Err(FrameError::Invalid(_))
    ));
}

#[test]
fn the_worker_reuses_a_persistent_session_across_requests() {
    let _sessions = crate::session_cache::serialize_test_sessions();
    crate::session_cache::clear();
    let tree = TempTree::new("reuse");
    let program = std::env::current_exe().expect("test executable");
    let state_dir = state_dir_for(tree.path(), &program).expect("state dir");
    let idle = Duration::from_secs(2);
    let server_dir = state_dir.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (exit_tx, exit_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let _ = ready_tx.send(());
        let result = serve(&server_dir, idle);
        let _ = exit_tx.send(result);
    });
    ready_rx.recv().expect("server thread starts");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !state_dir.join(STATE_FILE).is_file() {
        assert!(
            Instant::now() < deadline,
            "the worker publishes its state file in time"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let source = tree.path().join("main.sl");
    std::fs::write(
        &source,
        "func stable() -> i32 { 2 }\nfunc edited() -> i32 { 1 }\n",
    )
    .expect("source writes");
    let argv = check_argv(&source);
    let local = crate::run_captured_with_policy(argv.clone(), SessionPolicy::Ephemeral);
    let first = run_captured_with_program(tree.path(), &program, argv.clone())
        .expect("the worker answers the first request");
    assert_eq!(
        (first.exit_code, &first.stdout, &first.stderr),
        (local.exit_code, &local.stdout, &local.stderr),
        "a worker result matches an ephemeral in-process check"
    );
    let after_first = crate::session_cache::stats();
    assert_eq!(after_first.misses, 1, "the first request creates a session");
    assert_eq!(after_first.hits, 0);

    let session = session_for(&argv);
    {
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        session.queries().reset_stats();
    }
    let second = run_captured_with_program(tree.path(), &program, argv.clone())
        .expect("the worker answers the second request");
    assert_eq!(second.exit_code, 0);
    assert_eq!(second.stdout, first.stdout);
    assert_eq!(second.stderr, first.stderr);
    {
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stats = session.queries().stats();
        let typeck = stats
            .by_kind
            .get(&QueryKind::TypeckBody)
            .expect("the request type-checks bodies");
        assert_eq!(
            typeck.misses, 0,
            "an unchanged body type-checks zero times in a second request: {stats:?}"
        );
        assert!(
            typeck.hits >= 2,
            "both bodies reuse their checked result: {stats:?}"
        );
    }

    // Editing the last body changes the unit's content but not its plan
    // identity: the same session stays alive, the untouched body keeps its
    // checked result, and only the edited body is type-checked again.
    std::fs::write(
        &source,
        "func stable() -> i32 { 2 }\nfunc edited() -> i32 { 1 + 1 }\n",
    )
    .expect("edit writes");
    {
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        session.queries().reset_stats();
    }
    let third = run_captured_with_program(tree.path(), &program, argv.clone())
        .expect("the worker answers after an edit");
    assert_eq!(third.exit_code, 0);
    {
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stats = session.queries().stats();
        let typeck = stats
            .by_kind
            .get(&QueryKind::TypeckBody)
            .expect("the request type-checks bodies");
        assert_eq!(
            typeck.misses, 1,
            "only the edited body is type-checked again: {stats:?}"
        );
        assert!(
            typeck.hits >= 1,
            "the untouched body reuses its checked result: {stats:?}"
        );
    }
    let after_third = crate::session_cache::stats();
    assert_eq!(
        after_third.misses, 1,
        "an edit does not create another persistent session"
    );

    // A failing check replays exactly the bytes of an in-process invocation.
    std::fs::write(&source, "func main() -> i32 { true }\n").expect("failing source writes");
    let failing_local = crate::run_captured_with_policy(argv.clone(), SessionPolicy::Ephemeral);
    let failing = run_captured_with_program(tree.path(), &program, argv.clone())
        .expect("the worker answers a failing check");
    assert_ne!(failing.exit_code, 0);
    assert_eq!(
        (failing.exit_code, &failing.stdout, &failing.stderr),
        (
            failing_local.exit_code,
            &failing_local.stdout,
            &failing_local.stderr
        )
    );

    std::fs::remove_dir_all(tree.path()).expect("state root removal stops the server");
    let result = exit_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the server exits when its project directory disappears");
    result.expect("the server exits cleanly");
    server.join().expect("server thread");
}

#[test]
fn a_missing_worker_program_is_an_error_for_the_caller_to_fall_back() {
    let tree = TempTree::new("missing");
    let missing = tree.path().join("does-not-exist");
    let argv = check_argv(&tree.path().join("main.sl"));
    let error = run_captured_with_program(tree.path(), &missing, argv)
        .expect_err("a missing server program cannot serve");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}
