//! Worker client: environment-keyed state directory, on-demand spawn, and
//! authenticated requests.
//!
//! The key directory hashes the server executable identity, the working
//! directory, the protocol version, and every environment variable the compiler
//! can observe. A different binary, environment, or project therefore never
//! talks to a worker created under another configuration. Concurrent spawns are
//! serialized with an owner-only lock file.

use std::fs::{self, File};
use std::io::{self, Read};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::CapturedRun;

use super::access::{create_private_file, ensure_private_dir};
use super::protocol::{self, Request, ServerState};
use super::{PROTOCOL_VERSION, SPAWN_LOCK_FILE, STATE_FILE, WORKER_SUBCOMMAND, idle_timeout};

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const SPAWN_LOCK_STALE: Duration = Duration::from_secs(30);
const LOCK_POLL: Duration = Duration::from_millis(10);
const ENVIRONMENT_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "CC",
    "AR",
    "SOURCE_DATE_EPOCH",
    "RUST_MIN_STACK",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
];

/// Runs one compile request through the worker for `program`.
pub(crate) fn run_captured(
    state_root: &Path,
    program: &Path,
    argv: Vec<String>,
) -> io::Result<CapturedRun> {
    let state_dir = state_dir_for(state_root, program)?;
    ensure_private_dir(&state_dir)?;

    for _ in 0..2 {
        if let Some(state) = read_state(&state_dir) {
            match send_request(&state, &argv) {
                Ok(run) => return Ok(run),
                Err(SendError::Absent | SendError::Broken) => {
                    remove_state_if_token(&state_dir, &state.token);
                }
            }
        }
        spawn_worker(&state_dir, program)?;
    }

    // The loop above tries one existing state and one freshly spawned server.
    // Reaching this point means both disappeared between the write and connect.
    if let Some(state) = read_state(&state_dir)
        && let Ok(run) = send_request(&state, &argv)
    {
        return Ok(run);
    }
    Err(io::Error::other("the compiler worker did not answer"))
}

/// Computes the per-key state directory below `state_root`.
pub(crate) fn state_dir_for(state_root: &Path, program: &Path) -> io::Result<PathBuf> {
    let key = environment_key(program)?;
    Ok(state_root.join(format!("{key:032x}")))
}

fn environment_key(program: &Path) -> io::Result<u128> {
    let metadata = fs::metadata(program)?;
    let resolved = fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    let cwd = std::env::current_dir()?;
    let mut environment: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, value) in std::env::vars_os() {
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("SEAL_") && !ENVIRONMENT_NAMES.contains(&name) {
            continue;
        }
        environment.push((name.to_owned(), os_bytes(&value)));
    }
    environment.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = seal_hash::StableHasher::new();
    hasher.write_u32(PROTOCOL_VERSION);
    hasher.write_str(&resolved.display().to_string());
    hasher.write_u64(metadata.len());
    hasher.write_u128(modified);
    hasher.write_str(&cwd.display().to_string());
    hasher.write_length(environment.len());
    for (name, value) in &environment {
        hasher.write_str(name);
        hasher.write_bytes(value);
    }
    hasher.write_str(WORKER_SUBCOMMAND);
    Ok(hasher.finish().as_u128())
}

#[cfg(unix)]
fn os_bytes(value: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn os_bytes(value: &std::ffi::OsStr) -> Vec<u8> {
    value.to_string_lossy().into_owned().into_bytes()
}

enum SendError {
    /// No worker was listening on the recorded port.
    Absent,
    /// A worker accepted the connection but did not complete the exchange.
    Broken,
}

fn send_request(state: &ServerState, argv: &[String]) -> Result<CapturedRun, SendError> {
    if state.protocol != PROTOCOL_VERSION || state.port == 0 {
        return Err(SendError::Absent);
    }
    let address = SocketAddr::from(([127, 0, 0, 1], state.port));
    let mut stream =
        TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).map_err(|_| SendError::Absent)?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let request = Request {
        protocol: PROTOCOL_VERSION,
        token: state.token.clone(),
        argv: argv.to_vec(),
    };
    protocol::write_request(&mut stream, &request).map_err(|_| SendError::Broken)?;
    let _ = stream.set_write_timeout(None);
    protocol::read_response(&mut stream).map_err(|_| SendError::Broken)
}

fn spawn_worker(state_dir: &Path, program: &Path) -> io::Result<()> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    let lock_path = state_dir.join(SPAWN_LOCK_FILE);
    let lock = acquire_spawn_lock(&lock_path, deadline)?;
    let result = spawn_worker_locked(state_dir, program, deadline);
    drop(lock);
    result
}

fn spawn_worker_locked(state_dir: &Path, program: &Path, deadline: Instant) -> io::Result<()> {
    // Another client may have started the worker while this one waited for the
    // lock. A recorded state is enough: the caller connects immediately after
    // this function returns and removes a dead record on failure.
    if read_state(state_dir).is_some() {
        return Ok(());
    }
    let idle = idle_timeout().as_secs().max(1);
    let mut command = Command::new(program);
    command
        .arg(WORKER_SUBCOMMAND)
        .arg("--state-dir")
        .arg(state_dir)
        .arg("--idle-seconds")
        .arg(idle.to_string())
        .current_dir(std::env::current_dir()?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    loop {
        if read_state(state_dir).is_some() {
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            return Err(io::Error::other(format!(
                "the compiler worker exited during startup ({status})"
            )));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the compiler worker did not publish its state in time",
            ));
        }
        thread::sleep(LOCK_POLL);
    }
}

struct LockGuard {
    path: PathBuf,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn acquire_spawn_lock(path: &Path, deadline: Instant) -> io::Result<LockGuard> {
    loop {
        match create_private_file(path) {
            Ok(_file) => {
                return Ok(LockGuard {
                    path: path.to_path_buf(),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if is_stale_lock(path) {
                    let _ = fs::remove_file(path);
                    continue;
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "timed out waiting for the compiler worker spawn lock",
                    ));
                }
                thread::sleep(LOCK_POLL);
            }
            Err(error) => return Err(error),
        }
    }
}

fn is_stale_lock(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age >= SPAWN_LOCK_STALE)
}

fn read_state(state_dir: &Path) -> Option<ServerState> {
    let file = File::open(state_dir.join(STATE_FILE)).ok()?;
    let mut bytes = Vec::new();
    file.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    let state: ServerState = serde_json::from_slice(&bytes).ok()?;
    (state.protocol == PROTOCOL_VERSION && state.port != 0 && !state.token.is_empty())
        .then_some(state)
}

fn remove_state_if_token(state_dir: &Path, token: &str) {
    let path = state_dir.join(STATE_FILE);
    if read_state(state_dir).is_some_and(|state| protocol::token_matches(token, &state.token)) {
        let _ = fs::remove_file(path);
    }
}
