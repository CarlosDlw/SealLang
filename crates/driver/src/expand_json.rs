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

use crate::timings::TimingSnapshot;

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
///
/// `timings` is present only when the build asked for macro timings. Clock
/// readings are not reproducible, so a document that carries them is one the
/// caller asked to be about time; leaving the field out otherwise is what keeps
/// the golden corpus a function of the program alone.
pub(crate) fn expand_json(
    session: &Session,
    hir: &Hir,
    baseline: &Baseline,
    target: &Target,
    timings: Option<TimingSnapshot>,
) -> String {
    let map = session.source_map();
    let interner = session.interner();
    let mut records: Vec<(SortKey, Record<'_>)> = Vec::new();
    for (sequence, record) in hir.expansions().iter().enumerate() {
        if !target.contains(hir, record.call_span) {
            continue;
        }
        records.push((
            sort_key(record.call_span, sequence),
            Record::Declarative(record),
        ));
    }
    for (sequence, record) in hir.supermacro_expansions().iter().enumerate() {
        if !target.contains(hir, record.call_span) {
            continue;
        }
        records.push((
            sort_key(record.call_span, sequence),
            Record::Supermacro(record),
        ));
    }
    records.sort_by_key(|(key, _)| *key);
    let contexts: Vec<&ContextSnapshot> = {
        let mut contexts: Vec<&ContextSnapshot> = hir.contexts().iter().collect();
        contexts.sort_by_key(|entry| entry.context);
        contexts
    };
    let snapshots: std::collections::HashMap<u32, &ContextSnapshot> = contexts
        .iter()
        .map(|context| (context.context, *context))
        .collect();
    let mut handles = Handles::default();
    // The root context is always present and always first: it is what source
    // syntax without an expansion carries.
    handles.context(0, &snapshots);
    for (_, record) in &records {
        match record {
            Record::Declarative(record) => {
                handles.context(record.ctx.index() as u32, &snapshots);
                handles.mark(record.mark.as_u32());
                handles.trace(record.trace.as_u32());
            }
            Record::Supermacro(record) => {
                handles.context(record.context.index() as u32, &snapshots);
            }
        }
    }
    let document = json!({
        "version": VERSION,
        "contexts": handles
            .contexts
            .iter()
            .map(|index| context_json(&snapshots, &handles, *index))
            .collect::<Vec<_>>(),
        "records": records
            .iter()
            .map(|(_, record)| match record {
                Record::Declarative(record) => declarative_json(
                    session,
                    hir,
                    &handles,
                    map,
                    interner,
                    record,
                ),
                Record::Supermacro(record) => {
                    supermacro_json(session, hir, &handles, record)
                }
            })
            .collect::<Vec<_>>(),
        "stats": ProgramStats::measure(
            session,
            baseline,
            records.iter().filter_map(|(_, record)| match record {
                Record::Supermacro(record) => Some(*record),
                Record::Declarative(_) => None,
            }),
        )
        .json(),
    });
    let mut document = document;
    if let Some(timings) = timings
        && let Some(object) = document.as_object_mut()
    {
        object.insert("timings".to_owned(), timings.json());
    }
    // A document built from owned strings and integers cannot fail to serialize;
    // an empty document here would be a bug in this writer, not in the input.
    let mut text = serde_json::to_string_pretty(&document).unwrap_or_default();
    text.push('\n');
    text
}

/// The package a report describes: the target being compiled.
///
/// The lowering sees the whole plan, dependencies included, so a report about
/// one target has to name the package that target is: the standard library's
/// own macro calls are part of the standard library's build, not of the program
/// the user compiled.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Target {
    package: seal_def::PackageId,
}

impl Target {
    /// Returns the target of the program `hir` lowered.
    pub(crate) fn of(hir: &Hir) -> Self {
        Self {
            package: hir.primary_package(),
        }
    }

    /// Whether `span` was written in the target.
    pub(crate) fn contains(&self, hir: &Hir, span: Span) -> bool {
        match hir
            .module_of_file(span.file())
            .and_then(|module| hir.modules().get(module))
        {
            // Every source of the plan belongs to exactly one module, so a
            // module names the package the syntax was written in.
            Some(module) => module.package == self.package,
            // A span no module claims still belongs to the program being
            // reported: a memoized expansion carries the file of the earlier
            // generation of the same input, which the current map no longer
            // names, and only a dependency's own sources are known to be
            // somebody else's.
            None => true,
        }
    }
}

/// One record of the report, before its handles are numbered.
enum Record<'a> {
    /// A declarative expansion.
    Declarative(&'a seal_hir::ExpansionRecord),
    /// A supermacro invocation.
    Supermacro(&'a SupermacroExpansion),
}

/// The handles one report numbers.
///
/// The lowering numbers contexts, marks, scopes, and traces for the whole plan,
/// dependencies included. The document describes one target, so it numbers the
/// handles it prints densely, in the order its records name them: two builds of
/// the same program agree on every number even when a dependency changed.
///
/// Each kind keeps the reserved first handle of its own table: the root context
/// is `0`, the source mark is `0`, and the root scope is `0`, so a dense handle
/// never claims one of them.
#[derive(Default)]
struct Handles {
    /// The used contexts in allocation order; `contexts[0]` holds one.
    contexts: Vec<u32>,
    context_ids: std::collections::HashMap<u32, u32>,
    marks: std::collections::HashMap<u32, u32>,
    scopes: std::collections::HashMap<u32, u32>,
    traces: std::collections::HashMap<u32, u32>,
}

impl Handles {
    /// Numbers `index` and every handle its context names.
    fn context(
        &mut self,
        index: u32,
        snapshots: &std::collections::HashMap<u32, &ContextSnapshot>,
    ) {
        if self.context_ids.contains_key(&index) {
            return;
        }
        let dense = self.context_ids.len() as u32;
        self.context_ids.insert(index, dense);
        self.contexts.push(index);
        let Some(snapshot) = snapshots.get(&index) else {
            return;
        };
        // A definition site is a scope, so both draw from one counter: the
        // reader sees the scopes a context uses and then where it defined what.
        for scope in &snapshot.scopes {
            self.scope(*scope);
        }
        for site in &snapshot.def_sites {
            self.scope(*site);
        }
        for mark in &snapshot.marks {
            self.mark(*mark);
        }
    }

    fn mark(&mut self, mark: u32) -> u32 {
        if let Some(dense) = self.marks.get(&mark) {
            return *dense;
        }
        let dense = self.marks.len() as u32 + 1;
        self.marks.insert(mark, dense);
        dense
    }

    fn scope(&mut self, scope: u32) -> u32 {
        if let Some(dense) = self.scopes.get(&scope) {
            return *dense;
        }
        let dense = self.scopes.len() as u32 + 1;
        self.scopes.insert(scope, dense);
        dense
    }

    fn trace(&mut self, trace: u32) -> u32 {
        if let Some(dense) = self.traces.get(&trace) {
            return *dense;
        }
        let dense = self.traces.len() as u32;
        self.traces.insert(trace, dense);
        dense
    }

    fn context_id(&self, index: u32) -> u32 {
        self.context_ids.get(&index).copied().unwrap_or(0)
    }

    fn mark_id(&self, mark: u32) -> u32 {
        self.marks.get(&mark).copied().unwrap_or(0)
    }

    fn scope_id(&self, scope: u32) -> u32 {
        self.scopes.get(&scope).copied().unwrap_or(0)
    }

    fn trace_id(&self, trace: u32) -> u32 {
        self.traces.get(&trace).copied().unwrap_or(0)
    }
}

/// Renders one interned context with its dense handles.
fn context_json(
    snapshots: &std::collections::HashMap<u32, &ContextSnapshot>,
    handles: &Handles,
    index: u32,
) -> Value {
    let (scopes, def_sites, marks) = match snapshots.get(&index) {
        Some(context) => (
            context.scopes.as_slice(),
            context.def_sites.as_slice(),
            context.marks.as_slice(),
        ),
        None => (&[][..], &[][..], &[][..]),
    };
    let marks: Vec<u32> = marks.iter().map(|mark| handles.mark_id(*mark)).collect();
    json!({
        "id": handles.context_id(index),
        "scopes": scopes
            .iter()
            .map(|scope| handles.scope_id(*scope))
            .collect::<Vec<_>>(),
        "def_sites": def_sites
            .iter()
            .map(|site| handles.scope_id(*site))
            .collect::<Vec<_>>(),
        "mark": match marks.as_slice() {
            [mark] => Value::from(*mark),
            _ => Value::Null,
        },
        "marks": marks,
    })
}

/// Renders one declarative record with its dense handles.
#[allow(clippy::too_many_arguments)]
fn declarative_json(
    session: &Session,
    hir: &Hir,
    handles: &Handles,
    map: &SourceMap,
    interner: &seal_symbol::Interner,
    record: &seal_hir::ExpansionRecord,
) -> Value {
    let _ = session;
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
    json!({
        "kind": "declarative",
        "macro": name,
        "definition": span_json(map, definition),
        "call": span_json(map, record.call_span),
        "rule": record.rule_index,
        "mark": handles.mark_id(record.mark.as_u32()),
        "trace": handles.trace_id(record.trace.as_u32()),
        "parent": record.parent.map(|parent| handles.trace_id(parent)),
        "context": handles.context_id(record.ctx.index() as u32),
        "arguments": record.arguments.to_string(),
        "captures": captures,
        "printed": record.printed,
    })
}

/// Renders one supermacro record with its dense handles.
fn supermacro_json(
    session: &Session,
    hir: &Hir,
    handles: &Handles,
    record: &SupermacroExpansion,
) -> Value {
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
        "context": handles.context_id(record.context.index() as u32),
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
        "printed": record.printed(interner),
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
