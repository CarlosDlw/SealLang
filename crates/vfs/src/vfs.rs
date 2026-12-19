use std::collections::HashMap;
use std::collections::btree_map::{BTreeMap, Entry as MapEntry};
use std::fmt;
use std::sync::{Arc, OnceLock};

use crate::{
    Change, ChangeBatch, ChangedFile, FileId, FileState, LineIndex, Overlay, VfsChange, VfsPath,
};

/// An immutable snapshot of file identity and text.
///
/// Clone an `Arc<Vfs>` to let a worker read a frozen world. [`Vfs::apply`]
/// produces the next snapshot and leaves this one untouched.
pub struct Vfs {
    by_path: Arc<HashMap<VfsPath, FileId>>,
    files: FilePages,
    next_id: u32,
}

/// Files stored in copy-on-write pages.
///
/// Applying a batch clones only the page of each changed file, so an immutable
/// snapshot keeps its own page pointers while the next snapshot shares every
/// untouched page.
const FILE_PAGE: usize = 256;

#[derive(Clone)]
struct FilePages {
    pages: Vec<Arc<Vec<Option<Arc<FileEntry>>>>>,
    len: usize,
}

impl FilePages {
    fn new() -> Self {
        Self {
            pages: Vec::new(),
            len: 0,
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn get(&self, id: usize) -> Option<&Arc<FileEntry>> {
        let page = id / FILE_PAGE;
        let slot = id % FILE_PAGE;
        self.pages.get(page)?.get(slot)?.as_ref()
    }

    fn set(&mut self, id: usize, entry: Option<Arc<FileEntry>>) {
        let page = id / FILE_PAGE;
        let slot = id % FILE_PAGE;
        while self.pages.len() <= page {
            self.pages.push(Arc::new(vec![None; FILE_PAGE]));
        }
        let pages = Arc::make_mut(&mut self.pages[page]);
        pages[slot] = entry;
        self.len = self.len.max(id + 1);
    }
}

struct FileEntry {
    path: VfsPath,
    disk: FileState,
    overlay: Option<Overlay>,
    line_index: OnceLock<Arc<LineIndex>>,
}

impl FileEntry {
    fn text(&self) -> Option<&Arc<str>> {
        self.overlay
            .as_ref()
            .map(|overlay| &overlay.text)
            .or_else(|| self.disk.text())
    }
}

impl Vfs {
    /// Creates an empty snapshot.
    pub fn new() -> Self {
        Self {
            by_path: Arc::new(HashMap::new()),
            files: FilePages::new(),
            next_id: 0,
        }
    }

    /// Applies a batch atomically and returns the next snapshot.
    pub fn apply(&self, batch: &ChangeBatch) -> VfsChange {
        let mut by_path = Arc::clone(&self.by_path);
        let mut files = self.files.clone();
        let mut next_id = self.next_id;
        let mut changed: BTreeMap<FileId, ChangedFile> = BTreeMap::new();
        let mut ignored = Vec::new();

        for change in batch.changes() {
            match change {
                Change::SetFile { path, state } => {
                    let id = intern(path, &mut by_path, &mut files, &mut next_id);
                    let entry = files
                        .get(id.as_usize())
                        .unwrap_or_else(|| unreachable!("an interned path always has an entry"));
                    let old_text = entry.text().cloned();
                    let replacement = Arc::new(FileEntry {
                        path: path.clone(),
                        disk: state.clone(),
                        overlay: entry.overlay.clone(),
                        line_index: OnceLock::new(),
                    });
                    let new_text = replacement.text().cloned();
                    files.set(id.as_usize(), Some(replacement));
                    record(&mut changed, id, path, old_text, new_text);
                }
                Change::SetOverlay {
                    path,
                    text,
                    version,
                } => {
                    let id = intern(path, &mut by_path, &mut files, &mut next_id);
                    let entry = files
                        .get(id.as_usize())
                        .unwrap_or_else(|| unreachable!("an interned path always has an entry"));
                    if let Some(current) = entry.overlay.as_ref() {
                        if *version <= current.version {
                            ignored.push(id);
                            continue;
                        }
                    }
                    let old_text = entry.text().cloned();
                    let replacement = Arc::new(FileEntry {
                        path: path.clone(),
                        disk: entry.disk.clone(),
                        overlay: Some(Overlay::from_shared(Arc::clone(text), *version)),
                        line_index: OnceLock::new(),
                    });
                    let new_text = replacement.text().cloned();
                    files.set(id.as_usize(), Some(replacement));
                    record(&mut changed, id, path, old_text, new_text);
                }
                Change::CloseOverlay { path } => {
                    let Some(&id) = by_path.get(path) else {
                        continue;
                    };
                    let entry = files
                        .get(id.as_usize())
                        .unwrap_or_else(|| unreachable!("an interned path always has an entry"));
                    if entry.overlay.is_none() {
                        continue;
                    }
                    let old_text = entry.text().cloned();
                    let replacement = Arc::new(FileEntry {
                        path: path.clone(),
                        disk: entry.disk.clone(),
                        overlay: None,
                        line_index: OnceLock::new(),
                    });
                    let new_text = replacement.text().cloned();
                    files.set(id.as_usize(), Some(replacement));
                    record(&mut changed, id, path, old_text, new_text);
                }
            }
        }

        let vfs = Arc::new(Self {
            by_path,
            files,
            next_id,
        });
        VfsChange {
            vfs,
            changed: changed.into_values().collect(),
            ignored,
        }
    }

    /// Returns the id assigned to a path, if it was ever mentioned.
    pub fn file_id(&self, path: &VfsPath) -> Option<FileId> {
        self.by_path.get(path).copied()
    }

    /// Returns the path of a file.
    pub fn path(&self, id: FileId) -> Option<&VfsPath> {
        self.entry(id).map(|entry| &entry.path)
    }

    /// Returns the effective text: the overlay when open, otherwise the disk
    /// text.
    pub fn text(&self, id: FileId) -> Option<&Arc<str>> {
        self.entry(id).and_then(FileEntry::text)
    }

    /// Returns the disk-layer state.
    pub fn disk_state(&self, id: FileId) -> Option<&FileState> {
        self.entry(id).map(|entry| &entry.disk)
    }

    /// Returns the overlay of an open document.
    pub fn overlay(&self, id: FileId) -> Option<&Overlay> {
        self.entry(id).and_then(|entry| entry.overlay.as_ref())
    }

    /// Returns the version of an open document.
    pub fn overlay_version(&self, id: FileId) -> Option<i32> {
        self.overlay(id).map(|overlay| overlay.version)
    }

    /// Returns `true` when the document is open in the editor.
    pub fn is_open(&self, id: FileId) -> bool {
        self.overlay(id).is_some()
    }

    /// Returns the line index of a file, building it on first use.
    pub fn line_index(&self, id: FileId) -> Option<Arc<LineIndex>> {
        let entry = self.entry(id)?;
        if let Some(index) = entry.line_index.get() {
            return Some(Arc::clone(index));
        }
        let text = entry.text()?;
        let index = LineIndex::new(Arc::clone(text)).ok()?;
        let index = Arc::new(index);
        let _ = entry.line_index.set(Arc::clone(&index));
        Some(index)
    }

    /// Returns the number of ids ever allocated.
    pub fn file_count(&self) -> u32 {
        self.files.len() as u32
    }

    /// Returns the ids of the documents open in the editor.
    ///
    /// A document keeps its overlay even when it leaves the project model, so
    /// this is how a reader of the model finds the files that must stay
    /// analyzable from their unsaved text.
    pub fn open_files(&self) -> impl Iterator<Item = FileId> + '_ {
        self.files
            .pages
            .iter()
            .enumerate()
            .flat_map(|(page_index, page)| {
                page.iter().enumerate().filter_map(move |(slot, entry)| {
                    let entry = entry.as_ref()?;
                    entry.overlay.as_ref()?;
                    let id = page_index * FILE_PAGE + slot;
                    Some(FileId::from_raw(id as u32))
                })
            })
    }

    /// Returns every file with effective text, in id order.
    ///
    /// The analysis builds one immutable input table from this iterator, so a
    /// loaded workspace closes over the same effective texts the VFS snapshot
    /// exposes, including unsaved overlays.
    pub fn loaded_files(&self) -> impl Iterator<Item = (FileId, &Arc<str>)> + '_ {
        self.files
            .pages
            .iter()
            .enumerate()
            .flat_map(|(page_index, page)| {
                page.iter().enumerate().filter_map(move |(slot, entry)| {
                    let entry = entry.as_ref()?;
                    let text = entry.text()?;
                    let id = page_index * FILE_PAGE + slot;
                    Some((FileId::from_raw(id as u32), text))
                })
            })
    }

    /// Returns the number of open documents.
    pub fn open_document_count(&self) -> usize {
        self.open_files().count()
    }

    fn entry(&self, id: FileId) -> Option<&FileEntry> {
        self.files.get(id.as_usize()).map(Arc::as_ref)
    }
}

impl Default for Vfs {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Vfs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vfs")
            .field("files", &self.files.len())
            .field("open_documents", &self.open_document_count())
            .finish()
    }
}

fn intern(
    path: &VfsPath,
    by_path: &mut Arc<HashMap<VfsPath, FileId>>,
    files: &mut FilePages,
    next_id: &mut u32,
) -> FileId {
    if let Some(&id) = by_path.get(path) {
        return id;
    }
    let id = FileId::from_raw(*next_id);
    *next_id = next_id
        .checked_add(1)
        .unwrap_or_else(|| panic!("file id space exhausted"));
    Arc::make_mut(by_path).insert(path.clone(), id);
    files.set(
        id.as_usize(),
        Some(Arc::new(FileEntry {
            path: path.clone(),
            disk: FileState::Absent,
            overlay: None,
            line_index: OnceLock::new(),
        })),
    );
    id
}

fn record(
    changed: &mut BTreeMap<FileId, ChangedFile>,
    id: FileId,
    path: &VfsPath,
    old_text: Option<Arc<str>>,
    new_text: Option<Arc<str>>,
) {
    let text_changed = !same_text(old_text.as_ref(), new_text.as_ref());
    match changed.entry(id) {
        MapEntry::Vacant(slot) => {
            slot.insert(ChangedFile {
                id,
                path: path.clone(),
                text: new_text,
                text_changed,
            });
        }
        MapEntry::Occupied(mut slot) => {
            let entry = slot.get_mut();
            entry.text = new_text;
            entry.text_changed |= text_changed;
        }
    }
}

fn same_text(left: Option<&Arc<str>>, right: Option<&Arc<str>>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => Arc::ptr_eq(left, right) || left.as_ref() == right.as_ref(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(index: usize) -> VfsPath {
        VfsPath::parse(format!("/ws/file{index}.sl")).expect("the path parses")
    }

    #[test]
    fn editing_one_file_shares_untouched_pages_and_the_path_index() {
        let paths: Vec<VfsPath> = (0..600).map(path).collect();
        let mut batch = ChangeBatch::new();
        for (index, path) in paths.iter().enumerate() {
            batch.push(Change::SetOverlay {
                path: path.clone(),
                text: Arc::from(format!("func f{index}() {{}}\n")),
                version: 1,
            });
        }
        let first = Vfs::new().apply(&batch);
        assert!(first.vfs.files.pages.len() > 2);
        let first_path_index = Arc::as_ptr(&first.vfs.by_path);

        let mut edit = ChangeBatch::new();
        edit.push(Change::SetOverlay {
            path: paths[10].clone(),
            text: Arc::from("func changed() {}\n"),
            version: 2,
        });
        let second = first.vfs.apply(&edit);
        assert_eq!(
            Arc::as_ptr(&second.vfs.by_path),
            first_path_index,
            "an existing path does not clone the path index"
        );
        assert!(
            Arc::ptr_eq(&first.vfs.files.pages[1], &second.vfs.files.pages[1]),
            "an untouched page is shared with the previous snapshot"
        );
        assert!(
            Arc::ptr_eq(&first.vfs.files.pages[2], &second.vfs.files.pages[2]),
            "the last page is shared too"
        );
        assert!(
            !Arc::ptr_eq(&first.vfs.files.pages[0], &second.vfs.files.pages[0]),
            "the changed page is copied on write"
        );
        let changed = second
            .vfs
            .file_id(&paths[10])
            .expect("the path keeps its id");
        let untouched = second
            .vfs
            .file_id(&paths[500])
            .expect("the path keeps its id");
        assert_eq!(
            &**second.vfs.text(changed).expect("text"),
            "func changed() {}\n"
        );
        assert_eq!(&**first.vfs.text(changed).expect("text"), "func f10() {}\n");
        assert_eq!(
            &**second.vfs.text(untouched).expect("text"),
            "func f500() {}\n"
        );
        assert_eq!(second.vfs.open_document_count(), 600);
        assert_eq!(second.vfs.open_files().count(), 600);

        let mut add = ChangeBatch::new();
        add.push(Change::SetOverlay {
            path: path(600),
            text: Arc::from("func added() {}\n"),
            version: 1,
        });
        let third = second.vfs.apply(&add);
        assert_ne!(
            Arc::as_ptr(&third.vfs.by_path),
            first_path_index,
            "a new path updates the index"
        );
        assert!(Arc::ptr_eq(
            &second.vfs.files.pages[0],
            &third.vfs.files.pages[0]
        ));
        let added = third
            .vfs
            .file_id(&path(600))
            .expect("the new path is indexed");
        assert_eq!(&**third.vfs.text(added).expect("text"), "func added() {}\n");
        assert_eq!(third.vfs.file_count(), 601);
        assert_eq!(
            &**second.vfs.text(changed).expect("text"),
            "func changed() {}\n"
        );
    }
}
