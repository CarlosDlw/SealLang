//! Feature tests on code a macro generated.
//!
//! The fixture is a real package: it loads the shipped standard library, so a
//! `@supermacro` derive compiles against the contract types the library
//! declares. The editor sees the expansion as a document of its own, and the
//! features answer on it exactly as they answer on a written file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use seal_fs::RealFs;
use seal_ide::{
    AnalysisHost, CancellationToken, CompletionOptions, Dependency, HoverFact, Package,
    PackageFile, Prelude, Project,
};
use seal_ide_db::ExpansionFile;
use seal_vfs::{Change, ChangeBatch, FileId, FileState, Vfs, VfsPath};
use seal_workspace::Workspace;
use seal_workspace::project::{self, ProjectSources};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// The largest source file the fixture installs.
const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;

/// The manifest of the fixture package.
const MANIFEST: &str = "\
[project]
name = \"demo\"

[package]
name = \"demo\"
version = \"0.1.0\"
edition = \"2026\"
";

/// A package whose derive adds two methods to `User`.
///
/// `mark_USER` generates one method with a local binding, for hover and inlay
/// hints, and one method that calls it, for goto definition and completion
/// inside a generated body.
const SOURCE: &str = "\
use std::supermacro::DeriveInput;
use std::supermacro::Expansion;
use std::supermacro::ImplBuilder;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::failed;
use std::supermacro::items;
use std::supermacro::ok;

@supermacro(form = derive, capabilities(emit))
func mark_USER(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  let builder = ImplBuilder::new(quote_text(\"User\"));
  let _ = builder.self_type(quote_text(\"User\"));
  let _ = builder.item(quote_text(\"func probe_USER(self: *User) -> i32 { let value = 7; value }\"));
  let _ = builder.item(quote_text(\"func call_USER(self: *User) -> i32 { self.probe_USER() }\"));
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(_) => { return failed(\"the impl builder refused the output\"); }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@derive(mark_USER)
public struct User { id: i32 }
";

/// A scratch workspace directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-ide-macros-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("src")).expect("the scratch directory is created");
        Self(root)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.0.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("the parent is created");
        }
        std::fs::write(path, text).expect("the file is written");
    }

    fn root(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Installs a workspace with the shipped standard library and returns the
/// host and the fixture's own source file.
fn fixture(name: &str, source: &str) -> (AnalysisHost, FileId) {
    let (host, main, _) = fixture_with(name, source, &[]);
    (host, main)
}

/// Installs a workspace with the shipped standard library and returns the
/// host, `src/lib.sl`, and every extra source file in the order given.
fn fixture_with(
    name: &str,
    source: &str,
    extra: &[(&str, &str)],
) -> (AnalysisHost, FileId, Vec<FileId>) {
    let scratch = Scratch::new(name);
    scratch.write("seal.toml", MANIFEST);
    scratch.write("src/lib.sl", source);
    for (relative, text) in extra {
        scratch.write(&format!("src/{relative}"), text);
    }
    let root = VfsPath::parse(scratch.root().to_str().expect("a UTF-8 scratch path"))
        .expect("the path parses");
    let mut workspace = Workspace::new();
    workspace.add_root(root.clone());
    let views = project::load_views(&RealFs, &[root]);
    assert!(
        views[0].warnings.is_empty(),
        "the fixture loads without warnings: {:?}",
        views[0].warnings
    );

    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let mut batch = ChangeBatch::new();
    let mut loaded = std::collections::BTreeSet::new();
    for view in &views {
        for package in &view.packages {
            for file in &package.files {
                if !loaded.insert(file.path.clone()) {
                    continue;
                }
                let bytes = std::fs::read(file.path.as_str()).expect("the source is readable");
                let state = FileState::from_bytes(&bytes, MAX_SOURCE_BYTES);
                assert!(state.is_loaded(), "the source is text");
                batch.push(Change::SetFile {
                    path: file.path.clone(),
                    state,
                });
            }
        }
    }
    let change = host.vfs().apply(&batch);
    host.apply_vfs_change(&change);

    let project = convert(
        &host,
        views.into_iter().next().expect("the base view exists"),
    );
    let demo = project
        .packages
        .iter()
        .find(|package| package.name == "demo")
        .expect("the fixture names its demo package");
    let main = demo
        .files
        .iter()
        .find(|entry| {
            host.vfs()
                .path(entry.file)
                .and_then(|path| path.file_name())
                .is_some_and(|name| name == "lib.sl")
        })
        .or_else(|| demo.files.first())
        .map(|file| file.file)
        .expect("the fixture names its source");
    let extras = extra
        .iter()
        .map(|(relative, _)| {
            let file_name = relative.rsplit('/').next().unwrap_or(relative);
            demo.files
                .iter()
                .find(|entry| {
                    host.vfs()
                        .path(entry.file)
                        .and_then(|path| path.file_name())
                        .is_some_and(|name| name == file_name)
                })
                .map(|file| file.file)
                .unwrap_or_else(|| panic!("the extra fixture file {relative:?} is in the package"))
        })
        .collect();
    host.set_project(project)
        .expect("the fixture project is valid");
    (host, main, extras)
}

/// Converts discovered sources into the analysis model.
fn convert(host: &AnalysisHost, sources: ProjectSources) -> Project {
    let packages: Vec<Package> = sources
        .packages
        .into_iter()
        .map(|package| {
            let files: Vec<PackageFile> = package
                .files
                .iter()
                .filter_map(|entry| {
                    let file = host.vfs().file_id(&entry.path)?;
                    Some(PackageFile {
                        file,
                        primary: entry.primary,
                    })
                })
                .collect();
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
            converted.cfg.test = package.test;
            converted.cfg.bench = package.bench;
            converted
        })
        .collect();
    let primary = sources.primary.min(packages.len().saturating_sub(1));
    Project { packages, primary }
}

/// Returns the generated document that holds `needle`.
fn generated(host: &AnalysisHost, needle: &str) -> (ExpansionFile, String) {
    let analysis = host.snapshot();
    let expansions = analysis.expansions().expect("the project has expansions");
    let file = expansions
        .files()
        .iter()
        .find(|expansion| expansion.text.contains(needle))
        .unwrap_or_else(|| {
            let texts: Vec<&str> = expansions
                .files()
                .iter()
                .map(|expansion| expansion.text.as_ref())
                .collect();
            panic!("no expansion holds {needle:?}; generated: {texts:?}")
        })
        .clone();
    let text = file.text.to_string();
    (file, text)
}

/// Returns the byte offset of `needle` in `text`.
fn offset(text: &str, needle: &str) -> u32 {
    u32::try_from(
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle:?} is in the generated text: {text}")),
    )
    .expect("the generated text is small")
}

/// A package whose derive adds a method with a type error in its body.
///
/// The error lives in the generated document, which no editor can address, so
/// the editor must see it at the call that produced the code.
const BROKEN: &str = "\
use std::supermacro::DeriveInput;
use std::supermacro::Expansion;
use std::supermacro::ImplBuilder;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::failed;
use std::supermacro::items;
use std::supermacro::ok;

@supermacro(form = derive, capabilities(emit))
func mark_USER(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  let builder = ImplBuilder::new(quote_text(\"User\"));
  let _ = builder.self_type(quote_text(\"User\"));
  let _ = builder.item(quote_text(\"func broken_USER(self: *User) -> i32 { let bad: i32 = true; 0 }\"));
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(_) => { return failed(\"the impl builder refused the output\"); }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@derive(mark_USER)
public struct User { id: i32 }
";

/// A package whose derive refuses every item it annotates.
const FAILING: &str = "\
use std::supermacro::DeriveInput;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::failed;

@supermacro(form = derive, capabilities(emit))
func mark_USER(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  failed(\"the derive refused the item\")
}

@derive(mark_USER)
public struct User { id: i32 }

public func answer() -> i32 { 42 }
";

/// Replaces the fixture's source with `text` and applies the revision.
fn edit(host: &mut AnalysisHost, file: FileId, text: &str) {
    edit_at(host, file, text, 2);
}

/// Replaces one fixture file at `version` and applies the revision.
fn edit_at(host: &mut AnalysisHost, file: FileId, text: &str, version: i32) {
    let path = host
        .vfs()
        .path(file)
        .expect("the fixture file has a path")
        .clone();
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path,
        text: Arc::from(text),
        version,
    });
    let change = host.vfs().apply(&batch);
    host.apply_vfs_change(&change);
}

#[test]
fn a_macro_neutral_edit_keeps_the_installed_generated_document() {
    let (mut host, main, extras) = fixture_with(
        "neutral-cache",
        SOURCE,
        &[("helpers.sl", "public func helper() -> i32 { 1 }\n")],
    );
    let helper = extras[0];
    let initial = host.snapshot();
    let before = initial.expansions().expect("the project answers");
    assert_eq!(before.files().len(), 1, "{before:?}");
    let document = before.files()[0].clone();
    drop(initial);

    edit_at(&mut host, helper, "public func helper() -> i32 { 7 }\n", 2);
    let analysis = host.snapshot();
    let after = analysis.expansions().expect("the project answers");
    assert_eq!(after.files().len(), 1, "{after:?}");
    assert_eq!(after.files()[0].file, document.file);
    assert_eq!(after.files()[0].span_file, document.span_file);
    assert_eq!(after.files()[0].text, document.text);
    assert_eq!(
        analysis.file_text(document.file).as_deref(),
        Some(document.text.as_ref()),
        "the generated document stays installed"
    );
    drop(analysis);

    edit_at(&mut host, main, "public func answer() -> i32 { 42 }\n", 2);
    let analysis = host.snapshot();
    let removed = analysis.expansions().expect("the project answers");
    assert!(
        removed.files().is_empty(),
        "removing the derive removes its generated document: {removed:?}"
    );
    assert!(
        analysis.file_text(document.file).is_none(),
        "the stale generated document is uninstalled"
    );
}

#[test]
fn a_failing_macro_reports_the_error_and_keeps_the_facts() {
    let (mut host, main) = fixture("failing", SOURCE);
    let before = host.snapshot();
    let generated = before.expansions().expect("the project answers");
    assert_eq!(generated.files().len(), 1, "the derive produced a document");
    let old = generated.files()[0].file;
    drop(before);

    edit(&mut host, main, FAILING);
    let analysis = host.snapshot();
    let diagnostics = analysis
        .syntax_header_diagnostics(main, &CancellationToken::new())
        .expect("the package lowers");
    let error = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("the derive refused the item"))
        .unwrap_or_else(|| panic!("the refusal is reported: {diagnostics:?}"));
    let attribute = offset(FAILING, "@derive(mark_USER)");
    assert!(
        error.range.start >= attribute
            && error.range.end <= attribute + "@derive(mark_USER)".len() as u32,
        "the refusal points at the derive that ran: {:?}",
        error.range
    );

    // The declarations the program still has keep answering: a macro that
    // refuses its item removes the generated code, not the package.
    let hover = analysis
        .hover(main, offset(FAILING, "answer"), &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the declared function is described");
    assert!(hover.headline.contains("answer"), "{hover:?}");

    // The failed revision stores no generated document, and the document the
    // previous revision showed is gone instead of surviving as stale text.
    assert_eq!(
        analysis
            .expansions()
            .expect("the project answers")
            .files()
            .len(),
        0,
        "a refused expansion produces no document"
    );
    assert!(
        analysis.file_text(old).is_none(),
        "the failed revision stores no generated text"
    );
    assert_eq!(
        host.view_containing(old),
        None,
        "no view owns the removed document"
    );
}

#[test]
fn editing_a_macro_replaces_the_generated_document() {
    let (mut host, main) = fixture("revision", SOURCE);
    let (expansion, _) = generated(&host, "let value = 7");

    edit(&mut host, main, &SOURCE.replace("value = 7", "value = 9"));
    let (updated, text) = generated(&host, "let value = 9");
    assert_eq!(
        updated.file, expansion.file,
        "the document keeps its identity in the next revision"
    );
    assert!(
        !text.contains("value = 7"),
        "the previous revision's text is replaced: {text:?}"
    );
    let analysis = host.snapshot();
    let stored = analysis
        .file_text(updated.file)
        .expect("the new revision installs the document");
    assert!(
        stored.contains("value = 9"),
        "the installed text is the new expansion: {stored:?}"
    );
}

#[test]
fn hover_answers_on_a_generated_method() {
    let (host, _main) = fixture("hover", SOURCE);
    let (expansion, text) = generated(&host, "func probe_USER");
    let analysis = host.snapshot();
    let hover = analysis
        .hover(
            expansion.file,
            offset(&text, "probe_USER") + 1,
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the generated method is described");
    assert!(
        hover.headline.contains("probe_USER"),
        "{:?}",
        hover.headline
    );
    assert!(
        hover
            .signature
            .as_ref()
            .is_some_and(|signature| signature.text.contains("probe_USER")),
        "the generated declaration renders its signature: {hover:?}"
    );
}

#[test]
fn inlay_hints_answer_inside_generated_code() {
    let (host, _main) = fixture("hints", SOURCE);
    let (expansion, text) = generated(&host, "let value = 7");
    let analysis = host.snapshot();
    let hints = analysis
        .inlay_hints(expansion.file, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the generated document has text");
    assert!(
        hints.complete,
        "the generated document's package lowered completely"
    );
    let at = offset(&text, "value = 7") + "value".len() as u32;
    assert!(
        hints
            .hints
            .iter()
            .any(|hint| hint.offset == at && hint.label.contains("i32")),
        "a hint names the inferred type of the generated local: {:?}",
        hints.hints
    );
}

#[test]
fn definition_from_generated_code_lands_on_the_template_line() {
    let (host, main) = fixture("definition", SOURCE);
    let (expansion, text) = generated(&host, "self . probe_USER");
    let analysis = host.snapshot();
    let at = offset(&text, "self . probe_USER") + "self . ".len() as u32;
    let target = analysis
        .definition(expansion.file, at, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the call resolves to the generated method");
    assert_eq!(
        target.file, main,
        "the followed origin is the template line in the real file"
    );
    let source = analysis.file_text(main).expect("the source has text");
    let line = source[target.selection_range.start as usize..]
        .lines()
        .next()
        .unwrap_or("");
    assert!(
        line.contains("probe_USER"),
        "the template line that wrote the call is the target: {line:?}"
    );
}

#[test]
fn completion_answers_inside_generated_code() {
    let (host, _main) = fixture("completion", SOURCE);
    let (expansion, text) = generated(&host, "self . probe_USER");
    let analysis = host.snapshot();
    let at = offset(&text, "self . probe_USER") + "self . ".len() as u32;
    let result = analysis
        .completion(
            expansion.file,
            at,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the generated document has text");
    let labels: Vec<&str> = result
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect();
    assert!(
        labels.contains(&"probe_USER"),
        "completion inside generated code offers the generated method: {labels:?}"
    );
    assert!(
        labels.contains(&"call_USER"),
        "completion inside generated code offers the other generated method: {labels:?}"
    );
}

#[test]
fn hover_on_generated_code_names_the_expansion_and_its_call() {
    let (host, _main) = fixture("generated-note", SOURCE);
    let (expansion, text) = generated(&host, "func probe_USER");
    let analysis = host.snapshot();
    let hover = analysis
        .hover(
            expansion.file,
            offset(&text, "probe_USER") + 1,
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the generated method is described");
    let note = hover
        .facts
        .iter()
        .find_map(|fact| match fact {
            HoverFact::GeneratedIn(note) => Some(note),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the hover names the expansion: {:?}", hover.facts));
    assert!(
        note.document.contains("expansion of") && note.document.contains("src/lib.sl:"),
        "the note names the call that produced the document: {}",
        note.document
    );
    let call = note
        .call
        .as_deref()
        .expect("the call site is in a real file");
    let template = note
        .template
        .as_deref()
        .expect("the template is in a real file");
    assert!(
        call.contains("src/lib.sl:"),
        "the call site names the file, line and column: {call}"
    );
    assert!(
        template.contains("src/lib.sl:"),
        "the template names the file, line and column: {template}"
    );
    let provenance = analysis
        .generated_in(expansion.file, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the document is an expansion");
    assert_eq!(
        provenance, *note,
        "the provenance query answers what the hover note shows"
    );
    let source_file = analysis.expansions().expect("the project answers").files()[0]
        .call_site
        .expect("the document names its call")
        .file;
    assert!(
        analysis
            .generated_in(source_file, &CancellationToken::new())
            .expect("analysis succeeds")
            .is_none(),
        "a real file has no provenance"
    );
}

#[test]
fn the_call_of_an_expansion_offers_the_document_it_produced() {
    let (host, main) = fixture("targets", SOURCE);
    let analysis = host.snapshot();
    let targets = analysis
        .expansion_targets(main, &CancellationToken::new())
        .expect("analysis succeeds");
    assert_eq!(targets.len(), 1, "the derive is the only call: {targets:?}");
    let target = &targets[0];
    let source = analysis.file_text(main).expect("the source has text");
    let call = &source[target.call_site.start as usize..target.call_site.end as usize];
    assert!(
        call.starts_with("@derive(mark_USER)"),
        "the target covers the call that produced the document: {call:?}"
    );
    let text = analysis
        .file_text(target.file)
        .expect("the document is installed");
    assert_eq!(
        target.text.as_ref(),
        text.as_ref(),
        "the target carries the text of the document"
    );
    assert!(
        target.text.contains("func probe_USER"),
        "the text is the printed expansion: {:?}",
        target.text
    );

    // A position in the call resolves to the same target, and a position
    // outside every call resolves to none.
    let inside = target.call_site.start + 1;
    let resolved = analysis
        .expansion_target(main, inside, 0, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the call is at that position");
    assert_eq!(resolved, *target);
    assert!(
        analysis
            .expansion_target(main, 0, 0, &CancellationToken::new())
            .expect("analysis succeeds")
            .is_none(),
        "the start of the file is outside every call"
    );
    assert!(
        analysis
            .expansion_target(main, inside, 1, &CancellationToken::new())
            .expect("analysis succeeds")
            .is_none(),
        "the call produced one document"
    );
}

/// A package whose body invokes a supermacro that expands to `answer()`.
const BODY_SOURCE: &str = "\
@supermacro
func call_answer(input: Invocation) -> Outcome<Expr> {
  let _ = input.tokens().len();
  Outcome::Ok(Expansion::of(quote_text(\"answer()\")))
}
public func answer() -> i32 { 42 }
public func main() -> i32 { call_answer!() }
";

/// A package whose derive adds a method with a destructuring `let` binding.
const DESTRUCTURE_SOURCE: &str = "\
use std::supermacro::DeriveInput;
use std::supermacro::Expansion;
use std::supermacro::ImplBuilder;
use std::supermacro::Items;
use std::supermacro::Outcome;
use std::supermacro::failed;
use std::supermacro::items;
use std::supermacro::ok;

@supermacro(form = derive, capabilities(emit))
func make_USER(input: DeriveInput) -> Outcome<Items> {
  let _ = input;
  let builder = ImplBuilder::new(quote_text(\"User\"));
  let _ = builder.self_type(quote_text(\"User\"));
  let _ = builder.item(quote_text(\"func probe_USER(self: *User) -> i32 { let (left, right) = (1, true); left }\"));
  let decl = match builder.build() {
    Result::Ok(decl) => decl,
    Result::Err(_) => { return failed(\"the impl builder refused the output\"); }
  };
  let list = items();
  let _ = list.push(decl);
  ok(Expansion::of(list.to_tokens()))
}

@derive(make_USER)
public struct User { id: i32 }
";

#[test]
fn destructuring_bindings_work_inside_generated_body_code() {
    let (host, _main) = fixture("destructure-body", DESTRUCTURE_SOURCE);
    let (expansion, text) = generated(&host, "let (");
    let analysis = host.snapshot();
    assert!(text.contains("left") && text.contains("right"), "{text}");

    let last_left = u32::try_from(text.rfind("left").expect("the use is printed"))
        .expect("the generated text is small");
    let hover = analysis
        .hover(expansion.file, last_left + 1, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the generated binding is described");
    assert!(
        hover.facts.iter().any(|fact| matches!(
            fact,
            HoverFact::Type(ty) if ty == "i32"
        )),
        "{hover:?}"
    );
    assert!(
        hover.facts.iter().any(|fact| matches!(
            fact,
            HoverFact::BindingMode(mode) if mode.label() == "by value"
        )),
        "{hover:?}"
    );
    assert!(
        hover
            .facts
            .iter()
            .any(|fact| matches!(fact, HoverFact::GeneratedIn(_))),
        "{hover:?}"
    );

    let completions = analysis
        .completion(
            expansion.file,
            last_left,
            CompletionOptions::default(),
            &CancellationToken::new(),
        )
        .expect("analysis succeeds")
        .expect("the generated document has text");
    let labels: Vec<&str> = completions
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect();
    assert!(labels.contains(&"left"), "{labels:?}");
    assert!(labels.contains(&"right"), "{labels:?}");
}

#[test]
fn a_body_macro_call_offers_the_document_it_produced() {
    let (host, main) = fixture("body-targets", BODY_SOURCE);
    let analysis = host.snapshot_for(main);
    let targets = analysis
        .expansion_targets(main, &CancellationToken::new())
        .expect("analysis succeeds");
    assert_eq!(
        targets.len(),
        1,
        "the body call is the only call: {targets:?}"
    );
    let target = &targets[0];
    let source = analysis.file_text(main).expect("the source has text");
    let call = &source[target.call_site.start as usize..target.call_site.end as usize];
    assert!(
        call.starts_with("call_answer!"),
        "the target covers the body call that produced the document: {call:?}"
    );
    assert!(
        target.text.contains("answer"),
        "the text is the printed body expansion: {:?}",
        target.text
    );
    let stored = analysis
        .file_text(target.file)
        .expect("the body document is installed");
    assert_eq!(
        stored.as_ref(),
        target.text.as_ref(),
        "the installed text is the document's text"
    );
}

#[test]
fn hover_inside_generated_body_code_names_the_expansion() {
    let (host, main) = fixture("body-hover", BODY_SOURCE);
    let analysis = host.snapshot_for(main);
    let targets = analysis
        .expansion_targets(main, &CancellationToken::new())
        .expect("analysis succeeds");
    let target = targets.first().expect("the body call produced a document");
    let at = offset(target.text.as_ref(), "answer") + 1;
    let hover = analysis
        .hover(target.file, at, &CancellationToken::new())
        .expect("analysis succeeds")
        .expect("the generated body call is described");
    assert!(hover.headline.contains("answer"), "{:?}", hover.headline);
    let note = hover
        .facts
        .iter()
        .find_map(|fact| match fact {
            HoverFact::GeneratedIn(note) => Some(note),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the hover names the expansion: {:?}", hover.facts));
    assert!(
        note.document.contains("expansion of") && note.document.contains("src/lib.sl:"),
        "the note names the body call that produced the document: {}",
        note.document
    );
    assert!(
        note.call
            .as_deref()
            .is_some_and(|call| call.contains("src/lib.sl:")),
        "the note names the call site: {:?}",
        note.call
    );
    assert!(
        note.template
            .as_deref()
            .is_some_and(|template| template.contains("src/lib.sl:")),
        "the note names the template line: {:?}",
        note.template
    );
}

#[test]
fn removing_a_body_call_removes_its_document() {
    let (mut host, main) = fixture("body-removed", BODY_SOURCE);
    let analysis = host.snapshot_for(main);
    let targets = analysis
        .expansion_targets(main, &CancellationToken::new())
        .expect("analysis succeeds");
    let old = targets
        .first()
        .expect("the body call produced a document")
        .file;
    drop(analysis);

    edit(&mut host, main, &BODY_SOURCE.replace("call_answer!()", "0"));
    let analysis = host.snapshot_for(main);
    let targets = analysis
        .expansion_targets(main, &CancellationToken::new())
        .expect("analysis succeeds");
    assert!(
        targets.is_empty(),
        "the removed call offers no document: {targets:?}"
    );
    assert!(
        analysis.file_text(old).is_none(),
        "the document of the removed call is not installed"
    );
}

#[test]
fn a_diagnostic_in_generated_code_moves_to_the_call_with_a_note() {
    let (host, main) = fixture("generated-diagnostic", BROKEN);
    let (_expansion, _text) = generated(&host, "func broken_USER");
    let analysis = host.snapshot();
    let diagnostics = analysis
        .file_diagnostics(main, &CancellationToken::new())
        .expect("analysis succeeds");
    let moved = diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic
                .notes
                .iter()
                .any(|note| note.contains("in the expansion") && note.contains("line"))
        })
        .unwrap_or_else(|| panic!("the generated error reaches the call: {diagnostics:?}"));
    let attribute = offset(BROKEN, "@derive(mark_USER)");
    assert!(
        moved.range.start >= attribute
            && moved.range.end <= attribute + "@derive(mark_USER)".len() as u32,
        "the diagnostic points at the call that produced the code: {:?}",
        moved.range
    );
    let note = moved
        .notes
        .iter()
        .find(|note| note.contains("in the expansion"))
        .expect("the note names the document");
    assert!(
        note.contains("in the expansion of `") && note.contains("src/lib.sl:"),
        "the note names the call the reader can open: {note}"
    );
    assert!(
        note.contains("at line ") && note.contains(", column "),
        "the note names the position inside the document: {note}"
    );
}

#[test]
fn repeated_generated_diagnostic_requests_are_identical_and_ordered() {
    let (host, main) = fixture("generated-differential", BROKEN);
    let (expansion, text) = generated(&host, "func broken_USER");
    let analysis = host.snapshot();
    let first = analysis
        .file_diagnostics(main, &CancellationToken::new())
        .expect("analysis succeeds");
    let second = analysis
        .file_diagnostics(main, &CancellationToken::new())
        .expect("analysis succeeds");
    assert_eq!(
        first, second,
        "repeated requests answer the same diagnostics"
    );
    let generated_first = analysis
        .file_diagnostics(expansion.file, &CancellationToken::new())
        .expect("analysis succeeds");
    let generated_second = analysis
        .file_diagnostics(expansion.file, &CancellationToken::new())
        .expect("analysis succeeds");
    assert_eq!(
        generated_first, generated_second,
        "the expansion document diagnostics are stable too"
    );
    assert!(
        first
            .windows(2)
            .all(|pair| pair[0].range.start <= pair[1].range.start),
        "merged diagnostics are ordered by range: {first:?}"
    );
    assert!(
        text.contains("broken_USER"),
        "the expansion contains the generated declaration: {text}"
    );
}
