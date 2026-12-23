//! Running a harness process with captured output and an optional timeout.

use std::io::{ErrorKind, Read};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

/// Maximum bytes retained per stream and a little extra for boundary tests.
///
/// The reader drains and discards everything after the limit so a noisy child
/// never blocks on a full pipe and never grows the parent's memory with its
/// output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CapturePolicy {
    /// Bytes retained from standard output.
    pub(crate) stdout: usize,
    /// Bytes retained from standard error.
    pub(crate) stderr: usize,
}

impl CapturePolicy {
    /// Creates a policy with separate limits for stdout and stderr.
    pub(crate) const fn new(stdout: usize, stderr: usize) -> Self {
        Self { stdout, stderr }
    }

    /// Creates a policy with the same limit for both streams.
    pub(crate) const fn per_stream(limit: usize) -> Self {
        Self::new(limit, limit)
    }
}

/// One captured stream: retained bytes, total bytes seen, and truncation flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StreamCapture {
    /// At most `limit + 1` bytes, enough to reproduce the historical truncation
    /// prefix and UTF-8 boundary handling.
    pub(crate) bytes: Vec<u8>,
    /// Every byte read from the stream, including discarded bytes.
    pub(crate) total_bytes: u64,
    /// Whether the stream produced more bytes than the policy limit.
    pub(crate) truncated: bool,
}

impl StreamCapture {
    /// Creates an empty stream capture.
    pub(crate) fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            total_bytes: 0,
            truncated: false,
        }
    }
}

/// Everything one harness invocation produced.
#[derive(Clone, Debug)]
pub(crate) struct Captured {
    /// The termination status.
    pub status: ExitStatus,
    /// Standard output capture.
    pub stdout: StreamCapture,
    /// Standard error capture.
    pub stderr: StreamCapture,
    /// Whether the runner killed the process at the deadline.
    pub timed_out: bool,
}

/// Runs `command`, capturing both streams within `policy`.
///
/// Both readers run on their own threads so a test that writes more than a pipe
/// buffer cannot deadlock the parent while it waits for termination. Each reader
/// retains at most `limit + 1` bytes and drains the rest while counting bytes.
/// On timeout the child is killed and reaped before the readers are joined.
pub(crate) fn run(
    mut command: Command,
    timeout: Option<Duration>,
    policy: CapturePolicy,
) -> std::io::Result<Captured> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    // A test may start helper processes. Putting the harness in its own process
    // group lets the timeout kill the whole tree instead of leaving a grandchild
    // holding the output pipes open.
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_reader = stdout.map(|stream| capture(stream, policy.stdout));
    let err_reader = stderr.map(|stream| capture(stream, policy.stderr));

    let deadline = timeout.map(|limit| Instant::now() + limit);
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            timed_out = true;
            kill(&mut child);
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let stdout = out_reader
        .map(|reader| reader.join().unwrap_or_else(|_| StreamCapture::empty()))
        .unwrap_or_else(StreamCapture::empty);
    let stderr = err_reader
        .map(|reader| reader.join().unwrap_or_else(|_| StreamCapture::empty()))
        .unwrap_or_else(StreamCapture::empty);
    Ok(Captured {
        status,
        stdout,
        stderr,
        timed_out,
    })
}

/// Reads one stream into a bounded buffer and drains the remainder.
fn capture(
    mut stream: impl Read + Send + 'static,
    limit: usize,
) -> std::thread::JoinHandle<StreamCapture> {
    std::thread::spawn(move || {
        let capacity = limit.saturating_add(1);
        let mut bytes = Vec::with_capacity(capacity.min(8 * 1024));
        let mut total = 0_u64;
        let mut buffer = [0_u8; 8 * 1024];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    total = total.saturating_add(read as u64);
                    if bytes.len() < capacity {
                        let take = (capacity - bytes.len()).min(read);
                        bytes.extend_from_slice(&buffer[..take]);
                    }
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let truncated = u64::try_from(limit).is_ok_and(|limit| total > limit);
        StreamCapture {
            bytes,
            total_bytes: total,
            truncated,
        }
    })
}

/// Terminates the child and, on Unix, every process in its group.
#[cfg(unix)]
fn kill(child: &mut std::process::Child) {
    use rustix::process::{Pid, Signal, kill_process_group};

    if let Some(pid) = Pid::from_raw(child.id() as i32) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
    let _ = child.kill();
}

/// Terminates the child.
#[cfg(not(unix))]
fn kill(child: &mut std::process::Child) {
    let _ = child.kill();
}

/// Returns the terminating signal on Unix, or `None` elsewhere.
#[cfg(unix)]
pub(crate) fn signal(status: ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

/// Returns the terminating signal on Unix, or `None` elsewhere.
#[cfg(not(unix))]
pub(crate) fn signal(_status: ExitStatus) -> Option<i32> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::{CapturePolicy, Captured, run};
    use std::process::Command;
    use std::time::Duration;

    const LIMIT: usize = 64 * 1024;

    fn shell(script: &str, timeout: Option<Duration>, limit: usize) -> Captured {
        let mut command = Command::new("sh");
        command.arg("-c").arg(script);
        run(command, timeout, CapturePolicy::per_stream(limit)).expect("process run")
    }

    #[test]
    fn captures_output_below_at_and_above_the_limit() {
        for (count, truncated, kept) in [
            (LIMIT - 1, false, LIMIT - 1),
            (LIMIT, false, LIMIT),
            (LIMIT + 1, true, LIMIT + 1),
        ] {
            let script = format!("yes x | head -c {count}");
            let captured = shell(&script, Some(Duration::from_secs(5)), LIMIT);
            assert!(captured.status.success());
            assert_eq!(captured.stdout.total_bytes, count as u64);
            assert_eq!(captured.stdout.bytes.len(), kept);
            assert_eq!(captured.stdout.truncated, truncated);
        }
    }

    #[test]
    fn keeps_a_multibyte_character_at_the_boundary_whole() {
        let script = format!("yes x | head -c {}; printf 'é'", LIMIT - 1);
        let captured = shell(&script, Some(Duration::from_secs(5)), LIMIT);
        assert!(captured.status.success());
        assert_eq!(captured.stdout.total_bytes, (LIMIT + 1) as u64);
        assert!(captured.stdout.truncated);
        assert_eq!(captured.stdout.bytes.len(), LIMIT + 1);
        assert_eq!(&captured.stdout.bytes[LIMIT - 1..], "é".as_bytes());
    }

    #[test]
    fn drains_a_noisy_child_without_deadlock() {
        let script = "yes noise | head -c 1048576";
        let captured = shell(script, Some(Duration::from_secs(5)), LIMIT);
        assert!(captured.status.success());
        assert_eq!(captured.stdout.total_bytes, 1_048_576);
        assert_eq!(captured.stdout.bytes.len(), LIMIT + 1);
        assert!(captured.stdout.truncated);
    }

    #[test]
    fn a_noisy_timeout_is_killed_and_bounded() {
        let captured = shell("yes noise", Some(Duration::from_millis(100)), LIMIT);
        assert!(captured.timed_out);
        assert!(captured.stdout.bytes.len() <= LIMIT + 1);
        assert!(captured.stdout.total_bytes > 0);
    }

    #[test]
    fn captures_stdout_and_stderr_separately() {
        let script = format!(
            "yes out | head -c {}; yes err | head -c {} >&2",
            LIMIT + 1,
            LIMIT + 2
        );
        let captured = shell(&script, Some(Duration::from_secs(5)), LIMIT);
        assert!(captured.status.success());
        assert_eq!(captured.stdout.total_bytes, (LIMIT + 1) as u64);
        assert_eq!(captured.stderr.total_bytes, (LIMIT + 2) as u64);
        assert_eq!(captured.stdout.bytes.len(), LIMIT + 1);
        assert_eq!(captured.stderr.bytes.len(), LIMIT + 1);
        assert!(captured.stdout.bytes.starts_with(b"out\n"));
        assert!(captured.stderr.bytes.starts_with(b"err\n"));
    }
}
