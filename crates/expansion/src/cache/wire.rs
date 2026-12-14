//! The byte layer of the expansion cache.
//!
//! Every value is written little-endian and every variable-length sequence is
//! preceded by its length, so a reader never has to guess where a field ends.
//! Reading is bounds-checked: a short buffer is an error with the number of
//! bytes that were wanted and the number that were left, never a partial value.
//!
//! The layer is deliberately small and has no knowledge of what it carries. The
//! encoder in [`super`] decides the order, and the reader here refuses to read
//! past the end of the block it was given.

use super::Error;

/// Appends values to one block.
#[derive(Debug, Default)]
pub(super) struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    /// Creates an empty writer.
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Creates a writer with room for `capacity` bytes.
    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    /// Appends one byte.
    pub(super) fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    /// Appends a two-byte integer.
    pub(super) fn u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    /// Appends a four-byte integer.
    pub(super) fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    /// Appends an eight-byte integer.
    pub(super) fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    /// Appends a sixteen-byte integer.
    pub(super) fn u128(&mut self, value: u128) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    /// Appends a length.
    ///
    /// # Panics
    ///
    /// Panics if `length` does not fit in four bytes. Every length this module
    /// writes comes from an in-memory vector or string, and a Rust allocation
    /// cannot exceed four gigabytes on the targets this compiler supports, so a
    /// longer value is a bug in the caller rather than user input.
    pub(super) fn length(&mut self, length: usize) {
        let value = u32::try_from(length).expect("a length that fits in four bytes");
        self.u32(value);
    }

    /// Appends raw bytes without a length prefix.
    pub(super) fn raw(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// Appends a length-prefixed byte string.
    pub(super) fn bytes(&mut self, bytes: &[u8]) {
        self.length(bytes.len());
        self.raw(bytes);
    }

    /// Appends a length-prefixed UTF-8 string.
    pub(super) fn str(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    /// Returns how many bytes were written.
    pub(super) fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Returns the bytes written so far.
    pub(super) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Reads values from one block.
#[derive(Debug)]
pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    /// Creates a reader over one block.
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    /// Returns how many bytes are left.
    pub(super) fn remaining(&self) -> usize {
        self.bytes.len() - self.at
    }

    /// Returns whether every byte was read.
    pub(super) fn at_end(&self) -> bool {
        self.at == self.bytes.len()
    }

    /// Reads `count` raw bytes.
    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let left = self.remaining();
        if count > left {
            return Err(Error::Truncated {
                wanted: count,
                left,
            });
        }
        let start = self.at;
        self.at += count;
        Ok(&self.bytes[start..self.at])
    }

    /// Reads one byte.
    pub(super) fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    /// Reads a two-byte integer.
    pub(super) fn u16(&mut self) -> Result<u16, Error> {
        let slice = self.take(2)?;
        Ok(u16::from_le_bytes([slice[0], slice[1]]))
    }

    /// Reads a four-byte integer.
    pub(super) fn u32(&mut self) -> Result<u32, Error> {
        let slice = self.take(4)?;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    /// Reads an eight-byte integer.
    pub(super) fn u64(&mut self) -> Result<u64, Error> {
        let slice = self.take(8)?;
        let mut octet = [0u8; 8];
        octet.copy_from_slice(slice);
        Ok(u64::from_le_bytes(octet))
    }

    /// Reads a sixteen-byte integer.
    pub(super) fn u128(&mut self) -> Result<u128, Error> {
        let slice = self.take(16)?;
        let mut octet = [0u8; 16];
        octet.copy_from_slice(slice);
        Ok(u128::from_le_bytes(octet))
    }

    /// Reads a length prefix.
    pub(super) fn length(&mut self) -> Result<usize, Error> {
        Ok(self.u32()? as usize)
    }

    /// Reads `count` raw bytes.
    pub(super) fn raw(&mut self, count: usize) -> Result<&'a [u8], Error> {
        self.take(count)
    }

    /// Reads a length-prefixed byte string.
    pub(super) fn bytes(&mut self) -> Result<&'a [u8], Error> {
        let count = self.length()?;
        self.take(count)
    }

    /// Reads a length-prefixed UTF-8 string.
    pub(super) fn str(&mut self) -> Result<&'a str, Error> {
        std::str::from_utf8(self.bytes()?).map_err(|_| Error::Corrupt("a string is not UTF-8"))
    }
}

#[cfg(test)]
mod tests {
    use super::{Reader, Writer};

    #[test]
    fn every_width_round_trips_in_order() {
        let mut writer = Writer::new();
        writer.u8(0xAB);
        writer.u16(0xBEEF);
        writer.u32(0xDEAD_BEEF);
        writer.u64(0x0123_4567_89AB_CDEF);
        writer.u128(u128::MAX - 1);
        writer.str("name");
        writer.bytes(&[1, 2, 3]);
        let bytes = writer.into_bytes();

        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.u8().expect("a byte"), 0xAB);
        assert_eq!(reader.u16().expect("two bytes"), 0xBEEF);
        assert_eq!(reader.u32().expect("four bytes"), 0xDEAD_BEEF);
        assert_eq!(reader.u64().expect("eight bytes"), 0x0123_4567_89AB_CDEF);
        assert_eq!(reader.u128().expect("sixteen bytes"), u128::MAX - 1);
        assert_eq!(reader.str().expect("a string"), "name");
        assert_eq!(reader.bytes().expect("a byte string"), &[1, 2, 3]);
        assert!(reader.at_end());
    }

    #[test]
    fn reading_past_the_end_says_how_much_was_missing() {
        let bytes = {
            let mut writer = Writer::new();
            writer.str("short");
            writer.into_bytes()
        };
        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.str().expect("a string"), "short");
        let error = reader.u32().expect_err("the block ended");
        assert_eq!(error.to_string(), "the entry ended: wanted 4 bytes, 0 left");
    }

    #[test]
    fn the_writer_reports_its_size_before_it_is_finished() {
        let mut writer = Writer::new();
        writer.u32(1);
        writer.str("ab");
        assert_eq!(writer.len(), 4 + 4 + 2);
    }

    #[test]
    fn a_length_prefix_beyond_the_block_is_refused() {
        let bytes = {
            let mut writer = Writer::new();
            writer.length(64);
            writer.u8(1);
            writer.into_bytes()
        };
        let mut reader = Reader::new(&bytes);
        assert!(reader.bytes().is_err());
    }

    #[test]
    fn text_that_is_not_utf8_is_refused() {
        let bytes = {
            let mut writer = Writer::new();
            writer.bytes(&[0xFF, 0xFE]);
            writer.into_bytes()
        };
        let mut reader = Reader::new(&bytes);
        assert_eq!(
            reader.str().expect_err("not UTF-8").to_string(),
            "the entry is corrupt: a string is not UTF-8"
        );
    }
}
