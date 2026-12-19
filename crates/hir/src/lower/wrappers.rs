//! Compiler-known storage wrapper validation and marking.
//!
//! The classifier in [`crate::builtin::wrappers`] names the canonical
//! `core::mem::ManuallyDrop`. Marking its aggregate changes a compiler rule:
//! `needs_drop` answers `false` for it, so a union accepts it as a field even
//! when `T` has a destructor, and a value of the wrapper is never dropped.
//!
//! The mark is applied only after the fields are lowered and only when the
//! declaration has the exact shape the rest of the compiler relies on: one type
//! parameter and one named field of that parameter's type, under the default
//! Seal representation. A declaration that does not match stays an ordinary
//! struct; the standard library then fails to use it as a union field with
//! `E2112`, which points at the declaration that broke the contract instead of
//! silently changing how its bytes are treated.

use seal_ty::TyKind;

use super::Lowering;

impl Lowering<'_> {
    /// Marks every canonical compiler wrapper whose shape matches the contract.
    pub(super) fn mark_compiler_wrappers(&mut self) {
        let items = self.struct_items.clone();
        for (item, definition) in items {
            self.enter_unit(item.unit);
            if self
                .hir
                .compiler_wrapper(definition, &self.interner)
                .is_none()
            {
                continue;
            }
            let Some(generics) = self.hir.generics(definition) else {
                continue;
            };
            let [parameter] = generics.params.as_slice() else {
                continue;
            };
            let Some(adt) = self.hir.adt(definition) else {
                continue;
            };
            let definition_data = self.hir.ty_ctxt().adt(adt);
            if definition_data.is_c_repr() {
                continue;
            }
            let [field] = definition_data.fields.as_slice() else {
                continue;
            };
            let TyKind::Param(field_parameter) = self.hir.ty_ctxt().kind(field.ty) else {
                continue;
            };
            if parameter.ty_param() != Some(field_parameter) {
                continue;
            }
            self.hir.ty_ctxt().mark_adt_dropless(adt);
        }
    }
}
