//! The state one expansion chain shares with the runs inside it.
//!
//! A macro body can ask the compiler to expand another macro. The nested run is
//! not a new build: it is the same chain, so it charges the same budget, opens a
//! frame on the same stack, and joins the same cycle check. This module owns that
//! shared state, and keeps the table of definitions the chain can reach.
//!
//! The table is shared by pointer, not copied: compiling a definition while a
//! run holds the table would invalidate it, so a definition that has not been
//! compiled when the snapshot is taken is not reachable from the nested run.

use std::cell::RefCell;
use std::rc::Rc;

use seal_def::DefId;
use seal_hash::Fingerprint;
use seal_supermacro::{
    BudgetHandle, ChainEnter, ChainEnterError, ChainHandle, ChainPath, MacroDef, MacroDefId,
    MacroTable,
};

/// The definitions and the chain one top-level invocation shares.
pub(crate) struct Runtime {
    table: Rc<MacroTable>,
    budget: BudgetHandle,
    chain: ChainHandle,
    /// The definitions a resolution handed out, in reference order.
    ///
    /// A reference is an index into this list, so a body can pass it back
    /// without the driver exposing a definition id, and a reference from another
    /// invocation names nothing here.
    references: RefCell<Vec<DefId>>,
}

impl Runtime {
    /// Creates the runtime for one chain.
    pub(crate) fn new(table: Rc<MacroTable>, budget: BudgetHandle, chain: ChainHandle) -> Rc<Self> {
        Rc::new(Self {
            table,
            budget,
            chain,
            references: RefCell::new(Vec::new()),
        })
    }

    /// Returns the chain's budget.
    pub(crate) fn budget(&self) -> &BudgetHandle {
        &self.budget
    }

    /// Returns the chain the runs share.
    pub(crate) fn chain(&self) -> &ChainHandle {
        &self.chain
    }

    /// Records a resolved definition and returns its reference.
    ///
    /// The same definition keeps its reference, so a body that resolves a name
    /// twice compares equal handles.
    pub(crate) fn register(&self, definition: DefId) -> u64 {
        let mut references = self.references.borrow_mut();
        if let Some(index) = references.iter().position(|entry| *entry == definition) {
            return index as u64;
        }
        references.push(definition);
        (references.len() - 1) as u64
    }

    /// Returns the definition a reference names.
    pub(crate) fn definition(&self, reference: u64) -> Option<DefId> {
        usize::try_from(reference)
            .ok()
            .and_then(|index| self.references.borrow().get(index).copied())
    }

    /// Returns the compiled definition `id` names.
    pub(crate) fn compiled(&self, id: MacroDefId) -> Option<&MacroDef> {
        self.table.get(id)
    }

    /// Opens one frame and returns the guard that closes it.
    ///
    /// The cycle check is the pair, not the definition: a macro that expands its
    /// own name with smaller input is normal recursion and terminates; the same
    /// definition with the same tokens would never terminate, so it is refused
    /// before it runs. The chain refuses a cycle or a limit before pushing the
    /// frame, and the guard is the only writer that pops it.
    pub(crate) fn enter_frame(
        &self,
        definition: DefId,
        arguments: Fingerprint,
        name: &str,
    ) -> Result<ChainEnter, ChainEnterError> {
        self.chain.enter(definition, name, arguments)
    }
}

/// Renders the cycle message both expansion paths report as `E2315`.
pub(crate) fn cycle_message(path: &ChainPath) -> String {
    let name = path
        .frames()
        .last()
        .map_or("the macro", |frame| frame.name.as_str());
    format!("the macro `{name}` expands to itself with the same input: {path}")
}
