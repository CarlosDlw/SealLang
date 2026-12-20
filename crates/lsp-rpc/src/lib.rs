//! JSON-RPC 2.0 over a byte stream, framed by `Content-Length`.
//!
//! This crate knows the protocol envelope and nothing about LSP: it reads and
//! writes requests, notifications, and responses, and it leaves both `params`
//! and `result` as raw JSON so a message can be queued, cancelled, or rejected
//! before anyone pays for deserializing it into a typed value.
//!
//! # Framing
//!
//! ```text
//! Content-Length: 42\r\n
//! \r\n
//! {"jsonrpc":"2.0",...}
//! ```
//!
//! Header lines are read until an empty line. `Content-Length` is required and
//! bounded by [`MAX_MESSAGE_BYTES`]; unknown headers are ignored, which is what
//! makes the reader compatible with clients that add `Content-Type`.
//!
//! # Failure handling
//!
//! A message whose framing is intact but whose JSON is invalid becomes
//! [`Incoming::Invalid`], so the server can answer with a protocol error and
//! keep reading. A broken header cannot be resynchronized and becomes a
//! [`FrameError`]; the connection is then over.
//!
//! # Queues, priorities, and cancellation
//!
//! Incoming messages are accounted in bounded normal, latency, and background
//! lanes. Lifecycle, `$/cancelRequest`, and shutdown use the latency lane;
//! requests use normal; background work uses background. A full lane rejects new
//! work with [`error_codes::SERVER_BUSY`] without dropping queued tasks. Outgoing
//! work is queued with byte and message accounting and replaceable notifications
//! can be coalesced. Per-request cancellation tokens and deadlines travel with
//! the task, not with the protocol envelope. See `docs/lsp.md` for the server
//! lifecycle and error contract.

#![warn(missing_docs)]

pub mod outgoing;
pub mod queue;
pub mod scheduler;

use std::fmt;
use std::io::{self, BufRead, IoSlice, Read, Write};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// The largest message body the reader accepts.
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

/// The largest header block the reader accepts.
pub const MAX_HEADER_BYTES: usize = 8 * 1024;

/// The JSON-RPC error codes the server uses.
pub mod error_codes {
    /// The JSON could not be parsed.
    pub const PARSE_ERROR: i32 = -32700;
    /// The envelope is not a valid request.
    pub const INVALID_REQUEST: i32 = -32600;
    /// The method does not exist.
    pub const METHOD_NOT_FOUND: i32 = -32601;
    /// The params do not match the method.
    pub const INVALID_PARAMS: i32 = -32602;
    /// An internal invariant failed.
    pub const INTERNAL_ERROR: i32 = -32603;
    /// The server is busy and cannot accept the request.
    pub const SERVER_BUSY: i32 = -32001;
    /// The server is not initialized yet.
    pub const SERVER_NOT_INITIALIZED: i32 = -32002;
    /// The client cancelled the request.
    pub const REQUEST_CANCELLED: i32 = -32800;
    /// The request snapshot is stale and must be retried by the client.
    pub const CONTENT_MODIFIED: i32 = -32801;
    /// The server cancelled the request on purpose.
    pub const SERVER_CANCELLED: i32 = -32802;
    /// The feature cannot answer.
    pub const REQUEST_FAILED: i32 = -32803;
}

/// A request identifier, numeric or string.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    /// A numeric id.
    Number(i64),
    /// A string id.
    String(String),
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(number) => write!(f, "{number}"),
            Self::String(text) => f.write_str(text),
        }
    }
}

/// A JSON-RPC error object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    /// The numeric code.
    pub code: i32,
    /// A stable, user-facing message.
    pub message: String,
    /// Optional structured detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl RpcError {
    /// Creates an error with no data.
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for RpcError {}

/// One message read from the client.
#[derive(Clone, Debug)]
pub enum Incoming {
    /// A request that expects a response.
    Request {
        /// The identifier to answer with.
        id: RequestId,
        /// The method name.
        method: String,
        /// The raw params, if the client sent any.
        params: Option<Box<RawValue>>,
    },
    /// A notification that never gets a response.
    Notification {
        /// The method name.
        method: String,
        /// The raw params, if the client sent any.
        params: Option<Box<RawValue>>,
    },
    /// A response to a server-originated request.
    Response {
        /// The identifier of the request being answered.
        id: RequestId,
        /// The result, when the response is a success.
        result: Option<Box<RawValue>>,
        /// The error, when the response is a failure.
        error: Option<RpcError>,
    },
    /// A message that parsed as JSON but not as a valid envelope.
    Invalid {
        /// The id, when the envelope carried one.
        id: Option<RequestId>,
        /// The protocol error to send back.
        error: RpcError,
    },
}

impl Incoming {
    /// Estimates the accounted bytes of this message, including its envelope.
    pub fn accounted_bytes(&self) -> usize {
        match self {
            Self::Request { id, method, params } => {
                64 + id_bytes(id)
                    + method.len()
                    + params.as_ref().map_or(0, |params| params.get().len())
            }
            Self::Notification { method, params } => {
                48 + method.len() + params.as_ref().map_or(0, |params| params.get().len())
            }
            Self::Response { id, result, error } => {
                48 + id_bytes(id)
                    + result.as_ref().map_or(0, |result| result.get().len())
                    + error.as_ref().map_or(0, |error| error.message.len() + 64)
            }
            Self::Invalid { id, error } => {
                48 + id.as_ref().map_or(0, id_bytes) + error.message.len() + 64
            }
        }
    }
}

fn id_bytes(id: &RequestId) -> usize {
    match id {
        RequestId::Number(_) => 20,
        RequestId::String(text) => text.len() + 2,
    }
}

/// A message sent to the client.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum Outgoing {
    /// A response to a client request.
    Response {
        /// Always `2.0`.
        jsonrpc: &'static str,
        /// The request being answered.
        id: RequestId,
        /// The result or the error.
        #[serde(flatten)]
        body: ResponseBody,
    },
    /// A notification.
    Notification {
        /// Always `2.0`.
        jsonrpc: &'static str,
        /// The method name.
        method: String,
        /// The params.
        params: Box<RawValue>,
    },
    /// A request the client must answer.
    Request {
        /// Always `2.0`.
        jsonrpc: &'static str,
        /// The identifier the client answers with.
        id: RequestId,
        /// The method name.
        method: String,
        /// The params.
        params: Box<RawValue>,
    },
}

/// The mutually exclusive payload of a response.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum ResponseBody {
    /// A successful result.
    Result {
        /// The result value.
        result: Box<RawValue>,
    },
    /// A failed request.
    Error {
        /// The error value.
        error: RpcError,
    },
}

impl Outgoing {
    /// Builds a successful response.
    pub fn result(id: RequestId, value: impl Serialize) -> Result<Self, serde_json::Error> {
        Ok(Self::Response {
            jsonrpc: "2.0",
            id,
            body: ResponseBody::Result {
                result: serde_json::value::to_raw_value(&value)?,
            },
        })
    }

    /// Builds an error response.
    pub fn error(id: RequestId, error: RpcError) -> Self {
        Self::Response {
            jsonrpc: "2.0",
            id,
            body: ResponseBody::Error { error },
        }
    }

    /// Builds a notification.
    pub fn notification(
        method: impl Into<String>,
        params: impl Serialize,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self::Notification {
            jsonrpc: "2.0",
            method: method.into(),
            params: serde_json::value::to_raw_value(&params)?,
        })
    }

    /// Builds a request the client must answer.
    pub fn request(
        id: RequestId,
        method: impl Into<String>,
        params: impl Serialize,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self::Request {
            jsonrpc: "2.0",
            id,
            method: method.into(),
            params: serde_json::value::to_raw_value(&params)?,
        })
    }
}

/// A framing failure that makes the stream unusable.
#[derive(Debug)]
pub enum FrameError {
    /// The underlying stream failed.
    Io(io::Error),
    /// The stream ended in the middle of a message.
    UnexpectedEof,
    /// The header block is larger than [`MAX_HEADER_BYTES`].
    HeadersTooLarge,
    /// A header line is not `Name: value`.
    MalformedHeader(String),
    /// The message has no `Content-Length`.
    MissingContentLength,
    /// The declared body is larger than [`MAX_MESSAGE_BYTES`].
    TooLarge(usize),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::UnexpectedEof => f.write_str("stream ended in the middle of a message"),
            Self::HeadersTooLarge => f.write_str("message headers are too large"),
            Self::MalformedHeader(line) => write!(f, "malformed header line `{line}`"),
            Self::MissingContentLength => f.write_str("message has no Content-Length"),
            Self::TooLarge(len) => write!(f, "message of {len} bytes exceeds the limit"),
        }
    }
}

impl std::error::Error for FrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for FrameError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Reads framed messages from a buffered stream.
pub struct FrameReader<R> {
    reader: R,
    body: Vec<u8>,
}

impl<R: BufRead> FrameReader<R> {
    /// Wraps a buffered stream.
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            body: Vec::new(),
        }
    }

    /// Reads the next message.
    ///
    /// Returns `Ok(None)` on a clean end of stream at a message boundary.
    pub fn read(&mut self) -> Result<Option<Incoming>, FrameError> {
        let Some(length) = self.read_headers()? else {
            return Ok(None);
        };
        // The header parser already rejected lengths over MAX_MESSAGE_BYTES
        // before this resize can allocate.
        self.body.resize(length, 0);
        self.reader.read_exact(&mut self.body)?;
        Ok(Some(parse_body(&self.body)))
    }

    /// Returns the capacity of the reusable body buffer.
    pub fn body_buffer_capacity(&self) -> usize {
        self.body.capacity()
    }

    fn read_headers(&mut self) -> Result<Option<usize>, FrameError> {
        let mut length = None;
        let mut total = 0usize;
        let mut line = Vec::new();
        loop {
            line.clear();
            // Bound the read itself: an untrusted client must not be able to
            // allocate a header line larger than the header budget.
            let limit = (MAX_HEADER_BYTES.saturating_sub(total) + 1) as u64;
            let read = self
                .reader
                .by_ref()
                .take(limit)
                .read_until(b'\n', &mut line)?;
            if read == 0 {
                if total == 0 {
                    return Ok(None);
                }
                return Err(FrameError::UnexpectedEof);
            }
            total += read;
            if total > MAX_HEADER_BYTES {
                return Err(FrameError::HeadersTooLarge);
            }
            let Ok(header) = std::str::from_utf8(&line) else {
                return Err(FrameError::MalformedHeader(
                    String::from_utf8_lossy(&line).into_owned(),
                ));
            };
            let header = header.trim_end_matches(['\r', '\n']);
            if header.is_empty() {
                break;
            }
            let Some((name, value)) = header.split_once(':') else {
                return Err(FrameError::MalformedHeader(header.to_owned()));
            };
            if name.eq_ignore_ascii_case("content-length") {
                let value = value.trim();
                let parsed: usize = value
                    .parse()
                    .map_err(|_| FrameError::MalformedHeader(header.to_owned()))?;
                if parsed > MAX_MESSAGE_BYTES {
                    return Err(FrameError::TooLarge(parsed));
                }
                length = Some(parsed);
            }
        }
        match length {
            Some(length) => Ok(Some(length)),
            None => Err(FrameError::MissingContentLength),
        }
    }
}

fn parse_body(body: &[u8]) -> Incoming {
    let message: WireMessage = match serde_json::from_slice(body) {
        Ok(message) => message,
        Err(error) => {
            return Incoming::Invalid {
                id: None,
                error: RpcError::new(error_codes::PARSE_ERROR, format!("invalid JSON: {error}")),
            };
        }
    };
    if message.jsonrpc.as_deref() != Some("2.0") {
        return Incoming::Invalid {
            id: message.id,
            error: RpcError::new(
                error_codes::INVALID_REQUEST,
                "missing or invalid `jsonrpc` version",
            ),
        };
    }
    match (message.method, message.id) {
        (Some(method), Some(id)) => Incoming::Request {
            id,
            method,
            params: message.params,
        },
        (Some(method), None) => Incoming::Notification {
            method,
            params: message.params,
        },
        (None, Some(id)) => Incoming::Response {
            id,
            result: message.result,
            error: message.error,
        },
        (None, None) => Incoming::Invalid {
            id: None,
            error: RpcError::new(
                error_codes::INVALID_REQUEST,
                "message has neither a method nor an id",
            ),
        },
    }
}

#[derive(Deserialize)]
struct WireMessage {
    jsonrpc: Option<String>,
    #[serde(default)]
    id: Option<RequestId>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Option<Box<RawValue>>,
    #[serde(default)]
    result: Option<Box<RawValue>>,
    #[serde(default)]
    error: Option<RpcError>,
}

/// Writes framed messages to a stream.
pub struct FrameWriter<W> {
    writer: W,
    body: Vec<u8>,
    header: String,
    bytes_written: u64,
}

impl<W: Write> FrameWriter<W> {
    /// Wraps a stream.
    pub fn new(writer: W) -> Self {
        Self {
            writer,
            body: Vec::new(),
            header: String::with_capacity(32),
            bytes_written: 0,
        }
    }

    /// Writes one message and flushes it, returning its wire byte count.
    ///
    /// The serialization and header buffers are reused across messages, and
    /// the header and body are written with vectored writes when the stream
    /// supports them.
    pub fn write(&mut self, message: &Outgoing) -> io::Result<usize> {
        self.body.clear();
        {
            let _serialize = seal_metrics::Timer::start(seal_metrics::Stage::Serialization);
            serde_json::to_writer(&mut self.body, message).map_err(io::Error::other)?;
        }
        self.header.clear();
        std::fmt::Write::write_fmt(
            &mut self.header,
            format_args!("Content-Length: {}\r\n\r\n", self.body.len()),
        )
        .map_err(io::Error::other)?;
        let header = self.header.as_bytes();
        let mut header_offset = 0usize;
        let mut body_offset = 0usize;
        while header_offset < header.len() || body_offset < self.body.len() {
            let written = if header_offset < header.len() && body_offset < self.body.len() {
                self.writer.write_vectored(&[
                    IoSlice::new(&header[header_offset..]),
                    IoSlice::new(&self.body[body_offset..]),
                ])?
            } else if header_offset < header.len() {
                self.writer.write(&header[header_offset..])?
            } else {
                self.writer.write(&self.body[body_offset..])?
            };
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write a complete frame",
                ));
            }
            if header_offset < header.len() {
                let header_remaining = header.len() - header_offset;
                if written < header_remaining {
                    header_offset += written;
                } else {
                    header_offset = header.len();
                    body_offset += written - header_remaining;
                }
            } else {
                body_offset += written;
            }
        }
        self.writer.flush()?;
        let total = header.len() + self.body.len();
        self.bytes_written = self.bytes_written.saturating_add(total as u64);
        Ok(total)
    }

    /// Returns the total wire bytes written so far.
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Returns the capacity of the reusable serialization buffer.
    pub fn serialization_buffer_capacity(&self) -> usize {
        self.body.capacity()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{
        FrameError, FrameReader, FrameWriter, Incoming, Outgoing, RequestId, RpcError, error_codes,
    };

    fn frame(body: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    fn read_all(bytes: Vec<u8>) -> Vec<Incoming> {
        let mut reader = FrameReader::new(Cursor::new(bytes));
        let mut messages = Vec::new();
        while let Some(message) = reader.read().expect("frame is valid") {
            messages.push(message);
        }
        messages
    }

    #[test]
    fn reads_requests_notifications_and_responses() {
        let bytes = [
            frame(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#),
            frame(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#),
            frame(r#"{"jsonrpc":"2.0","id":"abc","result":null}"#),
        ]
        .concat();
        let messages = read_all(bytes);
        assert_eq!(messages.len(), 3);
        assert!(matches!(
            &messages[0],
            Incoming::Request { id: RequestId::Number(1), method, params: Some(_) } if method == "initialize"
        ));
        assert!(matches!(
            &messages[1],
            Incoming::Notification { method, .. } if method == "initialized"
        ));
        assert!(matches!(
            &messages[2],
            Incoming::Response { id: RequestId::String(id), .. } if id == "abc"
        ));
    }

    #[test]
    fn tolerates_extra_headers_and_bare_newlines() {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"shutdown"}"#;
        let bytes = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\nContent-Length: {}\n\n{body}",
            body.len()
        );
        let messages = read_all(bytes.into_bytes());
        assert_eq!(messages.len(), 1);
    }

    #[test]
    fn a_missing_content_length_is_a_frame_error() {
        let mut reader = FrameReader::new(Cursor::new(b"Content-Type: x\r\n\r\n{}".to_vec()));
        assert!(matches!(
            reader.read(),
            Err(FrameError::MissingContentLength)
        ));
    }

    #[test]
    fn oversized_bodies_are_rejected_before_allocating() {
        let bytes = format!("Content-Length: {}\r\n\r\n", super::MAX_MESSAGE_BYTES + 1);
        let mut reader = FrameReader::new(Cursor::new(bytes.into_bytes()));
        assert!(matches!(reader.read(), Err(FrameError::TooLarge(_))));
    }

    #[test]
    fn an_unbounded_header_line_is_rejected() {
        let mut bytes = vec![b'A'; super::MAX_HEADER_BYTES + 64];
        bytes.extend_from_slice(b"\r\n\r\n");
        let mut reader = FrameReader::new(Cursor::new(bytes));
        assert!(matches!(reader.read(), Err(FrameError::HeadersTooLarge)));
    }

    #[test]
    fn invalid_json_becomes_a_recoverable_protocol_error() {
        let messages = read_all(frame("{not json"));
        assert_eq!(messages.len(), 1);
        match &messages[0] {
            Incoming::Invalid { error, .. } => {
                assert_eq!(error.code, error_codes::PARSE_ERROR);
            }
            other => panic!("expected an invalid message, got {other:?}"),
        }
    }

    #[test]
    fn a_wrong_jsonrpc_version_is_invalid() {
        let messages = read_all(frame(r#"{"jsonrpc":"1.0","id":7,"method":"x"}"#));
        match &messages[0] {
            Incoming::Invalid { id, error } => {
                assert_eq!(*id, Some(RequestId::Number(7)));
                assert_eq!(error.code, error_codes::INVALID_REQUEST);
            }
            other => panic!("expected an invalid message, got {other:?}"),
        }
    }

    #[test]
    fn writer_output_round_trips_through_the_reader() {
        let mut buffer = Vec::new();
        {
            let mut writer = FrameWriter::new(&mut buffer);
            writer
                .write(&Outgoing::result(RequestId::Number(1), 7).expect("serializes"))
                .expect("writes");
            writer
                .write(
                    &Outgoing::notification(
                        "window/logMessage",
                        serde_json::json!({"message": "hi"}),
                    )
                    .expect("serializes"),
                )
                .expect("writes");
            writer
                .write(
                    &Outgoing::request(
                        RequestId::String("refresh-1".to_owned()),
                        "workspace/diagnostic/refresh",
                        serde_json::json!(null),
                    )
                    .expect("serializes"),
                )
                .expect("writes");
        }
        let messages = read_all(buffer);
        assert_eq!(messages.len(), 3);
        assert!(matches!(
            &messages[1],
            Incoming::Notification { method, params: Some(params) }
                if method == "window/logMessage" && params.get().contains("\"hi\"")
        ));
        assert!(matches!(
            &messages[2],
            Incoming::Request { id: RequestId::String(id), method, .. }
                if id == "refresh-1" && method == "workspace/diagnostic/refresh"
        ));
    }

    #[test]
    fn errors_serialize_with_a_code_and_message() {
        let error = RpcError::new(42, "nope");
        let json =
            serde_json::to_value(Outgoing::error(RequestId::Number(9), error)).expect("serializes");
        assert_eq!(json["id"], 9);
        assert_eq!(json["error"]["code"], 42);
    }

    #[test]
    fn malformed_headers_are_a_frame_error() {
        let mut reader = FrameReader::new(Cursor::new(b"not a header\r\n\r\n{}".to_vec()));
        assert!(matches!(reader.read(), Err(FrameError::MalformedHeader(_))));
        let mut reader = FrameReader::new(Cursor::new(b"Content-Length: ten\r\n\r\n{}".to_vec()));
        assert!(matches!(reader.read(), Err(FrameError::MalformedHeader(_))));
    }

    #[test]
    fn a_truncated_body_is_an_unexpected_eof() {
        let mut reader = FrameReader::new(Cursor::new(b"Content-Length: 10\r\n\r\n{}".to_vec()));
        assert!(
            matches!(reader.read(), Err(FrameError::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof)
        );
    }

    #[test]
    fn a_declared_length_over_the_cap_is_rejected_before_allocation() {
        let bytes = format!("Content-Length: {}\r\n\r\n", usize::MAX);
        let mut reader = FrameReader::new(Cursor::new(bytes.into_bytes()));
        assert!(matches!(
            reader.read(),
            Err(FrameError::TooLarge(usize::MAX))
        ));
        assert_eq!(reader.body_buffer_capacity(), 0);
    }

    #[test]
    fn frames_split_across_many_small_reads_are_reassembled() {
        struct Trickle {
            bytes: Vec<u8>,
            position: usize,
        }
        impl std::io::Read for Trickle {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.position >= self.bytes.len() || buffer.is_empty() {
                    return Ok(0);
                }
                buffer[0] = self.bytes[self.position];
                self.position += 1;
                Ok(1)
            }
        }
        impl std::io::BufRead for Trickle {
            fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
                if self.position >= self.bytes.len() {
                    return Ok(&[]);
                }
                Ok(&self.bytes[self.position..self.position + 1])
            }
            fn consume(&mut self, amount: usize) {
                self.position += amount;
            }
        }
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"shutdown"}"#;
        let bytes = format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes();
        let mut reader = FrameReader::new(Trickle { bytes, position: 0 });
        let message = reader.read().expect("reads").expect("message");
        assert!(matches!(
            message,
            Incoming::Request { id: RequestId::Number(1), method, .. } if method == "shutdown"
        ));
    }

    #[test]
    fn writer_handles_partial_writes_and_reuses_buffers() {
        struct Partial {
            bytes: Vec<u8>,
            limit: usize,
        }
        impl std::io::Write for Partial {
            fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
                let take = buffer.len().min(self.limit);
                self.bytes.extend_from_slice(&buffer[..take]);
                Ok(take)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut writer = FrameWriter::new(Partial {
            bytes: Vec::new(),
            limit: 3,
        });
        let first =
            Outgoing::result(RequestId::Number(1), "first message body").expect("serializes");
        let second = Outgoing::result(RequestId::Number(2), 7).expect("serializes");
        let first_bytes = writer.write(&first).expect("writes");
        let capacity = writer.serialization_buffer_capacity();
        let second_bytes = writer.write(&second).expect("writes");
        assert!(capacity > 0);
        assert_eq!(writer.serialization_buffer_capacity(), capacity);
        assert_eq!(writer.bytes_written() as usize, first_bytes + second_bytes);
        let mut reader = FrameReader::new(Cursor::new(writer.writer.bytes));
        assert!(matches!(
            reader.read().expect("reads").expect("message"),
            Incoming::Response {
                id: RequestId::Number(1),
                ..
            }
        ));
        assert!(matches!(
            reader.read().expect("reads").expect("message"),
            Incoming::Response {
                id: RequestId::Number(2),
                ..
            }
        ));
    }
}
