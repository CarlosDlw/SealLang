//! Post-header installation for iterator defaults that depend on core types.
//!
//! `Iterator` is installed before user declarations so its methods are
//! available during name resolution. Methods that return `Option` require the
//! core enum's variant and field definitions, so they are appended once the
//! core enums have been lowered.

use seal_def::DefKind;
use seal_ty::AdtKind;

use crate::Protocol;
use crate::builtin::iterator::OptionSupport;

use super::Lowering;

impl<'a> Lowering<'a> {
    /// Appends the `Option`-returning iterator defaults when the core library is
    /// part of the compilation.
    pub(super) fn install_iterator_core_methods(&mut self) {
        let Some(option) = self.core_option() else {
            return;
        };
        let trait_def = self.hir.protocol_trait(Protocol::Iterator);
        let fn_traits = *self.hir.function_traits();
        let interner = self.interner.clone();
        let pending = crate::builtin::iterator::install_core_methods(
            self.hir_mut(),
            &interner,
            &fn_traits,
            trait_def,
            option,
        );
        crate::builtin::extend_pending_iterator_bodies(self.hir_mut(), pending);
    }

    /// Builds the compiler-owned iterator bodies queued by the header phase.
    pub(super) fn install_builtin_bodies(&mut self) {
        let interner = self.interner.clone();
        crate::builtin::install_pending_bodies(self.hir_mut(), &interner);
    }

    /// Finds the canonical core `Option` enum by package fact and variant
    /// shape, independent of module paths or user-defined enums.
    fn core_option(&self) -> Option<OptionSupport> {
        let option_name = self.interner.intern("Option");
        let some_name = self.interner.intern("Some");
        let none_name = self.interner.intern("None");
        let hir = &self.hir;
        for (def, data) in hir.definitions().iter_enumerated() {
            if data.kind != DefKind::Enum || data.name != option_name {
                continue;
            }
            let is_stdlib = hir
                .packages()
                .get(data.package)
                .is_some_and(|package| package.stdlib);
            if !is_stdlib {
                continue;
            }
            let Some(adt) = hir.adt(def) else {
                continue;
            };
            let definition = hir.ty_ctxt().adt(adt);
            if definition.kind != AdtKind::Enum || definition.generic_count != 1 {
                continue;
            }
            let Some(some_index) = definition
                .variants
                .iter()
                .position(|variant| variant.name == some_name)
            else {
                continue;
            };
            let Some(none_index) = definition
                .variants
                .iter()
                .position(|variant| variant.name == none_name)
            else {
                continue;
            };
            let some = &definition.variants[some_index];
            let none = &definition.variants[none_index];
            if some.fields.len() != 1 || !none.fields.is_empty() {
                continue;
            }
            let some_variant = definition
                .variant_index(some.def)
                .expect("the matched Some variant belongs to Option");
            let none_variant = definition
                .variant_index(none.def)
                .expect("the matched None variant belongs to Option");
            return Some(OptionSupport {
                def,
                adt,
                some_variant,
                none_variant,
                some_field: some.fields[0].def,
            });
        }
        None
    }
}
