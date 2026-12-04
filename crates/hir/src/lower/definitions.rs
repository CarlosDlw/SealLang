//! Compiling `@supermacro` definitions between the header phase and the bodies.
//!
//! A macro definition is a function whose body is not part of the program: it
//! runs inside the compiler. The front end lowers that body like any other, then
//! hands it to the [`MacroHost`](crate::MacroHost), which type-checks it and
//! lowers it to MIR.
//!
//! The pass runs before every other body. A definition therefore exists before
//! any body that calls it is lowered, which is what makes a package able to use
//! its own macros (design D11/D26). It also means the header phase is complete
//! when a body is compiled: a macro body sees the package's declarations, its
//! types, and its trait implementations, and never an inferred type of the
//! calling body.
//!
//! A definition that carries a broken contract was already reported by
//! [`super::Lowering::check_supermacro_contract`], and one whose body the host
//! cannot compile is reported by the host. Neither is compiled twice: the call
//! site reports the definition's own diagnostic.

use crate::{MacroDefId, MacroDefinition, MacroHost};

use super::headers::{BodyRequest, BodyRequestKind};
use super::{ItemRef, Lowering};

impl Lowering<'_> {
    /// Compiles every `@supermacro` definition of the package, in declaration
    /// order.
    ///
    /// The handle of each definition is assigned before the body is lowered, so
    /// the driver's compiled-definition table and the tree agree on the number
    /// even when a definition fails: the failure is a missing entry, not a
    /// missing definition.
    pub(super) fn compile_macro_definitions(&mut self, host: &mut dyn MacroHost) {
        // A macro body is type-checked before the rest of the package's bodies
        // exist, so every declaration's signature is lowered first: a body that
        // calls a function declared anywhere in the plan sees its declared types
        // instead of a missing entry.
        self.lower_declared_signatures();
        let owners: Vec<(ItemRef, seal_def::DefId)> = self
            .function_items
            .iter()
            .copied()
            .filter(|(_, owner)| self.is_macro_definition(*owner))
            .collect();
        for (index, (item, owner)) in owners.into_iter().enumerate() {
            let id = MacroDefId::new(index as u32);
            // A macro body sees the supermacro prelude, and an ordinary body does
            // not. The module is installed around this one body's lowering — the
            // only lowering it has, since a second request finds the first result
            // — so a name that is only in the prelude stays invisible everywhere
            // else (finding F10).
            let module = self.supermacro_prelude_module();
            let previous = std::mem::replace(&mut self.macro_prelude, module);
            // The definition joins the ancestor chain before its body is lowered:
            // a call to itself inside that body is a repetition the chain can
            // name, and `E2315` is reported without running anything.
            self.macro_chain.push(owner);
            self.lower_owner(BodyRequest {
                owner,
                item,
                kind: BodyRequestKind::Function,
            });
            let body = self.hir.body_id_of(owner);
            // A declaration without a body is not a macro: the contract pass
            // reported it, and there is nothing to compile.
            let spec = self
                .hir
                .supermacro_spec(owner)
                .cloned()
                .filter(|_| body.is_some());
            let (Some(body), Some(spec)) = (body, spec) else {
                self.macro_chain.pop();
                self.macro_prelude = previous;
                continue;
            };
            let compiled = host.compile_definition(MacroDefinition {
                id,
                owner,
                body,
                hir: &self.hir,
                spec: &spec,
            });
            self.macro_chain.pop();
            self.macro_prelude = previous;
            if compiled {
                self.hir.insert_supermacro_def(owner, id);
            }
        }
    }

    /// Returns the module whose public names a macro body sees unqualified.
    ///
    /// The supermacro surface lives in the standard library's
    /// `supermacro::prelude`, so the module is found by package fact (the
    /// standard library) and by the path the surface declares, never by a name
    /// invented here. A compilation without that module simply has no macro
    /// prelude, and a body that relies on it sees an unresolved name.
    pub(super) fn supermacro_prelude_module(&self) -> Option<crate::ModuleId> {
        let supermacro = self.interner.intern("supermacro");
        let prelude = self.interner.intern("prelude");
        for package in self.hir.packages().iter() {
            if !package.stdlib {
                continue;
            }
            let Some(module) = self.hir.child_module(package.root, supermacro) else {
                continue;
            };
            if let Some(prelude) = self.hir.child_module(module, prelude) {
                return Some(prelude);
            }
        }
        None
    }

    /// Returns whether `owner` is a macro definition with a valid contract.
    ///
    /// The definition is a macro when its declaration carries `@supermacro` and
    /// the contract pass accepted it. A rejected contract leaves an ordinary
    /// function behind, which is what keeps later phases from seeing a
    /// half-registered macro.
    pub(super) fn is_macro_definition(&self, owner: seal_def::DefId) -> bool {
        self.hir.supermacro_spec(owner).is_some() && !self.invalid_supermacros.contains(&owner)
    }
}
