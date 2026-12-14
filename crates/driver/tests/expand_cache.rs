//! Acceptance tests for the persistent expansion cache.
//!
//! The cache is a tool, so every test here is about one promise: it saves work
//! and never changes what the compiler says. The corpus is run twice, the
//! documents are compared byte for byte, a corrupted entry must be a miss rather
//! than a panic, and editing a definition must be a different entry.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A temporary directory that removes itself on drop.
struct Temporary(PathBuf);

impl Temporary {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "seal-expand-cache-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("the directory is writable");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// Returns the files the cache holds, sorted.
    fn entries(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(self.path())
            .expect("the cache directory is readable")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        files
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `sealc expand --json` on `source` with the cache in `cache`.
fn expand(source: &Path, cache: &Temporary) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("expand")
        .arg("--json")
        .arg("--macro-cache-dir")
        .arg(cache.path())
        .arg(source)
        .output()
        .expect("the compiler runs")
}

/// Asserts that a run succeeded and returns its document.
fn document(output: &Output, what: &str) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{what} expands: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout.clone()
}

/// Returns the golden corpus, the expansions the compiler already documents.
fn corpus() -> Vec<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources: Vec<PathBuf> = std::fs::read_dir(manifest.join("tests/golden/expand"))
        .expect("the golden directory exists")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "sl"))
        .collect();
    sources.sort();
    sources
}

#[test]
fn every_expansion_of_the_corpus_is_stored_and_replayed_byte_for_byte() {
    let cache = Temporary::new("corpus");
    for source in corpus() {
        let name = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let first = expand(&source, &cache);
        let cold = document(&first, &name);
        let second = expand(&source, &cache);
        let warm = document(&second, &name);
        assert_eq!(
            cold, warm,
            "{name}: a second process replays the same document"
        );
    }
    assert!(
        !cache.entries().is_empty(),
        "the corpus stored at least one entry"
    );
}

#[test]
fn a_corrupted_entry_is_a_miss_and_never_a_panic() {
    let cache = Temporary::new("corrupt");
    let source = corpus()
        .into_iter()
        .find(|path| path.to_string_lossy().contains("supermacro-derive"))
        .expect("the corpus has a supermacro fixture");
    let cold = document(&expand(&source, &cache), "the fixture");
    let entries = cache.entries();
    assert!(!entries.is_empty(), "the run stored an entry");
    for entry in &entries {
        let mut bytes = std::fs::read(entry).expect("the stored entry");
        let last = bytes.len() - 24;
        bytes[last] ^= 0xFF;
        std::fs::write(entry, &bytes).expect("the changed entry");
    }

    let warm = expand(&source, &cache);
    assert!(
        warm.status.success(),
        "a corrupted entry does not stop the build: {}",
        String::from_utf8_lossy(&warm.stderr)
    );
    assert_eq!(
        cold, warm.stdout,
        "a corrupted entry is a miss, so the run produces the same document"
    );
}

#[test]
fn editing_a_definition_is_a_new_entry() {
    let cache = Temporary::new("edited");
    let directory = Temporary::new("edited-source");
    let source = directory.path().join("counter.sl");
    let write = |value: i32| {
        std::fs::write(
            &source,
            format!(
                "@supermacro(form = derive, capabilities(emit))\n\
                 func total(input: DeriveInput) -> Outcome<Items> {{\n\
                 \x20 let method = quote! {{ func total(self: *Counter) -> i32 {{ {value} }} }};\n\
                 \x20 let builder = ImplBuilder::new(quote_text(\"Counter\"));\n\
                 \x20 let _ = builder.self_type(quote_text(\"Counter\"));\n\
                 \x20 let _ = builder.item(method);\n\
                 \x20 let decl = match builder.build() {{\n\
                 \x20   Result::Ok(decl) => decl,\n\
                 \x20   Result::Err(error) => {{\n\
                 \x20     return failed(\"the impl builder refused the output\");\n\
                 \x20   }}\n\
                 \x20 }};\n\
                 \x20 let list = items();\n\
                 \x20 let _ = list.push(decl);\n\
                 \x20 ok(Expansion::of(list.to_tokens()))\n\
                 }}\n\
                 \n\
                 @derive(total)\n\
                 struct Counter {{\n\
                 \x20 value: i32,\n\
                 }}\n"
            ),
        )
        .expect("the source is writable");
    };

    write(1);
    let first = document(&expand(&source, &cache), "the first build");
    let after_first = cache.entries();
    write(2);
    let second = document(&expand(&source, &cache), "the edited build");
    let after_second = cache.entries();

    assert_ne!(
        first, second,
        "the document reports what the edited definition produced"
    );
    assert!(
        after_second.len() > after_first.len(),
        "an edited definition is a different identity, so it is a new entry"
    );
}
