//! Coverage of the inlay hint model over the language example corpus.
//!
//! Every example is opened as its own project. The contract is structural:
//! offsets are in bounds, labels are single-line and bounded by the model, no
//! duplicate `(offset, label)` remains, and the corpus exercises all categories.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use seal_ide::{
    AnalysisHost, CancellationToken, Edition, InlayHintCategory, Package, PackageFile, Project,
};
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

fn examples() -> Vec<PathBuf> {
    fn walk(directory: &Path, found: &mut Vec<PathBuf>) {
        let mut entries = std::fs::read_dir(directory)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", directory.display()))
            .map(|entry| entry.expect("a directory entry").path())
            .collect::<Vec<_>>();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "sl") {
                found.push(path);
            }
        }
    }

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut found = Vec::new();
    walk(&root, &mut found);
    assert!(found.len() > 70, "the example corpus is present");
    found
}

fn host(source: &str) -> (AnalysisHost, FileId) {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let path = VfsPath::parse("/ws/example.sl").expect("path parses");
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text: Arc::from(source),
        version: 1,
    });
    let change = host.vfs().apply(&batch);
    let file = change.vfs.file_id(&path).expect("the path is registered");
    host.apply_vfs_change(&change);
    host.set_project(Project {
        packages: vec![Package {
            name: "example".to_owned(),
            edition: Edition::CURRENT,
            files: vec![PackageFile {
                file,
                primary: true,
            }],
            exposed: vec![Vec::new()],
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
            stdlib: false,
        }],
        primary: 0,
    })
    .expect("the project is valid");
    (host, file)
}

#[test]
fn every_example_has_valid_and_categorized_inlay_hints() {
    let cancel = CancellationToken::new();
    let mut categories = Vec::new();
    let mut total = 0usize;

    for path in examples() {
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        let (host, file) = host(&source);
        let result = host
            .snapshot()
            .inlay_hints(file, &cancel)
            .unwrap_or_else(|error| panic!("{} was cancelled: {error:?}", path.display()))
            .unwrap_or_else(|| panic!("{} has text", path.display()));
        assert!(
            result.complete,
            "{} has a complete package result",
            path.display()
        );

        let mut previous_offset = 0u32;
        let mut previous_key = None;
        for hint in &result.hints {
            assert!(
                hint.offset as usize <= source.len(),
                "{} has an in-bounds hint at {}",
                path.display(),
                hint.offset
            );
            assert!(
                hint.offset >= previous_offset,
                "{} has hints in source order",
                path.display()
            );
            previous_offset = hint.offset;
            assert!(
                !hint.label.contains(['\r', '\n', '\t']),
                "{} has a single-line label: {:?}",
                path.display(),
                hint.label
            );
            assert!(
                !hint.label.contains("<error>") && !hint.label.contains("TyKind"),
                "{} has no internal type sentinel: {:?}",
                path.display(),
                hint.label
            );
            let key = (hint.offset, hint.label.clone());
            assert!(
                previous_key.as_ref() != Some(&key),
                "{} has no duplicate hint at {key:?}",
                path.display()
            );
            previous_key = Some(key);
            if !categories.contains(&hint.category) {
                categories.push(hint.category);
            }
            total += 1;
        }
    }

    assert!(total > 500, "the corpus produces hints: {total}");
    for expected in [
        InlayHintCategory::Type,
        InlayHintCategory::Parameter,
        InlayHintCategory::Generic,
        InlayHintCategory::Return,
    ] {
        assert!(
            categories.contains(&expected),
            "the corpus covers {expected:?}: {categories:?}"
        );
    }
}
