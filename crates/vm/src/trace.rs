//! Execution traces: the block sequence one run entered.
//!
//! A trace is how a macro author (and `seal expand --trace`) sees what ran. It is
//! part of the determinism contract: the same program produces the same trace,
//! and a trace never contains an address, a pointer, or a hash-ordered list.

use seal_def::DefId;
use seal_span::Span;

/// One block entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceEvent {
    /// The function whose block was entered.
    pub def: DefId,
    /// The block index inside that body.
    pub block: u32,
    /// The source range of the block's terminator.
    pub span: Span,
}

/// The blocks one run entered, in execution order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    events: Vec<TraceEvent>,
}

impl Trace {
    /// Creates an empty trace.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records one block entry.
    pub(crate) fn push(&mut self, event: TraceEvent) {
        self.events.push(event);
    }

    /// Returns the events, in execution order.
    pub fn events(&self) -> &[TraceEvent] {
        &self.events
    }

    /// Returns how many blocks the run entered.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Reports whether the run entered no block.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Renders one line per event.
    ///
    /// Rendering is stable: definitions, block indices, and byte offsets only, so
    /// two runs of one program print the same text.
    pub fn render(&self) -> Vec<String> {
        self.events
            .iter()
            .map(|event| {
                format!(
                    "{:?} block {} at {}..{}",
                    event.def,
                    event.block,
                    event.span.lo().to_u32(),
                    event.span.hi().to_u32()
                )
            })
            .collect()
    }
}
