use std::collections::HashMap;
use std::sync::Arc;

use salsa::{Durability, Setter};
use seal_symbol::Interner;
use seal_vfs::FileId;

use crate::{Parse, compiler};

#[allow(missing_docs)]
pub(crate) mod input {
    use std::sync::Arc;

    /// The source text of one file, as the analysis sees it.
    ///
    /// The input stores only text, not its path or version: identity is
    /// [`FileId`](seal_vfs::FileId), and the text is what queries depend on.
    /// Writing the same text twice still starts a revision, so the server only
    /// writes when [`seal_vfs::ChangedFile::text_changed`] is set.
    #[salsa::input]
    pub struct FileText {
        /// The effective text of the file.
        #[returns(ref)]
        pub text: Arc<str>,
    }
}

pub use input::FileText;

/// The analysis database interface shared by every query.
///
/// Queries depend on this trait, not on [`RootDatabase`], so a test can supply
/// a database with extra instrumentation without changing the query graph.
#[salsa::db]
pub trait Db: salsa::Database {
    /// Returns the process-wide symbol table.
    ///
    /// The table is monotonic: a symbol, once interned, resolves for the life
    /// of the process. Sharing one table across files and revisions keeps
    /// identifier equality cheap and does not weaken incrementality, because
    /// the table is only appended to.
    fn symbols(&self) -> &Arc<Interner>;
}

/// The language server's analysis database.
///
/// Cloning is cheap and yields an immutable snapshot for a worker. The main
/// loop owns the original and is the only writer.
#[salsa::db]
#[derive(Clone, Default)]
pub struct RootDatabase {
    storage: salsa::Storage<Self>,
    files: HashMap<FileId, FileText>,
    symbols: Arc<Interner>,
}

#[salsa::db]
impl salsa::Database for RootDatabase {}

#[salsa::db]
impl Db for RootDatabase {
    fn symbols(&self) -> &Arc<Interner> {
        &self.symbols
    }
}

/// Parses one file.
///
/// `no_eq` is correct here: the parse is a pure function of the input text, so
/// two executions with the same text always produce the same tree, and skipping
/// the structural comparison avoids walking a large tree on every keystroke.
#[salsa::tracked(no_eq, returns(clone))]
pub(crate) fn parse_file(db: &dyn Db, file: FileText) -> Arc<Parse> {
    salsa::Database::unwind_if_revision_cancelled(db);
    compiler::parse_text(file.text(db), Arc::clone(db.symbols()))
}

impl RootDatabase {
    /// Creates an empty database with a fresh symbol table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the text of a file, creating its input on first use.
    ///
    /// Returns `true` when the input was created.
    pub fn set_file_text(&mut self, file: FileId, text: Arc<str>) -> bool {
        match self.files.get(&file).copied() {
            Some(input) => {
                input
                    .set_text(self)
                    .with_durability(Durability::LOW)
                    .to(text);
                false
            }
            None => {
                let input = FileText::builder(text)
                    .durability(Durability::LOW)
                    .new(self);
                self.files.insert(file, input);
                true
            }
        }
    }

    /// Removes a file from the database.
    ///
    /// The input stays in salsa's storage until it is reclaimed, but no query
    /// can reach it through this database.
    pub fn remove_file(&mut self, file: FileId) -> bool {
        self.files.remove(&file).is_some()
    }

    /// Returns `true` when the file has an input.
    pub fn has_file(&self, file: FileId) -> bool {
        self.files.contains_key(&file)
    }

    /// Returns the text of a file.
    pub fn text(&self, file: FileId) -> Option<&Arc<str>> {
        self.files.get(&file).map(|input| input.text(self))
    }

    /// Parses a file, or returns `None` when it has no input.
    pub fn parse(&self, file: FileId) -> Option<Arc<Parse>> {
        self.files
            .get(&file)
            .copied()
            .map(|input| parse_file(self, input))
    }

    /// Returns the number of files with an input.
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Unwinds with [`salsa::Cancelled`] when a newer revision started.
    ///
    /// Features call this between expensive steps; the outermost boundary
    /// catches the unwind and reports the request as stale.
    pub fn unwind_if_cancelled(&self) {
        salsa::Database::unwind_if_revision_cancelled(self);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_vfs::{Change, ChangeBatch, FileId, FileState, Vfs, VfsPath};

    use crate::{RootDatabase, Severity};

    fn allocate(count: usize) -> Vec<FileId> {
        let mut batch = ChangeBatch::new();
        for index in 0..count {
            let path = VfsPath::parse(format!("/ws/file{index}.sl")).expect("path parses");
            batch.push(Change::SetFile {
                path,
                state: FileState::Absent,
            });
        }
        Vfs::new()
            .apply(&batch)
            .changed
            .into_iter()
            .map(|file| file.id)
            .collect()
    }

    #[test]
    fn parses_a_clean_file() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func add(a: i32, b: i32) -> i32 { a + b }\n"));
        let parse = db.parse(id).expect("file has an input");
        assert!(parse.diagnostics.is_empty());
        assert_eq!(parse.ast.program().items().len(), 1);
        assert!(parse.is_clean());
    }

    #[test]
    fn partial_input_produces_ranges_inside_the_text() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        let text: Arc<str> = Arc::from("func calculate(");
        db.set_file_text(id, Arc::clone(&text));
        let parse = db.parse(id).expect("file has an input");
        assert!(!parse.diagnostics.is_empty());
        assert!(parse.diagnostics.iter().all(|diagnostic| {
            diagnostic.range.end <= text.len() as u32 && diagnostic.severity == Severity::Error
        }));
        assert!(
            parse
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.is_some())
        );
    }

    #[test]
    fn repeated_reads_of_the_same_revision_reuse_the_value() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func main() {}\n"));
        let first = db.parse(id).expect("text");
        let second = db.parse(id).expect("text");
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn editing_one_file_does_not_reparse_another() {
        let mut db = RootDatabase::new();
        let files = allocate(2);
        let first = files[0];
        let second = files[1];
        db.set_file_text(first, Arc::from("func a() {}\n"));
        db.set_file_text(second, Arc::from("func b() {}\n"));
        let before = db.parse(first).expect("text");

        db.set_file_text(second, Arc::from("func b() { 1 + 2; }\n"));
        let after = db.parse(first).expect("text");
        assert!(Arc::ptr_eq(&before, &after));
    }

    #[test]
    fn editing_a_file_produces_a_new_parse() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func a() {}\n"));
        let before = db.parse(id).expect("text");
        db.set_file_text(id, Arc::from("func a( {}\n"));
        let after = db.parse(id).expect("text");
        assert!(!Arc::ptr_eq(&before, &after));
        assert!(!after.diagnostics.is_empty());
    }

    #[test]
    fn removing_a_file_removes_its_analysis() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func a() {}\n"));
        assert!(db.has_file(id));
        assert!(db.remove_file(id));
        assert!(!db.has_file(id));
        assert!(db.parse(id).is_none());
        assert!(db.text(id).is_none());
    }

    #[test]
    fn symbol_names_resolve_from_the_shared_table() {
        let mut db = RootDatabase::new();
        let files = allocate(1);
        let id = files[0];
        db.set_file_text(id, Arc::from("func calculate() {}\n"));
        let parse = db.parse(id).expect("text");
        let item = &parse.ast.item(parse.ast.program().items()[0]);
        let seal_ast::ItemKind::Func(function) = &item.kind else {
            panic!("expected a function");
        };
        assert_eq!(parse.symbol_name(function.name), "calculate");
    }
}
