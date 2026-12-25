//! Wire format between the worker client and server.
//!
//! Every message is length-prefixed with big-endian `u32` lengths and bounded
//! before allocation. Requests are one JSON object; responses are a binary
//! header followed by the captured standard output and standard error. The
//! response starts with a magic value and the protocol version so a stale or
//! foreign loopback listener is detected instead of being mistaken for a
//! compile result.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use crate::CapturedRun;

use super::PROTOCOL_VERSION;

const REQUEST_MAGIC: [u8; 4] = *b"SEAW";
const RESPONSE_MAGIC: [u8; 4] = *b"SELR";
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_RESPONSE_STREAM_BYTES: usize = 64 * 1024 * 1024;
const MAX_ARGUMENTS: usize = 4096;
const MAX_ARGUMENT_BYTES: usize = 1024 * 1024;

/// One compile request sent over a connection.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    /// Protocol version of the sender.
    pub(crate) protocol: u32,
    /// Owner-only token copied from the server state file.
    pub(crate) token: String,
    /// Compiler arguments, starting with the program name.
    pub(crate) argv: Vec<String>,
}

/// Contents of the owner-only state file that announces a running worker.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ServerState {
    /// Protocol version the server speaks.
    pub(crate) protocol: u32,
    /// Process id of the server, for diagnostics.
    pub(crate) pid: u32,
    /// Loopback port the server listens on.
    pub(crate) port: u16,
    /// Secret token every request must repeat.
    pub(crate) token: String,
}

/// Why a frame was rejected.
#[derive(Debug)]
pub(crate) enum FrameError {
    /// The peer closed the connection before a complete frame arrived.
    Truncated,
    /// The frame exceeds a protocol limit or violates the schema.
    Invalid(String),
    /// The underlying stream failed.
    Io(io::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => f.write_str("the worker connection ended unexpectedly"),
            Self::Invalid(reason) => write!(f, "invalid worker frame: {reason}"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl From<io::Error> for FrameError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Self::Truncated
        } else {
            Self::Io(error)
        }
    }
}

/// Compares two tokens without short-circuiting on the first difference.
pub(crate) fn token_matches(expected: &str, supplied: &str) -> bool {
    let expected = expected.as_bytes();
    let supplied = supplied.as_bytes();
    if expected.len() != supplied.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in expected.iter().zip(supplied) {
        difference |= left ^ right;
    }
    difference == 0
}

/// Validates a request before it is sent or executed.
pub(crate) fn validate_request(request: &Request) -> Result<(), FrameError> {
    if request.protocol != PROTOCOL_VERSION {
        return Err(FrameError::Invalid(format!(
            "protocol {} does not match {PROTOCOL_VERSION}",
            request.protocol
        )));
    }
    if request.argv.is_empty() {
        return Err(FrameError::Invalid(
            "the argument vector is empty".to_owned(),
        ));
    }
    if request.argv.len() > MAX_ARGUMENTS {
        return Err(FrameError::Invalid(format!(
            "the argument vector has {} entries, exceeding {MAX_ARGUMENTS}",
            request.argv.len()
        )));
    }
    for argument in &request.argv {
        if argument.len() > MAX_ARGUMENT_BYTES {
            return Err(FrameError::Invalid(format!(
                "an argument is {} bytes, exceeding {MAX_ARGUMENT_BYTES}",
                argument.len()
            )));
        }
        if argument.as_bytes().contains(&0) {
            return Err(FrameError::Invalid(
                "an argument contains a NUL byte".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Writes one request frame.
pub(crate) fn write_request(stream: &mut impl Write, request: &Request) -> Result<(), FrameError> {
    validate_request(request)?;
    let payload = serde_json::to_vec(request)
        .map_err(|error| FrameError::Invalid(format!("cannot encode the request: {error}")))?;
    if payload.len() > MAX_REQUEST_BYTES {
        return Err(FrameError::Invalid(format!(
            "the request is {} bytes, exceeding {MAX_REQUEST_BYTES}",
            payload.len()
        )));
    }
    let length = u32::try_from(payload.len())
        .map_err(|_| FrameError::Invalid("the request does not fit in u32".to_owned()))?;
    stream.write_all(&REQUEST_MAGIC)?;
    stream.write_all(&length.to_be_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()?;
    Ok(())
}

/// Reads one request frame and checks its structure.
pub(crate) fn read_request(stream: &mut impl Read) -> Result<Request, FrameError> {
    let mut magic = [0u8; 4];
    stream.read_exact(&mut magic)?;
    if magic != REQUEST_MAGIC {
        return Err(FrameError::Invalid("the request magic is wrong".to_owned()));
    }
    let length = read_u32(stream)? as usize;
    if length > MAX_REQUEST_BYTES {
        return Err(FrameError::Invalid(format!(
            "the request is {length} bytes, exceeding {MAX_REQUEST_BYTES}"
        )));
    }
    let mut payload = vec![0u8; length];
    stream.read_exact(&mut payload)?;
    let request: Request = serde_json::from_slice(&payload)
        .map_err(|error| FrameError::Invalid(format!("cannot decode the request: {error}")))?;
    validate_request(&request)?;
    Ok(request)
}

/// Writes one response frame with the captured streams.
pub(crate) fn write_response(stream: &mut impl Write, run: &CapturedRun) -> Result<(), FrameError> {
    let stdout = u32::try_from(run.stdout.len())
        .ok()
        .filter(|length| *length as usize <= MAX_RESPONSE_STREAM_BYTES)
        .ok_or_else(|| FrameError::Invalid("standard output is too large".to_owned()))?;
    let stderr = u32::try_from(run.stderr.len())
        .ok()
        .filter(|length| *length as usize <= MAX_RESPONSE_STREAM_BYTES)
        .ok_or_else(|| FrameError::Invalid("standard error is too large".to_owned()))?;
    let mut header = Vec::with_capacity(17);
    header.extend_from_slice(&RESPONSE_MAGIC);
    header.extend_from_slice(&PROTOCOL_VERSION.to_be_bytes());
    header.push(run.exit_code);
    header.extend_from_slice(&stdout.to_be_bytes());
    header.extend_from_slice(&stderr.to_be_bytes());
    stream.write_all(&header)?;
    stream.write_all(&run.stdout)?;
    stream.write_all(&run.stderr)?;
    stream.flush()?;
    Ok(())
}

/// Reads one response frame.
pub(crate) fn read_response(stream: &mut impl Read) -> Result<CapturedRun, FrameError> {
    let mut magic = [0u8; 4];
    stream.read_exact(&mut magic)?;
    if magic != RESPONSE_MAGIC {
        return Err(FrameError::Invalid(
            "the response magic is wrong".to_owned(),
        ));
    }
    let protocol = read_u32(stream)?;
    if protocol != PROTOCOL_VERSION {
        return Err(FrameError::Invalid(format!(
            "protocol {protocol} does not match {PROTOCOL_VERSION}"
        )));
    }
    let mut exit_code = [0u8; 1];
    stream.read_exact(&mut exit_code)?;
    let stdout_length = read_u32(stream)? as usize;
    if stdout_length > MAX_RESPONSE_STREAM_BYTES {
        return Err(FrameError::Invalid(
            "standard output exceeds the response limit".to_owned(),
        ));
    }
    let stderr_length = read_u32(stream)? as usize;
    if stderr_length > MAX_RESPONSE_STREAM_BYTES {
        return Err(FrameError::Invalid(
            "standard error exceeds the response limit".to_owned(),
        ));
    }
    let mut stdout = vec![0u8; stdout_length];
    stream.read_exact(&mut stdout)?;
    let mut stderr = vec![0u8; stderr_length];
    stream.read_exact(&mut stderr)?;
    Ok(CapturedRun {
        exit_code: exit_code[0],
        stdout,
        stderr,
    })
}

fn read_u32(stream: &mut impl Read) -> Result<u32, FrameError> {
    let mut bytes = [0u8; 4];
    stream.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}
