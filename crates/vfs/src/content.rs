use std::fmt;
use std::sync::Arc;

/// Why a file's bytes could not become analysis text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnreadableReason {
    /// The file does not exist.
    NotFound,
    /// The process is not allowed to read the file.
    PermissionDenied,
    /// The bytes are not valid UTF-8.
    NotUtf8,
    /// The file system reported another error.
    Io(String),
}

impl fmt::Display for UnreadableReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("not found"),
            Self::PermissionDenied => f.write_str("permission denied"),
            Self::NotUtf8 => f.write_str("not valid UTF-8"),
            Self::Io(message) => f.write_str(message),
        }
    }
}

/// The disk-layer state of one file.
///
/// Every state is a value, never an error that aborts a request. A file that
/// cannot be read is analyzed as empty and reported through [`crate::Vfs`]
/// accessors; the editor is not the place to surface a permission problem for a
/// file the user did not open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileState {
    /// The text was read successfully. `has_bom` records whether the original
    /// bytes started with a UTF-8 byte order mark, which was stripped from
    /// `text`.
    Loaded {
        /// The stripped file text.
        text: Arc<str>,
        /// Whether the original bytes started with a byte order mark.
        has_bom: bool,
    },
    /// The file exists but its bytes cannot be used.
    Unreadable {
        /// Why the bytes could not be read.
        reason: UnreadableReason,
    },
    /// The file is above the analysis size cap.
    TooLarge {
        /// The observed length in bytes.
        len: u64,
        /// The configured cap in bytes.
        max: u64,
    },
    /// The path is known but has no disk content.
    Absent,
}

impl FileState {
    /// Creates a loaded state from text, stripping a leading byte order mark.
    pub fn loaded(text: impl Into<String>) -> Self {
        let text = text.into();
        match text.strip_prefix('\u{feff}') {
            Some(stripped) => Self::Loaded {
                text: Arc::from(stripped),
                has_bom: true,
            },
            None => Self::Loaded {
                text: Arc::from(text),
                has_bom: false,
            },
        }
    }

    /// Creates a loaded state from untrusted bytes.
    ///
    /// Bytes above `max` become [`FileState::TooLarge`]; bytes that are not
    /// UTF-8 become [`FileState::Unreadable`].
    pub fn from_bytes(bytes: &[u8], max: u64) -> Self {
        let len = bytes.len() as u64;
        if len > max {
            return Self::TooLarge { len, max };
        }
        match std::str::from_utf8(bytes) {
            Ok(text) => Self::loaded(text),
            Err(_) => Self::Unreadable {
                reason: UnreadableReason::NotUtf8,
            },
        }
    }

    /// Returns the text when this state has analysis text.
    #[inline]
    pub fn text(&self) -> Option<&Arc<str>> {
        match self {
            Self::Loaded { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Returns `true` when the state has analysis text.
    #[inline]
    pub fn is_loaded(&self) -> bool {
        matches!(self, Self::Loaded { .. })
    }
}

/// The text an open document currently shows in the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overlay {
    /// The document text as sent by the client, with a leading byte order mark
    /// stripped.
    pub text: Arc<str>,
    /// The client's document version for this text.
    pub version: i32,
}

impl Overlay {
    /// Creates an overlay, stripping a leading byte order mark.
    pub fn new(text: impl Into<String>, version: i32) -> Self {
        Self::from_shared(Arc::from(text.into()), version)
    }

    /// Creates an overlay from already-shared text, stripping a leading byte
    /// order mark.
    pub fn from_shared(text: Arc<str>, version: i32) -> Self {
        let text = match text.strip_prefix('\u{feff}') {
            Some(stripped) => Arc::from(stripped),
            None => text,
        };
        Self { text, version }
    }
}
