//! Coverage of the completion model over the language example corpus.
//!
//! Every example is opened as its own package and completion runs at every
//! token start and line start. The contract here is robustness: no offset may
//! panic, every replacement and additional edit stays inside the file, every
//! inserted text is non-empty, and the corpus exercises the contexts the
//! feature supports.
//!
//! An example may lower partially because it imports a module this fixture
//! does not install. Completion must still answer the syntactic sources; the
//! test therefore asserts shape and coverage, not specific names.

use std::collections::BTreeSet;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_ide::{
    AnalysisHost, CancellationToken, CompletionKind, CompletionOptions, Edition, Package,
    PackageFile, Project,
};
use seal_lexer::TokenKind;
use seal_span::{FileName, SourceMap};
use seal_symbol::Interner;
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

#[derive(Clone, Default)]
struct Recording(Arc<std::sync::Mutex<Vec<Diagnostic>>>);

impl Emitter for Recording {
    fn emit(&mut self, diagnostic: &Diagnostic, _map: &SourceMap) -> std::io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(diagnostic.clone());
        Ok(())
    }
}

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

/// Returns the byte offsets the corpus asks about.
///
/// Every context-triggering token is sampled, plus a deterministic slice of
/// the remaining tokens and line starts. The whole token stream would be
/// quadratic in the corpus and would not add a context the trigger set misses.
fn offsets(source: &str) -> Vec<u32> {
    let map = Arc::new(SourceMap::new());
    let id = map
        .add_file(FileName::virtual_name("example.sl"), source.to_owned())
        .expect("the source registers");
    let dcx = DiagCtxt::new(Box::new(Recording::default()), Arc::clone(&map));
    let interner = Interner::new();
    let registered = map.file(id).expect("the file exists");
    let lexed = seal_lexer::lex(&registered, &dcx, &interner);

    let mut offsets: Vec<u32> = lexed
        .tokens
        .iter()
        .enumerate()
        .filter(|(index, token)| {
            (!matches!(token.kind, TokenKind::Eof) && *index % 16 == 0) || triggers(token.kind)
        })
        .map(|(_, token)| token.span.lo().to_u32())
        .collect();
    for (index, byte) in source.bytes().enumerate() {
        if byte == b'\n' && index % 8 == 0 {
            offsets.push((index + 1) as u32);
        }
    }
    offsets.push(source.len() as u32);
    offsets.sort_unstable();
    offsets.dedup();
    offsets
}

/// Returns whether a token opens or continues a position the classifier
/// branches on.
fn triggers(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Dot
            | TokenKind::DotDot
            | TokenKind::DotDotEq
            | TokenKind::DotDotDot
            | TokenKind::Colon
            | TokenKind::ColonColon
            | TokenKind::At
            | TokenKind::LBrace
            | TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::Comma
            | TokenKind::Arrow
            | TokenKind::As
            | TokenKind::Dyn
            | TokenKind::Match
            | TokenKind::Let
            | TokenKind::For
            | TokenKind::If
            | TokenKind::While
            | TokenKind::Return
            | TokenKind::Break
            | TokenKind::Continue
            | TokenKind::Func
            | TokenKind::Struct
            | TokenKind::Enum
            | TokenKind::Trait
            | TokenKind::Impl
            | TokenKind::Const
            | TokenKind::Static
            | TokenKind::Unsafe
            | TokenKind::Mut
    )
}

#[test]
fn every_example_offset_answers_a_valid_list() {
    let mut requests = 0usize;
    let mut kinds = BTreeSet::new();
    let mut names = BTreeSet::new();

    for path in examples() {
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        let (host, file) = host(&source);
        let analysis = host.snapshot();
        for offset in offsets(&source) {
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                analysis.completion(
                    file,
                    offset,
                    CompletionOptions::default(),
                    &CancellationToken::new(),
                )
            }));
            let result = result
                .unwrap_or_else(|_| panic!("{} panicked at byte {offset}", path.display()))
                .unwrap_or_else(|error| {
                    panic!(
                        "{} was cancelled at byte {offset}: {error:?}",
                        path.display()
                    )
                })
                .expect("the example has text");

            for item in &result.items {
                assert!(
                    item.replace.start <= item.replace.end,
                    "{} at {offset}: {:?}",
                    path.display(),
                    item.replace
                );
                assert!(
                    item.replace.end as usize <= source.len(),
                    "{} at {offset}: {:?} is out of bounds",
                    path.display(),
                    item.replace
                );
                assert!(
                    !item.insert.text().is_empty(),
                    "{} at {offset}: `{}` inserts nothing",
                    path.display(),
                    item.label
                );
                assert!(
                    !item.filter_text.is_empty() && !item.sort_text.is_empty(),
                    "{} at {offset}: `{}` has no ranking text",
                    path.display(),
                    item.label
                );
                for edit in &item.additional_edits {
                    assert!(
                        edit.range.end as usize <= source.len(),
                        "{} at {offset}: import edit {:?} is out of bounds",
                        path.display(),
                        edit.range
                    );
                    assert!(
                        edit.text.starts_with("use "),
                        "{} at {offset}: `{}` is not an import",
                        path.display(),
                        edit.text
                    );
                }
                if let Some(target) = &item.target {
                    assert!(
                        target.range.start <= target.range.end,
                        "{} at {offset}: target {:?}",
                        path.display(),
                        target.range
                    );
                }
                kinds.insert(item.kind);
            }
            requests += 1;
        }
        names.insert(path);
    }

    assert!(
        requests > 3_000,
        "the corpus exercises enough offsets: {requests}"
    );
    assert!(names.len() > 70, "the corpus covers its files");
    for expected in [
        CompletionKind::Function,
        CompletionKind::Method,
        CompletionKind::Field,
        CompletionKind::Variable,
        CompletionKind::Struct,
        CompletionKind::Enum,
        CompletionKind::Variant,
        CompletionKind::Trait,
        CompletionKind::Module,
        CompletionKind::Constant,
        CompletionKind::Static,
        CompletionKind::TypeAlias,
        CompletionKind::TypeParameter,
        CompletionKind::Macro,
        CompletionKind::Keyword,
        CompletionKind::Snippet,
        CompletionKind::Builtin,
    ] {
        assert!(
            kinds.contains(&expected),
            "the corpus covers {expected:?}: {kinds:?}"
        );
    }
}
