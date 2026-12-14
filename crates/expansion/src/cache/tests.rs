//! Round-trip and refusal tests for the expansion cache.
//!
//! The round trip is proved against real lexer output: a corpus that spells every
//! operator, delimiter and keyword, plus one token of every payload-carrying kind.
//! The refusals are the part that matters for a cache — a flipped byte, another
//! key, a missing file — and each of them must be a miss, never a partial entry.

use std::collections::HashMap;
use std::sync::Arc;

use seal_diagnostics::{
    DiagCtxt, Diagnostic, ExpansionInfo, LabelStyle, Level, SilentEmitter, Suggestion,
};
use seal_hash::Fingerprint;
use seal_hir::{ExpansionCost, ExpansionOrigin, Provenance};
use seal_lexer::{Token, TokenKind};
use seal_span::{FileName, SourceMap, Span};
use seal_symbol::{Interner, SyntaxContextId};

use super::{
    ContextKey, ContextSink, ContextSource, Entry, Error, Facts, Key, decode, encode, verify,
};
use seal_expand::DefSite;

/// Every operator, delimiter and keyword the language has.
const CORPUS: &str = "a + b - c * d / e % f ++ -- = == != < > <= >= && || ! ? & | ^ ~ << >> \
    $ # += -= *= /= %= &= |= ^= <<= >>= -> => .. ..= ... :: : , ; . @ ( ) [ ] { } \
    func struct enum impl trait dyn for in if else let move mut while match break continue \
    return true false where as const static unsafe";

/// A context table that journals every pair it was asked about.
#[derive(Default)]
struct TestContexts {
    by_ctx: HashMap<SyntaxContextId, ContextKey>,
    by_key: HashMap<ContextKey, SyntaxContextId>,
    next: u32,
}

impl TestContexts {
    fn add(&mut self, key: ContextKey) -> SyntaxContextId {
        let ctx = SyntaxContextId::from_index(self.next as usize);
        self.next += 1;
        self.by_ctx.insert(ctx, key);
        self.by_key.insert(key, ctx);
        ctx
    }
}

impl ContextSource for TestContexts {
    fn key(&self, ctx: SyntaxContextId) -> Option<ContextKey> {
        self.by_ctx.get(&ctx).copied()
    }
}

impl ContextSink for TestContexts {
    fn intern(&mut self, key: ContextKey) -> Option<SyntaxContextId> {
        if let Some(ctx) = self.by_key.get(&key) {
            return Some(*ctx);
        }
        Some(self.add(key))
    }
}

/// What one fixture is made of.
struct Fixture {
    map: Arc<SourceMap>,
    interner: Interner,
    contexts: TestContexts,
    entry: Entry,
}

/// Builds a fixture: two files, a real token stream and one diagnostic.
fn fixture() -> Fixture {
    let map = Arc::new(SourceMap::new());
    let source = map
        .add_file(FileName::real("lib.sl"), CORPUS.to_owned())
        .expect("a file");
    let generated = map
        .add_file(FileName::virtual_name("generated"), "struct S;".to_owned())
        .expect("a file");
    let interner = Interner::new();
    let dcx = DiagCtxt::new(Box::new(SilentEmitter::default()), Arc::clone(&map));
    let file = map.file(source).expect("a file");
    let mut tokens = seal_lexer::lex(&file, &dcx, &interner).tokens;

    let mut contexts = TestContexts::default();
    let root = contexts.add(ContextKey {
        site: DefSite::new(1, 2, 3, 4),
        mark: 0,
    });
    let expanded = contexts.add(ContextKey {
        site: DefSite::new(5, 6, 7, 8),
        mark: 9,
    });
    for token in &mut tokens {
        token.ctx = root;
    }

    let span = |lo: u32, hi: u32| map.span(generated, lo..hi).expect("a span inside the file");
    let mut extra = Vec::new();
    let mut push = |kind: TokenKind, at: Span| {
        extra.push(Token {
            kind,
            span: at,
            preceded_by_newline: true,
            ctx: expanded,
        });
    };
    push(TokenKind::Ident(interner.intern("nome")), span(0, 1));
    push(TokenKind::Lifetime(interner.intern("a")), span(0, 1));
    push(
        TokenKind::Int {
            value: u128::MAX,
            base: seal_lexer::NumericBase::Hexadecimal,
            suffix: Some(seal_lexer::NumericSuffix::U128),
        },
        span(0, 1),
    );
    push(
        TokenKind::Float {
            value: 1.5,
            suffix: None,
        },
        span(0, 1),
    );
    push(TokenKind::Str(interner.intern("texto")), span(0, 1));
    push(TokenKind::CStr(interner.intern("c")), span(0, 1));
    push(TokenKind::Char('é'), span(0, 1));
    push(TokenKind::Byte(0xFF), span(0, 1));
    push(TokenKind::Backtick(interner.intern("a$b")), span(0, 1));
    push(TokenKind::Error, span(0, 1));
    tokens.extend(extra);

    let argument = map.span(source, 0..1).expect("a span");
    let provenance = tokens
        .iter()
        .enumerate()
        .map(|(index, token)| Provenance {
            token: index as u32,
            origin: match index % 3 {
                0 => ExpansionOrigin::Source(argument),
                1 => ExpansionOrigin::Expanded {
                    site: argument,
                    span: token.span,
                },
                _ => ExpansionOrigin::Contextual {
                    site: argument,
                    span: token.span,
                },
            },
        })
        .collect::<Vec<_>>();

    let diagnostics = vec![
        Diagnostic::new(Level::Warning, "the helper is never used")
            .with_code(seal_error_codes::E2350.diag_code())
            .with_lint(seal_diagnostics::UNUSED_HELPER)
            .with_label(argument, "this helper", LabelStyle::Primary)
            .with_label(argument, "supporting", LabelStyle::Secondary)
            .with_note("a note")
            .with_help("a help")
            .with_suggestion(Suggestion {
                message: "remove it".to_owned(),
                applicability: seal_diagnostics::Applicability::MachineApplicable,
                replacements: vec![(argument, String::new())],
            })
            .with_expansion(ExpansionInfo {
                rule: 3,
                mark: 9,
                parent: Some(2),
                call_site: argument,
            }),
    ];

    let facts = Facts {
        api: 1,
        cost: ExpansionCost {
            steps: 41,
            tokens: tokens.len() as u64,
            host_calls: 2,
            expansions: 1,
        },
        reads: vec!["cfg".to_owned(), "package".to_owned()],
        output: crate::tokens_fingerprint(&tokens),
        query: Fingerprint::from_u128(7),
        parallel_safe: true,
        failed: false,
        diagnostics: diagnostics.len() as u32,
    };
    Fixture {
        map,
        interner,
        contexts,
        entry: Entry {
            facts,
            tokens: tokens.into(),
            provenance: provenance.into(),
            diagnostics,
        },
    }
}

/// The key a fixture is stored under.
fn key(fixture: &Fixture) -> Key {
    let _ = fixture;
    Key {
        identity: Fingerprint::from_u128(11),
        compiler: Fingerprint::from_u128(22),
        target: "x86_64-unknown-linux-gnu".to_owned(),
    }
}

#[test]
fn an_entry_round_trips_token_for_token() {
    let fixture = fixture();
    let key = key(&fixture);
    let bytes = encode(
        &key,
        &fixture.entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    )
    .expect("an entry");

    let mut current = TestContexts::default();
    let decoded =
        decode(&bytes, &key, &fixture.map, &mut current, &fixture.interner).expect("an entry");

    assert_eq!(decoded.facts, fixture.entry.facts);
    assert_eq!(&*decoded.tokens, &*fixture.entry.tokens);
    assert_eq!(&*decoded.provenance, &*fixture.entry.provenance);
    assert_eq!(decoded.diagnostics, fixture.entry.diagnostics);
}

#[test]
fn a_context_is_reinterned_in_the_session_that_reads_the_entry() {
    let fixture = fixture();
    let key = key(&fixture);
    let bytes = encode(
        &key,
        &fixture.entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    )
    .expect("an entry");

    // A reader whose table already holds one unrelated context proves the handle
    // carried by the decoded tokens is the one this session allocated.
    let mut current = TestContexts::default();
    let unrelated = current.add(ContextKey {
        site: DefSite::new(90, 91, 92, 93),
        mark: 1,
    });
    let decoded =
        decode(&bytes, &key, &fixture.map, &mut current, &fixture.interner).expect("an entry");
    let first = decoded.tokens[0].ctx;
    assert_ne!(first, unrelated);
    assert_eq!(
        current.key(first),
        Some(ContextKey {
            site: DefSite::new(1, 2, 3, 4),
            mark: 0,
        })
    );
}

#[test]
fn the_header_names_the_key_without_decoding_the_entry() {
    let fixture = fixture();
    let key = key(&fixture);
    let bytes = encode(
        &key,
        &fixture.entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    )
    .expect("an entry");
    let header = verify(&bytes).expect("a header");
    assert_eq!(header.key, key);
    assert_eq!(header.len, bytes.len());
}

#[test]
fn a_flipped_byte_is_a_miss() {
    let fixture = fixture();
    let key = key(&fixture);
    let mut bytes = encode(
        &key,
        &fixture.entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    )
    .expect("an entry");
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x01;

    let error = verify(&bytes).expect_err("the bytes changed");
    assert!(
        matches!(error, Error::Checksum { .. }),
        "a changed entry reports its checksum, not {error}"
    );
    let mut current = TestContexts::default();
    assert!(decode(&bytes, &key, &fixture.map, &mut current, &fixture.interner).is_err());
}

#[test]
fn a_truncated_entry_is_a_miss() {
    let fixture = fixture();
    let key = key(&fixture);
    let bytes = encode(
        &key,
        &fixture.entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    )
    .expect("an entry");
    for cut in [0, 8, bytes.len() / 2, bytes.len() - 1] {
        let error = verify(&bytes[..cut]).expect_err("the entry is short");
        assert!(
            matches!(error, Error::Truncated { .. } | Error::Checksum { .. }),
            "a short entry reports that it ended, not {error}"
        );
    }
}

#[test]
fn another_key_is_a_miss() {
    let fixture = fixture();
    let key = key(&fixture);
    let bytes = encode(
        &key,
        &fixture.entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    )
    .expect("an entry");
    for other in [
        Key {
            identity: Fingerprint::from_u128(12),
            ..key.clone()
        },
        Key {
            compiler: Fingerprint::from_u128(23),
            ..key.clone()
        },
        Key {
            target: "aarch64-unknown-linux-gnu".to_owned(),
            ..key.clone()
        },
    ] {
        let mut current = TestContexts::default();
        let error = decode(
            &bytes,
            &other,
            &fixture.map,
            &mut current,
            &fixture.interner,
        )
        .expect_err("another key");
        assert!(
            matches!(error, Error::Mismatch(_)),
            "another key is refused, not {error}"
        );
    }
}

#[test]
fn a_file_this_build_does_not_have_is_a_miss() {
    let fixture = fixture();
    let key = key(&fixture);
    let bytes = encode(
        &key,
        &fixture.entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    )
    .expect("an entry");
    let other = SourceMap::new();
    other
        .add_file(FileName::real("elsewhere.sl"), CORPUS.to_owned())
        .expect("a file");
    let mut current = TestContexts::default();
    let error = decode(&bytes, &key, &other, &mut current, &fixture.interner)
        .expect_err("the files are not there");
    assert!(
        matches!(error, Error::MissingFile(_)),
        "a missing file is a miss, not {error}"
    );
}

#[test]
fn a_token_block_that_disagrees_with_its_fingerprint_is_a_miss() {
    let fixture = fixture();
    let key = key(&fixture);
    // The facts claim a fingerprint the tokens do not have. The checksum is
    // written over these bytes, so only the second check can catch this: the
    // decoder recomputes the fingerprint of what it read.
    let mut entry = Entry {
        facts: Facts {
            output: Fingerprint::from_u128(1),
            ..fixture.entry.facts.clone()
        },
        tokens: Arc::clone(&fixture.entry.tokens),
        provenance: Arc::clone(&fixture.entry.provenance),
        diagnostics: fixture.entry.diagnostics.clone(),
    };
    entry.facts.cost = fixture.entry.facts.cost;
    let bytes = encode(
        &key,
        &entry,
        &fixture.map,
        &fixture.contexts,
        &fixture.interner,
    )
    .expect("an entry");
    let mut current = TestContexts::default();
    let error = decode(&bytes, &key, &fixture.map, &mut current, &fixture.interner)
        .expect_err("the fingerprint disagrees");
    assert_eq!(
        error.to_string(),
        "the entry is corrupt: the tokens do not match the fingerprint the run recorded"
    );
}

#[test]
fn every_operator_delimiter_and_keyword_is_named_by_its_spelling() {
    let map = SourceMap::new();
    let source = map
        .add_file(FileName::real("lib.sl"), CORPUS.to_owned())
        .expect("a file");
    let interner = Interner::new();
    let dcx = DiagCtxt::new(
        Box::new(SilentEmitter::default()),
        Arc::new(SourceMap::new()),
    );
    let file = map.file(source).expect("a file");
    let lexed = seal_lexer::lex(&file, &dcx, &interner);
    let mut named = 0;
    for token in &lexed.tokens {
        if let Some(spelling) = token.kind.spelling() {
            assert_eq!(
                seal_lexer::token_from_spelling(spelling),
                Some(token.kind),
                "`{spelling}` names one kind"
            );
            named += 1;
        }
    }
    // The corpus is fixed tokens and the six operand names, and the end of the
    // file is neither. So every token that is not one of those has a spelling,
    // and a token that loses its spelling fails here.
    let names = lexed
        .tokens
        .iter()
        .filter(|token| matches!(token.kind, TokenKind::Ident(_)))
        .count();
    assert_eq!(named + names, lexed.tokens.len() - 1);
    assert_eq!(named, 78);
}

#[test]
fn a_source_file_identity_is_a_name_and_a_content_hash() {
    let map = SourceMap::new();
    let id = map
        .add_file(FileName::real("lib.sl"), "func f() {}".to_owned())
        .expect("a file");
    let file = map.file(id).expect("a file");
    assert_eq!(file.name().to_string(), "lib.sl");
    assert_ne!(file.content_hash(), Fingerprint::ZERO);
    assert_eq!(file.text().len() as u32, 11);
    assert_eq!(file.id(), id);
}
