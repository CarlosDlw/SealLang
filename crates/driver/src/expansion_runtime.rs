//! The state one expansion chain shares with the runs inside it.
//!
//! A macro body can ask the compiler to expand another macro. The nested run is
//! not a new build: it is the same chain, so it charges the same budget, counts
//! against the same depth, and joins the same cycle stack. This module owns that
//! shared state, and keeps the table of definitions the chain can reach.
//!
//! The table is shared by pointer, not copied: compiling a definition while a
//! run holds the table would invalidate it, so a definition that has not been
//! compiled when the snapshot is taken is not reachable from the nested run.

use std::cell::RefCell;
use std::rc::Rc;

use seal_def::DefId;
use seal_hash::Fingerprint;
use seal_supermacro::{BudgetHandle, MacroDef, MacroDefId, MacroTable};

/// The definitions and the stack one chain shares.
pub(crate) struct Runtime {
    table: Rc<MacroTable>,
    budget: BudgetHandle,
    /// The definitions a resolution handed out, in reference order.
    ///
    /// A reference is an index into this list, so a body can pass it back
    /// without the driver exposing a definition id, and a reference from another
    /// invocation names nothing here.
    references: RefCell<Vec<DefId>>,
    /// The frames currently running, outermost first.
    stack: RefCell<Vec<Frame>>,
}

/// One running invocation.
struct Frame {
    definition: DefId,
    arguments: Fingerprint,
    name: String,
}

impl Runtime {
    /// Creates the runtime for one chain.
    pub(crate) fn new(table: Rc<MacroTable>, budget: BudgetHandle) -> Rc<Self> {
        Rc::new(Self {
            table,
            budget,
            references: RefCell::new(Vec::new()),
            stack: RefCell::new(Vec::new()),
        })
    }

    /// Returns the chain's budget.
    pub(crate) fn budget(&self) -> &BudgetHandle {
        &self.budget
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

    /// Enters one frame, refusing a re-entry with the same input.
    ///
    /// The cycle is the pair, not the definition: a macro that expands its own
    /// name with smaller input is a normal recursion and terminates; the same
    /// definition with the same tokens would never terminate, so it is refused
    /// before it runs.
    pub(crate) fn enter(
        &self,
        definition: DefId,
        arguments: Fingerprint,
        name: &str,
    ) -> Result<(), String> {
        let mut stack = self.stack.borrow_mut();
        if let Some(position) = stack
            .iter()
            .position(|frame| frame.definition == definition && frame.arguments == arguments)
        {
            let mut chain: Vec<&str> = stack[position..]
                .iter()
                .map(|frame| frame.name.as_str())
                .collect();
            chain.push(name);
            return Err(format!(
                "the macro `{name}` expands to itself with the same input: {}",
                chain.join(" -> ")
            ));
        }
        stack.push(Frame {
            definition,
            arguments,
            name: name.to_owned(),
        });
        Ok(())
    }

    /// Leaves the frame [`Runtime::enter`] pushed.
    pub(crate) fn leave(&self) {
        self.stack.borrow_mut().pop();
    }

    /// Enters one frame and returns a guard that leaves it on drop.
    ///
    /// The guard is what keeps the stack balanced across the early returns of a
    /// run: every path out of the invocation, including a refused one, pops the
    /// frame it pushed.
    pub(crate) fn enter_frame(
        self: &Rc<Self>,
        definition: DefId,
        arguments: Fingerprint,
        name: &str,
    ) -> Result<FrameGuard, String> {
        self.enter(definition, arguments, name)?;
        Ok(FrameGuard {
            runtime: Rc::clone(self),
        })
    }
}

/// A frame that leaves the stack when it is dropped.
pub(crate) struct FrameGuard {
    runtime: Rc<Runtime>,
}

impl Drop for FrameGuard {
    fn drop(&mut self) {
        self.runtime.leave();
    }
}
