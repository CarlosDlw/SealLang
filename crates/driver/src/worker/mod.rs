//! A project-scoped compiler worker that keeps persistent sessions alive
//! between one-shot command invocations.
//!
//! The build layer caches completed actions on disk. When an input changes, the
//! affected action runs again; an in-process persistent session can reuse the
//! HIR, type-check, MIR, and monomorphized instances of unchanged packages and
//! bodies, but an ephemeral compiler session drops them when the command exits.
//! This module owns the process that keeps those sessions between commands.
//!
//! The client lives next to the server in [`client`]. A server is started on
//! demand under `<project>/seal/worker/<environment-key>/server.json`, listens
//! only on the loopback interface, authenticates every request with an
//! owner-only token, and serves one compiler invocation per connection with
//! [`SessionPolicy::Persistent`](crate::SessionPolicy::Persistent). It exits
//! when its state directory is removed (for example by `seal clean`) or when it
//! stays idle for the configured timeout.
//!
//! Every failure on the client side is reported as an error so the caller can
//! run the compiler in-process instead; a missing or stale worker never breaks
//! a build.

mod access;
mod client;
mod protocol;
mod server;

#[cfg(test)]
mod tests;

use std::io;
use std::path::Path;
use std::time::Duration;

use crate::CapturedRun;

/// Environment variable that enables or disables the compiler worker.
///
/// `0`, `off`, `false`, and `no` disable it; any other value keeps the default
/// enabled behavior. The variable is part of the worker environment key, so
/// changing it never talks to a worker started under another policy.
pub const WORKER_ENV: &str = "SEAL_WORKER";

/// Environment variable that overrides the idle timeout in whole seconds.
pub const IDLE_ENV: &str = "SEAL_WORKER_IDLE_SECS";

/// Protocol version exchanged between the client and the worker.
pub(crate) const PROTOCOL_VERSION: u32 = 1;

/// Hidden command the client passes to the compiler binary to start a server.
pub(crate) const WORKER_SUBCOMMAND: &str = "worker";

/// File in the key directory that announces the running server.
pub(crate) const STATE_FILE: &str = "server.json";

/// File that serializes concurrent worker spawns for one key directory.
pub(crate) const SPAWN_LOCK_FILE: &str = "spawn.lock";

/// Default idle timeout before a worker exits on its own: 15 minutes.
const DEFAULT_IDLE_SECS: u64 = 15 * 60;

/// Starts the worker server for one project key directory.
///
/// The server creates `state_dir`, binds `127.0.0.1:0`, writes an owner-only
/// state file, and serves connections until `state_dir` disappears or the
/// server has been idle for `idle`. In-flight requests finish before exit.
pub fn serve(state_dir: &Path, idle: Duration) -> io::Result<()> {
    server::serve(state_dir, idle)
}

/// Runs one compiler invocation through the project worker.
///
/// `state_root` is the project worker directory (`<project>/seal/worker`).
/// `argv` is the compiler argument vector, beginning with the program name.
/// The server is spawned on demand from the current executable. Any error means
/// the worker could not serve the request; the caller falls back to an
/// in-process invocation.
pub fn run_captured(state_root: &Path, argv: Vec<String>) -> io::Result<CapturedRun> {
    if !enabled() {
        return Err(io::Error::other(
            "the compiler worker is disabled by SEAL_WORKER",
        ));
    }
    let program = std::env::current_exe()?;
    client::run_captured(state_root, &program, argv)
}

/// Runs one compiler invocation against an explicit server program.
///
/// This is the seam used by tests that select the binary which implements the
/// hidden worker command. Production code uses [`run_captured`].
#[cfg(test)]
pub(crate) fn run_captured_with_program(
    state_root: &Path,
    program: &Path,
    argv: Vec<String>,
) -> io::Result<CapturedRun> {
    client::run_captured(state_root, program, argv)
}

/// Returns the key directory a server for `program` uses below `state_root`.
#[cfg(test)]
pub(crate) fn state_dir_for(state_root: &Path, program: &Path) -> io::Result<std::path::PathBuf> {
    client::state_dir_for(state_root, program)
}

/// Returns whether the worker is enabled by the environment.
pub(crate) fn enabled() -> bool {
    match std::env::var(WORKER_ENV) {
        Ok(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        ),
        Err(_) => true,
    }
}

/// Returns the configured idle timeout.
pub(crate) fn idle_timeout() -> Duration {
    std::env::var(IDLE_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map_or(Duration::from_secs(DEFAULT_IDLE_SECS), Duration::from_secs)
}
