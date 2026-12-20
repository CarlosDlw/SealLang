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

/// The line starts and non-ASCII tables of one text.
///
/// The table stores only derived state; callers pass the text the table
/// describes. This lets [`LineIndex`] keep shared text while [`TextBuffer`]
/// updates a mutable buffer in place.
#[derive(Clone, Debug)]
struct LineTable {
    starts: Vec<u32>,
    wide: Vec<Option<Box<[Wide]>>>,
}

impl LineTable {
    fn build(text: &str) -> Result<Self, LineIndexError> {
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
            wide.push(wide_for_line(text, &starts, line));
        }
        Ok(Self { starts, wide })
    }

    fn line_count(&self) -> u32 {
        self.starts.len() as u32
    }

    fn line_of(&self, offset: u32) -> u32 {
        self.starts.partition_point(|start| *start <= offset) as u32 - 1
    }

    fn line_start(&self, line: u32) -> u32 {
        self.starts[line.min(self.line_count() - 1) as usize]
    }

    fn content_end(&self, text: &str, line: u32) -> u32 {
        let start = self.starts[line as usize];
        let mut end = match self.starts.get(line as usize + 1) {
            Some(next) => *next - 1,
            None => text.len() as u32,
        };
        if end > start && text.as_bytes()[(end - 1) as usize] == b'\r' {
            end -= 1;
        }
        end
    }

    fn line_end(&self, text: &str, line: u32) -> u32 {
        self.content_end(text, line.min(self.line_count() - 1))
    }

    fn offset(&self, text: &str, line: u32, column: u32, encoding: PositionEncoding) -> u32 {
        let line = line.min(self.line_count() - 1);
        let start = self.starts[line as usize];
        let end = self.content_end(text, line);
        if column == 0 || start == end {
            return start;
        }
        match encoding {
            PositionEncoding::Utf8 => floor_char_boundary(text, start + column.min(end - start)),
            PositionEncoding::Utf16 | PositionEncoding::Utf32 => {
                if self.wide[line as usize].is_none() {
                    return start + column.min(end - start);
                }
                let line_text = &text[start as usize..end as usize];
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

    fn is_utf8_column_boundary(&self, text: &str, line: u32, column: u32) -> bool {
        let line = line.min(self.line_count() - 1);
        let start = self.starts[line as usize];
        let end = self.content_end(text, line);
        let offset = start.saturating_add(column);
        offset >= end || text.is_char_boundary(offset as usize)
    }

    fn position(&self, text: &str, offset: u32, encoding: PositionEncoding) -> (u32, u32) {
        let offset = offset.min(text.len() as u32);
        let line = self.line_of(offset);
        let start = self.starts[line as usize];
        let end = self.content_end(text, line);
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
        let line_text = &text[start as usize..end as usize];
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

    /// Rebuilds the table after `new_text` replaced `start..end` of the old
    /// text, whose length was `old_len`.
    fn apply_edit(&mut self, new_text: &str, old_len: usize, start: usize, end: usize) {
        let replacement_len = new_text.len() + (end - start) - old_len;
        let delta = replacement_len as isize - (end - start) as isize;
        let first_line = self.line_of(start as u32) as usize;
        let last_line = self.line_of(end as u32) as usize;
        let next_index = last_line + 1;
        let old_start = self.starts[first_line] as usize;
        let old_region_end = match self.starts.get(next_index) {
            Some(next) => *next as usize,
            None => old_len,
        };
        let new_region_end = (old_region_end as isize + delta) as usize;
        let old_starts_len = self.starts.len();
        let mut scanned = Vec::new();
        for (position, byte) in new_text.as_bytes()[old_start..new_region_end]
            .iter()
            .enumerate()
        {
            if *byte == b'\n' {
                scanned.push((old_start + position + 1) as u32);
            }
        }
        let has_suffix = next_index < old_starts_len;
        let suffix_new_start = if has_suffix {
            first_line + scanned.len()
        } else {
            first_line + 1 + scanned.len()
        };
        let new_start_count = first_line
            + 1
            + scanned.len()
            + if has_suffix {
                old_starts_len - next_index - 1
            } else {
                0
            };
        let mut new_starts = Vec::with_capacity(new_start_count);
        new_starts.extend_from_slice(&self.starts[..=first_line]);
        new_starts.extend_from_slice(&scanned);
        if has_suffix {
            for start in &self.starts[next_index + 1..] {
                new_starts.push((i64::from(*start) + delta as i64) as u32);
            }
        }
        debug_assert_eq!(new_starts.len(), new_start_count);
        let old_wide = std::mem::take(&mut self.wide);
        let mut new_wide = Vec::with_capacity(new_starts.len());
        new_wide.extend(old_wide[..first_line].iter().cloned());
        for line in first_line..suffix_new_start {
            new_wide.push(wide_for_line(new_text, &new_starts, line));
        }
        if has_suffix {
            new_wide.extend(old_wide[next_index..].iter().cloned());
        }
        debug_assert_eq!(
            new_wide.len(),
            new_starts.len(),
            "every line has one wide entry"
        );
        self.starts = new_starts;
        self.wide = new_wide;
    }
}

/// Moves `offset` back to the start of the character that contains it.
///
/// A column in bytes can point inside a multi-byte character; every offset the
/// line index returns must be a character boundary.
fn floor_char_boundary(text: &str, offset: u32) -> u32 {
    let mut offset = offset.min(text.len() as u32);
    while !text.is_char_boundary(offset as usize) {
        offset -= 1;
    }
    offset
}

fn wide_for_line(text: &str, starts: &[u32], line: usize) -> Option<Box<[Wide]>> {
    let start = starts[line] as usize;
    let end = match starts.get(line + 1) {
        Some(next) => *next as usize - 1,
        None => text.len(),
    };
    let line_text = &text[start..end];
    if line_text.is_ascii() {
        return None;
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
    Some(entries.into_boxed_slice())
}

/// Line starts and column conversion for one immutable text.
///
/// Construction is `O(text)`; a conversion is `O(log lines)` for UTF-8 and
/// `O(log lines + non-ASCII characters on the line)` for UTF-16/UTF-32.
/// Every position is clamped: no input panics.
#[derive(Debug)]
pub struct LineIndex {
    text: Arc<str>,
    table: LineTable,
}

impl LineIndex {
    /// Builds an index over `text`.
    pub fn new(text: Arc<str>) -> Result<Self, LineIndexError> {
        let table = LineTable::build(&text)?;
        Ok(Self { text, table })
    }

    /// Returns the indexed text.
    pub fn text(&self) -> &Arc<str> {
        &self.text
    }

    /// Returns the number of lines; an empty text has one line.
    pub fn line_count(&self) -> u32 {
        self.table.line_count()
    }

    /// Returns the byte offset of a zero-based line and encoded column.
    ///
    /// The line is clamped into range and the column into the line's content
    /// (excluding `\n` and a trailing `\r`). In UTF-8, a column inside a
    /// multi-byte character maps to the character's start.
    pub fn offset(&self, line: u32, column: u32, encoding: PositionEncoding) -> u32 {
        self.table.offset(&self.text, line, column, encoding)
    }

    /// Returns `true` when a zero-based UTF-8 column names a character
    /// boundary. A column past the end of the line is clamped and accepted.
    pub fn is_utf8_column_boundary(&self, line: u32, column: u32) -> bool {
        self.table.is_utf8_column_boundary(&self.text, line, column)
    }

    /// Converts a byte offset into a zero-based line and encoded column.
    ///
    /// An offset inside a multi-byte character maps to the character's start.
    pub fn position(&self, offset: u32, encoding: PositionEncoding) -> (u32, u32) {
        self.table.position(&self.text, offset, encoding)
    }

    /// Returns the byte offset of the first character of a line.
    pub fn line_start(&self, line: u32) -> u32 {
        self.table.line_start(line)
    }

    /// Returns the byte offset just past the content of a line.
    ///
    /// The newline and a trailing carriage return are excluded.
    pub fn line_end(&self, line: u32) -> u32 {
        self.table.line_end(&self.text, line)
    }
}

/// A mutable document buffer with an incrementally maintained line table.
///
/// Applying one edit updates the text in place and rebuilds only the line
/// tables the edit touched. A notification with many ordered edits therefore
/// resolves each edit against the previous one without rebuilding the whole
/// index per edit.
#[derive(Debug)]
pub struct TextBuffer {
    text: String,
    table: LineTable,
}

impl TextBuffer {
    /// Builds a buffer over `text`.
    pub fn new(text: &str) -> Result<Self, LineIndexError> {
        let table = LineTable::build(text)?;
        Ok(Self {
            text: text.to_owned(),
            table,
        })
    }

    /// Returns the current text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the current length in bytes.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Returns `true` when the buffer has no bytes.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns the number of lines; an empty text has one line.
    pub fn line_count(&self) -> u32 {
        self.table.line_count()
    }

    /// Returns the byte offset of a zero-based line and encoded column.
    pub fn offset(&self, line: u32, column: u32, encoding: PositionEncoding) -> u32 {
        self.table.offset(&self.text, line, column, encoding)
    }

    /// Returns `true` when a zero-based UTF-8 column names a character
    /// boundary. A column past the end of the line is clamped and accepted.
    pub fn is_utf8_column_boundary(&self, line: u32, column: u32) -> bool {
        self.table.is_utf8_column_boundary(&self.text, line, column)
    }

    /// Converts a byte offset into a zero-based line and encoded column.
    pub fn position(&self, offset: u32, encoding: PositionEncoding) -> (u32, u32) {
        self.table.position(&self.text, offset, encoding)
    }

    /// Replaces `range` with `replacement`, rejecting invalid byte ranges.
    pub fn splice(
        &mut self,
        range: crate::TextRange,
        replacement: &str,
    ) -> Result<(), crate::EditError> {
        let start = range.start as usize;
        let end = range.end as usize;
        if start > end || end > self.text.len() {
            return Err(crate::EditError::OutOfBounds);
        }
        if !self.text.is_char_boundary(start) || !self.text.is_char_boundary(end) {
            return Err(crate::EditError::NotCharBoundary);
        }
        let old_len = self.text.len();
        self.text.replace_range(start..end, replacement);
        self.table.apply_edit(&self.text, old_len, start, end);
        Ok(())
    }

    /// Replaces the whole text.
    pub fn replace_all(&mut self, text: &str) -> Result<(), LineIndexError> {
        let table = LineTable::build(text)?;
        self.text.clear();
        self.text.push_str(text);
        self.table = table;
        Ok(())
    }

    /// Consumes the buffer and returns its shared text.
    pub fn into_text(self) -> Arc<str> {
        Arc::from(self.text)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{LineIndex, PositionEncoding, TextBuffer};
    use crate::TextRange;

    fn assert_matches_fresh(buffer: &TextBuffer) {
        let fresh = LineIndex::new(Arc::from(buffer.text())).expect("the text fits");
        assert_eq!(buffer.line_count(), fresh.line_count());
        for line in 0..fresh.line_count() {
            assert_eq!(
                buffer.offset(line, 0, PositionEncoding::Utf8),
                fresh.line_start(line)
            );
            assert_eq!(
                buffer.offset(line, 0, PositionEncoding::Utf16),
                fresh.line_start(line)
            );
            let end = fresh.line_end(line);
            assert_eq!(
                buffer.offset(line, 0, PositionEncoding::Utf8),
                fresh.line_start(line)
            );
            assert_eq!(
                buffer.offset(line, u32::from(u16::MAX), PositionEncoding::Utf16),
                fresh.offset(line, u32::from(u16::MAX), PositionEncoding::Utf16)
            );
            assert_eq!(
                buffer.offset(line, u32::from(u16::MAX), PositionEncoding::Utf32),
                fresh.offset(line, u32::from(u16::MAX), PositionEncoding::Utf32)
            );
            assert_eq!(
                buffer.offset(line, u32::from(u16::MAX), PositionEncoding::Utf8),
                end
            );
        }
        for offset in 0..=u32::try_from(buffer.len()).expect("the test text is small") {
            for encoding in [
                PositionEncoding::Utf8,
                PositionEncoding::Utf16,
                PositionEncoding::Utf32,
            ] {
                assert_eq!(
                    buffer.position(offset, encoding),
                    fresh.position(offset, encoding)
                );
            }
        }
    }

    fn buffer(text: &str) -> TextBuffer {
        TextBuffer::new(text).expect("the text fits")
    }

    #[test]
    fn a_full_replacement_rebuilds_the_table() {
        let mut buffer = buffer("one\ntwo\n");
        buffer
            .replace_all("alpha\n\u{1f600}beta\n")
            .expect("valid text");
        assert_eq!(buffer.text(), "alpha\n\u{1f600}beta\n");
        assert_matches_fresh(&buffer);
    }

    #[test]
    fn editing_one_line_shifts_later_lines() {
        let mut buffer = buffer("first\nsecond\nthird\n");
        buffer
            .splice(TextRange::new(2, 5), "X\u{1f600}")
            .expect("valid edit");
        assert_eq!(buffer.text(), "fiX\u{1f600}\nsecond\nthird\n");
        assert_matches_fresh(&buffer);
    }

    #[test]
    fn inserting_and_deleting_newlines_updates_every_line() {
        let mut buffer = buffer("alpha\nbeta\ngamma\n");
        buffer
            .splice(TextRange::new(2, 2), "\n\n")
            .expect("valid edit");
        assert_matches_fresh(&buffer);
        buffer
            .splice(TextRange::new(5, 10), "")
            .expect("valid edit");
        assert_matches_fresh(&buffer);
        buffer
            .splice(
                TextRange::new(buffer.len() as u32, buffer.len() as u32),
                "\n",
            )
            .expect("valid edit");
        assert_matches_fresh(&buffer);
    }

    #[test]
    fn deleting_a_line_joining_newline_merges_lines() {
        let mut buffer = buffer("a\n\u{1f600}\nb\nc\n");
        let newline = buffer.text().find('\n').expect("the first newline") as u32;
        buffer
            .splice(TextRange::new(newline, newline + 1), "")
            .expect("valid edit");
        assert_eq!(buffer.text(), "a\u{1f600}\nb\nc\n");
        assert_matches_fresh(&buffer);
    }

    #[test]
    fn deleting_the_last_line_boundary_merges_the_tail() {
        let mut buffer = buffer("a\nb");
        buffer.splice(TextRange::new(1, 2), "").expect("valid edit");
        assert_eq!(buffer.text(), "ab");
        assert_matches_fresh(&buffer);
    }

    #[test]
    fn multi_byte_edits_keep_utf16_columns() {
        let mut buffer = buffer("a\u{1f600}b\nnext\n");
        buffer
            .splice(TextRange::new(1, 5), "\u{1f680}\u{1f680}")
            .expect("valid edit");
        assert_matches_fresh(&buffer);
        buffer
            .splice(TextRange::new(1, 1), "\n")
            .expect("valid edit");
        assert_matches_fresh(&buffer);
    }

    #[test]
    fn a_utf8_column_inside_a_character_maps_to_its_start() {
        let index = LineIndex::new(Arc::from("a\u{1f600}b\n")).expect("the text fits");
        assert_eq!(index.offset(0, 1, PositionEncoding::Utf8), 1);
        assert_eq!(index.offset(0, 2, PositionEncoding::Utf8), 1);
        assert_eq!(index.offset(0, 4, PositionEncoding::Utf8), 1);
        assert_eq!(index.offset(0, 5, PositionEncoding::Utf8), 5);
        assert_eq!(index.offset(0, 99, PositionEncoding::Utf8), 6);
        assert_eq!(
            index.offset(0, 2, PositionEncoding::Utf8),
            index.offset(0, 1, PositionEncoding::Utf8)
        );
        assert!(!index.is_utf8_column_boundary(0, 2));
        assert!(index.is_utf8_column_boundary(0, 1));
        assert!(index.is_utf8_column_boundary(0, 5));
        assert!(index.is_utf8_column_boundary(0, 99));
    }

    #[test]
    fn invalid_ranges_are_rejected_without_mutation() {
        let mut buffer = buffer("a\u{1f600}b");
        let before = buffer.text().to_owned();
        assert!(buffer.splice(TextRange::new(2, 3), "x").is_err());
        assert!(buffer.splice(TextRange::new(0, 99), "x").is_err());
        assert_eq!(buffer.text(), before);
        assert_matches_fresh(&buffer);
    }

    #[test]
    fn a_sequence_of_edits_matches_a_fresh_index_every_time() {
        let mut buffer = buffer("func main() {\n  let value = \u{1f600};\n}\n");
        let mut state = 0x1234_5678u64;
        for _ in 0..150 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let len = buffer.len() as u32;
            let start = ((state >> 16) as u32) % (len + 1);
            let mut start = start;
            while !buffer.text().is_char_boundary(start as usize) {
                start -= 1;
            }
            let max_end = len - start;
            let mut end = start + ((state >> 32) as u32) % (max_end + 1);
            while !buffer.text().is_char_boundary(end as usize) {
                end -= 1;
            }
            let fragments = ["", "x", "\n", "\r\n", "\u{1f600}", "alpha\n", "{", "}"];
            let replacement = fragments[((state >> 48) as usize) % fragments.len()];
            buffer
                .splice(TextRange::new(start, end), replacement)
                .expect("generated range is valid");
            assert_matches_fresh(&buffer);
        }
    }
}
