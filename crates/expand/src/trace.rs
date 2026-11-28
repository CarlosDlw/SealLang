//! Expansion records.
//!
//! A trace answers the questions a macro user and a macro author ask: which
//! macro expanded here, which rule matched, which capture supplied each token,
//! and which expansion contains this one. The table is ordered and append-only,
//! so trace identifiers are deterministic and `seal expand` prints the same
//! report for the same input.
//!
//! Records are metadata. They never reach type checking, MIR, or code
//! generation: those phases see only ordinary HIR.

use seal_ast::CaptureKind;
use seal_hash::Fingerprint;
use seal_lexer::Token;
use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};

use crate::hygiene::MarkId;

/// A handle for one expansion record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TraceId(u32);

impl TraceId {
    /// Returns the raw value.
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// One capture's matched tokens, for the trace.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureRecord {
    /// The capture name.
    pub name: Symbol,
    /// The capture grammar.
    pub kind: CaptureKind,
    /// The capture's position in the matcher.
    pub span: Span,
    /// Every token the capture matched, in order.
    pub tokens: Vec<Token>,
}

/// One expansion.
#[derive(Clone, Debug, PartialEq)]
pub struct ExpansionRecord {
    /// The stable trace identifier.
    pub id: TraceId,
    /// The macro that produced the expansion.
    pub macro_name: Symbol,
    /// The matched rule's index.
    pub rule_index: usize,
    /// The call's span.
    pub call_site: Span,
    /// The expansion that contains this call, when it is nested.
    pub parent: Option<TraceId>,
    /// The mark allocated for this expansion.
    pub mark: MarkId,
    /// The context the expansion's body tokens carry.
    pub ctx: SyntaxContextId,
    /// The matched template's span.
    pub template_span: Span,
    /// A fingerprint of the argument tokens, ignoring spans.
    pub argument_fingerprint: Fingerprint,
    /// The captures that supplied the template.
    pub captures: Vec<CaptureRecord>,
}

/// The ordered table of expansion records.
#[derive(Clone, Debug, Default)]
pub struct TraceTable {
    records: Vec<ExpansionRecord>,
}

impl TraceTable {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one record and returns its identifier.
    pub fn record(&mut self, mut record: ExpansionRecord) -> TraceId {
        let id = TraceId(self.records.len() as u32);
        record.id = id;
        self.records.push(record);
        id
    }

    /// Returns one record.
    pub fn get(&self, id: TraceId) -> Option<&ExpansionRecord> {
        self.records.get(id.0 as usize)
    }

    /// Returns every record, in expansion order.
    pub fn records(&self) -> &[ExpansionRecord] {
        &self.records
    }

    /// Returns the number of records.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` when nothing has been recorded.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Discards every record.
    pub fn reset(&mut self) {
        self.records.clear();
    }
}
