use std::fmt;
use std::sync::Arc;

/// How a client counts columns in a position.
///
/// The server negotiates one encoding per session (UTF-8 when the client offers
/// it) and converts every position through this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PositionEncoding {
    /// Columns are byte offsets.
    Utf8,
    /// Columns are UTF-16 code units, the protocol default.
    Utf16,
    /// Columns are Unicode scalar values.
    Utf32,
}

impl PositionEncoding {
    /// Returns the protocol name of the encoding.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16 => "utf-16",
            Self::Utf32 => "utf-32",
        }
    }
}

/// The text is too large to address with 32-bit offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineIndexError {
    /// The observed length in bytes.
    pub len: usize,
}

impl fmt::Display for LineIndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "text of {} bytes exceeds the 32-bit offset space",
            self.len
        )
    }
}

impl std::error::Error for LineIndexError {}

/// One non-ASCII character inside a line.
///
/// `byte`, `utf16`, and `utf32` are all relative to the start of the line and
/// describe the position at the character's first byte.
#[derive(Clone, Copy, Debug)]
struct Wide {
    byte: u32,
    utf16: u32,
    utf32: u32,
}

/// Line starts and column conversion for one immutable text.
///
/// Construction is `O(text)`; a conversion is `O(log lines)` for UTF-8 and
/// `O(log lines + non-ASCII characters on the line)` for UTF-16/UTF-32.
/// Every position is clamped: no input panics.
#[derive(Debug)]
pub struct LineIndex {
    text: Arc<str>,
    starts: Vec<u32>,
    wide: Vec<Option<Box<[Wide]>>>,
}

impl LineIndex {
    /// Builds an index over `text`.
    pub fn new(text: Arc<str>) -> Result<Self, LineIndexError> {
        if u32::try_from(text.len()).is_err() {
            return Err(LineIndexError { len: text.len() });
        }
        let bytes = text.as_bytes();
        let mut starts = Vec::with_capacity(bytes.len() / 24 + 1);
        starts.push(0u32);
        for (position, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' {
                starts.push(position as u32 + 1);
            }
        }
        let mut wide = Vec::with_capacity(starts.len());
        for line in 0..starts.len() {
            let start = starts[line] as usize;
            let end = match starts.get(line + 1) {
                Some(next) => *next as usize - 1,
                None => text.len(),
            };
            let line_text = &text[start..end];
            if line_text.is_ascii() {
                wide.push(None);
                continue;
            }
            let mut entries = Vec::new();
            let mut byte = 0u32;
            let mut utf16 = 0u32;
            for (utf32, ch) in line_text.chars().enumerate() {
                if !ch.is_ascii() {
                    entries.push(Wide {
                        byte,
                        utf16,
                        utf32: utf32 as u32,
                    });
                }
                byte += ch.len_utf8() as u32;
                utf16 += ch.len_utf16() as u32;
            }
            wide.push(Some(entries.into_boxed_slice()));
        }
        Ok(Self { text, starts, wide })
    }

    /// Returns the indexed text.
    pub fn text(&self) -> &Arc<str> {
        &self.text
    }

    /// Returns the number of lines; an empty text has one line.
    pub fn line_count(&self) -> u32 {
        self.starts.len() as u32
    }

    /// Returns the byte offset of a zero-based line and encoded column.
    ///
    /// The line is clamped into range and the column into the line's content
    /// (excluding `\n` and a trailing `\r`).
    pub fn offset(&self, line: u32, column: u32, encoding: PositionEncoding) -> u32 {
        let line = line.min(self.line_count() - 1);
        let start = self.starts[line as usize];
        let end = self.content_end(line);
        if column == 0 || start == end {
            return start;
        }
        match encoding {
            PositionEncoding::Utf8 => start + column.min(end - start),
            PositionEncoding::Utf16 | PositionEncoding::Utf32 => {
                if self.wide[line as usize].is_none() {
                    return start + column.min(end - start);
                }
                let line_text = &self.text[start as usize..end as usize];
                let mut byte = 0u32;
                let mut units = 0u32;
                for ch in line_text.chars() {
                    let width = match encoding {
                        PositionEncoding::Utf16 => ch.len_utf16() as u32,
                        _ => 1,
                    };
                    if column < units + width {
                        return start + byte;
                    }
                    units += width;
                    byte += ch.len_utf8() as u32;
                    if units == column {
                        return start + byte;
                    }
                }
                start + byte
            }
        }
    }

    /// Converts a byte offset into a zero-based line and encoded column.
    ///
    /// An offset inside a multi-byte character maps to the character's start.
    pub fn position(&self, offset: u32, encoding: PositionEncoding) -> (u32, u32) {
        let offset = offset.min(self.text.len() as u32);
        let line = self.line_of(offset);
        let start = self.starts[line as usize];
        let end = self.content_end(line);
        let delta = offset.min(end) - start;
        if encoding == PositionEncoding::Utf8 {
            return (line, delta);
        }
        let Some(entries) = self.wide[line as usize].as_deref() else {
            return (line, delta);
        };
        let utf16 = encoding == PositionEncoding::Utf16;
        let units = |entry: &Wide| if utf16 { entry.utf16 } else { entry.utf32 };
        let count = entries.partition_point(|entry| entry.byte <= delta);
        if count == 0 {
            return (line, delta);
        }
        let entry = entries[count - 1];
        let mut byte = entry.byte;
        let mut column = units(&entry);
        let line_text = &self.text[start as usize..end as usize];
        if let Some(ch) = line_text[byte as usize..].chars().next() {
            let width = match encoding {
                PositionEncoding::Utf16 => ch.len_utf16() as u32,
                _ => 1,
            };
            if byte + ch.len_utf8() as u32 > delta {
                return (line, column);
            }
            byte += ch.len_utf8() as u32;
            column += width;
        }
        // The bytes between two wide entries are ASCII, so columns and bytes
        // advance together.
        (line, column + (delta - byte))
    }

    /// Returns the byte offset of the first character of a line.
    pub fn line_start(&self, line: u32) -> u32 {
        self.starts[line.min(self.line_count() - 1) as usize]
    }

    /// Returns the byte offset just past the content of a line.
    ///
    /// The newline and a trailing carriage return are excluded.
    pub fn line_end(&self, line: u32) -> u32 {
        self.content_end(line.min(self.line_count() - 1))
    }

    fn line_of(&self, offset: u32) -> u32 {
        self.starts.partition_point(|start| *start <= offset) as u32 - 1
    }

    fn content_end(&self, line: u32) -> u32 {
        let start = self.starts[line as usize];
        let mut end = match self.starts.get(line as usize + 1) {
            Some(next) => *next - 1,
            None => self.text.len() as u32,
        };
        if end > start && self.text.as_bytes()[(end - 1) as usize] == b'\r' {
            end -= 1;
        }
        end
    }
}
