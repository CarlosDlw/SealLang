//! Compiler-known storage wrappers.
//!
//! One standard-library type changes a compiler rule instead of adding a new
//! kind: `core::mem::ManuallyDrop<T>` holds a `T` and never drops it. The
//! compiler recognizes the canonical declaration by package, module, and name,
//! the same way [`crate::BuiltinFunction`] recognizes `core::mem::forget`, and
//! marks its aggregate as dropless.
//!
//! Only the declaration is recognized here. The wrapper's shape is checked
//! after its fields are lowered; a declaration that does not match stays an
//! ordinary struct, so nothing outside the standard library can claim the
//! behavior by accident.

use seal_def::DefKind;
use seal_symbol::Interner;

use crate::Hir;

/// A nominal type whose storage the compiler treats specially.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompilerWrapper {
    /// `core::mem::ManuallyDrop<T>`: layout of `T`, never dropped.
    ManuallyDrop,
}

impl Hir {
    /// Returns the compiler wrapper named by `def`, if any.
    ///
    /// Only the canonical `core` declaration is recognized. A user struct named
    /// `ManuallyDrop`, or a module named `mem` in another package, is an
    /// ordinary struct: project validation reserves the package name `core` for
    /// the standard library, so a user package cannot impersonate it.
    pub fn compiler_wrapper(
        &self,
        def: seal_def::DefId,
        interner: &Interner,
    ) -> Option<CompilerWrapper> {
        let definition = self.definitions().get(def);
        if definition.kind != DefKind::Struct {
            return None;
        }
        if interner.resolve(self.package(definition.package).name) != "core"
            || interner.resolve(definition.name) != "ManuallyDrop"
        {
            return None;
        }
        let module = self.module(definition.module);
        let [segment] = module.path.segments() else {
            return None;
        };
        if interner.resolve(*segment) != "mem" {
            return None;
        }
        Some(CompilerWrapper::ManuallyDrop)
    }
}
