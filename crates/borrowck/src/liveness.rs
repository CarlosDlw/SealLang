//! Backward liveness over the control-flow graph.

use seal_hash::FxHashMap;
use seal_hir::Hir;
use seal_mir::{Body, Place, PlaceRoot};

use crate::access;
use crate::holds::{HoldState, Holds, LoanSet};

/// The loans carried by live places at each statement.
///
/// A live field reaches only the loans stored at that field; a live whole
/// aggregate reaches every path below it. Projecting the live set onto the
/// may-hold state here avoids storing a full place set per statement and
/// recomputing the same union in every consumer.
pub(crate) struct Liveness {
    /// `before[block][statement]` holds the active loans before that statement.
    pub(crate) before: Vec<Vec<LoanSet>>,
    /// `after[block]` holds the active loans at the block's terminator.
    pub(crate) after: Vec<LoanSet>,
}

/// A set of place IDs packed into machine words.
struct BitSet {
    words: Vec<u64>,
}

impl BitSet {
    fn with_places(place_count: usize) -> Self {
        Self {
            words: vec![0; place_count.div_ceil(64)],
        }
    }

    fn union_with(&mut self, other: &[u64]) {
        for (word, source) in self.words.iter_mut().zip(other) {
            *word |= *source;
        }
    }

    /// Applies `(live \ kills) ∪ uses` in place.
    fn transfer(&mut self, uses: &[u64], kills: &[u64]) {
        for ((word, uses), kills) in self.words.iter_mut().zip(uses).zip(kills) {
            *word = (*word & !kills) | uses;
        }
    }

    fn as_slice(&self) -> &[u64] {
        &self.words
    }
}

/// The uses and kills of one statement, precomputed as place-ID masks.
struct StatementFlow {
    uses: Vec<u64>,
    kills: Vec<u64>,
}

/// One block's terminator uses and per-statement masks.
struct BlockFlow {
    term_uses: Vec<u64>,
    statements: Vec<StatementFlow>,
}

/// Returns whether a local can carry a loan.
///
/// Only a local whose type can carry a reference or a raw pointer can ever
/// hold a loan, so liveness tracks nothing else: reads of scalar and
/// reference-free aggregate locals cannot keep a loan alive.
fn carries_loan(hir: &Hir, body: &Body, place: &Place) -> bool {
    match place.root {
        PlaceRoot::Local(local) => {
            let ty = body.local(local).ty;
            let tcx = hir.ty_ctxt();
            tcx.contains_reference(ty) || tcx.contains_raw_pointer(ty)
        }
        PlaceRoot::Static(_) | PlaceRoot::Const(_) => false,
    }
}

/// Interns the places that can carry loans into one table for a body.
///
/// A place that occurs in several statements gets one ID, and the fixpoint uses
/// bitset operations over those IDs instead of rebuilding a hash set for every
/// block and statement.
fn place_table(hir: &Hir, body: &Body) -> (Vec<Place>, FxHashMap<Place, usize>) {
    let mut places: Vec<Place> = Vec::new();
    let mut ids: FxHashMap<Place, usize> = FxHashMap::default();
    let add = |place: &Place, places: &mut Vec<Place>, ids: &mut FxHashMap<Place, usize>| {
        if carries_loan(hir, body, place) && !ids.contains_key(place) {
            let id = places.len();
            places.push(place.clone());
            ids.insert(place.clone(), id);
        }
    };
    for block in body.blocks.iter() {
        for statement in &block.statements {
            if let Some(definition) = access::statement_def(statement) {
                add(&definition, &mut places, &mut ids);
            }
            access::statement_uses(statement, &mut |place| {
                add(place, &mut places, &mut ids);
            });
        }
        access::terminator_uses(&block.terminator.kind, &mut |place| {
            add(place, &mut places, &mut ids);
        });
    }
    (places, ids)
}

/// Returns whether `prefix` names the same storage as `place` or an ancestor.
fn is_prefix(prefix: &Place, place: &Place) -> bool {
    prefix.root == place.root && place.projections.starts_with(&prefix.projections)
}

/// Computes liveness by iterating the union of successor states until stable.
///
/// A path is live at a point when some path from that point reads it before
/// defining it. Blocks that no edge reaches end with empty sets, which is the
/// least solution and never makes a dead loan look active. Definitions kill the
/// assigned subtree, so a write to one field does not end a sibling's loan.
pub(crate) fn analyze(hir: &Hir, body: &Body, holds: &Holds) -> Liveness {
    let block_count = body.blocks.len();
    let (places, ids) = place_table(hir, body);
    let flow = build_flow(body, &places, &ids);
    let words = places.len().div_ceil(64);

    let mut live_in = vec![vec![0u64; words]; block_count];

    loop {
        let mut changed = false;
        for (block_id, block) in body.blocks.iter_enumerated() {
            let index = block_id.index() as usize;
            let mut live = vec![0u64; words];
            for successor in block.terminator.kind.successors() {
                let incoming = &live_in[successor.index() as usize];
                for (word, source) in live.iter_mut().zip(incoming) {
                    *word |= *source;
                }
            }
            let flow = &flow[index];
            for (word, source) in live.iter_mut().zip(&flow.term_uses) {
                *word |= *source;
            }
            for statement in flow.statements.iter().rev() {
                for ((word, uses), kills) in
                    live.iter_mut().zip(&statement.uses).zip(&statement.kills)
                {
                    *word = (*word & !kills) | uses;
                }
            }

            if live != live_in[index] {
                live_in[index] = live;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut before = Vec::with_capacity(block_count);
    let mut after = Vec::with_capacity(block_count);
    for (block_id, block) in body.blocks.iter_enumerated() {
        let index = block_id.index() as usize;
        let mut live = BitSet::with_places(places.len());
        for successor in block.terminator.kind.successors() {
            live.union_with(&live_in[successor.index() as usize]);
        }
        live.union_with(&flow[index].term_uses);
        after.push(active_loans(&live, &places, &holds.exit[index]));

        let mut row = vec![LoanSet::default(); block.statements.len()];
        for (position, statement) in flow[index].statements.iter().enumerate().rev() {
            live.transfer(&statement.uses, &statement.kills);
            row[position] = active_loans(&live, &places, &holds.before[index][position]);
        }
        before.push(row);
    }

    Liveness { before, after }
}

fn build_flow(body: &Body, places: &[Place], ids: &FxHashMap<Place, usize>) -> Vec<BlockFlow> {
    let words = places.len().div_ceil(64);
    let mut result = Vec::with_capacity(body.blocks.len());
    for block in body.blocks.iter() {
        let mut term_uses = vec![0u64; words];
        access::terminator_uses(&block.terminator.kind, &mut |place| {
            if let Some(&id) = ids.get(place) {
                term_uses[id / 64] |= 1u64 << (id % 64);
            }
        });
        let mut statements = Vec::with_capacity(block.statements.len());
        for statement in &block.statements {
            let mut uses = vec![0u64; words];
            access::statement_uses(statement, &mut |place| {
                if let Some(&id) = ids.get(place) {
                    uses[id / 64] |= 1u64 << (id % 64);
                }
            });
            let mut kills = vec![0u64; words];
            if let Some(definition) = access::statement_def(statement) {
                for (id, place) in places.iter().enumerate() {
                    if is_prefix(&definition, place) {
                        kills[id / 64] |= 1u64 << (id % 64);
                    }
                }
            }
            statements.push(StatementFlow { uses, kills });
        }
        result.push(BlockFlow {
            term_uses,
            statements,
        });
    }
    result
}

/// Returns the loans carried by places that are live at this point.
///
/// The live set is not minimized first: if it carries both an aggregate and a
/// field below it, `extend_at` on the aggregate already includes every loan of
/// the field, so minimizing cannot change the union.
fn active_loans(live: &BitSet, places: &[Place], holds: &HoldState) -> LoanSet {
    let mut active = LoanSet::default();
    for (word_index, &word) in live.as_slice().iter().enumerate() {
        let mut bits = word;
        while bits != 0 {
            let bit = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let place = &places[word_index * 64 + bit];
            holds.extend_at(place, &mut active);
        }
    }
    active
}
