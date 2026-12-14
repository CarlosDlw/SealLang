//! The file table of one entry.
//!
//! A span is a file-local byte range, so an entry that stores a span must say
//! which file it belongs to in a way that outlives the session. A file id does
//! not: it is the position of the file in this session's registration order. The
//! table therefore stores a file's display name, its content hash and its length,
//! and the decoder matches all three against the files this build registered.
//!
//! Matching all three is what makes a span safe. The name alone would accept a
//! file that was edited since; the hash alone would accept a copy under another
//! path. A file that is not there is [`super::Error::MissingFile`], and the whole
//! entry is a miss: half of an expansion's spans pointing into one file and half
//! into another is not a result anyone can use.

use seal_hash::Fingerprint;
use seal_span::{FileId, SourceMap, Span};

use super::Error;
use super::wire::{Reader, Writer};

/// One file as the entry names it.
struct FileEntry {
    /// The file registered in this session.
    id: FileId,
    /// The name the file was registered under when the entry was written.
    name: String,
    /// The hash of the file's text.
    digest: Fingerprint,
    /// The length of the file's text in bytes.
    len: u32,
}

/// The files one entry refers to, numbered in the order they are first used.
#[derive(Default)]
pub(super) struct Files {
    entries: Vec<FileEntry>,
}

impl Files {
    /// Returns the table index of `file`, adding it when it is new.
    pub(super) fn index(&mut self, file: FileId, source_map: &SourceMap) -> Result<u32, Error> {
        if let Some(position) = self.entries.iter().position(|entry| entry.id == file) {
            return Ok(position as u32);
        }
        let source = source_map
            .file(file)
            .ok_or(Error::UnknownFile(file.index()))?;
        let name = source.name().to_string();
        let entry = FileEntry {
            id: file,
            name,
            digest: source.content_hash(),
            len: source.text().len() as u32,
        };
        self.entries.push(entry);
        Ok((self.entries.len() - 1) as u32)
    }

    /// Returns how many files the table holds.
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// The files one entry refers to, resolved in the current session.
#[derive(Debug)]
pub(super) struct FileTable {
    ids: Vec<FileId>,
}

impl FileTable {
    /// Reads a table and resolves every file against `source_map`.
    pub(super) fn read(bytes: &[u8], source_map: &SourceMap) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes);
        let count = reader.length()?;
        super::check_count(&reader, count, 24)?;
        // One scan of the session's files answers every entry: a build registers
        // thousands of files, and a table per entry names a handful of them.
        let registered = source_map.files();
        let mut ids = Vec::with_capacity(count);
        for _ in 0..count {
            let name = reader.str()?;
            let digest = Fingerprint::from_u128(reader.u128()?);
            let len = reader.u32()?;
            let id = registered
                .iter()
                .find(|(_, file)| {
                    file.name().to_string() == name
                        && file.content_hash() == digest
                        && file.text().len() as u32 == len
                })
                .map(|(id, _)| *id)
                .ok_or_else(|| Error::MissingFile(name.to_owned()))?;
            ids.push(id);
        }
        if !reader.at_end() {
            return Err(Error::Corrupt("the file table has trailing bytes"));
        }
        Ok(Self { ids })
    }

    /// Returns the file at `index`.
    pub(super) fn file(&self, index: u32) -> Result<FileId, Error> {
        self.ids
            .get(index as usize)
            .copied()
            .ok_or(Error::UnknownFile(index))
    }
}

/// Writes a span as its file's table index and its range.
pub(super) fn write_span(
    writer: &mut Writer,
    span: Span,
    files: &mut Files,
    source_map: &SourceMap,
) -> Result<(), Error> {
    writer.u32(files.index(span.file(), source_map)?);
    writer.u32(span.lo().to_u32());
    writer.u32(span.hi().to_u32());
    Ok(())
}

/// Reads a span and validates it against the file it names.
///
/// The range is validated by the source map, which is the only place that knows
/// the file's length and where its character boundaries are. A range that is out
/// of bounds, that ends before it starts, or that cuts a character is refused
/// here: a span the map would not have produced can never become a diagnostic
/// pointing at the wrong bytes.
pub(super) fn read_span(
    reader: &mut Reader<'_>,
    files: &FileTable,
    source_map: &SourceMap,
) -> Result<Span, Error> {
    let index = reader.u32()?;
    let lo = reader.u32()?;
    let hi = reader.u32()?;
    let file = files.file(index)?;
    source_map
        .span(file, lo..hi)
        .map_err(|_| Error::Corrupt("a span is not inside its file"))
}

/// Writes the file table of `files`.
pub(super) fn write_table(writer: &mut Writer, files: &Files) {
    writer.length(files.len());
    for entry in &files.entries {
        writer.str(&entry.name);
        writer.u128(entry.digest.as_u128());
        writer.u32(entry.len);
    }
}

/// Returns the bytes of the file table after every file an entry uses is named.
#[cfg(test)]
pub(super) fn table_bytes(files: &Files) -> Vec<u8> {
    let mut writer = Writer::new();
    write_table(&mut writer, files);
    writer.into_bytes()
}

#[cfg(test)]
mod tests {
    use seal_span::{FileId, FileName, SourceMap};

    use super::FileTable;
    use super::Files;

    fn map() -> (SourceMap, FileId, FileId) {
        let map = SourceMap::new();
        let first = map
            .add_file(FileName::real("a.sl"), "func a() {}".to_owned())
            .expect("a file");
        let second = map
            .add_file(FileName::virtual_name("generated"), "struct S;".to_owned())
            .expect("a file");
        (map, first, second)
    }

    #[test]
    fn a_file_is_named_once_however_often_it_is_used() {
        let (map, first, second) = map();
        let mut files = Files::default();
        let one = files.index(first, &map).expect("a file");
        let again = files.index(first, &map).expect("a file");
        let two = files.index(second, &map).expect("a file");
        assert_eq!(one, 0);
        assert_eq!(again, 0);
        assert_eq!(two, 1);
    }

    #[test]
    fn a_table_resolves_to_the_files_this_build_registered() {
        let (source_map, _, second) = map();
        let mut files = Files::default();
        files.index(second, &source_map).expect("a file");
        let bytes = super::table_bytes(&files);
        let table = FileTable::read(&bytes, &source_map).expect("a table");
        assert_eq!(table.file(0).expect("a file"), second);
        assert!(table.file(1).is_err());
    }

    #[test]
    fn a_file_that_this_build_does_not_have_is_refused() {
        let (source_map, first, _) = map();
        let mut files = Files::default();
        files.index(first, &source_map).expect("a file");
        let bytes = super::table_bytes(&files);
        let other = SourceMap::new();
        other
            .add_file(FileName::real("b.sl"), "func b() {}".to_owned())
            .expect("a file");
        let error = FileTable::read(&bytes, &other).expect_err("the file is not there");
        assert_eq!(
            error.to_string(),
            "the entry was written against `a.sl`, which is not in this build"
        );
    }

    #[test]
    fn a_file_with_the_same_name_and_another_content_is_refused() {
        let (source_map, first, _) = map();
        let mut files = Files::default();
        files.index(first, &source_map).expect("a file");
        let bytes = super::table_bytes(&files);
        let edited = SourceMap::new();
        edited
            .add_file(FileName::real("a.sl"), "func a() { 1 }".to_owned())
            .expect("a file");
        assert!(FileTable::read(&bytes, &edited).is_err());
    }
}
