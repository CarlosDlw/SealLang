//! Documentation resolve for a completion item.
//!
//! Resolve reads the declaring file through the database, renders the docs with
//! the single shared extractor, and caps the payload. It never re-runs the
//! completion pipeline or lowers a package.

use seal_ide_db::RootDatabase;
use seal_vfs::{FileId, TextRange};

use super::metadata;

/// The maximum number of bytes of documentation resolve returns.
pub(crate) const DOCS_LIMIT: usize = 100 * 1024;

/// Returns the documentation of the declaration whose name occupies `range`.
pub(crate) fn resolve(db: &RootDatabase, file: FileId, range: TextRange) -> Option<String> {
    let docs = crate::hover::docs_at_name_range(db, file, range)?;
    Some(metadata::truncate_bytes(&docs, DOCS_LIMIT))
}
