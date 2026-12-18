//! Concrete `Self` resolution for expressions and patterns.
//!
//! Inside an impl, `Self` names the impl's concrete type. Construction and
//! pattern lowering need a nominal struct, enum, or union to resolve fields or
//! variants; this module turns the lowered self type into one
//! [`NominalPath`] and reports the diagnostics for contexts where `Self` has no
//! concrete aggregate.

use seal_ast::{GenericArgs, PrimitiveType};
use seal_error_codes as codes;
use seal_span::Span;
use seal_ty::{FloatTy, IntTy, TyId, TyKind, UintTy};

use super::Lowering;
use super::aliases::NominalPath;

impl Lowering<'_> {
    /// Returns the concrete nominal type `Self` names, without diagnostics.
    ///
    /// Returns `None` inside a trait default body, outside a trait or impl, or
    /// when the impl's self type is not a nominal aggregate.
    pub(super) fn concrete_self_nominal_silent(&self) -> Option<NominalPath> {
        let self_ty = self.self_ty?;
        let tcx = self.hir.ty_ctxt();
        match tcx.kind(self_ty) {
            TyKind::Adt { adt, args, regions } => Some(NominalPath {
                definition: tcx.adt(adt).def,
                args: Some(args),
                regions: (tcx.region_list_len(regions) > 0).then_some(regions),
            }),
            _ => None,
        }
    }

    /// Returns the concrete nominal type `Self` names, reporting why not.
    pub(super) fn concrete_self_nominal(&mut self, span: Span) -> Option<NominalPath> {
        if let Some(nominal) = self.concrete_self_nominal_silent() {
            return Some(nominal);
        }
        let Some(self_ty) = self.self_ty else {
            if self.generic_self_param().is_some() {
                self.report_self_not_constructible(
                    span,
                    "`Self` does not name a struct, enum, or union",
                    "construct the value in an `impl` block, or return a concrete type",
                );
            } else {
                self.error(
                    codes::E2059,
                    span,
                    "`Self` is only allowed in a trait or impl context",
                )
                .help("write the concrete type instead")
                .emit();
            }
            return None;
        };
        if matches!(self.hir.ty_ctxt().kind(self_ty), TyKind::Error) {
            return None;
        }
        let display = self.display_ty(self_ty);
        self.report_self_not_constructible(
            span,
            format!("`Self` names `{display}`, which is not a struct, enum, or union"),
            "construct the value through its concrete type, or implement the trait for a struct or enum",
        );
        None
    }

    fn report_self_not_constructible(
        &mut self,
        span: Span,
        message: impl Into<String>,
        help: impl Into<String>,
    ) {
        self.error(codes::E2128, span, message).help(help).emit();
    }

    /// Returns the primitive spelling of a lowered self type, when it is one.
    pub(super) fn self_ty_primitive(&self, ty: TyId) -> Option<PrimitiveType> {
        match self.hir.ty_ctxt().kind(ty) {
            TyKind::Bool => Some(PrimitiveType::Bool),
            TyKind::Char => Some(PrimitiveType::Char),
            TyKind::Str => Some(PrimitiveType::Str),
            TyKind::Int(kind) => Some(match kind {
                IntTy::I8 => PrimitiveType::I8,
                IntTy::I16 => PrimitiveType::I16,
                IntTy::I32 => PrimitiveType::I32,
                IntTy::I64 => PrimitiveType::I64,
                IntTy::I128 => PrimitiveType::I128,
                IntTy::Isize => PrimitiveType::Isize,
            }),
            TyKind::Uint(kind) => Some(match kind {
                UintTy::U8 => PrimitiveType::U8,
                UintTy::U16 => PrimitiveType::U16,
                UintTy::U32 => PrimitiveType::U32,
                UintTy::U64 => PrimitiveType::U64,
                UintTy::U128 => PrimitiveType::U128,
                UintTy::Usize => PrimitiveType::Usize,
            }),
            TyKind::Float(kind) => Some(match kind {
                FloatTy::F32 => PrimitiveType::F32,
                FloatTy::F64 => PrimitiveType::F64,
            }),
            _ => None,
        }
    }

    /// Rejects type arguments written on `Self` in expression position.
    ///
    /// The type arguments are still lowered so their own names and types are
    /// checked once.
    pub(super) fn reject_self_type_arguments(&mut self, args: &GenericArgs) {
        self.error(
            codes::E2053,
            args.span,
            "`Self` does not take type arguments",
        )
        .help("remove the type argument list")
        .emit();
        for argument in &args.args {
            if let seal_ast::GenericArg::Type(ty) = argument {
                let _ = self.lower_type(*ty);
            }
        }
    }
}
