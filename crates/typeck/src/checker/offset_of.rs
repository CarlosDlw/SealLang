//! The compile-time `offset_of::<T>(field.path)` query.
//!
//! The selector is a field path, not a value expression. Type checking resolves
//! each named or tuple selection to a declaration-order field index and records
//! the path for MIR. The byte offset itself is computed from the target layout
//! after monomorphization, so a generic query works for every concrete
//! instantiation.

use seal_error_codes as codes;
use seal_hir::{HirExprId, OffsetSelector};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{AdtKind, TyId, TyKind};

use super::Checker;

/// A field path that does not describe a valid offset.
enum OffsetFailure {
    /// The selected type has no named or tuple fields.
    NoFields(TyId),
    /// An enum has no direct fields outside a variant.
    Enum(TyId),
    /// The aggregate does not declare the selected name.
    MissingField { ty: TyId, name: Symbol },
    /// The selected field is an unsized tail with a dynamic offset.
    UnsizedTail(TyId),
}

impl Checker<'_> {
    /// Checks `offset_of::<T>(field.path)` and types it as `usize`.
    ///
    /// The queried type must be sized. A valid path records its resolved field
    /// indices in the body results so MIR can apply the concrete layout.
    pub(super) fn check_offset_of(
        &mut self,
        expr: HirExprId,
        ty: TyId,
        path: &[OffsetSelector],
        span: Span,
    ) -> TyId {
        if self.is_error(ty) {
            return self.error_ty();
        }
        if !self.hir.ty_ctxt().is_custom_dst(ty) {
            let ty = self.storage_ty(ty, span, "an offset query");
            if self.is_error(ty) {
                return self.error_ty();
            }
        }
        if let Some(path) = self.resolve_offset_path(ty, path) {
            self.results.record_offset_path(expr, path);
        }
        self.usize_ty()
    }

    /// Resolves one field path against `ty` into declaration-order indices.
    fn resolve_offset_path(&mut self, ty: TyId, path: &[OffsetSelector]) -> Option<Vec<usize>> {
        let mut current = ty;
        let mut resolved = Vec::with_capacity(path.len());
        for selector in path {
            match *selector {
                OffsetSelector::Named { name, span } => {
                    let field = {
                        let tcx = self.hir.ty_ctxt();
                        match tcx.kind(current) {
                            TyKind::Adt { adt, args } => {
                                let definition = tcx.adt(adt);
                                if definition.kind == AdtKind::Enum {
                                    Err(OffsetFailure::Enum(current))
                                } else {
                                    match tcx.field_by_name(adt, name) {
                                        Some(field) => {
                                            let index = definition
                                                .fields
                                                .iter()
                                                .position(|candidate| candidate.def == field.def)
                                                .expect("a declared field has an index");
                                            if tcx
                                                .unsized_tail(adt, args)
                                                .is_some_and(|tail| tail.field_index == index)
                                            {
                                                Err(OffsetFailure::UnsizedTail(current))
                                            } else {
                                                Ok((
                                                    index,
                                                    field.def,
                                                    tcx.substitute(field.ty, args),
                                                ))
                                            }
                                        }
                                        None => {
                                            Err(OffsetFailure::MissingField { ty: current, name })
                                        }
                                    }
                                }
                            }
                            _ => Err(OffsetFailure::NoFields(current)),
                        }
                    };
                    let (index, field, field_ty) = match field {
                        Ok(field) => field,
                        Err(failure) => {
                            self.report_offset_failure(failure, span);
                            return None;
                        }
                    };
                    let _ = self.require_item_visible(field, span);
                    self.warn_deprecated(field, span);
                    resolved.push(index);
                    current = field_ty;
                }
                OffsetSelector::Tuple { index, span } => {
                    let element = {
                        let tcx = self.hir.ty_ctxt();
                        match tcx.kind(current) {
                            TyKind::Tuple(tuple) => {
                                let elements = tcx.tuple_elements(tuple);
                                if index >= elements.len() {
                                    Err((current, elements.len()))
                                } else {
                                    Ok(elements[index])
                                }
                            }
                            _ => Err((current, 0)),
                        }
                    };
                    let element = match element {
                        Ok(element) => element,
                        Err((ty, arity)) => {
                            if arity == 0 {
                                self.error(
                                    codes::E3015,
                                    span,
                                    format!("the type `{}` has no tuple fields", self.ty_text(ty)),
                                )
                                .help(
                                    "select a named field of a struct or union, or a tuple element",
                                )
                                .emit();
                            } else {
                                self.error(
                                    codes::E3036,
                                    span,
                                    format!(
                                        "tuple index {index} is out of bounds for `{}` with {arity} elements",
                                        self.ty_text(ty)
                                    ),
                                )
                                .help(format!("use an index below {arity}"))
                                .emit();
                            }
                            return None;
                        }
                    };
                    resolved.push(index);
                    current = element;
                }
            }
        }
        Some(resolved)
    }

    /// Reports why a selected field path has no offset.
    fn report_offset_failure(&mut self, failure: OffsetFailure, span: Span) {
        match failure {
            OffsetFailure::NoFields(ty) => {
                self.error(
                    codes::E3015,
                    span,
                    format!("the type `{}` has no fields", self.ty_text(ty)),
                )
                .help("only structs, unions, and tuples have fields to offset")
                .emit();
            }
            OffsetFailure::Enum(ty) => {
                self.error(
                    codes::E3015,
                    span,
                    format!("the enum `{}` has no direct fields", self.ty_text(ty)),
                )
                .help("enum fields belong to a variant, so select a struct, union, or tuple field")
                .emit();
            }
            OffsetFailure::MissingField { ty, name } => {
                self.error(
                    codes::E2007,
                    span,
                    format!(
                        "the type `{}` has no field `{}`",
                        self.ty_text(ty),
                        self.interner.resolve(name)
                    ),
                )
                .help("check the field name against the declaration")
                .emit();
            }
            OffsetFailure::UnsizedTail(ty) => {
                self.error(
                    codes::E3122,
                    span,
                    format!(
                        "cannot take the offset of the unsized tail of `{}`",
                        self.ty_text(ty)
                    ),
                )
                .help("the tail offset depends on the value's metadata; select a prefix field instead")
                .emit();
            }
        }
    }
}
