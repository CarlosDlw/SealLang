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

use crate::{BodyId, DefinitionOutcome, MacroDefId, MacroDefinition};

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
    pub(super) fn compile_macro_definitions(&mut self) {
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
        // The plan is recorded before the first definition compiles: a body
        // lowered for a unit may invoke a definition that has not run yet, and
        // the fixed point compiles it first (design D40).
        self.macro_definitions = owners
            .iter()
            .enumerate()
            .map(|(index, (item, owner))| (MacroDefId::new(index as u32), *item, *owner))
            .collect();
        for (id, item, owner) in self.macro_definitions.clone() {
            self.compile_definition(id, item, owner);
        }
        self.macro_definitions.clear();
    }

    /// Compiles one definition with the code its unit reaches.
    ///
    /// The host may answer that the unit calls bodies the pass has not lowered;
    /// the pass lowers them and asks again. A definition invoked by one of those
    /// bodies is compiled on demand before it is needed, which is the design's
    /// fixed point over macro bodies (D40). A body that invokes a definition
    /// whose unit is already being compiled is a cycle the invocation reports as
    /// `E2360`, not something this pass can resolve.
    pub(super) fn compile_definition(
        &mut self,
        id: MacroDefId,
        item: ItemRef,
        owner: seal_def::DefId,
    ) -> bool {
        if self.hir.supermacro_def(owner).is_some() {
            return true;
        }
        if self.compiling_definitions.contains(&owner) {
            return false;
        }
        self.compiling_definitions.push(owner);
        let errors_before = self.dcx.error_count();
        // A body the unit reached may have reported a diagnostic while it was
        // lowered (a cycle, an unresolved name, a failed expansion). The unit is
        // not runnable then, and running it would report the same mistake again
        // at the call site.
        let compiled = self.compile_definition_unit(id, item, owner)
            && self.dcx.error_count() == errors_before;
        self.compiling_definitions.pop();
        if compiled {
            self.hir_mut().insert_supermacro_def(owner, id);
        }
        compiled
    }

    /// Lowers the definition's own body and asks the host until the unit is done,
    /// leaving the caller where it stood.
    ///
    /// The definition is compiled on demand, while the invocation that needs it
    /// is still being lowered, so the unit this pass returns to is the caller's
    /// and not the definition's.
    fn compile_definition_unit(
        &mut self,
        id: MacroDefId,
        item: ItemRef,
        owner: seal_def::DefId,
    ) -> bool {
        let saved = self.saved_unit();
        let compiled = self.compile_definition_body(id, item, owner);
        self.restore_unit(saved);
        compiled
    }

    /// Lowers the definition's own body and asks the host until the unit is done.
    fn compile_definition_body(
        &mut self,
        id: MacroDefId,
        item: ItemRef,
        owner: seal_def::DefId,
    ) -> bool {
        // A macro body sees the supermacro prelude, and an ordinary body does
        // not. The module is installed around this one body's lowering — the
        // only lowering it has, since a second request finds the first result
        // — so a name that is only in the prelude stays invisible everywhere
        // else (finding F10). A helper lowered for the unit is ordinary code
        // and sees no prelude.
        // The body's template tokens resolve at the definition, so the site is
        // interned once here; every invocation allocates a fresh context over
        // it, and a `quote!` literal carries that context.
        let unit = &self.files[item.unit];
        let site = seal_expand::DefSite {
            package: unit.package.index(),
            instance: unit.instance.index(),
            module: unit.module.index(),
            file: unit.file_index as u32,
        };
        let site = self.expander.intern_def_site(site);
        self.hir_mut().insert_supermacro_site(owner, site);
        // The definition joins the ancestor chain before its body is lowered:
        // a call to itself inside that body is a repetition the chain can
        // name, and `E2315` is reported without running anything.
        self.with_macro_prelude(owner, |this| {
            this.macro_chain.push(owner);
            this.lower_declared_signature_of(item, owner);
            this.lower_owner(BodyRequest {
                owner,
                item,
                kind: BodyRequestKind::Function,
            });
            this.macro_chain.pop();
        });
        let body = self.hir.body_id_of(owner);
        // A declaration without a body is not a macro: the contract pass
        // reported it, and there is nothing to compile.
        let Some(spec) = self.hir.supermacro_spec(owner).cloned() else {
            return false;
        };
        let Some(body) = body else {
            return false;
        };
        loop {
            let outcome = match self.host.as_deref_mut() {
                Some(host) => host.compile_definition(MacroDefinition {
                    id,
                    owner,
                    body,
                    hir: self.hir.as_ref(),
                    spec: &spec,
                }),
                // Without a runtime the body is still lowered, under the module
                // a macro body sees, but no definition is compiled.
                None => return false,
            };
            match outcome {
                DefinitionOutcome::Compiled => return true,
                DefinitionOutcome::Failed => return false,
                DefinitionOutcome::NeedsBodies(bodies) => {
                    let mut progressed = false;
                    for requested in bodies {
                        let before = self.hir.body_id_of(requested).is_some();
                        let lowered = self.lower_body_of(requested);
                        if lowered.is_some() && !before {
                            progressed = true;
                        }
                    }
                    if !progressed {
                        // The host asked for a body the pass cannot lower, and
                        // asking again would loop forever. This is a compiler
                        // bug, not a program error.
                        self.dcx.bug(format!(
                            "the unit of `{}` asked for bodies that cannot be lowered",
                            self.interner.resolve(self.hir.definitions().name(owner))
                        ));
                    }
                }
            }
        }
    }

    /// Lowers the body of `owner`, when this package declares one.
    ///
    /// The definition pass reaches functions and trait-method defaults; a body
    /// that belongs to another owner (a closure, a value) is lowered with the
    /// body that creates it. Returns the body id either way, so a caller can
    /// tell "already lowered" from "this owner has no body".
    fn lower_body_of(&mut self, owner: seal_def::DefId) -> Option<BodyId> {
        if let Some(body) = self.hir.body_id_of(owner) {
            return Some(body);
        }
        let request = self
            .function_items
            .iter()
            .find(|(_, candidate)| *candidate == owner)
            .map(|(item, _)| BodyRequest {
                owner,
                item: *item,
                kind: BodyRequestKind::Function,
            })
            .or_else(|| {
                self.trait_method_items
                    .iter()
                    .find(|(_, candidate)| *candidate == owner)
                    .map(|(item, _)| BodyRequest {
                        owner,
                        item: *item,
                        kind: BodyRequestKind::TraitMethod,
                    })
            })?;
        self.lower_declared_signature_of(request.item, owner);
        self.lower_owner(request);
        self.hir.body_id_of(owner)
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

    /// Returns whether `owner` was written as a `@supermacro` declaration.
    ///
    /// A rejected contract is still a macro declaration for name resolution:
    /// the editor and the diagnostic pass should see the authoring scope in the
    /// header and body even though the declaration is not callable. This is the
    /// question the prelude guard asks; callability asks
    /// [`Self::is_macro_definition`] instead.
    pub(super) fn is_supermacro_declaration(&self, owner: seal_def::DefId) -> bool {
        self.hir.supermacro_spec(owner).is_some() || self.invalid_supermacros.contains(&owner)
    }

    /// Runs `body` with the macro prelude installed for a macro declaration.
    ///
    /// The previous value is restored on every return path, including a panic,
    /// so a panic cannot leak the authoring surface into an ordinary body. The
    /// guard is deliberately a closure rather than a borrow-holding guard: the
    /// closure needs the whole lowering pass, and a guard borrowing only
    /// `macro_prelude` would make that borrow conflict.
    pub(super) fn with_macro_prelude<R>(
        &mut self,
        owner: seal_def::DefId,
        body: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if !self.is_supermacro_declaration(owner) {
            return body(self);
        }
        let module = self.supermacro_prelude_module();
        let previous = std::mem::replace(&mut self.macro_prelude, module);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(self)));
        self.macro_prelude = previous;
        match result {
            Ok(value) => value,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
}
