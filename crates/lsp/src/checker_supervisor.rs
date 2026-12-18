//! The checker supervisor actor.
//!
//! The supervisor owns executable resolution, child spawn, process-group or
//! tree termination, timeout handling, and the stdout/stderr collector
//! threads. None of that runs on the dispatcher: the server only publishes a
//! desired start/stop state and receives lifecycle events.

use std::io::{self, BufRead, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use seal_vfs::VfsPath;

use crate::checker;
use crate::config::{CheckConfig, CheckMode};
use crate::logging::Logger;
use crate::server::Event;
use crate::transport::{EventSender, join_bounded};

/// The largest output accepted from one checker run.
pub(crate) const MAX_CHECK_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// The largest standard-error text kept for the status line.
pub(crate) const MAX_CHECK_STDERR_BYTES: usize = 64 * 1024;
/// How long the actor waits for collectors after the child exits.
const COLLECTOR_JOIN_TIMEOUT: Duration = Duration::from_millis(250);
/// How long wait-for-exit polls before falling back to a direct kill.
const CHILD_WAIT_TIMEOUT: Duration = Duration::from_millis(500);

/// One requested checker start.
#[derive(Clone, Debug)]
pub(crate) struct CheckRequest {
    /// The server generation this run belongs to.
    pub(crate) generation: u64,
    /// The workspace root.
    pub(crate) root: VfsPath,
    /// The package index.
    pub(crate) package: usize,
    /// The configuration snapshot.
    pub(crate) config: CheckConfig,
}

struct State {
    pending: Option<CheckRequest>,
    stop_epoch: u64,
    shutdown: bool,
    active: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    idle: Condvar,
}

/// The handle to the checker supervisor actor.
pub(crate) struct CheckerSupervisor {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl CheckerSupervisor {
    /// Spawns the supervisor thread.
    pub(crate) fn new(events: EventSender, logger: Logger) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                pending: None,
                stop_epoch: 0,
                shutdown: false,
                active: false,
            }),
            wake: Condvar::new(),
            idle: Condvar::new(),
        });
        let actor_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("seal-lsp-checker-supervisor".to_owned())
            .spawn(move || actor_loop(actor_shared, events, logger))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Requests a checker start, replacing any pending request.
    pub(crate) fn start(&self, request: CheckRequest) -> bool {
        let mut state = lock(&self.shared);
        if state.shutdown {
            return false;
        }
        state.pending = Some(request);
        state.stop_epoch = state.stop_epoch.wrapping_add(1);
        drop(state);
        self.shared.wake.notify_all();
        true
    }

    /// Requests cancellation of the running and pending checker.
    pub(crate) fn stop(&self) {
        let mut state = lock(&self.shared);
        state.pending = None;
        state.stop_epoch = state.stop_epoch.wrapping_add(1);
        drop(state);
        self.shared.wake.notify_all();
    }

    /// Stops the checker and waits up to `timeout` for the actor to be idle.
    pub(crate) fn stop_and_wait(&self, timeout: Duration) -> bool {
        self.stop();
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.shared);
        while state.active || state.pending.is_some() {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .shared
                .idle
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
        }
        true
    }

    /// Stops the actor and joins its thread within `timeout`.
    pub(crate) fn shutdown(&mut self, timeout: Duration) -> bool {
        {
            let mut state = lock(&self.shared);
            state.pending = None;
            state.stop_epoch = state.stop_epoch.wrapping_add(1);
            state.shutdown = true;
            drop(state);
            self.shared.wake.notify_all();
        }
        let Some(thread) = self.thread.take() else {
            return true;
        };
        join_bounded(thread, timeout)
    }
}

impl Drop for CheckerSupervisor {
    fn drop(&mut self) {
        let _ = self.shutdown(Duration::from_millis(200));
    }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, State> {
    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn actor_loop(shared: Arc<Shared>, events: EventSender, logger: Logger) {
    loop {
        let job = {
            let mut state = lock(&shared);
            loop {
                if let Some(request) = state.pending.take() {
                    state.active = true;
                    break Some((request, state.stop_epoch));
                }
                if state.shutdown {
                    state.active = false;
                    drop(state);
                    shared.idle.notify_all();
                    return;
                }
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let Some((request, epoch)) = job else {
            return;
        };
        run_check(&request, epoch, &shared, &events, &logger);
        let mut state = lock(&shared);
        state.active = false;
        drop(state);
        shared.idle.notify_all();
    }
}

fn is_cancelled(shared: &Shared, epoch: u64) -> bool {
    let state = lock(shared);
    state.shutdown || state.stop_epoch != epoch || state.pending.is_some()
}

fn wait_for_change(shared: &Shared, epoch: u64, timeout: Duration) -> bool {
    let mut state = lock(shared);
    if state.shutdown || state.stop_epoch != epoch || state.pending.is_some() {
        return true;
    }
    let (next, _) = shared
        .wake
        .wait_timeout(state, timeout)
        .unwrap_or_else(PoisonError::into_inner);
    state = next;
    state.shutdown || state.stop_epoch != epoch || state.pending.is_some()
}

fn run_check(
    request: &CheckRequest,
    epoch: u64,
    shared: &Shared,
    events: &EventSender,
    logger: &Logger,
) {
    let CheckRequest {
        generation,
        root,
        package,
        config,
    } = request;
    if is_cancelled(shared, epoch) {
        return;
    }
    let executable = match checker::resolve_executable(
        &config.path,
        std::env::var_os("SEAL").as_deref(),
        &std::env::current_exe().unwrap_or_default(),
        &std::env::current_dir().unwrap_or_default(),
        std::env::var_os("PATH").as_deref(),
    ) {
        Some(executable) => executable,
        None => {
            let _ = events.send_internal(Event::CheckerFailed {
                generation: *generation,
                root: root.clone(),
                error: "no checker executable found; set seal.check.path or SEAL".to_owned(),
            });
            return;
        }
    };
    let mut command = Command::new(&executable);
    command
        .arg("check")
        .arg("--project")
        .arg(root.as_str())
        .arg("--message-format=json")
        .arg("--color=never")
        .arg("--quiet")
        .current_dir(root.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if config.offline {
        command.arg("--offline");
    }
    if config.mode == CheckMode::Codegen {
        command.arg("--check-codegen");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = events.send_internal(Event::CheckerFailed {
                generation: *generation,
                root: root.clone(),
                error: format!(
                    "could not start the checker `{}`: {error}",
                    executable.display()
                ),
            });
            return;
        }
    };
    logger.debug(format!(
        "started checker generation {generation} with `{}`",
        executable.display()
    ));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
        terminate_child(&mut child);
        let _ = wait_child(&mut child, CHILD_WAIT_TIMEOUT);
        let _ = events.send_internal(Event::CheckerFailed {
            generation: *generation,
            root: root.clone(),
            error: "the checker has no standard output or standard error pipe".to_owned(),
        });
        return;
    };
    let stdout_slot: Arc<Mutex<Option<StdoutCapture>>> = Arc::new(Mutex::new(None));
    let stderr_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let stdout_thread = {
        let slot = Arc::clone(&stdout_slot);
        thread::Builder::new()
            .name("seal-lsp-checker-stdout".to_owned())
            .spawn(move || {
                let capture = collect_stdout(stdout);
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(capture);
            })
    };
    let stdout_thread = match stdout_thread {
        Ok(thread) => thread,
        Err(error) => {
            terminate_child(&mut child);
            let _ = wait_child(&mut child, CHILD_WAIT_TIMEOUT);
            let _ = events.send_internal(Event::CheckerFailed {
                generation: *generation,
                root: root.clone(),
                error: format!("could not start the checker stdout collector: {error}"),
            });
            return;
        }
    };
    let stderr_thread = {
        let slot = Arc::clone(&stderr_slot);
        thread::Builder::new()
            .name("seal-lsp-checker-stderr".to_owned())
            .spawn(move || {
                let text = collect_stderr(stderr);
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
            })
    };
    let stderr_thread = match stderr_thread {
        Ok(thread) => thread,
        Err(error) => {
            terminate_child(&mut child);
            let _ = wait_child(&mut child, CHILD_WAIT_TIMEOUT);
            let _ = join_collector(stdout_thread, COLLECTOR_JOIN_TIMEOUT);
            let _ = events.send_internal(Event::CheckerFailed {
                generation: *generation,
                root: root.clone(),
                error: format!("could not start the checker stderr collector: {error}"),
            });
            return;
        }
    };
    let started = Instant::now();
    let _ = events.send_internal(Event::CheckerStarted {
        generation: *generation,
        root: root.clone(),
    });
    let deadline = started + config.timeout;
    let (status, timed_out) = loop {
        if is_cancelled(shared, epoch) {
            terminate_child(&mut child);
            let _ = wait_child(&mut child, CHILD_WAIT_TIMEOUT);
            let _ = join_collector(stdout_thread, COLLECTOR_JOIN_TIMEOUT);
            let _ = join_collector(stderr_thread, COLLECTOR_JOIN_TIMEOUT);
            return;
        }
        match child.try_wait() {
            Ok(Some(exit)) => break (Some(exit), false),
            Ok(None) => {}
            Err(error) => {
                terminate_child(&mut child);
                let _ = wait_child(&mut child, CHILD_WAIT_TIMEOUT);
                let _ = join_collector(stdout_thread, COLLECTOR_JOIN_TIMEOUT);
                let _ = join_collector(stderr_thread, COLLECTOR_JOIN_TIMEOUT);
                let _ = events.send_internal(Event::CheckerFailed {
                    generation: *generation,
                    root: root.clone(),
                    error: format!("could not wait for the checker: {error}"),
                });
                return;
            }
        }
        if Instant::now() >= deadline {
            terminate_child(&mut child);
            let status = wait_child(&mut child, CHILD_WAIT_TIMEOUT);
            break (status, true);
        }
        if wait_for_change(shared, epoch, Duration::from_millis(5)) {
            terminate_child(&mut child);
            let _ = wait_child(&mut child, CHILD_WAIT_TIMEOUT);
            let _ = join_collector(stdout_thread, COLLECTOR_JOIN_TIMEOUT);
            let _ = join_collector(stderr_thread, COLLECTOR_JOIN_TIMEOUT);
            return;
        }
    };
    let _ = join_collector(stdout_thread, COLLECTOR_JOIN_TIMEOUT);
    let _ = join_collector(stderr_thread, COLLECTOR_JOIN_TIMEOUT);
    let capture = stdout_slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_default();
    let stderr = stderr_slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_default();
    if is_cancelled(shared, epoch) {
        return;
    }
    let _ = events.send_internal(Event::CheckerFinished {
        generation: *generation,
        root: root.clone(),
        package: *package,
        status,
        lines: if timed_out { Vec::new() } else { capture.lines },
        truncated: !timed_out && capture.truncated,
        stderr,
        timed_out,
        started,
    });
}

fn join_collector(handle: JoinHandle<()>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
    handle.join().is_ok()
}

fn wait_child(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            return child.try_wait().ok().flatten();
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Terminates the child and its descendants.
///
/// On Unix the child starts its own process group and receives `SIGKILL` for
/// the whole group through `rustix`; a direct kill is the fallback. On Windows
/// `taskkill /PID <pid> /T /F` terminates the tree; a direct kill is the
/// fallback. Both paths finish by ensuring the direct child is dead.
pub(crate) fn terminate_child(child: &mut Child) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        if let Ok(pid) = i32::try_from(child.id()) {
            if let Some(pid) = Pid::from_raw(pid) {
                let _ = kill_process_group(pid, Signal::KILL);
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .arg("/PID")
            .arg(child.id().to_string())
            .arg("/T")
            .arg("/F")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// Directly kills only the child; used as the tested fallback contract.
#[cfg(test)]
pub(crate) fn terminate_child_direct(child: &mut Child) {
    let _ = child.kill();
}

#[derive(Default)]
struct StdoutCapture {
    lines: Vec<String>,
    truncated: bool,
}

fn collect_stdout(reader: impl Read) -> StdoutCapture {
    let mut reader = io::BufReader::new(reader);
    let mut lines = Vec::new();
    let mut pending = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    while let Ok(buffer) = reader.fill_buf() {
        if buffer.is_empty() {
            break;
        }
        let mut consumed = 0usize;
        for &byte in buffer {
            consumed += 1;
            total = total.saturating_add(1);
            if total > MAX_CHECK_OUTPUT_BYTES {
                truncated = true;
                pending.clear();
                continue;
            }
            if byte == b'\n' {
                if pending.len() > checker::MAX_LINE_BYTES || lines.len() >= checker::MAX_RECORDS {
                    truncated = true;
                } else {
                    lines.push(String::from_utf8_lossy(&pending).into_owned());
                }
                pending.clear();
            } else if pending.len() <= checker::MAX_LINE_BYTES {
                pending.push(byte);
            } else {
                truncated = true;
            }
        }
        reader.consume(consumed);
    }
    if !pending.is_empty() {
        if pending.len() > checker::MAX_LINE_BYTES || lines.len() >= checker::MAX_RECORDS {
            truncated = true;
        } else {
            lines.push(String::from_utf8_lossy(&pending).into_owned());
        }
    }
    StdoutCapture { lines, truncated }
}

fn collect_stderr(mut reader: impl Read) -> String {
    let mut text = String::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        if text.len() < MAX_CHECK_STDERR_BYTES {
            let remaining = MAX_CHECK_STDERR_BYTES - text.len();
            let take = remaining.min(read);
            text.push_str(&String::from_utf8_lossy(&buffer[..take]));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{
        MAX_CHECK_OUTPUT_BYTES, MAX_CHECK_STDERR_BYTES, collect_stderr, collect_stdout,
        terminate_child, terminate_child_direct,
    };
    use crate::config::{CheckConfig, CheckMode};
    use crate::logging::{Level, Logger};
    use crate::server::Event;
    use crate::transport::{EventMailbox, TransportLimits};

    #[test]
    fn stdout_collector_drains_and_truncates_at_the_caps() {
        let long_line = format!("{}\n", "x".repeat(super::checker::MAX_LINE_BYTES + 1));
        let capture = collect_stdout(Cursor::new(long_line.into_bytes()));
        assert!(capture.lines.is_empty());
        assert!(capture.truncated);
        let total = "a\n".repeat(MAX_CHECK_OUTPUT_BYTES / 2 + 4);
        let capture = collect_stdout(Cursor::new(total.into_bytes()));
        assert!(capture.truncated);
        assert!(capture.lines.len() <= super::checker::MAX_RECORDS);
    }

    #[test]
    fn stderr_collector_drains_beyond_the_cap_without_growing() {
        let huge = "e".repeat(MAX_CHECK_STDERR_BYTES * 3);
        let text = collect_stderr(Cursor::new(huge.into_bytes()));
        assert_eq!(text.len(), MAX_CHECK_STDERR_BYTES);
        assert!(text.bytes().all(|byte| byte == b'e'));
    }

    #[cfg(unix)]
    #[test]
    fn direct_kill_fallback_terminates_a_child_without_process_groups() {
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg("exec sleep 30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("child starts");
        terminate_child_direct(&mut child);
        let status = child.wait().expect("child exits");
        assert!(!status.success());
    }

    #[cfg(unix)]
    #[test]
    fn process_group_kill_terminates_the_child_and_descendants() {
        use std::os::unix::process::CommandExt;
        let root =
            std::env::temp_dir().join(format!("seal-lsp-checker-kill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        let pid_file = root.join("grandchild.pid");
        let script = format!(
            "trap '' TERM\nsleep 30 &\necho $! > {}\nwait\n",
            pid_file.display()
        );
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(script)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command.process_group(0);
        let mut child = command.spawn().expect("child starts");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !pid_file.is_file() {
            assert!(
                std::time::Instant::now() < deadline,
                "grandchild pid not written"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let grandchild: i32 = std::fs::read_to_string(&pid_file)
            .expect("pid file")
            .trim()
            .parse()
            .expect("pid number");
        terminate_child(&mut child);
        let _ = child.wait();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let alive = Command::new("kill")
                .arg("-0")
                .arg(grandchild.to_string())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if !alive {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "grandchild {grandchild} is still alive"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn supervisor_reports_missing_executable_and_stops_cleanly() {
        let limits = TransportLimits::default();
        let mailbox = EventMailbox::new(&limits).expect("lanes");
        let sender = mailbox.sender();
        let receiver = mailbox.receiver();
        let mut supervisor = super::CheckerSupervisor::new(sender, Logger::new(None, Level::Off))
            .expect("supervisor starts");
        supervisor.start(super::CheckRequest {
            generation: 1,
            root: seal_vfs::VfsPath::parse("/ws").expect("path"),
            package: 0,
            config: CheckConfig {
                mode: CheckMode::Analysis,
                path: "/definitely/missing/seal".to_owned(),
                timeout: Duration::from_secs(1),
                offline: true,
            },
        });
        let event = receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("event");
        match event {
            Event::CheckerFailed {
                generation, error, ..
            } => {
                assert_eq!(generation, 1);
                assert!(error.contains("could not start the checker"), "{error}");
            }
            _ => panic!("expected CheckerFailed"),
        }
        assert!(supervisor.stop_and_wait(Duration::from_secs(1)));
        assert!(supervisor.shutdown(Duration::from_secs(1)));
    }

    #[cfg(unix)]
    #[test]
    fn supervisor_timeout_kills_the_process_group() {
        let root = std::env::temp_dir().join(format!(
            "seal-lsp-supervisor-timeout-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        let pid_file = root.join("grandchild.pid");
        let script = root.join("checker.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ntrap '' TERM\nsleep 30 &\necho $! > {}\nwait\n",
                pid_file.display()
            ),
        )
        .expect("script");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }
        let limits = TransportLimits::default();
        let mailbox = EventMailbox::new(&limits).expect("lanes");
        let sender = mailbox.sender();
        let receiver = mailbox.receiver();
        let mut supervisor = super::CheckerSupervisor::new(sender, Logger::new(None, Level::Off))
            .expect("supervisor starts");
        supervisor.start(super::CheckRequest {
            generation: 2,
            root: seal_vfs::VfsPath::parse(root.to_string_lossy().as_ref()).expect("path"),
            package: 0,
            config: CheckConfig {
                mode: CheckMode::Analysis,
                path: script.to_string_lossy().into_owned(),
                timeout: Duration::from_millis(300),
                offline: true,
            },
        });
        let mut saw_started = false;
        let mut finished = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !finished {
            assert!(Instant::now() < deadline, "checker did not time out");
            let event = match receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(event) => event,
                Err(seal_lsp_rpc::queue::RecvTimeoutError::Timeout) => continue,
                Err(seal_lsp_rpc::queue::RecvTimeoutError::Closed) => {
                    panic!("event queue closed")
                }
            };
            match event {
                Event::CheckerStarted { .. } => saw_started = true,
                Event::CheckerFinished { timed_out, .. } => {
                    assert!(timed_out, "the run must report the timeout");
                    finished = true;
                }
                Event::CheckerFailed { error, .. } => panic!("unexpected failure: {error}"),
                _ => panic!("unexpected event"),
            }
        }
        assert!(saw_started);
        if pid_file.is_file() {
            let grandchild: i32 = std::fs::read_to_string(&pid_file)
                .expect("pid")
                .trim()
                .parse()
                .expect("number");
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let alive = Command::new("kill")
                    .arg("-0")
                    .arg(grandchild.to_string())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success());
                if !alive {
                    break;
                }
                assert!(Instant::now() < deadline, "grandchild survived timeout");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(supervisor.shutdown(Duration::from_secs(1)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
