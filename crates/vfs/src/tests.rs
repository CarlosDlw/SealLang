use std::sync::Arc;

use crate::{
    Change, ChangeBatch, EditError, FileState, LineIndex, PathError, PositionEncoding, TextRange,
    Vfs, VfsPath, splice,
};

fn path(value: &str) -> VfsPath {
    VfsPath::parse(value).expect("path parses")
}

fn index(text: &str) -> LineIndex {
    LineIndex::new(Arc::from(text)).expect("text fits the offset space")
}

#[test]
fn normalizes_dot_and_dot_dot_components() {
    assert_eq!(path("/ws/./src/../a.sl").as_str(), "/ws/a.sl");
    assert_eq!(path("/ws/src/sub/../../a.sl").as_str(), "/ws/a.sl");
    assert_eq!(path("/../../a.sl").as_str(), "/a.sl");
    assert_eq!(path("/").as_str(), "/");
    assert_eq!(path("/ws/").as_str(), "/ws");
}

#[test]
fn rejects_relative_and_empty_paths() {
    assert_eq!(
        VfsPath::parse("src/a.sl"),
        Err(PathError::Relative("src/a.sl".to_owned()))
    );
    assert_eq!(VfsPath::parse(""), Err(PathError::Empty));
    assert_eq!(VfsPath::parse("/a\0b"), Err(PathError::Nul));
}

#[test]
fn converts_file_uris() {
    let decoded = VfsPath::from_uri("file:///tmp/a%20b.sl").expect("file URI");
    assert_eq!(decoded.as_str(), "/tmp/a b.sl");
    assert_eq!(
        VfsPath::from_uri("untitled:Untitled-1"),
        Err(PathError::NotFileUri("untitled".to_owned()))
    );
    let uri = decoded.to_uri().expect("path is representable");
    assert!(uri.ends_with("/tmp/a%20b.sl"), "unexpected URI {uri}");
}

#[test]
fn reports_parent_and_file_name() {
    let file = path("/ws/src/a.sl");
    assert_eq!(
        file.parent().map(|path| path.as_str().to_owned()),
        Some("/ws/src".to_owned())
    );
    assert_eq!(file.file_name(), Some("a.sl"));
    assert_eq!(path("/").parent(), None);
    assert_eq!(path("/").file_name(), None);
    assert_eq!(
        path("/ws").parent().map(|path| path.as_str().to_owned()),
        Some("/".to_owned())
    );
}

#[test]
fn containment_respects_component_boundaries() {
    let root = path("/a/b");
    assert!(path("/a/b/c.sl").is_within(&root));
    assert!(path("/a/b").is_within(&root));
    assert!(!path("/a/bc.sl").is_within(&root));
    assert!(path("/anything").is_within(&path("/")));
}

#[test]
fn ascii_positions_round_trip() {
    let index = index("abc\ndef\n");
    assert_eq!(index.line_count(), 3);
    assert_eq!(index.position(0, PositionEncoding::Utf8), (0, 0));
    assert_eq!(index.position(2, PositionEncoding::Utf8), (0, 2));
    assert_eq!(index.position(4, PositionEncoding::Utf8), (1, 0));
    assert_eq!(index.offset(1, 2, PositionEncoding::Utf8), 6);
    assert_eq!(
        index.offset(9, 99, PositionEncoding::Utf8),
        index.line_end(2)
    );
}

#[test]
fn utf16_counts_surrogates_and_clamps_inside_characters() {
    let text = "a\u{e9}\u{1f600}b\n";
    let index = index(text);
    assert_eq!(index.position(1, PositionEncoding::Utf16), (0, 1));
    assert_eq!(index.position(2, PositionEncoding::Utf16), (0, 1));
    assert_eq!(index.position(3, PositionEncoding::Utf16), (0, 2));
    assert_eq!(index.position(5, PositionEncoding::Utf16), (0, 2));
    assert_eq!(index.position(7, PositionEncoding::Utf16), (0, 4));
    assert_eq!(index.offset(0, 3, PositionEncoding::Utf16), 3);
    assert_eq!(index.offset(0, 4, PositionEncoding::Utf16), 7);
    assert_eq!(index.offset(0, 5, PositionEncoding::Utf16), 8);
}

#[test]
fn utf32_counts_scalar_values() {
    let index = index("a\u{e9}\u{1f600}b\n");
    assert_eq!(index.position(7, PositionEncoding::Utf32), (0, 3));
    assert_eq!(index.offset(0, 3, PositionEncoding::Utf32), 7);
    assert_eq!(index.offset(0, 2, PositionEncoding::Utf32), 3);
}

#[test]
fn crlf_excludes_the_carriage_return() {
    let index = index("ab\r\ncd");
    assert_eq!(index.line_count(), 2);
    assert_eq!(index.line_end(0), 2);
    assert_eq!(index.offset(0, 99, PositionEncoding::Utf8), 2);
    assert_eq!(index.position(4, PositionEncoding::Utf16), (1, 0));
    assert_eq!(index.offset(1, 1, PositionEncoding::Utf8), 5);
}

#[test]
fn empty_and_trailing_newline_texts_are_valid() {
    let empty = index("");
    assert_eq!(empty.line_count(), 1);
    assert_eq!(empty.offset(0, 5, PositionEncoding::Utf16), 0);
    assert_eq!(empty.position(999, PositionEncoding::Utf16), (0, 0));

    let trailing = index("a\n");
    assert_eq!(trailing.line_count(), 2);
    assert_eq!(trailing.offset(1, 0, PositionEncoding::Utf8), 2);
    assert_eq!(trailing.position(2, PositionEncoding::Utf32), (1, 0));
}

#[test]
fn splices_only_valid_character_boundaries() {
    assert_eq!(
        splice("abcdef", TextRange::new(1, 3), "XY").expect("valid range"),
        "aXYdef"
    );
    assert_eq!(
        splice("abcdef", TextRange::new(6, 6), "!").expect("append"),
        "abcdef!"
    );
    assert_eq!(
        splice("abcdef", TextRange::new(1, 9), "x"),
        Err(EditError::OutOfBounds)
    );
    assert_eq!(
        splice("\u{e9}", TextRange::new(1, 2), "x"),
        Err(EditError::NotCharBoundary)
    );
}

fn set_file(path: &VfsPath, text: &str) -> Change {
    Change::SetFile {
        path: path.clone(),
        state: FileState::loaded(text),
    }
}

fn open(path: &VfsPath, text: &str, version: i32) -> Change {
    Change::SetOverlay {
        path: path.clone(),
        text: Arc::from(text),
        version,
    }
}

#[test]
fn overlay_wins_over_disk_and_closing_reveals_disk() {
    let file = path("/ws/a.sl");
    let mut batch = ChangeBatch::new();
    batch.push(set_file(&file, "disk"));
    let change = Vfs::new().apply(&batch);
    let id = change.vfs.file_id(&file).expect("file registered");
    assert_eq!(&**change.vfs.text(id).expect("loaded"), "disk");
    assert!(change.changed[0].text_changed);

    let mut batch = ChangeBatch::new();
    batch.push(open(&file, "editor", 2));
    let change = change.vfs.apply(&batch);
    assert_eq!(&**change.vfs.text(id).expect("overlay"), "editor");
    assert!(change.changed[0].text_changed);

    let mut batch = ChangeBatch::new();
    batch.push(set_file(&file, "new disk"));
    let change = change.vfs.apply(&batch);
    assert_eq!(&**change.vfs.text(id).expect("overlay"), "editor");
    assert!(!change.changed[0].text_changed);
    assert!(change.vfs.is_open(id));

    let mut batch = ChangeBatch::new();
    batch.push(Change::CloseOverlay { path: file.clone() });
    let change = change.vfs.apply(&batch);
    assert_eq!(&**change.vfs.text(id).expect("disk"), "new disk");
    assert!(change.changed[0].text_changed);
    assert_eq!(change.vfs.file_id(&file), Some(id));
}

#[test]
fn stale_overlay_versions_are_ignored() {
    let file = path("/ws/a.sl");
    let mut batch = ChangeBatch::new();
    batch.push(open(&file, "newer", 3));
    let change = Vfs::new().apply(&batch);
    let id = change.vfs.file_id(&file).expect("file registered");

    let mut batch = ChangeBatch::new();
    batch.push(open(&file, "older", 2));
    let change = change.vfs.apply(&batch);
    assert_eq!(change.ignored, vec![id]);
    assert!(change.changed.is_empty());
    assert_eq!(&**change.vfs.text(id).expect("text"), "newer");
}

#[test]
fn one_batch_reports_each_file_once_with_final_text() {
    let file = path("/ws/a.sl");
    let mut batch = ChangeBatch::new();
    batch.push(set_file(&file, "one"));
    batch.push(set_file(&file, "two"));
    batch.push(set_file(&file, "three"));
    let change = Vfs::new().apply(&batch);
    assert_eq!(change.changed.len(), 1);
    let changed = &change.changed[0];
    assert_eq!(&**changed.text.as_ref().expect("text"), "three");
    assert!(changed.text_changed);
}

#[test]
fn absent_files_keep_their_identity() {
    let file = path("/ws/a.sl");
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetFile {
        path: file.clone(),
        state: FileState::Absent,
    });
    let change = Vfs::new().apply(&batch);
    let id = change.vfs.file_id(&file).expect("id allocated");
    assert!(change.changed[0].text.is_none());

    let mut batch = ChangeBatch::new();
    batch.push(set_file(&file, "back"));
    let change = change.vfs.apply(&batch);
    assert_eq!(change.vfs.file_id(&file), Some(id));
    assert_eq!(&**change.vfs.text(id).expect("text"), "back");
}

#[test]
fn snapshots_are_independent() {
    let file = path("/ws/a.sl");
    let mut batch = ChangeBatch::new();
    batch.push(set_file(&file, "first"));
    let first = Vfs::new().apply(&batch);
    let id = first.vfs.file_id(&file).expect("id");

    let mut batch = ChangeBatch::new();
    batch.push(set_file(&file, "second"));
    let second = first.vfs.apply(&batch);

    assert_eq!(&**first.vfs.text(id).expect("text"), "first");
    assert_eq!(&**second.vfs.text(id).expect("text"), "second");
}

#[test]
fn line_index_is_shared_across_snapshots_for_untouched_files() {
    let a = path("/ws/a.sl");
    let b = path("/ws/b.sl");
    let mut batch = ChangeBatch::new();
    batch.push(set_file(&a, "a\n"));
    batch.push(set_file(&b, "b\n"));
    let first = Vfs::new().apply(&batch);
    let a_id = first.vfs.file_id(&a).expect("a");
    let b_id = first.vfs.file_id(&b).expect("b");
    let a_index = first.vfs.line_index(a_id).expect("index");
    let b_index = first.vfs.line_index(b_id).expect("index");

    let mut batch = ChangeBatch::new();
    batch.push(set_file(&b, "changed\n"));
    let second = first.vfs.apply(&batch);
    assert!(Arc::ptr_eq(
        &a_index,
        &second.vfs.line_index(a_id).expect("index")
    ));
    assert!(!Arc::ptr_eq(
        &b_index,
        &second.vfs.line_index(b_id).expect("index")
    ));
}

#[test]
fn from_bytes_rejects_non_utf8_and_oversized_files() {
    assert!(matches!(
        FileState::from_bytes(&[0xff, 0xfe], 10),
        FileState::Unreadable { .. }
    ));
    assert!(matches!(
        FileState::from_bytes(b"01234567890", 4),
        FileState::TooLarge { .. }
    ));
    assert!(FileState::from_bytes(b"ok", 4).is_loaded());
}
