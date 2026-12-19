//! Tests for the workspace input and the derived file queries.

use std::sync::Arc;

use seal_vfs::{Change, ChangeBatch, FileId, FileState, Vfs, VfsPath};

use crate::RootDatabase;
use crate::project::{Package, PackageFile, Project};

fn allocate(count: usize) -> Vec<FileId> {
    let mut batch = ChangeBatch::new();
    for index in 0..count {
        let path = VfsPath::parse(format!("/ws/workspace{index}.sl")).expect("path parses");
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

fn project(files: &[FileId]) -> Project {
    Project {
        packages: vec![Package {
            name: "main".to_owned(),
            edition: seal_version::Edition::CURRENT,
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
            cfg: seal_hir::CfgEnvironment::default(),
            prelude: None,
            stdlib: false,
        }],
        primary: 0,
    }
}

#[test]
fn one_batch_applies_all_files_in_one_workspace_revision() {
    let files = allocate(2);
    let first = files[0];
    let second = files[1];
    let mut db = RootDatabase::from_workspace(None, Vec::new()).expect("an empty workspace starts");
    let workspace = db.workspace_input().expect("the workspace is installed");
    let changed = db.apply_file_batch(&[
        (first, Some(Arc::from("func first() {}\n"))),
        (second, Some(Arc::from("func second() {}\n"))),
    ]);
    assert!(changed, "both files land in the batch");
    assert!(
        db.workspace_input() == Some(workspace),
        "one batch mutates one workspace input"
    );
    assert_eq!(db.file_count(), 2);
    assert_eq!(db.text(first).as_deref(), Some("func first() {}\n"));
    assert_eq!(db.text(second).as_deref(), Some("func second() {}\n"));
    let first_parse = db.parse(first).expect("the first file parses");
    let second_parse = db.parse(second).expect("the second file parses");

    let changed = db.apply_file_batch(&[(second, Some(Arc::from("func second_changed() {}\n")))]);
    assert!(changed);
    assert!(
        Arc::ptr_eq(&first_parse, &db.parse(first).expect("still parses")),
        "editing another file leaves the parse entry valid"
    );
    assert!(
        !Arc::ptr_eq(
            &second_parse,
            &db.parse(second).expect("the edited file parses")
        ),
        "editing a file produces its new parse"
    );
    assert!(
        db.workspace_input() == Some(workspace),
        "the workspace input handle stays stable across text batches"
    );
}

#[test]
fn applying_the_same_text_is_a_no_op() {
    let files = allocate(1);
    let file = files[0];
    let mut db = RootDatabase::from_workspace(None, Vec::new()).expect("an empty workspace starts");
    let text: Arc<str> = Arc::from("func stable() {}\n");
    assert!(db.apply_file_batch(&[(file, Some(Arc::clone(&text)))]));
    let parse = db.parse(file).expect("the file parses");
    assert!(!db.apply_file_batch(&[(file, Some(text))]));
    assert!(Arc::ptr_eq(
        &parse,
        &db.parse(file).expect("the parse stays valid")
    ));
    assert!(!db.set_file_text(file, Arc::from("func stable() {}\n")));
    assert!(db.remove_file(file));
    assert!(!db.remove_file(file));
    assert_eq!(db.file_count(), 0);
}

#[test]
fn a_combined_model_and_file_batch_is_atomic_and_validates_first() {
    let files = allocate(2);
    let first = files[0];
    let second = files[1];
    let first_model = project(&[first]);
    let second_model = project(&[second]);
    let mut db = RootDatabase::from_sources(
        first_model,
        [
            (first, Arc::from("func first() {}\n")),
            (second, Arc::from("func old_second() {}\n")),
        ],
    )
    .expect("the initial workspace starts");
    let before_workspace = db.workspace_input().expect("the workspace is installed");
    let invalid = Project {
        packages: Vec::new(),
        primary: 0,
    };
    assert!(
        db.apply_batch(Some(invalid), &[(first, None)]).is_err(),
        "an invalid model rejects the whole batch"
    );
    assert_eq!(db.project(), Some(&project(&[first])));
    assert_eq!(db.text(first).as_deref(), Some("func first() {}\n"));

    let changed = db
        .apply_batch(
            Some(second_model.clone()),
            &[
                (first, Some(Arc::from("func first() {}\n"))),
                (second, Some(Arc::from("func second() {}\n"))),
            ],
        )
        .expect("the combined batch applies");
    assert!(changed);
    assert_eq!(db.project(), Some(&second_model));
    assert_eq!(db.text(first).as_deref(), Some("func first() {}\n"));
    assert_eq!(db.text(second).as_deref(), Some("func second() {}\n"));
    assert!(
        db.workspace_input() != Some(before_workspace),
        "a combined model and file update installs one new workspace input"
    );
}
