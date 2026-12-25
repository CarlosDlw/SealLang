//! Coverage of the hover model over the language example corpus.
//!
//! Every declaration in `examples/` is opened as its own package and hovered at
//! its selection range. The test also covers every keyword token. An example
//! may lower partially because it imports a module this fixture does not
//! install, so the contract here is the syntactic declaration model and the
//! static language catalog, which must answer regardless of inference.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_ide::{
    AnalysisHost, CancellationToken, Edition, HoverKind, Package, PackageFile, Project,
};
use seal_lexer::keyword_token;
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

#[test]
fn every_associated_constant_declaration_has_a_canonical_hover() {
    const SOURCE: &str = "public trait Limit {\n    /// The largest value.\n    const MAX: i32;\n    const MIN: i32 = 0;\n}\n\npublic struct Counter { public hits: i32 }\n\nimpl Limit for Counter {\n    const MAX: i32 = 42;\n}\n\nimpl Counter {\n    const SIZE: usize = 7;\n}\n\nfunc read<T: Limit>() -> i32 { T::MAX + T::MIN }\n\nfunc main() -> i32 { Counter::MAX + Counter::SIZE as i32 }\n";
    let (host, file) = host(SOURCE);
    let analysis = host.snapshot();
    let cancel = CancellationToken::new();

    for (needle, value) in [
        ("MAX: i32;", None),
        ("MIN: i32 = 0", Some("0")),
        ("MAX: i32 = 42", Some("42")),
        ("SIZE: usize", Some("7")),
        ("MAX + Counter::SIZE", Some("42")),
        ("MAX + T::MIN", None),
    ] {
        let offset = SOURCE.find(needle).expect("the needle is in the fixture") as u32;
        let hover = analysis
            .hover(file, offset, &cancel)
            .expect("analysis succeeds")
            .unwrap_or_else(|| panic!("{needle} hovers"));
        assert_eq!(hover.kind, HoverKind::AssociatedConst, "{needle}");
        assert_eq!(
            hover.facts.first(),
            Some(&seal_ide::HoverFact::Kind(HoverKind::AssociatedConst)),
            "{needle}"
        );
        assert!(
            hover
                .signature
                .as_ref()
                .is_some_and(|signature| signature.text.starts_with("const ")),
            "{needle} keeps the declaration prefix: {hover:?}"
        );
        let found = hover.facts.iter().find_map(|fact| match fact {
            seal_ide::HoverFact::Value(text) => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(found, value, "{needle}: {hover:?}");
    }

    let documented = analysis
        .hover(
            file,
            SOURCE.find("MAX: i32;").expect("the fixture") as u32,
            &cancel,
        )
        .expect("analysis succeeds")
        .expect("the declaration hovers");
    assert!(
        documented
            .docs
            .as_ref()
            .is_some_and(|docs| docs.markdown.contains("largest value")),
        "{documented:?}"
    );
}

#[test]
fn every_example_declaration_and_keyword_has_a_canonical_hover() {
    let mut declarations = 0usize;
    let mut keywords = 0usize;
    let mut kinds = Vec::new();
    let cancel = CancellationToken::new();

    for path in examples() {
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        let (host, file) = host(&source);
        let analysis = host.snapshot();
        let symbols = analysis
            .document_symbols(file, &cancel)
            .expect("analysis succeeds");
        assert!(!symbols.is_empty(), "{} has declarations", path.display());

        for symbol in &symbols {
            let hover = analysis
                .hover(file, symbol.selection_range.start, &cancel)
                .unwrap_or_else(|error| {
                    panic!(
                        "{} `{}` was cancelled: {error:?}",
                        path.display(),
                        symbol.name
                    )
                })
                .unwrap_or_else(|| {
                    panic!(
                        "{} `{}` at {} has no hover",
                        path.display(),
                        symbol.name,
                        symbol.selection_range.start
                    )
                });
            assert_eq!(
                hover.range,
                symbol.selection_range,
                "{} `{}` selects its name",
                path.display(),
                symbol.name
            );
            assert!(
                hover.signature.is_some(),
                "{} `{}` keeps a declaration signature",
                path.display(),
                symbol.name
            );
            assert!(
                !hover.headline.is_empty(),
                "{} `{}` has a headline",
                path.display(),
                symbol.name
            );
            assert!(
                hover.facts.iter().any(
                    |fact| matches!(fact, seal_ide::HoverFact::Kind(kind) if *kind == hover.kind)
                ),
                "{} `{}` carries its kind fact",
                path.display(),
                symbol.name
            );
            declarations += 1;
            if !kinds.contains(&hover.kind) {
                kinds.push(hover.kind);
            }
        }

        let map = Arc::new(SourceMap::new());
        let id = map
            .add_file(FileName::virtual_name("example.sl"), source.clone())
            .expect("the source registers");
        let dcx = DiagCtxt::new(Box::new(Recording::default()), Arc::clone(&map));
        let interner = Interner::new();
        let registered = map.file(id).expect("the file exists");
        let lexed = seal_lexer::lex(&registered, &dcx, &interner);
        for token in &lexed.tokens {
            let Some(spelling) = token.kind.spelling() else {
                continue;
            };
            if keyword_token(spelling).is_none() {
                continue;
            }
            let offset = token.span.lo().to_u32();
            let hover = analysis
                .hover(file, offset, &cancel)
                .expect("analysis succeeds")
                .unwrap_or_else(|| {
                    panic!(
                        "{} keyword `{spelling}` at {offset} has no hover",
                        path.display()
                    )
                });
            // An exact token usually selects the language catalog, but a
            // keyword inside an expression or an impl header selects the
            // smallest expression or the enclosing declaration. The contract
            // here is that the corpus never falls through to `None`.
            assert!(
                hover.facts.iter().any(
                    |fact| matches!(fact, seal_ide::HoverFact::Kind(kind) if *kind == hover.kind)
                ),
                "{} keyword `{spelling}` carries its kind fact",
                path.display()
            );
            keywords += 1;
        }
    }

    assert!(
        declarations > 500,
        "the corpus has declarations: {declarations}"
    );
    assert!(keywords > 1_000, "the corpus has keywords: {keywords}");
    for expected in [
        HoverKind::Function,
        HoverKind::Struct,
        HoverKind::Enum,
        HoverKind::Trait,
        HoverKind::Const,
        HoverKind::Static,
        HoverKind::TypeAlias,
    ] {
        assert!(
            kinds.contains(&expected),
            "the corpus covers {expected:?}: {kinds:?}"
        );
    }
}

#[test]
fn destructured_bindings_hover_with_their_binding_mode() {
    let source = "struct Point { x: i32, y: bool }\n\
func main(point: Point) {\n\
    let Point { x, ref y } = point;\n\
    x;\n\
    y;\n\
}\n";
    let (host, file) = host(source);
    let analysis = host.snapshot();
    let cancel = CancellationToken::new();

    let x = analysis
        .hover(
            file,
            source.find("x;").expect("the use is present") as u32,
            &cancel,
        )
        .expect("analysis succeeds")
        .expect("x hovers");
    assert_eq!(x.kind, HoverKind::Local);
    assert!(x.facts.iter().any(|fact| matches!(
        fact,
        seal_ide::HoverFact::BindingMode(mode) if mode.label() == "by value"
    )));

    let y = analysis
        .hover(
            file,
            source.find("y;").expect("the use is present") as u32,
            &cancel,
        )
        .expect("analysis succeeds")
        .expect("y hovers");
    assert_eq!(y.kind, HoverKind::Local);
    assert!(y.facts.iter().any(|fact| matches!(
        fact,
        seal_ide::HoverFact::BindingMode(mode) if mode.label() == "by shared borrow"
    )));
}
