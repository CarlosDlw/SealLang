//! Concurrency and batching tests for per-view host slots.

use std::sync::mpsc;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use seal_ide_db::Db;
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

use crate::{AnalysisHost, CancellationToken, Edition, Package, PackageFile, Project};

fn path(value: &str) -> VfsPath {
    VfsPath::parse(value).expect("path parses")
}

fn open(host: &mut AnalysisHost, path: &VfsPath, text: &str, version: i32) -> FileId {
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text: Arc::from(text),
        version,
    });
    let change = host.vfs().apply(&batch);
    let id = change.vfs.file_id(path).expect("path was just registered");
    host.apply_vfs_change(&change);
    id
}

fn open_batch(host: &mut AnalysisHost, files: &[(&VfsPath, &str, i32)]) -> Vec<FileId> {
    let mut batch = ChangeBatch::new();
    for (path, text, version) in files {
        batch.push(Change::SetOverlay {
            path: (*path).clone(),
            text: Arc::from(*text),
            version: *version,
        });
    }
    let change = host.vfs().apply(&batch);
    let ids = files
        .iter()
        .map(|(path, _, _)| change.vfs.file_id(path).expect("path was registered"))
        .collect();
    host.apply_vfs_change(&change);
    ids
}

fn project(files: &[FileId]) -> Project {
    Project {
        packages: vec![Package {
            name: "main".to_owned(),
            edition: Edition::CURRENT,
            files: files
                .iter()
                .enumerate()
                .map(|(index, file)| PackageFile {
                    file: *file,
                    primary: index == 0,
                })
                .collect(),
            exposed: vec![Vec::new()],
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
            stdlib: false,
        }],
        primary: 0,
    }
}

fn symbol_names(snapshot: &crate::Analysis, file: FileId) -> Vec<String> {
    snapshot
        .document_symbols(file, &CancellationToken::new())
        .expect("symbols succeed")
        .into_iter()
        .map(|symbol| symbol.name)
        .collect()
}

fn two_view_host() -> (AnalysisHost, FileId, FileId) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let base_path = path("/ws/base.sl");
    let test_path = path("/ws/test.sl");
    let base = open(
        &mut host,
        &base_path,
        "public func base() -> i32 { 1 }\n",
        1,
    );
    let test = open(
        &mut host,
        &test_path,
        "public func test() -> i32 { 2 }\n",
        1,
    );
    host.set_projects(vec![project(&[base]), project(&[test])])
        .expect("both views are valid");
    (host, base, test)
}

#[test]
fn a_blocked_view_does_not_block_apply_or_another_view() {
    let (mut host, base, test) = two_view_host();
    let slot = host.test_slot(0);
    let blocked = slot.block_for_test();

    // Creating a handle and applying input must never wait on the busy view.
    let old_handle = host.snapshot_handle(base);
    let test_handle = host.snapshot_handle(test);
    let base_path = path("/ws/base.sl");
    let revision_before = host.revision();
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: base_path,
        text: Arc::from("public func changed() -> i32 { 3 }\n"),
        version: 2,
    });
    let change = host.vfs().apply(&batch);
    host.apply_vfs_change(&change);
    assert_eq!(host.revision(), revision_before + 1);

    // The blocked view's worker waits inside the slot, while view 1 answers.
    let done = Arc::new(Barrier::new(2));
    let (sender, receiver) = mpsc::channel();
    let worker_barrier = Arc::clone(&done);
    let worker_handle = old_handle.clone();
    let worker = std::thread::spawn(move || {
        worker_barrier.wait();
        let snapshot = worker_handle.snapshot();
        sender.send(snapshot).expect("test receives snapshot");
    });
    done.wait();
    let test_snapshot = test_handle.snapshot();
    assert_eq!(test_snapshot.stamp().view, 1);
    assert_eq!(symbol_names(&test_snapshot, test), vec!["test".to_owned()]);
    drop(test_snapshot);
    assert!(
        receiver.try_recv().is_err(),
        "the busy view's worker must still be waiting on its slot"
    );

    drop(blocked);
    let old_snapshot = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("the released worker finishes");
    worker.join().expect("worker joins");
    assert_eq!(old_snapshot.stamp(), old_handle.stamp());
    assert_eq!(
        symbol_names(&old_snapshot, base),
        vec!["base".to_owned()],
        "the handle captures the revision it was created at"
    );
    assert_ne!(old_snapshot.stamp(), host.analysis_stamp(0));
    // Salsa 0.28 needs the previous snapshot dropped before the next write in
    // the same view; D6 moves generated refresh off writes, while this slice
    // keeps the boundary at the snapshot.
    drop(old_snapshot);
    let fresh = host.snapshot_handle(base).snapshot();
    assert_eq!(
        symbol_names(&fresh, base),
        vec!["changed".to_owned()],
        "the next snapshot catches up to the new input"
    );
}

#[test]
fn multi_file_batch_increments_revision_once_and_snapshot_sees_all_changes() {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let first_path = path("/ws/first.sl");
    let second_path = path("/ws/second.sl");
    let ids = open_batch(
        &mut host,
        &[
            (&first_path, "public func first() -> i32 { 1 }\n", 1),
            (&second_path, "public func second() -> i32 { 2 }\n", 1),
        ],
    );
    host.set_projects(vec![project(&ids)])
        .expect("the project is valid");
    let handle = host.snapshot_handle(ids[0]);
    assert_eq!(symbol_names(&handle.snapshot(), ids[0]), vec!["first"]);
    assert_eq!(symbol_names(&handle.snapshot(), ids[1]), vec!["second"]);

    let revision_before = host.revision();
    let new_ids = open_batch(
        &mut host,
        &[
            (&first_path, "public func first_edited() -> i32 { 1 }\n", 2),
            (
                &second_path,
                "public func second_edited() -> i32 { 2 }\n",
                2,
            ),
        ],
    );
    assert_eq!(new_ids, ids);
    assert_eq!(
        host.revision(),
        revision_before + 1,
        "one logical batch creates one revision"
    );
    let snapshot = host.snapshot_handle(ids[0]).snapshot();
    assert_eq!(symbol_names(&snapshot, ids[0]), vec!["first_edited"]);
    assert_eq!(symbol_names(&snapshot, ids[1]), vec!["second_edited"]);
}

#[test]
fn release_rejects_stale_results_and_rematerializes_safely() {
    let (mut host, base, test) = two_view_host();
    let old_handle = host.snapshot_handle(test);
    let old_snapshot = old_handle.snapshot();
    assert_eq!(old_snapshot.stamp().view, 1);
    assert!(host.view_loaded(1));

    assert!(host.release_view(1));
    assert!(!host.view_loaded(1));
    let released_stamp = host.analysis_stamp(1);
    assert_ne!(
        released_stamp.view_generation,
        old_handle.stamp().view_generation,
        "release bumps the view generation"
    );
    assert_ne!(released_stamp, old_handle.stamp());

    // A stale handle answers from its captured generation without reinstalling
    // the old database in the slot.
    let stale = old_handle.snapshot();
    assert_eq!(stale.stamp(), old_handle.stamp());
    assert!(!host.view_loaded(1));

    // Edits while released are picked up by the next materialized snapshot.
    let test_path = path("/ws/test.sl");
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: test_path,
        text: Arc::from("public func remade() -> i32 { 4 }\n"),
        version: 2,
    });
    let change = host.vfs().apply(&batch);
    host.apply_vfs_change(&change);

    let rebuilt_handle = host.snapshot_handle(test);
    let rebuilt = rebuilt_handle.snapshot();
    assert!(host.view_loaded(1));
    assert_eq!(
        rebuilt.stamp().view_generation,
        host.analysis_stamp(1).view_generation
    );
    assert_eq!(symbol_names(&rebuilt, test), vec!["remade"]);
    assert_eq!(symbol_names(&rebuilt, base), vec!["base"]);
}

#[test]
fn views_share_the_immutable_file_table_and_symbol_interner() {
    let (host, _base, _test) = two_view_host();
    let base = host.snapshot_view(0);
    let other = host.snapshot_view(1);
    let base_files = base
        .database()
        .workspace_files()
        .expect("the base view has an input table");
    let other_files = other
        .database()
        .workspace_files()
        .expect("the test view has an input table");
    assert!(
        Arc::ptr_eq(&base_files, &other_files),
        "views share the immutable workspace file table"
    );
    assert!(
        Arc::ptr_eq(Db::symbols(base.database()), Db::symbols(other.database())),
        "views share the symbol interner"
    );
}

#[test]
fn releasing_a_busy_view_is_non_blocking_and_cleans_up_on_next_snapshot() {
    let (mut host, base, test) = two_view_host();
    let materialized = host.snapshot_view(1);
    assert_eq!(materialized.stamp().view, 1);
    let slot = host.test_slot(1);
    let blocked = slot.block_for_test();
    assert!(host.release_view(1));
    assert!(!host.view_loaded(1));
    drop(blocked);

    let handle = host.snapshot_handle(test);
    let snapshot = handle.snapshot();
    assert!(host.view_loaded(1));
    assert_eq!(symbol_names(&snapshot, test), vec!["test"]);
    assert_eq!(symbol_names(&snapshot, base), vec!["base"]);
}
