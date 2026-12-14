//! The persistent expansion cache.
//!
//! A build spawns a fresh compiler process per action, so the in-process memo
//! cannot survive it. This module is the container: one invocation's result as
//! bytes on disk, keyed by the same identity the memo uses, plus a compiler build
//! fingerprint and the target.
//!
//! # What an entry holds
//!
//! Only the facts a stored run produced that the next build cannot recompute
//! cheaply: the tokens, where each token came from, the cost, the declared reads,
//! the fingerprints, the two flags and the diagnostics. It holds no definition
//! identifier, module identifier or call span: those name the session, and the
//! caller of a hit already has them from the invocation it is answering. A hit
//! therefore rehydrates a record from live facts plus these, which is why an
//! identifier can never be carried from one process into another.
//!
//! # What an entry cannot say half of
//!
//! A checksum covers every block, and a mismatch is [`Error::Checksum`]: the
//! caller treats it as a miss, never as a partial hit. On top of the checksum the
//! decoder recomputes the token fingerprint and compares it with the one the run
//! recorded, so a byte-level bug in this module could not pass silently.
//!
//! # Spans and contexts
//!
//! A span is stored as a reference into the entry's file table, and the table
//! names each file by display name, content hash and length. The decoder resolves
//! a table entry against the current source map and refuses the entry when one of
//! its files is not there, so a span can never point at another file's bytes. A
//! syntax context is stored as the definition site and mark it was interned
//! from, and the decoder interns it in the current table: hygiene survives a
//! process boundary without carrying a session handle.

mod contexts;
mod diagnostics;
mod files;
mod tokens;
mod wire;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use seal_diagnostics::Diagnostic;
use seal_hash::Fingerprint;
use seal_hir::{ExpansionCost, Provenance};
use seal_lexer::Token;
use seal_span::SourceMap;
use seal_symbol::Interner;

pub use contexts::{ContextKey, ContextSink, ContextSource};

use contexts::{Contexts, name_contexts, write_contexts};
use diagnostics::{read_diagnostics, write_diagnostics};
use files::{FileTable, Files, write_table};
use tokens::{read_provenance, read_tokens, write_provenance, write_tokens};
use wire::{Reader, Writer};

/// The first eight bytes of every entry.
///
/// The text names the format, so a file that is not a cache entry is refused
/// before any length is trusted.
pub const MAGIC: [u8; 8] = *b"SEALXC01";

/// The layout version of the format.
///
/// A reader refuses a version it does not know. The version changes whenever a
/// field changes meaning, is added, or is removed, so an entry written by an older
/// compiler is a miss and never a misread.
pub const VERSION: u16 = 1;

/// What an entry is stored under.
///
/// The identity is the caller's: the memo's key, which names the definition, the
/// call's tokens, the contexts and the semantic questions the run asked. The
/// compiler fingerprint and the target are here because one cache directory may
/// be shared by two toolchains or two targets, and a result from one is not a
/// result for the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    /// The identity of the invocation, as the memo computes it.
    pub identity: Fingerprint,
    /// The compiler build that produced the entry.
    pub compiler: Fingerprint,
    /// The target triple the entry was produced for.
    pub target: String,
}

/// The facts a run produced that are not tokens.
///
/// These are exactly the record fields a hit cannot take from the live
/// invocation: they describe what the run did, not where it was called from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    /// The supermacro API version the definition was written against.
    pub api: u32,
    /// What the run spent.
    pub cost: ExpansionCost,
    /// The declared inputs the run read, without their values.
    pub reads: Vec<String>,
    /// The fingerprint of the tokens the run produced.
    pub output: Fingerprint,
    /// The fingerprint of the semantic questions the run asked.
    pub query: Fingerprint,
    /// Whether a run of the definition could leave the lowering pass.
    pub parallel_safe: bool,
    /// Whether the invocation refused the call.
    pub failed: bool,
    /// How many diagnostics the run reported.
    pub diagnostics: u32,
}

/// One stored invocation.
#[derive(Debug)]
pub struct Entry {
    /// The facts the run produced.
    pub facts: Facts,
    /// The tokens the run produced, in order.
    pub tokens: Arc<[Token]>,
    /// Where every emitted token came from.
    pub provenance: Arc<[Provenance]>,
    /// The diagnostics the run emitted, to be replayed on a hit.
    pub diagnostics: Vec<Diagnostic>,
}

/// What a reader learns from an entry without decoding it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// The key the entry was written under.
    pub key: Key,
    /// The size of the whole entry in bytes.
    pub len: usize,
}

/// Why an entry could not be written or read.
///
/// Every variant is a miss for a caller, never a panic and never a partial
/// result: a cache that cannot answer exactly does not answer at all.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The entry does not start with [`MAGIC`].
    Magic,
    /// The entry was written by a format this compiler does not know.
    Version {
        /// The version found in the entry.
        found: u16,
        /// The version this compiler writes.
        expected: u16,
    },
    /// A field claims more bytes than the entry has left.
    Truncated {
        /// The number of bytes the field wanted.
        wanted: usize,
        /// The number of bytes that were left.
        left: usize,
    },
    /// A field holds a value that cannot be true.
    Corrupt(&'static str),
    /// The blocks changed after they were written.
    Checksum {
        /// The checksum the entry carries.
        expected: Fingerprint,
        /// The checksum of the bytes that are there.
        found: Fingerprint,
    },
    /// A token carries a kind the format cannot name.
    Token(seal_lexer::TokenKind),
    /// A span names a file the entry does not list.
    UnknownFile(u32),
    /// A span names a context the entry does not list.
    UnknownContext(u32),
    /// The current source map has no file with the name and content the entry
    /// recorded.
    MissingFile(String),
    /// A diagnostic carries a code this compiler does not define.
    UnknownCode(String),
    /// A diagnostic carries a lint this compiler does not define.
    UnknownLint(String),
    /// The entry was written under another key.
    Mismatch(&'static str),
    /// A syntax context could not be named by the table that was handed in.
    UnnameableContext,
    /// A definition site and mark could not be interned in the current table.
    UninternableContext,
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Magic => formatter.write_str("the entry is not an expansion cache entry"),
            Self::Version { found, expected } => write!(
                formatter,
                "the entry uses format version {found}, and this compiler writes {expected}"
            ),
            Self::Truncated { wanted, left } => {
                write!(
                    formatter,
                    "the entry ended: wanted {wanted} bytes, {left} left"
                )
            }
            Self::Corrupt(detail) => write!(formatter, "the entry is corrupt: {detail}"),
            Self::Checksum { expected, found } => write!(
                formatter,
                "the entry's checksum is {expected}, and its bytes are {found}"
            ),
            Self::Token(kind) => write!(formatter, "a token of kind {kind:?} has no encoding"),
            Self::UnknownFile(index) => {
                write!(
                    formatter,
                    "a span names file {index}, which the entry does not list"
                )
            }
            Self::UnknownContext(index) => write!(
                formatter,
                "a token names context {index}, which the entry does not list"
            ),
            Self::MissingFile(name) => {
                write!(
                    formatter,
                    "the entry was written against `{name}`, which is not in this build"
                )
            }
            Self::UnknownCode(code) => {
                write!(
                    formatter,
                    "a diagnostic carries code `{code}`, which this compiler does not define"
                )
            }
            Self::UnknownLint(lint) => {
                write!(
                    formatter,
                    "a diagnostic carries lint `{lint}`, which this compiler does not define"
                )
            }
            Self::Mismatch(field) => {
                write!(formatter, "the entry was written under another {field}")
            }
            Self::UnnameableContext => formatter
                .write_str("a token's syntax context is not in the table that was handed in"),
            Self::UninternableContext => {
                formatter.write_str("a stored syntax context could not be interned in this session")
            }
        }
    }
}

impl std::error::Error for Error {}

/// Encodes one entry.
///
/// The caller supplies the source map, so a span is written as a file reference
/// plus offsets, and the table that names syntax contexts, so hygiene crosses the
/// boundary as definition sites and marks.
pub fn encode(
    key: &Key,
    entry: &Entry,
    source_map: &SourceMap,
    contexts: &dyn ContextSource,
    interner: &Interner,
) -> Result<Vec<u8>, Error> {
    // The blocks are built before the frame is written, because the file table
    // is only complete once every token, provenance entry and diagnostic has
    // named the files it uses. The frame's order is what the reader depends on,
    // not the order the writes happen in.
    let mut files = Files::default();
    let mut table = Contexts::default();
    let indices = name_contexts(&entry.tokens, contexts, &mut table)?;

    let mut token_block = Writer::with_capacity(entry.tokens.len() * 12);
    write_tokens(
        &mut token_block,
        &entry.tokens,
        &indices,
        &mut files,
        source_map,
        interner,
    )?;
    let mut provenance_block = Writer::with_capacity(entry.provenance.len() * 16);
    write_provenance(
        &mut provenance_block,
        &entry.provenance,
        &mut files,
        source_map,
    )?;
    let mut diagnostic_block = Writer::new();
    write_diagnostics(
        &mut diagnostic_block,
        &entry.diagnostics,
        &mut files,
        source_map,
    )?;
    let mut file_block = Writer::new();
    write_table(&mut file_block, &files);
    let mut context_block = Writer::new();
    write_contexts(&mut context_block, &table);
    let mut facts_block = Writer::new();
    write_facts(&mut facts_block, &entry.facts);

    let mut writer = Writer::with_capacity(
        entry.tokens.len() * 16 + entry.diagnostics.len() * 64 + file_block.len(),
    );
    writer.raw(&MAGIC);
    writer.u16(VERSION);
    // Reserved for a future flag, so a reader of this version never meets a
    // field it does not know.
    writer.u16(0);
    writer.u128(key.compiler.as_u128());
    writer.str(&key.target);
    writer.u128(key.identity.as_u128());
    writer.bytes(&facts_block.into_bytes());
    writer.bytes(&file_block.into_bytes());
    writer.bytes(&context_block.into_bytes());
    writer.bytes(&token_block.into_bytes());
    writer.bytes(&provenance_block.into_bytes());
    writer.bytes(&diagnostic_block.into_bytes());

    let mut bytes = writer.into_bytes();
    let checksum = checksum_of(&bytes);
    bytes.extend_from_slice(&checksum.as_u128().to_le_bytes());
    Ok(bytes)
}

/// Checks that `bytes` is a complete entry for `key` without decoding it.
///
/// This is what a caller runs before it decides whether the work of reading is
/// worth it: the magic, the version, every block boundary and the checksum are
/// checked here, and nothing else is.
pub fn verify(bytes: &[u8]) -> Result<Header, Error> {
    let reached = bytes.len().checked_sub(16).ok_or(Error::Truncated {
        wanted: 16,
        left: bytes.len(),
    })?;
    let (body, tail) = bytes.split_at(reached);
    let expected = Fingerprint::from_u128(u128::from_le_bytes(
        tail.try_into().expect("sixteen bytes were split off"),
    ));
    let found = checksum_of(body);
    if expected != found {
        return Err(Error::Checksum { expected, found });
    }
    let mut reader = Reader::new(body);
    if reader.raw(MAGIC.len())? != MAGIC {
        return Err(Error::Magic);
    }
    let version = reader.u16()?;
    if version != VERSION {
        return Err(Error::Version {
            found: version,
            expected: VERSION,
        });
    }
    let _flags = reader.u16()?;
    let compiler = Fingerprint::from_u128(reader.u128()?);
    let target = reader.str()?.to_owned();
    let identity = Fingerprint::from_u128(reader.u128()?);
    // Every block is length-prefixed, so walking them checks that the frame adds
    // up to the bytes that are there and that no block claims what it does not
    // have.
    while !reader.at_end() {
        reader.bytes()?;
    }
    Ok(Header {
        key: Key {
            identity,
            compiler,
            target,
        },
        len: bytes.len(),
    })
}

/// Decodes one entry, refusing one that was written under another key.
pub fn decode(
    bytes: &[u8],
    key: &Key,
    source_map: &SourceMap,
    contexts: &mut dyn ContextSink,
    interner: &Interner,
) -> Result<Entry, Error> {
    let header = verify(bytes)?;
    if header.key.compiler != key.compiler {
        return Err(Error::Mismatch("compiler build"));
    }
    if header.key.target != key.target {
        return Err(Error::Mismatch("target"));
    }
    if header.key.identity != key.identity {
        return Err(Error::Mismatch("identity"));
    }
    let body = &bytes[..bytes.len() - 16];
    let mut reader = Reader::new(body);
    reader.raw(MAGIC.len())?;
    reader.u16()?;
    reader.u16()?;
    reader.u128()?;
    reader.str()?;
    reader.u128()?;

    let facts = read_facts(&mut Reader::new(reader.bytes()?))?;
    let files = FileTable::read(reader.bytes()?, source_map)?;
    let indices = Contexts::read(reader.bytes()?, contexts)?;
    let tokens = read_tokens(reader.bytes()?, &files, &indices, source_map, interner)?;
    let provenance = read_provenance(reader.bytes()?, &files, tokens.len(), source_map)?;
    let diagnostics = read_diagnostics(reader.bytes()?, &files, source_map)?;
    if !reader.at_end() {
        return Err(Error::Corrupt("the entry has trailing bytes"));
    }

    // The run recorded the fingerprint of the tokens it produced. A decode that
    // does not reproduce it has read different tokens, whatever the checksum of
    // the bytes said.
    if crate::tokens_fingerprint(&tokens) != facts.output {
        return Err(Error::Corrupt(
            "the tokens do not match the fingerprint the run recorded",
        ));
    }
    Ok(Entry {
        facts,
        tokens,
        provenance,
        diagnostics,
    })
}

/// Returns the checksum of `body`.
fn checksum_of(body: &[u8]) -> Fingerprint {
    let mut hasher = seal_hash::StableHasher::new();
    hasher.write(body);
    hasher.finish()
}

/// Writes the facts block.
fn write_facts(writer: &mut Writer, facts: &Facts) {
    writer.u32(facts.api);
    writer.u64(facts.cost.steps);
    writer.u64(facts.cost.tokens);
    writer.u64(facts.cost.host_calls);
    writer.u64(facts.cost.expansions);
    writer.u128(facts.output.as_u128());
    writer.u128(facts.query.as_u128());
    writer.u8(u8::from(facts.parallel_safe));
    writer.u8(u8::from(facts.failed));
    writer.u32(facts.diagnostics);
    writer.length(facts.reads.len());
    for read in &facts.reads {
        writer.str(read);
    }
}

/// Reads the facts block.
fn read_facts(reader: &mut Reader<'_>) -> Result<Facts, Error> {
    let api = reader.u32()?;
    let cost = ExpansionCost {
        steps: reader.u64()?,
        tokens: reader.u64()?,
        host_calls: reader.u64()?,
        expansions: reader.u64()?,
    };
    let output = Fingerprint::from_u128(reader.u128()?);
    let query = Fingerprint::from_u128(reader.u128()?);
    let parallel_safe = flag(reader.u8()?, "the parallel-safe flag")?;
    let failed = flag(reader.u8()?, "the failed flag")?;
    let diagnostics = reader.u32()?;
    let count = reader.length()?;
    check_count(reader, count, 4)?;
    let mut reads = Vec::with_capacity(count);
    for _ in 0..count {
        reads.push(reader.str()?.to_owned());
    }
    if !reader.at_end() {
        return Err(Error::Corrupt("the facts block has trailing bytes"));
    }
    Ok(Facts {
        api,
        cost,
        reads,
        output,
        query,
        parallel_safe,
        failed,
        diagnostics,
    })
}

/// Reads one flag, refusing a byte that is not one.
fn flag(byte: u8, what: &'static str) -> Result<bool, Error> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::Corrupt(what)),
    }
}

/// Refuses a count that cannot fit in the bytes that are left.
///
/// Every element of every block costs at least `least` bytes, so a corrupt count
/// is caught here instead of allocating a vector the entry could not fill.
fn check_count(reader: &Reader<'_>, count: usize, least: usize) -> Result<(), Error> {
    if count.saturating_mul(least) > reader.remaining() {
        return Err(Error::Corrupt("a count exceeds the block that holds it"));
    }
    Ok(())
}
