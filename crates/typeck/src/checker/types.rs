//! Type queries and display used by the checker.

use seal_ast::PrimitiveType;
use seal_hir::primitive_kind;
use seal_layout::{LayoutCtxt, LayoutError};
use seal_ty::{ConstArg, FnPtrDef, FnSigDef, GenericArg, RefKind, SubstsId, TyId, TyKind};

use super::Checker;

impl Checker<'_> {
    pub(super) fn interned(&self, kind: TyKind) -> TyId {
        self.hir.ty_ctxt().lookup(kind).unwrap_or_else(|| {
            panic!(
                "type `{kind:?}` was not interned during HIR lowering; \
                 this is an internal compiler error"
            )
        })
    }

    pub(super) fn unit(&self) -> TyId {
        self.interned(TyKind::Unit)
    }

    pub(super) fn bool_ty(&self) -> TyId {
        self.interned(TyKind::Bool)
    }

    pub(super) fn char_ty(&self) -> TyId {
        self.interned(TyKind::Char)
    }

    fn primitive(&self, primitive: PrimitiveType) -> TyId {
        self.interned(primitive_kind(primitive, self.hir.ty_ctxt().c_abi()))
    }

    pub(super) fn i32_ty(&self) -> TyId {
        self.primitive(PrimitiveType::I32)
    }

    pub(super) fn u32_ty(&self) -> TyId {
        self.primitive(PrimitiveType::U32)
    }

    pub(super) fn isize_ty(&self) -> TyId {
        self.primitive(PrimitiveType::Isize)
    }

    pub(super) fn u8_ty(&self) -> TyId {
        self.primitive(PrimitiveType::U8)
    }

    pub(super) fn f64_ty(&self) -> TyId {
        self.primitive(PrimitiveType::F64)
    }

    pub(super) fn error_ty(&self) -> TyId {
        self.interned(TyKind::Error)
    }

    pub(super) fn never(&self) -> TyId {
        self.interned(TyKind::Never)
    }

    pub(super) fn usize_ty(&self) -> TyId {
        self.primitive(PrimitiveType::Usize)
    }

    pub(super) fn array_ty(&self, element: TyId, length: u64) -> TyId {
        self.hir.ty_ctxt().array_ty(element, length)
    }

    pub(super) fn array_parts_arg(&self, ty: TyId) -> Option<(TyId, ConstArg)> {
        self.hir.ty_ctxt().array_parts(ty)
    }

    /// Returns `true` when the const argument still mentions an inference
    /// variable or a hole.
    pub(super) fn const_arg_contains_infer(&self, argument: ConstArg) -> bool {
        match argument {
            ConstArg::Infer(_) | ConstArg::Hole { .. } => true,
            ConstArg::Unevaluated { args, .. } => self
                .hir
                .ty_ctxt()
                .substs_args(args)
                .into_iter()
                .any(|argument| match argument {
                    GenericArg::Type(ty) => self.contains_infer(ty),
                    GenericArg::Const(value) => self.const_arg_contains_infer(value),
                }),
            ConstArg::Param(_) | ConstArg::Value { .. } | ConstArg::Error => false,
        }
    }

    pub(super) fn slice_ty(&self, element: TyId) -> TyId {
        self.hir.ty_ctxt().slice_ty(element)
    }

    pub(super) fn slice_parts(&self, ty: TyId) -> Option<TyId> {
        self.hir.ty_ctxt().slice_parts(ty)
    }

    pub(super) fn str_ref_ty(&self) -> TyId {
        let str_ty = self.interned(TyKind::Str);
        self.interned(TyKind::Ref {
            kind: RefKind::Shared,
            region: seal_ty::RegionKind::Erased,
            pointee: str_ty,
        })
    }

    /// Returns the reference type `kind` to `pointee`, interning it if needed.
    ///
    /// Borrowing a place creates a type the source never wrote, so this cannot
    /// go through [`Checker::interned`], which only looks up existing kinds.
    pub(super) fn ref_ty(&self, kind: RefKind, pointee: TyId) -> TyId {
        self.hir.ty_ctxt().ref_ty_with(kind, pointee)
    }

    /// Follows inference bindings at the top level of `ty`.
    pub(super) fn resolve(&mut self, ty: TyId) -> TyId {
        self.infer.resolve_shallow(self.hir.ty_ctxt(), ty)
    }

    /// Replaces every bound inference variable inside `ty`.
    pub(super) fn resolve_deep(&mut self, ty: TyId) -> TyId {
        self.infer.resolve_deep(self.hir.ty_ctxt(), ty)
    }

    /// Returns `true` if `ty` still contains an unresolved variable.
    pub(super) fn contains_infer(&self, ty: TyId) -> bool {
        match self.hir.ty_ctxt().kind(ty) {
            TyKind::Infer(_) => true,
            TyKind::Ref { pointee, .. } => self.contains_infer(pointee),
            TyKind::Array { element, length } => {
                self.contains_infer(element)
                    || matches!(length, ConstArg::Infer(_) | ConstArg::Hole { .. })
            }
            TyKind::Slice { element } => self.contains_infer(element),
            TyKind::Tuple(tuple) => self
                .hir
                .ty_ctxt()
                .tuple_elements(tuple)
                .into_iter()
                .any(|element| self.contains_infer(element)),
            TyKind::Adt { args, .. } => {
                self.hir
                    .ty_ctxt()
                    .substs_args(args)
                    .into_iter()
                    .any(|argument| match argument {
                        GenericArg::Type(ty) => self.contains_infer(ty),
                        GenericArg::Const(value) => self.const_arg_contains_infer(value),
                    })
            }
            _ => false,
        }
    }

    /// Substitutes flattened type arguments into `ty`.
    pub(super) fn substitute(&self, ty: TyId, args: SubstsId) -> TyId {
        self.hir.ty_ctxt().substitute(ty, args)
    }

    pub(super) fn ty_text(&self, ty: TyId) -> String {
        self.hir
            .ty_ctxt()
            .display_with(ty, self.interner)
            .to_string()
    }

    pub(super) fn is_error(&self, ty: TyId) -> bool {
        matches!(self.hir.ty_ctxt().kind(ty), TyKind::Error)
    }

    pub(super) fn is_never(&self, ty: TyId) -> bool {
        matches!(self.hir.ty_ctxt().kind(ty), TyKind::Never)
    }

    pub(super) fn is_bool(&self, ty: TyId) -> bool {
        matches!(self.hir.ty_ctxt().kind(ty), TyKind::Bool)
    }

    pub(super) fn is_unit(&self, ty: TyId) -> bool {
        matches!(self.hir.ty_ctxt().kind(ty), TyKind::Unit)
    }

    pub(super) fn is_char(&self, ty: TyId) -> bool {
        matches!(self.hir.ty_ctxt().kind(ty), TyKind::Char)
    }

    pub(super) fn is_float(&self, ty: TyId) -> bool {
        matches!(self.hir.ty_ctxt().kind(ty), TyKind::Float(_))
    }

    pub(super) fn is_integer(&self, ty: TyId) -> bool {
        matches!(
            self.hir.ty_ctxt().kind(ty),
            TyKind::Int(_) | TyKind::Uint(_)
        )
    }

    pub(super) fn is_numeric(&self, ty: TyId) -> bool {
        matches!(
            self.hir.ty_ctxt().kind(ty),
            TyKind::Int(_) | TyKind::Uint(_) | TyKind::Float(_)
        )
    }

    pub(super) fn is_sized(&self, ty: TyId) -> bool {
        self.hir.ty_ctxt().is_sized(ty)
    }

    pub(super) fn is_copy(&self, ty: TyId) -> bool {
        self.hir.ty_ctxt().is_copy_with(ty, &self.env)
    }

    /// Returns `true` when dropping `ty` runs a destructor under `env`.
    pub(super) fn needs_drop(&self, ty: TyId) -> bool {
        self.hir.ty_ctxt().needs_drop_with(ty, &self.env)
    }

    /// Returns `true` if `ty` is `Copy` under `env`.
    pub(super) fn is_copy_with(&self, ty: TyId, env: &seal_ty::ParamEnv) -> bool {
        self.hir.ty_ctxt().is_copy_with(ty, env)
    }

    /// Returns the bit width of an integer type, resolving `isize`/`usize` from
    /// the target's pointer width.
    pub(super) fn integer_bits(&self, ty: TyId) -> Option<u16> {
        match self.hir.ty_ctxt().kind(ty) {
            TyKind::Int(int) => Some(int.bits().unwrap_or(self.pointer_bits())),
            TyKind::Uint(uint) => Some(uint.bits().unwrap_or(self.pointer_bits())),
            _ => None,
        }
    }

    pub(super) fn pointer_bits(&self) -> u16 {
        u16::from(self.pointer_width)
    }

    /// Returns `true` when `found` satisfies `expected`.
    ///
    /// `Error` absorbs anything: its diagnostic was already reported. `Never`
    /// fits every type because the expression cannot produce a value.
    pub(super) fn is_compatible(&self, expected: TyId, found: TyId) -> bool {
        expected == found || self.is_error(expected) || self.is_error(found) || self.is_never(found)
    }

    /// Returns `true` when `ty` contains a const argument whose value is not
    /// concrete, such as a parameter, inference variable, or unevaluated
    /// expression.
    ///
    /// Layout queries need a concrete size or alignment; a dependent type
    /// cannot answer one before monomorphization.
    pub(super) fn type_depends_on_const(&self, ty: TyId) -> bool {
        if self.is_error(ty) {
            return false;
        }
        let tcx = self.hir.ty_ctxt();
        let substs_depend = |substs: SubstsId| {
            tcx.substs_args(substs).iter().any(|arg| match arg {
                GenericArg::Type(inner) => self.type_depends_on_const(*inner),
                GenericArg::Const(const_arg) => Self::const_arg_is_symbolic(*const_arg),
            })
        };
        match tcx.kind(ty) {
            TyKind::Array { element, length } => {
                self.type_depends_on_const(element) || Self::const_arg_is_symbolic(length)
            }
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                self.type_depends_on_const(pointee)
            }
            TyKind::Slice { element } => self.type_depends_on_const(element),
            TyKind::Tuple(tuple) => tcx
                .tuple_elements(tuple)
                .iter()
                .any(|element| self.type_depends_on_const(*element)),
            TyKind::Adt { args, .. } | TyKind::Dyn { args, .. } => substs_depend(args),
            TyKind::Projection { self_ty, args, .. } => {
                self.type_depends_on_const(self_ty) || substs_depend(args)
            }
            TyKind::FnPtr(_) => tcx.fn_ptr_parts(ty).is_some_and(|definition| {
                definition
                    .params
                    .iter()
                    .any(|param| self.type_depends_on_const(*param))
                    || self.type_depends_on_const(definition.ret)
            }),
            TyKind::FnSig(id) => {
                let definition = tcx.fn_sig(id);
                definition
                    .params
                    .iter()
                    .any(|param| self.type_depends_on_const(*param))
                    || self.type_depends_on_const(definition.ret)
            }
            _ => false,
        }
    }

    /// Returns `true` when `ty` mentions an unevaluated const expression.
    pub(super) fn type_has_unevaluated_const(&self, ty: TyId) -> bool {
        if self.is_error(ty) {
            return false;
        }
        let tcx = self.hir.ty_ctxt();
        let substs_have = |substs: SubstsId| {
            tcx.substs_args(substs).iter().any(|arg| match arg {
                GenericArg::Type(inner) => self.type_has_unevaluated_const(*inner),
                GenericArg::Const(ConstArg::Unevaluated { .. }) => true,
                GenericArg::Const(
                    ConstArg::Value { .. }
                    | ConstArg::Param(_)
                    | ConstArg::Hole { .. }
                    | ConstArg::Infer(_)
                    | ConstArg::Error,
                ) => false,
            })
        };
        match tcx.kind(ty) {
            TyKind::Array { element, length } => {
                self.type_has_unevaluated_const(element)
                    || matches!(length, ConstArg::Unevaluated { .. })
            }
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                self.type_has_unevaluated_const(pointee)
            }
            TyKind::Slice { element } => self.type_has_unevaluated_const(element),
            TyKind::Tuple(tuple) => tcx
                .tuple_elements(tuple)
                .iter()
                .any(|element| self.type_has_unevaluated_const(*element)),
            TyKind::Adt { args, .. } | TyKind::Dyn { args, .. } => substs_have(args),
            TyKind::Projection { self_ty, args, .. } => {
                self.type_has_unevaluated_const(self_ty) || substs_have(args)
            }
            TyKind::FnPtr(_) => tcx.fn_ptr_parts(ty).is_some_and(|definition| {
                definition
                    .params
                    .iter()
                    .any(|param| self.type_has_unevaluated_const(*param))
                    || self.type_has_unevaluated_const(definition.ret)
            }),
            TyKind::FnSig(id) => {
                let definition = tcx.fn_sig(id);
                definition
                    .params
                    .iter()
                    .any(|param| self.type_has_unevaluated_const(*param))
                    || self.type_has_unevaluated_const(definition.ret)
            }
            _ => false,
        }
    }

    /// Returns `true` when a const argument cannot provide a concrete value.
    pub(super) fn const_arg_is_symbolic(arg: ConstArg) -> bool {
        matches!(
            arg,
            ConstArg::Param(_)
                | ConstArg::Unevaluated { .. }
                | ConstArg::Hole { .. }
                | ConstArg::Infer(_)
        )
    }

    /// Resolves a declared type for storage, reporting unsized types and
    /// arrays that cannot fit in the target's address space.
    ///
    /// The returned type is the error type when the declaration is invalid, so
    /// later checks do not cascade from a value that cannot be stored.
    pub(super) fn storage_ty(&mut self, ty: TyId, span: seal_span::Span, what: &str) -> TyId {
        let ty = self.validate_array_lengths(ty, span);
        if self.is_error(ty) {
            return ty;
        }
        if !self.is_sized(ty) {
            self.report_unsized(span, ty, what);
            return self.error_ty();
        }
        if self.array_exceeds_address_space(ty) {
            self.report_array_too_large(span, ty, what);
            return self.error_ty();
        }
        ty
    }

    /// Validates every array length inside a type after normalization.
    ///
    /// Literal lengths are checked while lowering; an evaluated expression
    /// length is only known here, so range and scalar-type errors are reported
    /// before layout or code generation sees the type.
    fn validate_array_lengths(&mut self, ty: TyId, span: seal_span::Span) -> TyId {
        if self.is_error(ty) {
            return ty;
        }
        let tcx = self.hir.ty_ctxt();
        match tcx.kind(ty) {
            TyKind::Array { element, length } => {
                let checked_element = self.validate_array_lengths(element, span);
                let checked = self.check_array_length_arg(length, span);
                if matches!(checked, ConstArg::Error) {
                    return self.error_ty();
                }
                if checked_element != element || checked != length {
                    tcx.array_ty_with(checked_element, checked)
                } else {
                    ty
                }
            }
            TyKind::Ref {
                kind,
                region,
                pointee,
            } => {
                let checked = self.validate_array_lengths(pointee, span);
                if checked != pointee {
                    tcx.ref_ty_with_region(kind, region, checked)
                } else {
                    ty
                }
            }
            TyKind::RawPtr { kind, pointee } => {
                let checked = self.validate_array_lengths(pointee, span);
                if checked != pointee {
                    tcx.raw_ptr_ty_with(kind, checked)
                } else {
                    ty
                }
            }
            TyKind::Slice { element } => {
                let checked = self.validate_array_lengths(element, span);
                if checked != element {
                    tcx.slice_ty(checked)
                } else {
                    ty
                }
            }
            TyKind::Tuple(tuple) => {
                let elements = tcx.tuple_elements(tuple);
                let checked: Vec<TyId> = elements
                    .iter()
                    .map(|element| self.validate_array_lengths(*element, span))
                    .collect();
                if checked != elements {
                    tcx.tuple_ty(&checked)
                } else {
                    ty
                }
            }
            TyKind::Adt { adt, args, regions } => {
                let checked = self.validate_substs_arrays(args, span);
                if checked != args {
                    tcx.adt_ty_with_regions(adt, checked, regions)
                } else {
                    ty
                }
            }
            TyKind::Dyn {
                trait_def,
                args,
                bindings,
                regions,
                region,
            } => {
                let checked = self.validate_substs_arrays(args, span);
                if checked != args {
                    tcx.dyn_ty_with_regions(trait_def, checked, bindings, regions, region)
                } else {
                    ty
                }
            }
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => {
                let checked_self = self.validate_array_lengths(self_ty, span);
                let checked_args = self.validate_substs_arrays(args, span);
                if checked_self != self_ty || checked_args != args {
                    tcx.projection_ty(assoc, checked_self, checked_args)
                } else {
                    ty
                }
            }
            TyKind::FnPtr(_) => {
                let Some(definition) = tcx.fn_ptr_parts(ty) else {
                    return ty;
                };
                let params: Vec<TyId> = definition
                    .params
                    .iter()
                    .map(|param| self.validate_array_lengths(*param, span))
                    .collect();
                let ret = self.validate_array_lengths(definition.ret, span);
                if params != definition.params || ret != definition.ret {
                    tcx.fn_ptr_ty(FnPtrDef {
                        params,
                        ret,
                        is_unsafe: definition.is_unsafe,
                    })
                } else {
                    ty
                }
            }
            TyKind::FnSig(id) => {
                let definition = tcx.fn_sig(id);
                let params: Vec<TyId> = definition
                    .params
                    .iter()
                    .map(|param| self.validate_array_lengths(*param, span))
                    .collect();
                let ret = self.validate_array_lengths(definition.ret, span);
                if params != definition.params || ret != definition.ret {
                    tcx.fn_sig_ty(FnSigDef {
                        abi: definition.abi,
                        params,
                        ret,
                        variadic: definition.variadic,
                    })
                } else {
                    ty
                }
            }
            _ => ty,
        }
    }

    fn validate_substs_arrays(&mut self, args: SubstsId, span: seal_span::Span) -> SubstsId {
        let tcx = self.hir.ty_ctxt();
        let arguments = tcx.substs_args(args);
        let checked: Vec<GenericArg> = arguments
            .iter()
            .map(|argument| match argument {
                GenericArg::Type(ty) => GenericArg::Type(self.validate_array_lengths(*ty, span)),
                GenericArg::Const(value) => GenericArg::Const(*value),
            })
            .collect();
        if checked != arguments {
            tcx.generic_substs(&checked)
        } else {
            args
        }
    }

    /// Returns `true` when laying `ty` out overflows or exceeds what a target
    /// pointer can address.
    ///
    /// Only a size failure belongs to `E3023` here. A recursive or unsized type
    /// is reported by another check, and a layout that depends on a relaxed
    /// parameter is left to monomorphization: this is the point where the
    /// generic body has no concrete pointee, so the concrete instance is the
    /// only place that can compare the real size with the address space.
    pub(super) fn array_exceeds_address_space(&self, ty: TyId) -> bool {
        let layout = match LayoutCtxt::new(self.hir.ty_ctxt(), self.pointer_width).layout_of(ty) {
            Ok(layout) => layout,
            Err(LayoutError::TooLarge(_)) => return true,
            // Every other failure is either reported elsewhere or unresolved
            // until monomorphization; none of them proves an overflow.
            Err(_) => return false,
        };
        let address_space_max = if self.pointer_width >= 64 {
            u64::MAX
        } else {
            (1u64 << self.pointer_width) - 1
        };
        layout.size() > address_space_max
    }

    pub(super) fn report_array_too_large(&self, span: seal_span::Span, ty: TyId, what: &str) {
        self.error(
            seal_error_codes::E3023,
            span,
            format!(
                "the type `{}` is too large for the {}-bit target",
                self.ty_text(ty),
                self.pointer_width
            ),
        )
        .help(format!(
            "use a smaller array length or element type for this {what}"
        ))
        .emit();
    }
}
