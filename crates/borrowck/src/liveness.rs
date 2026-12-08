//! Backward liveness over the control-flow graph.

use seal_mir::Body;

use crate::access;

pub(crate) use crate::access::PlaceSet;

/// The set of storage paths live at each statement.
///
/// Paths are prefix-minimal: a whole aggregate covers its fields, and a field
/// covers its own descendants. This is the liveness half of field-sensitive
/// loan termination; the may-hold analysis supplies the loans each path
/// carries.
pub(crate) struct Liveness {
    /// `before[block][statement]` holds the paths live before that statement.
    pub(crate) before: Vec<Vec<PlaceSet>>,
    /// `after[block]` holds the paths live at the block's terminator, after
    /// its last statement.
    pub(crate) after: Vec<PlaceSet>,
}

/// Computes liveness by iterating the union of successor states until stable.
///
/// A path is live at a point when some path from that point reads it before
/// defining it. Blocks that no edge reaches end with empty sets, which is the
/// least solution and never makes a dead loan look active. Definitions kill the
/// assigned subtree, so a write to one field does not end a sibling's loan.
pub(crate) fn analyze(body: &Body) -> Liveness {
    let block_count = body.blocks.len();
    let mut live_in = vec![PlaceSet::default(); block_count];

    loop {
        let mut changed = false;
        for (block_id, block) in body.blocks.iter_enumerated() {
            let mut live = PlaceSet::default();
            for successor in block.terminator.kind.successors() {
                live.extend(live_in[successor.index() as usize].iter().cloned());
            }
            access::terminator_uses(&block.terminator.kind, &mut live);

            for statement in block.statements.iter().rev() {
                if let Some(definition) = access::statement_def(statement) {
                    access::kill_place(&mut live, &definition);
                }
                access::statement_uses(statement, &mut live);
            }

            if live != live_in[block_id.index() as usize] {
                live_in[block_id.index() as usize] = live;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut before = Vec::with_capacity(block_count);
    let mut after = Vec::with_capacity(block_count);
    for block in body.blocks.iter() {
        let mut live = PlaceSet::default();
        for successor in block.terminator.kind.successors() {
            live.extend(live_in[successor.index() as usize].iter().cloned());
        }
        access::terminator_uses(&block.terminator.kind, &mut live);
        let mut compact = live.clone();
        access::minimize(&mut compact);
        after.push(compact);

        let mut row = vec![PlaceSet::default(); block.statements.len()];
        for (position, statement) in block.statements.iter().enumerate().rev() {
            if let Some(definition) = access::statement_def(statement) {
                access::kill_place(&mut live, &definition);
            }
            access::statement_uses(statement, &mut live);
            let mut compact = live.clone();
            access::minimize(&mut compact);
            row[position] = compact;
        }
        before.push(row);
    }

    Liveness { before, after }
}
