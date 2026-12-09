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
    files: Arc<Vec<Option<Arc<FileEntry>>>>,
    next_id: u32,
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
            files: Arc::new(Vec::new()),
            next_id: 0,
        }
    }

    /// Applies a batch atomically and returns the next snapshot.
    pub fn apply(&self, batch: &ChangeBatch) -> VfsChange {
        let mut by_path_arc = Arc::clone(&self.by_path);
        let by_path = Arc::make_mut(&mut by_path_arc);
        let mut files_arc = Arc::clone(&self.files);
        let files = Arc::make_mut(&mut files_arc);
        let mut next_id = self.next_id;
        let mut changed: BTreeMap<FileId, ChangedFile> = BTreeMap::new();
        let mut ignored = Vec::new();

        for change in batch.changes() {
            match change {
                Change::SetFile { path, state } => {
                    let id = intern(path, by_path, files, &mut next_id);
                    let entry = files[id.as_usize()]
                        .as_ref()
                        .unwrap_or_else(|| unreachable!("an interned path always has an entry"));
                    let old_text = entry.text().cloned();
                    let replacement = Arc::new(FileEntry {
                        path: path.clone(),
                        disk: state.clone(),
                        overlay: entry.overlay.clone(),
                        line_index: OnceLock::new(),
                    });
                    let new_text = replacement.text().cloned();
                    files[id.as_usize()] = Some(replacement);
                    record(&mut changed, id, path, old_text, new_text);
                }
                Change::SetOverlay {
                    path,
                    text,
                    version,
                } => {
                    let id = intern(path, by_path, files, &mut next_id);
                    let entry = files[id.as_usize()]
                        .as_ref()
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
                    files[id.as_usize()] = Some(replacement);
                    record(&mut changed, id, path, old_text, new_text);
                }
                Change::CloseOverlay { path } => {
                    let Some(&id) = by_path.get(path) else {
                        continue;
                    };
                    let entry = files[id.as_usize()]
                        .as_ref()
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
                    files[id.as_usize()] = Some(replacement);
                    record(&mut changed, id, path, old_text, new_text);
                }
            }
        }

        let vfs = Arc::new(Self {
            by_path: by_path_arc,
            files: files_arc,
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
        self.files.iter().enumerate().filter_map(|(index, entry)| {
            let entry = entry.as_ref()?;
            entry
                .overlay
                .is_some()
                .then(|| FileId::from_raw(index as u32))
        })
    }

    /// Returns the number of open documents.
    pub fn open_document_count(&self) -> usize {
        self.files
            .iter()
            .filter_map(|entry| entry.as_ref())
            .filter(|entry| entry.overlay.is_some())
            .count()
    }

    fn entry(&self, id: FileId) -> Option<&FileEntry> {
        self.files.get(id.as_usize())?.as_deref()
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
    by_path: &mut HashMap<VfsPath, FileId>,
    files: &mut Vec<Option<Arc<FileEntry>>>,
    next_id: &mut u32,
) -> FileId {
    if let Some(&id) = by_path.get(path) {
        return id;
    }
    let id = FileId::from_raw(*next_id);
    *next_id = next_id
        .checked_add(1)
        .unwrap_or_else(|| panic!("file id space exhausted"));
    by_path.insert(path.clone(), id);
    while files.len() <= id.as_usize() {
        files.push(None);
    }
    files[id.as_usize()] = Some(Arc::new(FileEntry {
        path: path.clone(),
        disk: FileState::Absent,
        overlay: None,
        line_index: OnceLock::new(),
    }));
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
