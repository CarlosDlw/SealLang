//! `expand.v1`: every expansion record as one deterministic document.
//!
//! The text printer is for a person reading one file; this document is for a
//! tool comparing two builds. It carries both kinds of record in one sorted list
//! and pins the schema with a version, because a consumer that reads `version: 1`
//! must never have to guess what a field means.
//!
//! Determinism is a property of the writer, not of the data: every span is
//! resolved to a display name and a line/column, records are sorted by file,
//! offset, and sequence, and nothing here reads a clock, an address, or a hash
//! order.
//!
//! # Addendum: scope sets
//!
//! The document carries the hygiene table the resolver used in a top-level
//! `contexts` array, and every record names its context. The fields are
//! additive: `version` stays `1`, no existing field was removed or renamed, and
//! a consumer that reads only the fields it knows is unaffected.
//!
//! A context is one interned set of scopes. `scopes` and `def_sites` are handles
//! sorted ascending; `mark` is the expansion mark when the context carries
//! exactly one and `null` otherwise, and `marks` always lists every mark so a
//! joined context loses nothing. `id` is the dense handle the report's
//! `context` field refers to.
//!
//! # Addendum: statistics
//!
//! The document carries a `stats` object describing what the program's lowering
//! cost: `executed` expansions, `hits` served from the memo table, `backdated`
//! recomputations, `evicted` retained records, `resident_bytes` at document
//! time, `chains` (distinct chains that left a record), `max_depth` (the deepest
//! syntactic nesting), and `max_expansions` (the widest record). The query
//! counters are a delta over this program, not the session total: a session that
//! compiled another input first must not make this one look busier. `depth` is a
//! property of the program, so a reused record reports the same number, and the
//! chain count is likewise stable: the records carry a build-local chain id that
//! is counted here and never printed.

use std::collections::BTreeSet;

use seal_expand::ContextSnapshot;
use seal_hir::{ExpansionOrigin, Hir, SupermacroExpansion};
use seal_query::{QueryKind, QueryStats};
use seal_session::Session;
use seal_span::{SourceMap, Span};
use serde_json::{Value, json};

/// The schema version this writer produces.
const VERSION: u32 = 1;

/// The query counters captured before one program's lowering.
///
/// The document reports a delta, so the reader sees this program's work and not
/// the work of every input the session compiled before it.
#[derive(Clone, Debug)]
pub(crate) struct Baseline {
    stats: QueryStats,
}

impl Baseline {
    /// Captures the counters a program's statistics are measured from.
    pub(crate) fn capture(session: &Session) -> Self {
        Self {
            stats: session.queries().stats(),
        }
    }
}

/// What one program's lowering added to the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProgramStats {
    /// Expansions computed during this program's lowering.
    pub(crate) executed: u64,
    /// Expansions served from the memo table.
    pub(crate) hits: u64,
    /// Recomputed expansions whose fingerprint did not change.
    pub(crate) backdated: u64,
    /// Weighted records evicted during this program's lowering.
    pub(crate) evicted: u64,
    /// Bytes the memo table retains at document time.
    pub(crate) resident_bytes: u64,
    /// Distinct chains that left at least one record.
    pub(crate) chains: u64,
    /// The deepest syntactic nesting of any record.
    pub(crate) max_depth: u32,
    /// The widest record: the most invocations one chain entry accounts for.
    pub(crate) max_expansions: u64,
}

impl ProgramStats {
    /// Measures one program from its counter baseline and its records.
    ///
    /// The chain counters are derived from the records, so they survive a warm
    /// session unchanged: a reused expansion keeps its syntactic depth and its
    /// cost, and the difference appears only in the query counters.
    pub(crate) fn measure<'a>(
        session: &Session,
        baseline: &Baseline,
        records: impl Iterator<Item = &'a SupermacroExpansion>,
    ) -> Self {
        let delta = session.queries().stats().since(&baseline.stats);
        let expansions = delta
            .by_kind
            .get(&QueryKind::MacroExpansion)
            .cloned()
            .unwrap_or_default();
        let mut stats = Self {
            executed: expansions.misses,
            hits: expansions.hits,
            backdated: expansions.backdated,
            evicted: delta.evicted,
            resident_bytes: session.queries().resident_bytes(),
            chains: 0,
            max_depth: 0,
            max_expansions: 0,
        };
        // A chain is counted once, however many records it left. The depth of a
        // record cannot answer this: a call written inside a declarative
        // expansion is a chain of its own and still one level deep.
        let mut chains: BTreeSet<u64> = BTreeSet::new();
        for record in records {
            chains.insert(record.chain);
            stats.max_depth = stats.max_depth.max(record.depth);
            stats.max_expansions = stats.max_expansions.max(record.cost.expansions);
        }
        stats.chains = u64::try_from(chains.len()).unwrap_or(u64::MAX);
        stats
    }

    /// Renders the document's `stats` object.
    fn json(&self) -> Value {
        json!({
            "executed": self.executed,
            "hits": self.hits,
            "backdated": self.backdated,
            "evicted": self.evicted,
            "resident_bytes": self.resident_bytes,
            "chains": self.chains,
            "max_depth": self.max_depth,
            "max_expansions": self.max_expansions,
        })
    }
}

/// Renders the expansion records as an `expand.v1` document.
///
/// The returned text ends in a newline, like the text printer's output, so a
/// shell prompt does not end up on the closing brace.
pub(crate) fn expand_json(session: &Session, hir: &Hir, baseline: &Baseline) -> String {
    let map = session.source_map();
    let interner = session.interner();
    let mut records: Vec<(SortKey, Value)> = Vec::new();
    for (sequence, record) in hir.expansions().iter().enumerate() {
        let name = interner
            .resolve(hir.definitions().name(record.definition))
            .to_owned();
        let captures: Vec<Value> = record
            .captures
            .iter()
            .map(|capture| {
                json!({
                    "name": interner.resolve(capture.name),
                    "kind": capture.kind,
                    "span": span_json(map, capture.span),
                    "extent": span_json(map, capture.extent),
                    "tokens": capture.tokens,
                })
            })
            .collect();
        let definition = hir.definitions().get(record.definition).name_span;
        let document = json!({
            "kind": "declarative",
            "macro": name,
            "definition": span_json(map, definition),
            "call": span_json(map, record.call_span),
            "rule": record.rule_index,
            "mark": record.mark.as_u32(),
            "trace": record.trace.as_u32(),
            "parent": record.parent,
            "context": record.ctx.index(),
            "arguments": record.arguments.to_string(),
            "captures": captures,
            "printed": record.printed,
        });
        records.push((sort_key(record.call_span, sequence), document));
    }
    for (sequence, record) in hir.supermacro_expansions().iter().enumerate() {
        let document = supermacro_json(session, hir, record);
        records.push((sort_key(record.call_span, sequence), document));
    }
    records.sort_by_key(|(key, _)| *key);
    let mut contexts: Vec<&ContextSnapshot> = hir.contexts().iter().collect();
    contexts.sort_by_key(|entry| entry.context);
    let stats = ProgramStats::measure(session, baseline, hir.supermacro_expansions().iter());
    let document = json!({
        "version": VERSION,
        "contexts": contexts
            .into_iter()
            .map(context_json)
            .collect::<Vec<_>>(),
        "records": records.into_iter().map(|(_, value)| value).collect::<Vec<_>>(),
        "stats": stats.json(),
    });
    // A document built from owned strings and integers cannot fail to serialize;
    // an empty document here would be a bug in this writer, not in the input.
    let mut text = serde_json::to_string_pretty(&document).unwrap_or_default();
    text.push('\n');
    text
}

/// Renders one interned context.
fn context_json(context: &ContextSnapshot) -> Value {
    json!({
        "id": context.context,
        "scopes": context.scopes,
        "def_sites": context.def_sites,
        "mark": match context.marks.as_slice() {
            [mark] => Value::from(*mark),
            _ => Value::Null,
        },
        "marks": context.marks,
    })
}

/// Renders one supermacro record.
fn supermacro_json(session: &Session, hir: &Hir, record: &SupermacroExpansion) -> Value {
    let map = session.source_map();
    let interner = session.interner();
    let name = interner
        .resolve(hir.definitions().name(record.definition))
        .to_owned();
    let definition = hir.definitions().get(record.definition).name_span;
    let module = hir.module(record.module).path.display(interner);
    let provenance: Vec<Value> = record
        .provenance
        .iter()
        .map(|entry| {
            let origin = match entry.origin {
                ExpansionOrigin::Source(span) => json!({ "source": span_json(map, span) }),
                ExpansionOrigin::Expanded { site, span }
                | ExpansionOrigin::Contextual { site, span } => json!({
                    "expanded": {
                        "site": span_json(map, site),
                        "span": span_json(map, span),
                    },
                }),
            };
            json!({ "token": entry.token, "origin": origin })
        })
        .collect();
    json!({
        "kind": "supermacro",
        "macro": name,
        "definition": span_json(map, definition),
        "call": span_json(map, record.call_span),
        "form": record.form.name(),
        "api": record.api,
        "mode": record.mode.name(),
        "position": record.position.name(),
        "module": module,
        "depth": record.depth,
        "mark": null,
        "trace": null,
        "parent": null,
        "context": record.context.index(),
        "arguments": record.arguments.to_string(),
        "target": record.target.to_string(),
        "output": record.output.to_string(),
        "grants": record.grants,
        "budget": {
            "steps": record.step_limit,
            "heap_bytes": record.heap_limit,
        },
        "reads": record.reads,
        "cost": {
            "steps": record.cost.steps,
            "tokens": record.cost.tokens,
            "host_calls": record.cost.host_calls,
            "expansions": record.cost.expansions,
        },
        "diagnostics": record.diagnostics,
        "printed": record.printed,
        "provenance": provenance,
        "failed": record.failed,
    })
}

/// The order records are printed in: file, start, end, then the run order.
type SortKey = (u32, u32, u32, u32);

/// Returns the sort key of one record.
fn sort_key(span: Span, sequence: usize) -> SortKey {
    (
        span.file().index(),
        span.lo().to_u32(),
        span.hi().to_u32(),
        sequence.try_into().unwrap_or(u32::MAX),
    )
}

/// Renders one span as the schema's object.
///
/// The file is the name the source map displays, never a machine path the map
/// hides; a span that is not in the map keeps its offsets and reports position
/// one, which is what a synthetic range means.
fn span_json(map: &SourceMap, span: Span) -> Value {
    let file = map
        .display_name(span.file())
        .unwrap_or_else(|| "<unknown>".to_owned());
    let (start_line, start_column, end_line, end_column) = match map.line_col(span) {
        Some((_, start, end)) => (start.line, start.column, end.line, end.column),
        None => (1, 1, 1, 1),
    };
    json!({
        "file": file,
        "start": {
            "line": start_line,
            "column": start_column,
            "offset": span.lo().to_u32(),
        },
        "end": {
            "line": end_line,
            "column": end_column,
            "offset": span.hi().to_u32(),
        },
    })
}
