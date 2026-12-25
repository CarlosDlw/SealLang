//! Worker server: accepts authenticated compile requests on loopback.
//!
//! The server is single-process and spawns one handler thread per connection so
//! independent frontend and check actions keep running in parallel. Handler
//! threads call the driver with persistent sessions; the session cache bounds
//! what survives between requests.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::SessionPolicy;

use super::access::{create_private_file, ensure_private_dir};
use super::protocol::{self, FrameError, Request, ServerState};
use super::{PROTOCOL_VERSION, STATE_FILE};

const ACCEPT_POLL: Duration = Duration::from_millis(10);
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(30);
const RESPONSE_WRITE_TIMEOUT: Duration = Duration::from_secs(300);
const DEFAULT_HANDLER_STACK: usize = 8 * 1024 * 1024;
const MIN_HANDLER_STACK: usize = 1024 * 1024;
const MAX_HANDLER_STACK: usize = 64 * 1024 * 1024;

/// Starts the worker server in the current thread until it exits.
pub(crate) fn serve(state_dir: &Path, idle: Duration) -> io::Result<()> {
    ensure_private_dir(state_dir)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let token = random_token()?;
    let state = ServerState {
        protocol: PROTOCOL_VERSION,
        pid: std::process::id(),
        port,
        token: token.clone(),
    };
    write_state(state_dir, &state)?;

    let active = Arc::new(AtomicUsize::new(0));
    let mut handlers: Vec<thread::JoinHandle<()>> = Vec::new();
    let mut last_activity = Instant::now();
    let result = loop {
        if !state_dir.exists() {
            break Ok(());
        }
        if active.load(Ordering::Relaxed) == 0 && last_activity.elapsed() >= idle {
            break Ok(());
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                last_activity = Instant::now();
                active.fetch_add(1, Ordering::Relaxed);
                let guard = ActiveGuard(Arc::clone(&active));
                let token = token.clone();
                let stack_size = handler_stack_size();
                // On a failed spawn the closure, and with it the active guard,
                // is dropped without decrementing twice.
                if let Ok(handle) = thread::Builder::new()
                    .name("seal-worker-compile".to_owned())
                    .stack_size(stack_size)
                    .spawn(move || {
                        let _guard = guard;
                        let _ = handle(stream, &token);
                    })
                {
                    handlers.push(handle);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => break Err(error),
        }
        handlers.retain(|handle| !handle.is_finished());
    };

    // Let in-flight requests answer before the process exits. When the state
    // directory was removed on purpose, handlers still finish their current
    // compilation and the client receives the result that was already running.
    let wait_started = Instant::now();
    while active.load(Ordering::Relaxed) > 0 && wait_started.elapsed() < Duration::from_secs(600) {
        thread::sleep(ACCEPT_POLL);
    }
    cleanup_state(state_dir, &token);
    result
}

fn handle(mut stream: TcpStream, token: &str) -> Result<(), FrameError> {
    let _ = stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT));
    let request = protocol::read_request(&mut stream)?;
    if !protocol::token_matches(token, &request.token) {
        return Err(FrameError::Invalid("the request token is wrong".to_owned()));
    }
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(Some(RESPONSE_WRITE_TIMEOUT));
    let run = run_request(request);
    protocol::write_response(&mut stream, &run)
}

fn run_request(request: Request) -> crate::CapturedRun {
    crate::run_captured_with_policy(request.argv, SessionPolicy::Persistent)
}

struct ActiveGuard(Arc<AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn handler_stack_size() -> usize {
    std::env::var("RUST_MIN_STACK")
        .ok()
        .and_then(|value| parse_stack_size(value.trim()))
        .unwrap_or(DEFAULT_HANDLER_STACK)
        .clamp(MIN_HANDLER_STACK, MAX_HANDLER_STACK)
}

fn parse_stack_size(value: &str) -> Option<usize> {
    if let Some(hex) = value.strip_prefix("0x") {
        usize::from_str_radix(hex, 16).ok()
    } else {
        value.parse::<usize>().ok()
    }
}

fn write_state(state_dir: &Path, state: &ServerState) -> io::Result<()> {
    let bytes = serde_json::to_vec(state)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let temp = state_dir.join(format!(
        ".{STATE_FILE}.{}.{}.tmp",
        std::process::id(),
        state.port
    ));
    let mut file = create_private_file(&temp)?;
    file.write_all(&bytes)?;
    file.flush()?;
    drop(file);
    let target = state_dir.join(STATE_FILE);
    match fs::rename(&temp, &target) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
            ) =>
        {
            let _ = fs::remove_file(&target);
            fs::rename(&temp, &target).inspect_err(|_| {
                let _ = fs::remove_file(&temp);
            })
        }
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

fn cleanup_state(state_dir: &Path, token: &str) {
    let path = state_dir.join(STATE_FILE);
    if let Ok(bytes) = fs::read(&path)
        && let Ok(state) = serde_json::from_slice::<ServerState>(&bytes)
        && protocol::token_matches(token, &state.token)
    {
        let _ = fs::remove_file(&path);
    }
    let _ = fs::remove_dir(state_dir);
}

fn random_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    if let Ok(mut file) = File::open("/dev/urandom")
        && file.read_exact(&mut bytes).is_ok()
    {
        return Ok(hex(&bytes));
    }
    // Fallback for platforms without /dev/urandom: RandomState is seeded from
    // the operating system's random source once per thread.
    use std::hash::{BuildHasher, Hasher};
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    for (index, chunk) in bytes.chunks_mut(8).enumerate() {
        let state = std::collections::hash_map::RandomState::new();
        let mut hasher = state.build_hasher();
        hasher.write_usize(std::process::id() as usize);
        hasher.write_u128(now);
        hasher.write_usize(index);
        chunk.copy_from_slice(&hasher.finish().to_le_bytes());
    }
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}
