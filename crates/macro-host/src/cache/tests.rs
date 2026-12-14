//! The store's own tests: one entry per identity, and a miss for everything else.
//!
//! The codec's round trip is proved in `seal_expansion`; these tests prove the
//! directory rules — a hit answers only its own identity, a file another compiler
//! wrote is a miss, a file that changed is a miss, and pruning keeps the
//! directory under its cap by dropping the least recently used entries.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use seal_diagnostics::{DiagCtxt, SilentEmitter};
use seal_expand::DefSite;
use seal_expansion::cache::{ContextKey, ContextSink, ContextSource, Entry, Facts};
use seal_hash::Fingerprint;
use seal_hir::{ExpansionCost, ExpansionOrigin, Provenance};
use seal_lexer::{Token, TokenKind};
use seal_session::Options;
use seal_span::{FileName, SourceMap};
use seal_symbol::{Interner, SyntaxContextId};
use seal_version::{Edition, LanguageVersion};

use super::Cache;
use crate::temp::TemporaryDirectory;

/// A context table that names and interns the pairs it is asked about.
#[derive(Default)]
struct Contexts {
    by_ctx: HashMap<SyntaxContextId, ContextKey>,
    by_key: HashMap<ContextKey, SyntaxContextId>,
    next: u32,
}

impl Contexts {
    fn add(&mut self, key: ContextKey) -> SyntaxContextId {
        let ctx = SyntaxContextId::from_index(self.next as usize);
        self.next += 1;
        self.by_ctx.insert(ctx, key);
        self.by_key.insert(key, ctx);
        ctx
    }
}

impl ContextSource for Contexts {
    fn key(&self, ctx: SyntaxContextId) -> Option<ContextKey> {
        self.by_ctx.get(&ctx).copied()
    }
}

impl ContextSink for Contexts {
    fn intern(&mut self, key: ContextKey) -> Option<SyntaxContextId> {
        if let Some(ctx) = self.by_key.get(&key) {
            return Some(*ctx);
        }
        Some(self.add(key))
    }
}

/// One invocation's result, ready to be stored.
struct Fixture {
    map: Arc<SourceMap>,
    interner: Interner,
    contexts: Contexts,
    entry: Entry,
}

/// Builds a fixture whose tokens are real lexer output.
fn fixture() -> Fixture {
    let map = Arc::new(SourceMap::new());
    let source = map
        .add_file(FileName::real("lib.sl"), "func main() {}".to_owned())
        .expect("a file");
    let interner = Interner::new();
    let dcx = DiagCtxt::new(Box::new(SilentEmitter::default()), Arc::clone(&map));
    let file = map.file(source).expect("a file");
    let mut tokens = seal_lexer::lex(&file, &dcx, &interner).tokens;

    let mut contexts = Contexts::default();
    let definition = contexts.add(ContextKey::new(DefSite::new(1, 2, 3, 4), 0));
    let expansion = contexts.add(ContextKey::new(DefSite::new(5, 6, 7, 8), 9));
    for (index, token) in tokens.iter_mut().enumerate() {
        token.ctx = if index % 2 == 0 {
            definition
        } else {
            expansion
        };
    }

    let span = map.span(source, 0..4).expect("a span");
    let provenance = tokens
        .iter()
        .enumerate()
        .map(|(index, token)| Provenance {
            token: index as u32,
            origin: match index % 3 {
                0 => ExpansionOrigin::Source(span),
                1 => ExpansionOrigin::Expanded {
                    site: span,
                    span: token.span,
                },
                _ => ExpansionOrigin::Contextual {
                    site: span,
                    span: token.span,
                },
            },
        })
        .collect::<Vec<_>>();
    let facts = Facts {
        api: 1,
        cost: ExpansionCost {
            steps: 41,
            tokens: tokens.len() as u64,
            host_calls: 2,
            expansions: 1,
        },
        reads: vec!["cfg".to_owned()],
        output: seal_expansion::tokens_fingerprint(&tokens),
        query: Fingerprint::from_u128(7),
        parallel_safe: true,
        failed: false,
        diagnostics: 0,
    };
    Fixture {
        map,
        interner,
        contexts,
        entry: Entry {
            facts,
            tokens: tokens.into(),
            provenance: provenance.into(),
            diagnostics: Vec::new(),
        },
    }
}

/// Builds session options that put the cache in `directory`.
fn options(directory: &Path, cap: u64) -> Options {
    Options {
        macro_cache: Some(directory.to_path_buf()),
        macro_cache_bytes: cap,
        ..Options::default()
    }
}

/// Stores one entry and returns the cache that holds it.
fn store(directory: &Path, cap: u64, fixture: &Fixture, identity: Fingerprint) -> Cache {
    let cache = Cache::from_options(&options(directory, cap)).expect("a cache");
    cache.store(
        identity,
        &fixture.entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    );
    cache
}

/// Looks one identity up with a table that knows no context yet.
fn lookup(cache: &Cache, fixture: &Fixture, identity: Fingerprint) -> Option<Entry> {
    let mut contexts = Contexts::default();
    cache.lookup(identity, &fixture.map, &mut contexts, &fixture.interner)
}

#[test]
fn a_stored_entry_answers_its_own_identity() {
    let directory = TemporaryDirectory::new().expect("a temporary directory");
    let fixture = fixture();
    let identity = Fingerprint::from_u128(11);
    let cache = store(directory.path(), 1024 * 1024, &fixture, identity);

    let entry = lookup(&cache, &fixture, identity).expect("a hit");
    assert_eq!(entry.facts, fixture.entry.facts);
    assert_eq!(&*entry.tokens, &*fixture.entry.tokens);
    assert_eq!(&*entry.provenance, &*fixture.entry.provenance);
}

#[test]
fn an_identity_that_was_never_stored_is_a_miss() {
    let directory = TemporaryDirectory::new().expect("a temporary directory");
    let fixture = fixture();
    let cache = store(
        directory.path(),
        1024 * 1024,
        &fixture,
        Fingerprint::from_u128(11),
    );

    assert!(lookup(&cache, &fixture, Fingerprint::from_u128(12)).is_none());
}

#[test]
fn an_entry_this_compiler_did_not_write_is_a_miss() {
    let directory = TemporaryDirectory::new().expect("a temporary directory");
    let fixture = fixture();
    let identity = Fingerprint::from_u128(11);
    let cache = store(directory.path(), 1024 * 1024, &fixture, identity);
    let path = cache.path(identity);
    assert!(path.exists());

    // Another language version is another compiler build: its readings of the
    // stored tokens are not this build's.
    let other = Cache::from_options(&Options {
        language_version: LanguageVersion::new(0, 2),
        edition: Edition::CURRENT,
        ..options(directory.path(), 1024 * 1024)
    })
    .expect("a cache");
    assert!(lookup(&other, &fixture, identity).is_none());
}

#[test]
fn an_entry_that_changed_on_disk_is_a_miss() {
    let directory = TemporaryDirectory::new().expect("a temporary directory");
    let fixture = fixture();
    let identity = Fingerprint::from_u128(11);
    let cache = store(directory.path(), 1024 * 1024, &fixture, identity);

    let path = cache.path(identity);
    let mut bytes = std::fs::read(&path).expect("the stored entry");
    let last = bytes.len() - 32;
    bytes[last] ^= 0xFF;
    std::fs::write(&path, &bytes).expect("the changed entry");

    assert!(lookup(&cache, &fixture, identity).is_none());
}

/// Sets one file's modification time, so the prune order is not the clock's.
fn age(path: &Path, seconds: u64) {
    let file = std::fs::File::options()
        .write(true)
        .open(path)
        .expect("the stored entry");
    let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    file.set_times(std::fs::FileTimes::new().set_modified(when))
        .expect("a stored time");
}

#[test]
fn the_newest_entries_survive_and_the_directory_stays_under_the_cap() {
    let directory = TemporaryDirectory::new().expect("a temporary directory");
    let fixture = fixture();
    let first = Fingerprint::from_u128(1);
    let second = Fingerprint::from_u128(2);
    let third = Fingerprint::from_u128(3);
    let cache = store(directory.path(), 1024 * 1024, &fixture, first);
    let len = std::fs::metadata(cache.path(first))
        .expect("the stored entry")
        .len();
    // The order the prune sees is the modification time, so the test sets it
    // instead of relying on two writes landing in two different instants.
    age(&cache.path(first), 1_000);
    let cap = len * 3 / 2;
    store(directory.path(), cap, &fixture, second);
    age(&cache.path(second), 2_000);
    // Writing the third entry is what pushes the directory over its cap.
    store(directory.path(), cap, &fixture, third);

    assert!(!cache.path(first).exists(), "the oldest entry is gone");
    assert!(!cache.path(second).exists(), "the next oldest is gone too");
    assert!(cache.path(third).exists(), "the newest entry stays");
    let total: u64 = std::fs::read_dir(directory.path())
        .expect("the directory")
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .map(|metadata| metadata.len())
        .sum();
    assert!(total <= cap, "the directory fits in the cap");
}

#[test]
fn a_cache_the_session_did_not_ask_for_is_not_built() {
    assert!(Cache::from_options(&Options::default()).is_none());
}

#[test]
fn a_token_with_an_unknown_context_is_never_stored() {
    let directory = TemporaryDirectory::new().expect("a temporary directory");
    let fixture = fixture();
    let identity = Fingerprint::from_u128(11);
    let cache = Cache::from_options(&options(directory.path(), 1024 * 1024)).expect("a cache");
    // A table that names nothing: the token's context cannot be written down, so
    // the entry must be dropped instead of stored with a guessed context.
    let nameless = Contexts::default();
    let entry = Entry {
        facts: fixture.entry.facts.clone(),
        tokens: vec![Token {
            kind: TokenKind::Error,
            span: fixture.entry.tokens[0].span,
            preceded_by_newline: false,
            ctx: SyntaxContextId::from_index(7),
        }]
        .into(),
        provenance: vec![Provenance {
            token: 0,
            origin: ExpansionOrigin::Source(fixture.entry.tokens[0].span),
        }]
        .into(),
        diagnostics: Vec::new(),
    };
    cache.store(identity, &entry, &fixture.map, &nameless, &fixture.interner);

    assert!(!cache.path(identity).exists(), "nothing was written");
}
