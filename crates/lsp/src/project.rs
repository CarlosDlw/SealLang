//! Installs the workspace project into the analysis.
//!
//! `seal-workspace` decides what the packages are: it reads manifests, loads
//! the standard library, and describes every file by path. This module only
//! performs the IO policy the server owns: it reads each described file into
//! the VFS, maps the paths to file ids, and converts the description into the
//! analysis input. No manifest, dependency, or package rule lives here.

use std::collections::BTreeSet;

use seal_fs::RealFs;
use seal_ide::{
    AnalysisHost, Dependency, Edition, Package, PackageFile, Prelude, Project, ProjectError,
};
use seal_vfs::{Change, ChangeBatch, FileState, Vfs, VfsPath};
use seal_workspace::Workspace;
use seal_workspace::project::{self, ProjectSources};

use crate::limits::MAX_SOURCE_BYTES;

/// What one install produced.
pub(crate) struct Installed {
    /// The number of packages in the model.
    pub(crate) packages: usize,
    /// The number of files that entered the model.
    pub(crate) files: usize,
    /// Recoverable problems reported by discovery.
    pub(crate) warnings: Vec<String>,
}

/// The files and model descriptions discovered before installation.
///
/// Loading performs discovery and every file read off the dispatcher. The
/// prepared value is immutable and moves to the dispatcher, where installation
/// applies the VFS batch and replaces the model atomically.
pub(crate) struct Prepared {
    /// The source descriptions of every analysis view.
    views: Vec<ProjectSources>,
    /// The disk states of every discovered file.
    batch: ChangeBatch,
    /// Recoverable discovery warnings.
    warnings: Vec<String>,
}

/// Discovers the workspace project and reads its files.
///
/// A file that cannot be read is left out of the model; a package keeps the
/// files it could load. This function never touches the analysis host and is
/// safe to run on the loader actor.
pub(crate) fn load(workspace: &Workspace) -> Prepared {
    let roots: Vec<VfsPath> = workspace
        .roots()
        .iter()
        .map(|root| root.path.clone())
        .collect();
    let views = project::load_views(&RealFs, &roots);
    let warnings = views
        .first()
        .map(|view| view.warnings.clone())
        .unwrap_or_default();
    let mut batch = ChangeBatch::new();
    let mut loaded = BTreeSet::new();
    for view in &views {
        for package in &view.packages {
            for file in &package.files {
                if !loaded.insert(file.path.clone()) {
                    continue;
                }
                let Some(state) = read_state(&file.path) else {
                    continue;
                };
                batch.push(Change::SetFile {
                    path: file.path.clone(),
                    state,
                });
            }
        }
    }
    Prepared {
        views,
        batch,
        warnings,
    }
}

/// Applies one prepared load to the host on the dispatcher.
///
/// The VFS batch is applied once and the model replacement is a single host
/// update. A validation failure leaves the previous model installed.
pub(crate) fn install_prepared(
    host: &mut AnalysisHost,
    prepared: Prepared,
) -> Result<Installed, ProjectError> {
    let Prepared {
        views,
        batch,
        warnings,
    } = prepared;
    let change = host.vfs().apply(&batch);
    let projects: Vec<Project> = views
        .into_iter()
        .map(|view| convert(&change.vfs, view))
        .collect();
    let packages = projects
        .first()
        .map(|project| project.packages.len())
        .unwrap_or(0);
    let files = projects
        .iter()
        .flat_map(|project| project.packages.iter())
        .flat_map(|package| package.files.iter())
        .map(|file| file.file)
        .collect::<BTreeSet<_>>()
        .len();
    host.install_projects(&change, projects)?;
    Ok(Installed {
        packages,
        files,
        warnings,
    })
}

/// Discovers the workspace project and installs it synchronously.
///
/// This is the test-facing helper; the server uses [`load`] on the loader
/// actor and [`install_prepared`] on the dispatcher.
#[cfg(test)]
pub(crate) fn install(
    host: &mut AnalysisHost,
    workspace: &Workspace,
) -> Result<Installed, ProjectError> {
    install_prepared(host, load(workspace))
}

/// Converts discovered sources into the analysis model.
fn convert(vfs: &Vfs, sources: ProjectSources) -> Project {
    let mut packages = Vec::with_capacity(sources.packages.len());
    for package in sources.packages {
        let files: Vec<PackageFile> = package
            .files
            .iter()
            .filter_map(|file| {
                vfs.file_id(&file.path).map(|file_id| PackageFile {
                    file: file_id,
                    primary: file.primary,
                })
            })
            .collect();
        let test = package.test;
        let bench = package.bench;
        let target = package.target;
        let env = package.env;
        let features = package.features;
        let mut converted = Package {
            name: package.name,
            edition: package.edition,
            files,
            exposed: package.exposed,
            dependencies: package
                .dependencies
                .into_iter()
                .map(|dependency| Dependency {
                    alias: dependency.alias,
                    package: dependency.package,
                })
                .collect(),
            cfg: Default::default(),
            prelude: package.prelude.map(|prelude| Prelude {
                package: prelude.package,
                module: prelude.module,
            }),
            stdlib: package.stdlib,
        };
        converted.cfg.test = test;
        converted.cfg.bench = bench;
        converted.cfg.target_os = target.target_os;
        converted.cfg.target_arch = target.target_arch;
        converted.cfg.target_env = target.target_env;
        converted.cfg.pointer_width = target.pointer_width;
        converted.cfg.debug_assertions = target.debug_assertions;
        converted.cfg.env = env;
        converted.cfg.features = features;
        packages.push(converted);
    }
    if packages.is_empty() {
        packages.push(Package {
            name: "root".to_owned(),
            edition: Edition::CURRENT,
            files: Vec::new(),
            exposed: Vec::new(),
            dependencies: Vec::new(),
            cfg: Default::default(),
            prelude: None,
            stdlib: false,
        });
    }
    let primary = sources.primary.min(packages.len() - 1);
    Project { packages, primary }
}

/// Reads a source file into a VFS state, or `None` when it cannot be analyzed.
///
/// Only regular files are read. A directory, FIFO, device, or socket in a
/// workspace must not block the loader or pull unbounded data into memory.
pub(crate) fn read_state(path: &VfsPath) -> Option<FileState> {
    let metadata = std::fs::metadata(path.as_str()).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let bytes = std::fs::read(path.as_str()).ok()?;
    let state = FileState::from_bytes(&bytes, MAX_SOURCE_BYTES);
    state.is_loaded().then_some(state)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use seal_diagnostics::{DiagCtxt, SilentEmitter};
    use seal_ide::{AnalysisHost, CancellationToken};
    use seal_ide_db::{Db, RootDatabase, span_file};
    use seal_lexer::{Lexed, Token, TokenKind};
    use seal_span::{FileName, SourceFile, SourceMap};
    use seal_vfs::{Vfs, VfsPath};
    use seal_workspace::Workspace;

    use super::install;

    static NEXT_SCRATCH: AtomicUsize = AtomicUsize::new(0);

    struct Scratch {
        root: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "seal-lsp-project-{name}-{}-{}",
                std::process::id(),
                NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&root).expect("the scratch directory is created");
            Self { root }
        }

        fn file(&self, relative: &str, text: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("the parent is created");
            }
            std::fs::write(path, text).expect("the file is written");
        }

        fn path(&self, relative: &str) -> VfsPath {
            VfsPath::parse(self.root.join(relative).to_str().expect("UTF-8 path"))
                .expect("the path parses")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn installed_sources_answer_module_scopes() {
        let scratch = Scratch::new("scopes");
        scratch.file("main.sl", "module app;\npublic struct Point { x: i32 }\n");
        scratch.file("util.sl", "module app::util;\nuse app::Point;\n");
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));

        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        install(&mut host, &workspace).expect("the project is valid");
        let project = host.project().expect("a project is installed");
        assert_eq!(project.packages[project.primary].files.len(), 2);

        let main = host
            .vfs()
            .file_id(&scratch.path("main.sl"))
            .expect("main is loaded");
        let scope = host
            .snapshot()
            .module_scope(main, &CancellationToken::new())
            .expect("analysis succeeds")
            .expect("main belongs to a module");
        assert_eq!(scope.path, vec!["app"]);
        assert_eq!(scope.entries[0].name, "Point");

        let util = host
            .vfs()
            .file_id(&scratch.path("util.sl"))
            .expect("util is loaded");
        assert!(
            host.snapshot()
                .header_diagnostics(util, &CancellationToken::new())
                .expect("analysis succeeds")
                .is_empty(),
            "the import resolves against the installed package"
        );
    }

    #[test]
    fn a_test_target_gets_its_own_analysis_view() {
        let scratch = Scratch::new("test-view");
        scratch.file(
            "seal.toml",
            "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\n\
             version = \"0.1.0\"\nedition = \"2026\"\n",
        );
        scratch.file("src/lib.sl", "public func answer() -> i32 { 42 }\n");
        scratch.file(
            "tests/check.sl",
            "@test\nfunc check() {\n  let value: i32 = \"text\";\n}\n",
        );
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));

        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        install(&mut host, &workspace).expect("the project is valid");
        assert_eq!(host.view_count(), 2, "one base view and one test view");

        let base = host.project().expect("the base view is installed");
        let demo = base
            .packages
            .iter()
            .find(|package| !package.stdlib && package.name == "demo")
            .expect("the package is installed");
        assert!(demo.cfg.test, "the base view analyzes test code");

        let check = host
            .vfs()
            .file_id(&scratch.path("tests/check.sl"))
            .expect("the test file is loaded");
        assert_eq!(host.view_of(check), 1);
        let diagnostics = host
            .snapshot_for(check)
            .file_diagnostics(check, &CancellationToken::new())
            .expect("the test view analyzes its file");
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_deref() == Some("E3001")),
            "the test body is type-checked: {diagnostics:?}"
        );
    }

    #[test]
    fn default_features_reach_the_analysis_cfg() {
        let scratch = Scratch::new("features");
        scratch.file(
            "seal.toml",
            "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\n\
             version = \"0.1.0\"\nedition = \"2026\"\n\n\
             [package.features]\ndefault = [\"extra\"]\nextra = []\n\n\
             [package.api]\nexpose = [\"root\", \"support\"]\n",
        );
        scratch.file("src/lib.sl", "public func root() -> i32 { 0 }\n");
        scratch.file(
            "src/support.sl",
            "module support;\npublic func call() -> i32 { ffi::raw() }\n",
        );
        scratch.file(
            "src/ffi/raw.sl",
            "@cfg(feature(\"extra\"))\nmodule ffi;\ninternal func raw() -> i32 { 1 }\n",
        );
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));

        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        install(&mut host, &workspace).expect("the project is valid");
        let project = host.project().expect("a project is installed");
        let demo = project
            .packages
            .iter()
            .find(|package| !package.stdlib && package.name == "demo")
            .expect("the package is installed");
        assert!(
            demo.cfg.features.contains("extra"),
            "the default feature reaches the analysis cfg: {:?}",
            demo.cfg.features
        );
        let support = host
            .vfs()
            .file_id(&scratch.path("src/support.sl"))
            .expect("the module file is loaded");
        let diagnostics = host
            .snapshot()
            .file_diagnostics(support, &CancellationToken::new())
            .expect("analysis succeeds");
        assert!(
            diagnostics.is_empty(),
            "the configured module item resolves: {diagnostics:?}"
        );
    }

    #[test]
    fn unreadable_files_are_skipped_and_empty_roots_are_valid() {
        let scratch = Scratch::new("unreadable");
        scratch.file("main.sl", "func main() {}\n");
        scratch.file("util.sl", "module util;\n");
        let mut workspace = Workspace::new();
        workspace.add_root(scratch.path(""));
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        install(&mut host, &workspace).expect("the project is valid");
        let project = host.project().expect("a project");
        assert_eq!(project.packages[project.primary].files.len(), 2);

        std::fs::remove_file(scratch.root.join("util.sl")).expect("the file is removed");
        install(&mut host, &workspace).expect("a missing file must not fail the model");
        let project = host.project().expect("a project");
        accept_primary_files(project, 1);

        let empty = Scratch::new("empty");
        let mut empty_workspace = Workspace::new();
        empty_workspace.add_root(empty.path(""));
        install(&mut host, &empty_workspace).expect("an empty root is a valid project");
        accept_primary_files(host.project().expect("a project"), 0);
    }

    /// Asserts the primary package holds `expected` files.
    fn accept_primary_files(project: &seal_ide::Project, expected: usize) {
        assert_eq!(project.packages[project.primary].files.len(), expected);
    }

    fn example_roots() -> (PathBuf, Vec<VfsPath>) {
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let examples = std::fs::canonicalize(&examples).expect("the examples directory exists");
        let mut roots = vec![
            VfsPath::parse(examples.to_str().expect("UTF-8 path"))
                .expect("the examples path parses"),
        ];
        fn collect(directory: &Path, roots: &mut Vec<VfsPath>) {
            let Ok(entries) = std::fs::read_dir(directory) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if !path.is_dir() || matches!(name, "target" | "seal" | ".git") {
                    continue;
                }
                if path.join("seal.toml").is_file() {
                    roots.push(
                        VfsPath::parse(path.to_str().expect("UTF-8 path"))
                            .expect("the project path parses"),
                    );
                }
                collect(&path, roots);
            }
        }
        collect(&examples, &mut roots);
        (examples, roots)
    }

    fn lexed(text: &str, file: seal_vfs::FileId) -> Lexed {
        let source = SourceFile::with_id(
            FileName::virtual_name("coverage.sl"),
            text.to_owned(),
            span_file(file),
        )
        .expect("the file is addressable");
        let db = RootDatabase::new();
        let dcx = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::new(SourceMap::new()));
        seal_lexer::lex(&source, &dcx, db.symbols())
    }

    fn is_delimiter(kind: TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::LParen
                | TokenKind::RParen
                | TokenKind::LBrace
                | TokenKind::RBrace
                | TokenKind::LBracket
                | TokenKind::RBracket
                | TokenKind::Comma
                | TokenKind::Semicolon
                | TokenKind::Colon
                | TokenKind::ColonColon
                | TokenKind::Dot
                | TokenKind::DotDotDot
                | TokenKind::Arrow
                | TokenKind::FatArrow
                | TokenKind::Dollar
                | TokenKind::Hash
                | TokenKind::Backtick(_)
                | TokenKind::Lt
                | TokenKind::Gt
                | TokenKind::Shl
                | TokenKind::Shr
        )
    }

    /// Marks the tokens that belong to a macro definition, call, or attribute.
    fn macro_tokens(tokens: &[Token], text: &str) -> Vec<bool> {
        let mut flags = vec![false; tokens.len()];
        let mut groups: Vec<bool> = Vec::new();
        let mut definition = false;
        let mut definition_depth = 0usize;
        for (index, token) in tokens.iter().enumerate() {
            let inside = groups.last().copied().unwrap_or(false);
            let span = token.span;
            let spelling = text
                .get(span.lo().to_u32() as usize..span.hi().to_u32() as usize)
                .unwrap_or_default();
            if spelling == "macro" && !definition {
                definition = true;
                definition_depth = 0;
            }
            if definition {
                flags[index] = true;
                match token.kind {
                    TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                        if token.kind == TokenKind::LBrace {
                            definition_depth += 1;
                        }
                        groups.push(true);
                    }
                    TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                        groups.pop();
                        if token.kind == TokenKind::RBrace {
                            definition_depth = definition_depth.saturating_sub(1);
                            if definition_depth == 0 {
                                definition = false;
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            flags[index] = inside;
            let call = index >= 2
                && tokens[index - 1].kind == TokenKind::Bang
                && matches!(tokens[index - 2].kind, TokenKind::Ident(_) | TokenKind::Gt);
            let previous = index.checked_sub(1).map(|previous| &tokens[previous]);
            let attribute = previous.is_some_and(|token| {
                if token.kind == TokenKind::At {
                    return true;
                }
                let span = token.span;
                text.get(span.lo().to_u32() as usize..span.hi().to_u32() as usize)
                    .is_some_and(|spelling| matches!(spelling, "deprecated" | "cfg"))
            });
            if call {
                flags[index - 2] = true;
                flags[index - 1] = true;
            }
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    groups.push(inside || call || attribute);
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    groups.pop();
                }
                _ => {}
            }
        }
        flags
    }

    #[test]
    fn every_example_token_is_classified_or_explicitly_skipped() {
        let (examples, roots) = example_roots();
        assert!(roots.len() > 1, "the examples have project roots");
        let mut workspace = Workspace::new();
        for root in &roots {
            workspace.add_root(root.clone());
        }
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        install(&mut host, &workspace).expect("the examples install");
        let project = host.project().expect("a project");
        let prefix = examples.to_str().expect("UTF-8 path");
        let cancel = CancellationToken::new();
        let mut files = 0usize;
        let mut checked = 0usize;
        for package in &project.packages {
            for file in &package.files {
                let Some(path) = host.vfs().path(file.file) else {
                    continue;
                };
                if !path.as_str().starts_with(prefix) {
                    continue;
                }
                let Some(text) = host.vfs().text(file.file) else {
                    continue;
                };
                let snapshot = host.snapshot();
                let tokens = snapshot
                    .semantic_tokens(file.file, &cancel)
                    .expect("analysis succeeds")
                    .expect("the file has text");
                let lexed = lexed(text, file.file);
                let mut covered = BTreeSet::new();
                for token in &tokens {
                    covered.insert((token.range.start, token.range.end));
                }
                let macro_tokens = macro_tokens(&lexed.tokens, text);
                for (index, token) in lexed.tokens.iter().enumerate() {
                    checked += 1;
                    if token.kind == TokenKind::Eof {
                        continue;
                    }
                    let range = (token.span.lo().to_u32(), token.span.hi().to_u32());
                    let ident = matches!(token.kind, TokenKind::Ident(_));
                    // The classifier never guesses: an identifier that the
                    // resolver cannot prove stays with the TextMate grammar.
                    // Navigation returning nothing is the explicit test that
                    // the name has no declaration to classify.
                    let unresolved = ident
                        && !macro_tokens[index]
                        && snapshot
                            .definition(file.file, range.0, &cancel)
                            .expect("analysis succeeds")
                            .is_none();
                    let skipped = is_delimiter(token.kind)
                        || token.kind == TokenKind::Error
                        || (ident && macro_tokens[index])
                        || unresolved;
                    assert!(
                        covered.contains(&range) || skipped,
                        "{}: {:?} at {range:?} is neither classified nor skipped",
                        path,
                        token.kind
                    );
                }
                for trivia in &lexed.trivia {
                    checked += 1;
                    let range = (trivia.span.lo().to_u32(), trivia.span.hi().to_u32());
                    assert!(
                        covered.contains(&range),
                        "{}: comment at {range:?} is not classified",
                        path
                    );
                }
                files += 1;
            }
        }
        assert!(files >= 100, "only {files} example files were checked");
        eprintln!("coverage: {checked} tokens in {files} example files");
    }
}
