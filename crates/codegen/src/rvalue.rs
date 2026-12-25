//! Evaluating right-hand sides.
//!
//! Integer division and remainder panic through the runtime instead of invoking
//! LLVM's undefined behaviour for a zero divisor or for the signed minimum
//! divided by minus one. Shifts mask the amount to the operand width, so an
//! oversized shift is defined and deterministic rather than target-dependent.

use inkwell::values::{
    BasicMetadataValueEnum, BasicValueEnum, FloatValue, IntValue, PointerValue, ValueKind,
};
use inkwell::{FloatPredicate, IntPredicate};
use seal_def::DefId;
use seal_hash::FxHashMap;
use seal_mir::{AggregateKind, BinOp, CallTarget, Operand, Rvalue, UnOp};
use seal_span::Span;
use seal_ty::{Instance, SubstsId, TyKind, VariantIdx};

use crate::c_abi::{CParamKind, CReturn};
use crate::error::CodegenError;
use crate::function::FunctionLowerer;

impl<'a, 'ctx> FunctionLowerer<'a, 'ctx> {
    /// Evaluates `rvalue` and returns its value.
    pub(crate) fn emit_rvalue(
        &self,
        rvalue: &Rvalue,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match rvalue {
            Rvalue::Use(operand) => self.load_operand(operand),
            Rvalue::Cast {
                kind,
                operand,
                from,
                to,
            } => self.cast(*kind, operand, *from, *to),
            Rvalue::Discriminant(place) => self.discriminant(place),
            Rvalue::Ref { place, kind } => self.reference_value(place, *kind),
            Rvalue::OwnedView { source, ty, .. } => {
                let value = self.load_operand(source)?;
                let expected = self.mapper.basic(*ty)?;
                if value.get_type() != expected {
                    return Err(CodegenError::internal(
                        "an owned view source and target have different LLVM representations",
                    ));
                }
                Ok(value)
            }
            Rvalue::RawView { source, ty, .. } => {
                let value = self.load_operand(source)?;
                let expected = self.mapper.basic(*ty)?;
                if value.get_type() != expected {
                    return Err(CodegenError::internal(
                        "a raw view source and target have different LLVM representations",
                    ));
                }
                Ok(value)
            }
            Rvalue::SliceRef {
                base,
                start,
                end,
                ty,
                ..
            } => self.slice_ref(base, start.as_ref(), end.as_ref(), *ty),
            Rvalue::StrView {
                kind,
                base,
                start,
                end,
                ty,
            } => self.str_view(*kind, base, start.as_ref(), end.as_ref(), *ty),
            Rvalue::Len { slice } => self.slice_len(slice),
            Rvalue::CallerLocation {
                file,
                line,
                column,
                result_ty,
            } => self.caller_location(file, *line, *column, *result_ty),
            Rvalue::ModulePath { path, result_ty } => self.module_path(path, *result_ty),
            Rvalue::TypeInfo {
                query,
                ty,
                path,
                arg,
                result_ty,
            } => self.type_info(*query, *ty, path, arg.as_ref(), *result_ty),
            Rvalue::Binary { op, lhs, rhs, span } => {
                let ty = self.operand_type(lhs)?;
                let lhs = self.load_operand(lhs)?;
                let rhs = self.load_operand(rhs)?;
                self.binary(*op, lhs, rhs, ty, *span)
            }
            Rvalue::Unary { op, operand } => {
                let value = self.load_operand(operand)?;
                self.unary(*op, value)
            }
            Rvalue::Intrinsic {
                method,
                receiver,
                args,
                span,
            } => self.emit_intrinsic(*method, receiver, args, *span),
            Rvalue::IndirectCall { callee, args, .. } => self.call_function_pointer(callee, args),
            // A host operation has no machine code: it is dispatched by the
            // compiler while a macro runs, and a macro body is never lowered to
            // object code. Reaching here is an internal invariant failure rather
            // than a program error.
            Rvalue::HostCall { .. } => Err(CodegenError::internal(
                "a host operation reached code generation",
            )),
            Rvalue::Call {
                target, args, span, ..
            } => {
                if let CallTarget::Extern { def, .. } = target {
                    return self.call_extern(*def, args);
                }
                if let CallTarget::FnPtr { ty, .. } = target {
                    return self.call_seal_function_pointer(*ty, args);
                }
                if target.is_trait_method() {
                    return Err(CodegenError::internal(
                        "a symbolic trait call reached code generation; monomorphization must \
                         resolve it first",
                    ));
                }
                if let CallTarget::Closure { instance } = target {
                    return self.call_closure(*instance, args);
                }
                self.call(target.instance(), args, *span)
            }
            Rvalue::Aggregate { kind, fields } => self.aggregate(*kind, fields),
            Rvalue::Tuple { elements, ty } => self.tuple_aggregate(elements, *ty),
            Rvalue::Array { elements, ty } => self.array_aggregate(elements, *ty),
            Rvalue::Repeat { value, count, ty } => self.array_repeat(value, *count, *ty),
            Rvalue::MakeTraitObject {
                source,
                source_ty,
                target_ty,
            } => self.make_trait_object(source, *source_ty, *target_ty),
            Rvalue::MakeUnsized {
                source,
                source_ty,
                target_ty,
            } => self.make_unsized(source, *source_ty, *target_ty),
            Rvalue::CoerceUnsized {
                source,
                source_ty,
                target_ty,
            } => self.make_coerce_unsized(source, *source_ty, *target_ty),
            Rvalue::DynamicCall {
                object_trait_ref,
                slot,
                receiver,
                args,
                arg_tys,
                ret_ty,
                ..
            } => self.dynamic_call(*object_trait_ref, *slot, receiver, args, arg_tys, *ret_ty),
        }
    }

    /// Produces the value of `&place` or `&mut place`.
    ///
    /// A sized place is its address. An unsized place carries a data word and
    /// one metadata word, so the borrow builds the exact thin or fat reference
    /// from the same [`crate::place::PlaceParts`] used by field projections.
    /// The loan itself was registered by borrow checking on the pointee place,
    /// exactly as for a sized pointee.
    fn reference_value(
        &self,
        place: &seal_mir::Place,
        kind: seal_ty::RefKind,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let parts = self.place_parts(place)?;
        if self.tcx.is_sized(parts.ty) {
            if parts.metadata.is_some() {
                return Err(CodegenError::internal(
                    "a sized reference place carried pointer metadata",
                ));
            }
            return Ok(parts.data.into());
        }
        let metadata = parts.metadata.ok_or_else(|| {
            CodegenError::internal(format!(
                "an unsized reference place `{:?}` has no metadata word",
                parts.ty
            ))
        })?;
        let reference_ty = self.tcx.ref_ty_with(kind, parts.ty);
        self.build_fat_pointer(
            reference_ty,
            parts.data,
            metadata,
            "reference data",
            "reference metadata",
        )
    }

    fn discriminant(&self, place: &seal_mir::Place) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ty = self.place_type(place)?;
        let TyKind::Adt { adt, args, .. } = self.tcx.kind(ty) else {
            return Err(CodegenError::internal(format!(
                "cannot read a discriminant from `{ty:?}`"
            )));
        };
        let enum_type = self.mapper.adt(adt, args)?;
        let pointer = self.place_ptr(place)?;
        let layout = self.mapper.enum_layout(adt, args)?;
        let tag_bits = u16::try_from(layout.tag.size() * 8).map_err(|_| {
            CodegenError::internal(format!("enum {adt:?} has a tag too wide for codegen"))
        })?;
        let tag_type = self.mapper.integer_type(tag_bits)?;
        let tag_pointer = self.build(
            self.builder
                .build_struct_gep(enum_type, pointer, 0, "enum.tag"),
            "enum tag projection",
        )?;
        let tag = self
            .build(
                self.builder.build_load(tag_type, tag_pointer, "enum tag"),
                "enum tag load",
            )?
            .into_int_value();
        let wide = self.context.i32_type();
        Ok(self
            .build(
                self.builder.build_int_z_extend(tag, wide, "discriminant"),
                "discriminant extension",
            )?
            .into())
    }

    fn slice_ref(
        &self,
        base: &seal_mir::Place,
        start: Option<&seal_mir::Operand>,
        end: Option<&seal_mir::Operand>,
        ty: seal_ty::TyId,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let base_ty = self.place_type(base)?;
        let (element, data, length) = match self.tcx.kind(base_ty) {
            TyKind::Array { element, length } => {
                let Some(length) = self.tcx.const_to_u64(length) else {
                    return Err(CodegenError::internal(format!(
                        "array length {length:?} is not concrete"
                    )));
                };
                (
                    element,
                    self.place_ptr(base)?,
                    self.mapper.usize_type()?.const_int(length, false),
                )
            }
            TyKind::Slice { element } => {
                let parts = self.place_parts(base)?;
                let length = parts.metadata.ok_or_else(|| {
                    CodegenError::internal(format!(
                        "a bare slice place `{base_ty:?}` has no length metadata"
                    ))
                })?;
                (element, parts.data, length.into_int_value())
            }
            TyKind::Ref { pointee, .. } => match self.tcx.kind(pointee) {
                TyKind::Array { element, length } => {
                    let Some(length) = self.tcx.const_to_u64(length) else {
                        return Err(CodegenError::internal(format!(
                            "array length {length:?} is not concrete"
                        )));
                    };
                    let pointer = self
                        .load_operand(&seal_mir::Operand::Copy(base.clone()))?
                        .into_pointer_value();
                    (
                        element,
                        pointer,
                        self.mapper.usize_type()?.const_int(length, false),
                    )
                }
                TyKind::Slice { element } => {
                    let fat = self
                        .load_operand(&seal_mir::Operand::Copy(base.clone()))?
                        .into_struct_value();
                    let data = self
                        .build(
                            self.builder.build_extract_value(fat, 0, "slice data"),
                            "slice data",
                        )?
                        .into_pointer_value();
                    let length = self
                        .build(
                            self.builder.build_extract_value(fat, 1, "slice length"),
                            "slice length",
                        )?
                        .into_int_value();
                    (element, data, length)
                }
                _ => {
                    return Err(CodegenError::internal(format!(
                        "cannot slice `{base_ty:?}` during code generation"
                    )));
                }
            },
            _ => {
                return Err(CodegenError::internal(format!(
                    "cannot slice `{base_ty:?}` during code generation"
                )));
            }
        };

        let zero = self.mapper.usize_type()?.const_zero();
        let start = match start {
            Some(start) => self.load_operand(start)?.into_int_value(),
            None => zero,
        };
        let end = match end {
            Some(end) => self.load_operand(end)?.into_int_value(),
            None => length,
        };
        let data = self.index_ptr(data, start, element)?;
        let length = self.build(
            self.builder.build_int_sub(end, start, "slice length"),
            "slice length",
        )?;

        self.make_fat_pointer(ty, data, length, "slice data", "slice length")
    }

    fn str_view(
        &self,
        kind: seal_mir::StrViewKind,
        base: &seal_mir::Place,
        start: Option<&seal_mir::Operand>,
        end: Option<&seal_mir::Operand>,
        ty: seal_ty::TyId,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let base_ty = self.place_type(base)?;
        if !matches!(
            self.tcx.kind(base_ty),
            TyKind::Ref {
                kind: seal_ty::RefKind::Shared,
                ..
            }
        ) {
            return Err(CodegenError::internal(format!(
                "a string view reads non-shared pointer `{base_ty:?}`"
            )));
        }
        let fat = self
            .load_operand(&seal_mir::Operand::Copy(base.clone()))?
            .into_struct_value();
        let mut data = self
            .build(
                self.builder.build_extract_value(fat, 0, "string data"),
                "string data",
            )?
            .into_pointer_value();
        let mut length = self
            .build(
                self.builder.build_extract_value(fat, 1, "string length"),
                "string length",
            )?
            .into_int_value();

        if kind == seal_mir::StrViewKind::Substring {
            let (Some(start), Some(end)) = (start, end) else {
                return Err(CodegenError::internal(
                    "a substring view has no complete byte range".to_owned(),
                ));
            };
            let start = self.load_operand(start)?.into_int_value();
            let end = self.load_operand(end)?.into_int_value();
            let bytes = self.tcx.uint_ty(seal_ty::UintTy::U8);
            data = self.index_ptr(data, start, bytes)?;
            length = self.build(
                self.builder.build_int_sub(end, start, "string length"),
                "string length",
            )?;
        }

        self.make_fat_pointer(ty, data, length, "string data", "string length")
    }

    /// Builds a slice-like fat pointer from its data address and length.
    fn make_fat_pointer(
        &self,
        ty: seal_ty::TyId,
        data: inkwell::values::PointerValue<'ctx>,
        length: IntValue<'ctx>,
        data_name: &str,
        length_name: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        self.build_fat_pointer(ty, data, length.into(), data_name, length_name)
    }

    fn slice_len(&self, slice: &seal_mir::Operand) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ty = self.operand_type(slice)?;
        if matches!(self.tcx.kind(ty), TyKind::Slice { .. })
            && let Some(place) = slice.place()
        {
            let parts = self.place_parts(&place)?;
            return parts.metadata.ok_or_else(|| {
                CodegenError::internal(format!(
                    "a bare slice place `{ty:?}` has no length metadata"
                ))
            });
        }
        let fat = self.load_operand(slice)?.into_struct_value();
        let _ = self.mapper.basic(ty)?;
        self.build(
            self.builder.build_extract_value(fat, 1, "slice length"),
            "slice length",
        )
    }

    fn tuple_aggregate(
        &self,
        elements: &[seal_mir::Operand],
        ty: seal_ty::TyId,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if matches!(self.tcx.kind(ty), TyKind::Unit) {
            if !elements.is_empty() {
                return Err(CodegenError::internal(
                    "a non-empty tuple literal cannot have the unit type".to_owned(),
                ));
            }
            return Ok(self.mapper.basic(ty)?.into_struct_type().get_undef().into());
        }
        let TyKind::Tuple(tuple) = self.tcx.kind(ty) else {
            return Err(CodegenError::internal(format!(
                "tuple construction has non-tuple type `{ty:?}`"
            )));
        };
        let element_types = self.tcx.tuple_elements(tuple);
        if elements.len() != element_types.len() {
            return Err(CodegenError::internal(format!(
                "tuple construction has {} elements for an arity of {}",
                elements.len(),
                element_types.len()
            )));
        }
        let tuple_type = self.mapper.basic(ty)?.into_struct_type();
        let mut aggregate = tuple_type.get_undef();
        for (index, element) in elements.iter().enumerate() {
            let value = self.load_operand(element)?;
            let next = self.build(
                self.builder
                    .build_insert_value(aggregate, value, index as u32, "tuple element"),
                "tuple element",
            )?;
            aggregate = match next {
                inkwell::values::AggregateValueEnum::StructValue(value) => value,
                other => {
                    return Err(CodegenError::internal(format!(
                        "tuple construction produced {other:?}"
                    )));
                }
            };
        }
        Ok(aggregate.into())
    }

    fn array_aggregate(
        &self,
        elements: &[seal_mir::Operand],
        ty: seal_ty::TyId,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let (_, length) = match self.tcx.kind(ty) {
            TyKind::Array { element, length } => (element, length),
            other => {
                return Err(CodegenError::internal(format!(
                    "array construction has non-array type `{other:?}`"
                )));
            }
        };
        let Some(length) = self.tcx.const_to_u64(length) else {
            return Err(CodegenError::internal(format!(
                "array length {length:?} is not concrete"
            )));
        };
        if elements.len() as u64 != length {
            return Err(CodegenError::internal(format!(
                "array construction has {} elements for a length of {length}",
                elements.len()
            )));
        }
        let array_type = self.mapper.basic(ty)?.into_array_type();
        let mut aggregate = array_type.const_zero();
        for (index, element) in elements.iter().enumerate() {
            let value = self.load_operand(element)?;
            let next = self.build(
                self.builder
                    .build_insert_value(aggregate, value, index as u32, "array element"),
                "array element",
            )?;
            aggregate = match next {
                inkwell::values::AggregateValueEnum::ArrayValue(value) => value,
                other => {
                    return Err(CodegenError::internal(format!(
                        "array construction produced {other:?}"
                    )));
                }
            };
        }
        Ok(aggregate.into())
    }

    fn array_repeat(
        &self,
        value: &seal_mir::Operand,
        count: seal_ty::ConstArg,
        ty: seal_ty::TyId,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let count = self.repeat_count(count)?;
        let element_ty = self.repeat_element(count, ty)?;
        let array_type = self.mapper.basic(ty)?.into_array_type();
        if count == 0 {
            return Ok(array_type.const_zero().into());
        }

        let value = self.load_operand(value)?;
        let storage = self.entry_alloca(array_type.into(), "array.repeat")?;
        self.fill_repeat(storage, value, count, element_ty)?;
        self.build(
            self.builder.build_load(array_type, storage, "array result"),
            "repeat result",
        )
    }

    /// Initializes `storage` with `count` copies of `value`.
    ///
    /// The assignment form writes the destination directly. Loading the whole
    /// array as one SSA value would make LLVM's SelectionDAG handle a single
    /// aggregate of unbounded size, which crashes the backend for large arrays.
    pub(crate) fn array_repeat_into(
        &self,
        storage: PointerValue<'ctx>,
        value: &seal_mir::Operand,
        count: seal_ty::ConstArg,
        ty: seal_ty::TyId,
    ) -> Result<(), CodegenError> {
        let count = self.repeat_count(count)?;
        let element_ty = self.repeat_element(count, ty)?;
        if count == 0 {
            return Ok(());
        }
        let value = self.load_operand(value)?;
        self.fill_repeat(storage, value, count, element_ty)
    }

    /// Resolves the repeat count of a specialized body.
    fn repeat_count(&self, count: seal_ty::ConstArg) -> Result<u64, CodegenError> {
        self.tcx.const_to_u64(count).ok_or_else(|| {
            CodegenError::internal(format!("array repeat count {count:?} is not concrete"))
        })
    }

    /// Returns the element type of a repeated array and checks its length.
    fn repeat_element(&self, count: u64, ty: seal_ty::TyId) -> Result<seal_ty::TyId, CodegenError> {
        match self.tcx.kind(ty) {
            TyKind::Array { element, length } => {
                let Some(length) = self.tcx.const_to_u64(length) else {
                    return Err(CodegenError::internal(format!(
                        "array length {length:?} is not concrete"
                    )));
                };
                if length == count {
                    Ok(element)
                } else {
                    Err(CodegenError::internal(format!(
                        "array repeat has count {count} for a length of {length}"
                    )))
                }
            }
            other => Err(CodegenError::internal(format!(
                "array repeat has non-array type `{other:?}`"
            ))),
        }
    }

    /// Fills `storage` with `count` copies of `value` through a loop.
    fn fill_repeat(
        &self,
        storage: PointerValue<'ctx>,
        value: BasicValueEnum<'ctx>,
        count: u64,
        element_ty: seal_ty::TyId,
    ) -> Result<(), CodegenError> {
        let usize_type = self.mapper.usize_type()?;
        let index_storage = self.entry_alloca(usize_type.into(), "array.index")?;
        self.build(
            self.builder
                .build_store(index_storage, usize_type.const_zero()),
            "repeat index init",
        )?;

        let loop_block = self
            .context
            .append_basic_block(self.function, "array.repeat.loop");
        let body_block = self
            .context
            .append_basic_block(self.function, "array.repeat.body");
        let done_block = self
            .context
            .append_basic_block(self.function, "array.repeat.done");
        self.build(
            self.builder.build_unconditional_branch(loop_block),
            "repeat branch",
        )?;

        self.builder.position_at_end(loop_block);
        let index = self
            .build(
                self.builder
                    .build_load(usize_type, index_storage, "array index"),
                "repeat index load",
            )?
            .into_int_value();
        let condition = self.build(
            self.builder.build_int_compare(
                IntPredicate::ULT,
                index,
                usize_type.const_int(count, false),
                "array index in range",
            ),
            "repeat comparison",
        )?;
        self.build(
            self.builder
                .build_conditional_branch(condition, body_block, done_block),
            "repeat branch",
        )?;

        self.builder.position_at_end(body_block);
        let element = self.index_ptr(storage, index, element_ty)?;
        self.build(
            self.builder.build_store(element, value),
            "repeat element store",
        )?;
        let next = self.build(
            self.builder
                .build_int_add(index, usize_type.const_int(1, false), "next"),
            "repeat index increment",
        )?;
        self.build(
            self.builder.build_store(index_storage, next),
            "repeat index store",
        )?;
        self.build(
            self.builder.build_unconditional_branch(loop_block),
            "repeat back edge",
        )?;

        self.builder.position_at_end(done_block);
        Ok(())
    }

    pub(crate) fn binary(
        &self,
        op: BinOp,
        lhs: BasicValueEnum<'ctx>,
        rhs: BasicValueEnum<'ctx>,
        ty: seal_ty::TyId,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match (lhs, rhs) {
            (BasicValueEnum::IntValue(lhs), BasicValueEnum::IntValue(rhs)) => {
                if lhs.get_type().get_bit_width() != rhs.get_type().get_bit_width() {
                    return Err(CodegenError::internal(
                        "integer operands of a binary operation have different widths",
                    ));
                }
                self.integer_binary(op, lhs, rhs, ty, span)
            }
            (BasicValueEnum::FloatValue(lhs), BasicValueEnum::FloatValue(rhs)) => {
                self.float_binary(op, lhs, rhs)
            }
            _ => match op {
                BinOp::Eq | BinOp::Ne => self.equality(ty, lhs, rhs, matches!(op, BinOp::Ne), span),
                _ => Err(CodegenError::internal(
                    "binary operands do not have the same scalar kind",
                )),
            },
        }
    }

    fn integer_binary(
        &self,
        op: BinOp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        ty: seal_ty::TyId,
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let signed = matches!(self.tcx.kind(ty), TyKind::Int(_));
        let value = match op {
            BinOp::Add => self.build(self.builder.build_int_add(lhs, rhs, "add"), "addition")?,
            BinOp::Sub => self.build(
                self.builder.build_int_sub(lhs, rhs, "subtract"),
                "subtraction",
            )?,
            BinOp::Mul => self.build(
                self.builder.build_int_mul(lhs, rhs, "multiply"),
                "multiplication",
            )?,
            BinOp::Div => {
                self.guard_divisor(lhs, rhs, signed, op, span)?;
                if signed {
                    self.build(
                        self.builder.build_int_signed_div(lhs, rhs, "divide"),
                        "signed division",
                    )?
                } else {
                    self.build(
                        self.builder.build_int_unsigned_div(lhs, rhs, "divide"),
                        "unsigned division",
                    )?
                }
            }
            BinOp::Rem => {
                self.guard_divisor(lhs, rhs, signed, op, span)?;
                if signed {
                    self.build(
                        self.builder.build_int_signed_rem(lhs, rhs, "remainder"),
                        "signed remainder",
                    )?
                } else {
                    self.build(
                        self.builder.build_int_unsigned_rem(lhs, rhs, "remainder"),
                        "unsigned remainder",
                    )?
                }
            }
            BinOp::Eq => self.build(
                self.builder
                    .build_int_compare(IntPredicate::EQ, lhs, rhs, "equal"),
                "comparison",
            )?,
            BinOp::Ne => self.build(
                self.builder
                    .build_int_compare(IntPredicate::NE, lhs, rhs, "not_equal"),
                "comparison",
            )?,
            BinOp::Lt => {
                let predicate = if signed {
                    IntPredicate::SLT
                } else {
                    IntPredicate::ULT
                };
                self.build(
                    self.builder.build_int_compare(predicate, lhs, rhs, "less"),
                    "comparison",
                )?
            }
            BinOp::Gt => {
                let predicate = if signed {
                    IntPredicate::SGT
                } else {
                    IntPredicate::UGT
                };
                self.build(
                    self.builder
                        .build_int_compare(predicate, lhs, rhs, "greater"),
                    "comparison",
                )?
            }
            BinOp::Le => {
                let predicate = if signed {
                    IntPredicate::SLE
                } else {
                    IntPredicate::ULE
                };
                self.build(
                    self.builder
                        .build_int_compare(predicate, lhs, rhs, "less_equal"),
                    "comparison",
                )?
            }
            BinOp::Ge => {
                let predicate = if signed {
                    IntPredicate::SGE
                } else {
                    IntPredicate::UGE
                };
                self.build(
                    self.builder
                        .build_int_compare(predicate, lhs, rhs, "greater_equal"),
                    "comparison",
                )?
            }
            BinOp::BitAnd => self.build(self.builder.build_and(lhs, rhs, "and"), "bitwise and")?,
            BinOp::BitOr => self.build(self.builder.build_or(lhs, rhs, "or"), "bitwise or")?,
            BinOp::BitXor => self.build(self.builder.build_xor(lhs, rhs, "xor"), "bitwise xor")?,
            BinOp::Shl => {
                let amount = self.shift_amount(rhs)?;
                self.build(
                    self.builder.build_left_shift(lhs, amount, "shift_left"),
                    "left shift",
                )?
            }
            BinOp::Shr => {
                let amount = self.shift_amount(rhs)?;
                self.build(
                    self.builder
                        .build_right_shift(lhs, amount, signed, "shift_right"),
                    "right shift",
                )?
            }
        };
        Ok(value.into())
    }

    fn float_binary(
        &self,
        op: BinOp,
        lhs: FloatValue<'ctx>,
        rhs: FloatValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        Ok(match op {
            BinOp::Add => self
                .build(
                    self.builder.build_float_add(lhs, rhs, "add"),
                    "float addition",
                )?
                .into(),
            BinOp::Sub => self
                .build(
                    self.builder.build_float_sub(lhs, rhs, "subtract"),
                    "float subtraction",
                )?
                .into(),
            BinOp::Mul => self
                .build(
                    self.builder.build_float_mul(lhs, rhs, "multiply"),
                    "float multiplication",
                )?
                .into(),
            BinOp::Div => self
                .build(
                    self.builder.build_float_div(lhs, rhs, "divide"),
                    "float division",
                )?
                .into(),
            BinOp::Rem => self
                .build(
                    self.builder.build_float_rem(lhs, rhs, "remainder"),
                    "float remainder",
                )?
                .into(),
            BinOp::Eq => self
                .build(
                    self.builder
                        .build_float_compare(FloatPredicate::OEQ, lhs, rhs, "equal"),
                    "float comparison",
                )?
                .into(),
            BinOp::Ne => self
                .build(
                    self.builder
                        .build_float_compare(FloatPredicate::UNE, lhs, rhs, "not_equal"),
                    "float comparison",
                )?
                .into(),
            BinOp::Lt => self
                .build(
                    self.builder
                        .build_float_compare(FloatPredicate::OLT, lhs, rhs, "less"),
                    "float comparison",
                )?
                .into(),
            BinOp::Gt => self
                .build(
                    self.builder
                        .build_float_compare(FloatPredicate::OGT, lhs, rhs, "greater"),
                    "float comparison",
                )?
                .into(),
            BinOp::Le => self
                .build(
                    self.builder
                        .build_float_compare(FloatPredicate::OLE, lhs, rhs, "less_equal"),
                    "float comparison",
                )?
                .into(),
            BinOp::Ge => self
                .build(
                    self.builder.build_float_compare(
                        FloatPredicate::OGE,
                        lhs,
                        rhs,
                        "greater_equal",
                    ),
                    "float comparison",
                )?
                .into(),
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                return Err(CodegenError::internal(
                    "a bitwise operation reached a floating-point operand",
                ));
            }
        })
    }

    fn unary(
        &self,
        op: UnOp,
        value: BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match (op, value) {
            (UnOp::Neg, BasicValueEnum::IntValue(value)) => Ok(self
                .build(self.builder.build_int_neg(value, "negate"), "negation")?
                .into()),
            (UnOp::Neg, BasicValueEnum::FloatValue(value)) => Ok(self
                .build(
                    self.builder.build_float_neg(value, "negate"),
                    "float negation",
                )?
                .into()),
            (UnOp::Not | UnOp::BitNot, BasicValueEnum::IntValue(value)) => Ok(self
                .build(self.builder.build_not(value, "complement"), "complement")?
                .into()),
            _ => Err(CodegenError::internal(
                "unary operand has an unexpected scalar kind",
            )),
        }
    }

    fn shift_amount(&self, rhs: IntValue<'ctx>) -> Result<IntValue<'ctx>, CodegenError> {
        let ty = rhs.get_type();
        let width = ty.get_bit_width();
        let mask = ty.const_int(u64::from(width.saturating_sub(1)), false);
        self.build(
            self.builder.build_and(rhs, mask, "shift_mask"),
            "shift mask",
        )
    }

    fn guard_divisor(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        signed: bool,
        op: BinOp,
        span: Span,
    ) -> Result<(), CodegenError> {
        let (zero_message, overflow_message) = match op {
            BinOp::Div => (
                "attempt to divide by zero",
                "attempt to divide with overflow",
            ),
            BinOp::Rem => (
                "attempt to calculate the remainder with a divisor of zero",
                "attempt to calculate the remainder with overflow",
            ),
            _ => {
                return Err(CodegenError::internal(
                    "a non-division operation reached the division guard",
                ));
            }
        };

        let ty = rhs.get_type();
        let zero = ty.const_zero();
        let is_zero = self.build(
            self.builder
                .build_int_compare(IntPredicate::EQ, rhs, zero, "divisor_is_zero"),
            "divisor check",
        )?;
        let overflow = if signed {
            let width = ty.get_bit_width();
            let minus_one = if width > 64 {
                ty.const_int_arbitrary_precision(&[u64::MAX, u64::MAX])
            } else {
                ty.const_int(u64::MAX, false)
            };
            let is_minus_one = self.build(
                self.builder.build_int_compare(
                    IntPredicate::EQ,
                    rhs,
                    minus_one,
                    "divisor_is_minus_one",
                ),
                "divisor check",
            )?;
            let minimum = self.int_constant(ty, 1u128 << (width - 1));
            let is_minimum = self.build(
                self.builder.build_int_compare(
                    IntPredicate::EQ,
                    lhs,
                    minimum,
                    "dividend_is_minimum",
                ),
                "dividend check",
            )?;
            Some(
                self.build(
                    self.builder
                        .build_and(is_minus_one, is_minimum, "division_overflows"),
                    "overflow check",
                )?,
            )
        } else {
            None
        };

        let zero_block = self
            .context
            .append_basic_block(self.function, "division.zero");
        let continuation = self
            .context
            .append_basic_block(self.function, "division.continue");
        let overflow_block = overflow.map(|_| {
            self.context
                .append_basic_block(self.function, "division.overflow")
        });

        match (overflow, overflow_block) {
            (Some(overflow), Some(overflow_block)) => {
                let check_block = self
                    .context
                    .append_basic_block(self.function, "division.check_overflow");
                self.build(
                    self.builder
                        .build_conditional_branch(is_zero, zero_block, check_block),
                    "division branch",
                )?;
                self.builder.position_at_end(check_block);
                self.build(
                    self.builder
                        .build_conditional_branch(overflow, overflow_block, continuation),
                    "overflow branch",
                )?;
                self.builder.position_at_end(zero_block);
                self.panic_at(span, zero_message)?;
                self.builder.position_at_end(overflow_block);
                self.panic_at(span, overflow_message)?;
            }
            _ => {
                self.build(
                    self.builder
                        .build_conditional_branch(is_zero, zero_block, continuation),
                    "division branch",
                )?;
                self.builder.position_at_end(zero_block);
                self.panic_at(span, zero_message)?;
            }
        }
        self.builder.position_at_end(continuation);
        Ok(())
    }

    /// Emits a call to an external function.
    ///
    /// A `void` function produces no LLVM value, so the destination receives
    /// the empty struct the language uses for `()`. The caller skips the store.
    fn call_extern(
        &self,
        def: DefId,
        arguments: &[Operand],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let function = self.externals.function(def).ok_or_else(|| {
            CodegenError::internal(format!("external function {def:?} was not declared"))
        })?;
        let signature = self.externals.signature(def).ok_or_else(|| {
            CodegenError::internal(format!("external function {def:?} has no C signature"))
        })?;
        let declaration = self.hir.extern_function(def).ok_or_else(|| {
            CodegenError::internal(format!("external function {def:?} has no HIR declaration"))
        })?;
        let returns = declaration.ret.unwrap_or_else(|| self.tcx.unit_ty());

        let mut values = Vec::with_capacity(signature.params.len());
        let mut sret_slot = None;
        if let CReturn::Sret(aggregate) = signature.ret {
            let slot = self.build(
                self.builder.build_alloca(aggregate, "extern.sret"),
                "external sret storage",
            )?;
            values.push(slot.into());
            sret_slot = Some(slot);
        }
        let fixed = usize::from(sret_slot.is_some());
        for (index, argument) in arguments.iter().enumerate() {
            let value = self.load_operand(argument)?;
            let converted = match signature.params.get(fixed + index) {
                Some(parameter) => match parameter.kind {
                    CParamKind::Direct => value,
                    CParamKind::Coerced(ty) => self.coerce_aggregate(value, ty)?,
                    CParamKind::ByPointer { aggregate, .. } => {
                        let slot = self.build(
                            self.builder.build_alloca(aggregate, "extern.byval"),
                            "external by-value storage",
                        )?;
                        self.build(
                            self.builder.build_store(slot, value),
                            "external by-value copy",
                        )?;
                        slot.into()
                    }
                },
                // A variadic argument has no declared parameter. Type checking
                // promoted it to the ABI type C expects, so it passes directly.
                None => value,
            };
            values.push(BasicMetadataValueEnum::from(converted));
        }
        let call = self.build(
            self.builder.build_call(function, &values, "extern call"),
            "external call",
        )?;
        match signature.ret {
            CReturn::Void => Ok(self.mapper.empty_type().const_zero().into()),
            CReturn::Direct => match call.try_as_basic_value() {
                ValueKind::Basic(value) => Ok(value),
                ValueKind::Instruction(_) => Err(CodegenError::internal(
                    "an external function returned no LLVM value",
                )),
            },
            CReturn::Coerced(_) => {
                let ValueKind::Basic(value) = call.try_as_basic_value() else {
                    return Err(CodegenError::internal(
                        "a coerced external result returned no LLVM value",
                    ));
                };
                self.coerce_aggregate(value, self.mapper.basic(returns)?)
            }
            CReturn::Sret(aggregate) => {
                let slot = sret_slot.ok_or_else(|| {
                    CodegenError::internal("an sret call has no destination storage")
                })?;
                self.build(
                    self.builder
                        .build_load(aggregate, slot, "extern.sret.result"),
                    "external sret load",
                )
            }
        }
    }

    /// Emits a call through a raw C function pointer.
    ///
    /// The pointer's signature supplies the C ABI shape. Arguments and the
    /// result are converted exactly like an external declaration's, because the
    /// callee is a C function selected at run time rather than a Seal body.
    fn call_function_pointer(
        &self,
        callee: &Operand,
        arguments: &[Operand],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let callee_ty = self.operand_type(callee)?;
        let (_, signature) = self.tcx.c_fn_ptr_parts(callee_ty).ok_or_else(|| {
            CodegenError::internal("an indirect call has a non-function callee".to_owned())
        })?;
        let c_signature =
            self.mapper
                .c_signature(&signature.params, signature.ret, signature.variadic)?;
        let function = self.load_operand(callee)?.into_pointer_value();

        let mut values = Vec::with_capacity(c_signature.params.len());
        let mut sret_slot = None;
        if let CReturn::Sret(aggregate) = c_signature.ret {
            let slot = self.build(
                self.builder.build_alloca(aggregate, "indirect.sret"),
                "indirect sret storage",
            )?;
            values.push(slot.into());
            sret_slot = Some(slot);
        }
        let fixed = usize::from(sret_slot.is_some());
        for (index, argument) in arguments.iter().enumerate() {
            let value = self.load_operand(argument)?;
            let converted = match c_signature.params.get(fixed + index) {
                Some(parameter) => match parameter.kind {
                    CParamKind::Direct => value,
                    CParamKind::Coerced(ty) => self.coerce_aggregate(value, ty)?,
                    CParamKind::ByPointer { aggregate, .. } => {
                        let slot = self.build(
                            self.builder.build_alloca(aggregate, "indirect.byval"),
                            "indirect by-value storage",
                        )?;
                        self.build(
                            self.builder.build_store(slot, value),
                            "indirect by-value copy",
                        )?;
                        slot.into()
                    }
                },
                None => value,
            };
            values.push(BasicMetadataValueEnum::from(converted));
        }
        let call = self.build(
            self.builder.build_indirect_call(
                c_signature.function_type,
                function,
                &values,
                "indirect call",
            ),
            "indirect call",
        )?;
        match c_signature.ret {
            CReturn::Void => Ok(self.mapper.empty_type().const_zero().into()),
            CReturn::Direct => match call.try_as_basic_value() {
                ValueKind::Basic(value) => Ok(value),
                ValueKind::Instruction(_) => Err(CodegenError::internal(
                    "an indirect function returned no LLVM value",
                )),
            },
            CReturn::Coerced(_) => {
                let ValueKind::Basic(value) = call.try_as_basic_value() else {
                    return Err(CodegenError::internal(
                        "a coerced indirect result returned no LLVM value",
                    ));
                };
                self.coerce_aggregate(value, self.mapper.basic(signature.ret)?)
            }
            CReturn::Sret(aggregate) => {
                let slot = sret_slot.ok_or_else(|| {
                    CodegenError::internal("an sret indirect call has no destination storage")
                })?;
                self.build(
                    self.builder
                        .build_load(aggregate, slot, "indirect.sret.result"),
                    "indirect sret load",
                )
            }
        }
    }

    /// Emits a call through a Seal function pointer.
    ///
    /// The pointer is the first argument, followed by the real arguments in
    /// source order. The callee has the internal Seal ABI, so parameters and
    /// the result use their language types directly; no C classification or
    /// trampoline is involved.
    fn call_seal_function_pointer(
        &self,
        pointer_ty: seal_ty::TyId,
        arguments: &[Operand],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let definition = self.tcx.fn_ptr_parts(pointer_ty).ok_or_else(|| {
            CodegenError::internal("a function pointer call has a non-pointer target".to_owned())
        })?;
        let (callee, arguments) = arguments.split_first().ok_or_else(|| {
            CodegenError::internal(
                "a function pointer call is missing its pointer argument".to_owned(),
            )
        })?;
        let function_type = self
            .mapper
            .function_type(&definition.params, definition.ret)?;
        let function = self.load_operand(callee)?.into_pointer_value();
        let mut values = Vec::with_capacity(arguments.len());
        for argument in arguments {
            values.push(BasicMetadataValueEnum::from(self.load_operand(argument)?));
        }
        let call = self.build(
            self.builder
                .build_indirect_call(function_type, function, &values, "fn pointer call"),
            "function pointer call",
        )?;
        match call.try_as_basic_value() {
            ValueKind::Basic(value) => Ok(value),
            ValueKind::Instruction(_) => Err(CodegenError::internal(
                "a Seal function pointer returned no LLVM value",
            )),
        }
    }

    /// Reinterprets a value through stack storage of `target` type.
    ///
    /// The two LLVM types have the same size (or the source is smaller and the
    /// remaining bytes are padding), so a store followed by a load performs the
    /// C ABI coercion without a pointer-integer cast.
    fn coerce_aggregate(
        &self,
        value: BasicValueEnum<'ctx>,
        target: inkwell::types::BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let slot = self.build(
            self.builder.build_alloca(target, "extern.coerce"),
            "external coercion storage",
        )?;
        self.build(
            self.builder.build_store(slot, value),
            "external coercion store",
        )?;
        self.build(
            self.builder.build_load(target, slot, "extern.coerce.value"),
            "external coercion load",
        )
    }

    /// Emits a direct closure call, adapting the environment argument to the
    /// representation the closure body expects.
    ///
    /// A call through a weaker function-trait bound passes the environment in
    /// the form that bound requires. An `FnOnce` bound on an `Fn` closure moves
    /// the environment by value, but the body still reads it through a shared
    /// borrow; an `FnMut` bound on an `Fn` closure passes an exclusive borrow
    /// where the body expects a shared one. Both pointers have the same LLVM
    /// representation, and a by-value environment is materialized in a local
    /// slot so the body can borrow it. Calls whose kinds agree pass through
    /// unchanged.
    fn call_closure(
        &self,
        instance: Instance,
        arguments: &[seal_mir::Operand],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let function = self.functions.get(&instance).copied().ok_or_else(|| {
            CodegenError::internal(format!("closure {instance:?} was not declared"))
        })?;
        let (environment, rest) = arguments.split_first().ok_or_else(|| {
            CodegenError::internal("a closure call is missing its environment".to_owned())
        })?;
        let expected = function.get_type().get_param_types().first().copied();
        let environment = self.adapt_environment(self.load_operand(environment)?, expected)?;
        let mut values = Vec::with_capacity(arguments.len());
        values.push(BasicMetadataValueEnum::from(environment));
        for argument in rest {
            values.push(BasicMetadataValueEnum::from(self.load_operand(argument)?));
        }
        let call = self.build(
            self.builder.build_call(function, &values, "closure call"),
            "closure call",
        )?;
        match call.try_as_basic_value() {
            ValueKind::Basic(value) => Ok(value),
            ValueKind::Instruction(_) => {
                Err(CodegenError::internal("a closure returned no LLVM value"))
            }
        }
    }

    fn adapt_environment(
        &self,
        environment: BasicValueEnum<'ctx>,
        expected: Option<inkwell::types::BasicMetadataTypeEnum<'ctx>>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        use inkwell::types::BasicMetadataTypeEnum;

        match (environment, expected) {
            (
                BasicValueEnum::PointerValue(pointer),
                Some(BasicMetadataTypeEnum::StructType(ty)),
            ) => self.build(
                self.builder
                    .build_load(ty, pointer, "closure.environment.value"),
                "closure environment load",
            ),
            (value, Some(BasicMetadataTypeEnum::PointerType(_))) if value.is_pointer_value() => {
                Ok(value)
            }
            (value, Some(BasicMetadataTypeEnum::PointerType(_))) => {
                let slot = self.entry_alloca(value.get_type(), "closure.environment")?;
                self.build(
                    self.builder.build_store(slot, value),
                    "closure environment store",
                )?;
                Ok(slot.into())
            }
            (value, _) => Ok(value),
        }
    }

    fn call(
        &self,
        instance: Instance,
        arguments: &[seal_mir::Operand],
        span: Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let function = self.functions.get(&instance).copied().ok_or_else(|| {
            CodegenError::internal(format!("call target {instance:?} was not declared"))
        })?;
        let mut values = Vec::with_capacity(arguments.len() + crate::caller::PARAMETER_COUNT);
        for argument in arguments {
            values.push(BasicMetadataValueEnum::from(self.load_operand(argument)?));
        }
        // A tracked callee receives its caller position. A tracked caller
        // forwards the position it received, so the outermost call site is the
        // one the panic reports.
        if self.hir.is_track_caller(instance.def) {
            match &self.caller_location {
                Some(location) => values.extend(location.arguments()),
                None => values.extend(crate::caller::Location::arguments_at(
                    self.context,
                    self.constants,
                    self.source_map,
                    span,
                )?),
            }
        }
        let call = self.build(
            self.builder.build_call(function, &values, "call"),
            "function call",
        )?;
        match call.try_as_basic_value() {
            ValueKind::Basic(value) => Ok(value),
            ValueKind::Instruction(_) => Err(CodegenError::internal(
                "a Seal function returned no LLVM value",
            )),
        }
    }

    fn aggregate(
        &self,
        kind: AggregateKind,
        fields: &[(DefId, seal_mir::Operand)],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match kind {
            AggregateKind::Struct { adt, args } => self.struct_aggregate(adt, args, fields),
            AggregateKind::Variant { adt, variant, args } => {
                self.variant_aggregate(adt, variant, args, fields)
            }
            AggregateKind::Union { adt, field, args } => {
                self.union_aggregate(adt, field, args, fields)
            }
        }
    }

    /// Builds a union with its active field stored at offset zero.
    ///
    /// The declared LLVM type is an alignment anchor plus a byte payload, so the
    /// field is stored at the start of the payload and the whole union value is
    /// loaded back. Exactly one field is an invariant: type checking already
    /// rejected any other count.
    fn union_aggregate(
        &self,
        def: DefId,
        field: DefId,
        args: SubstsId,
        fields: &[(DefId, seal_mir::Operand)],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if fields.len() != 1 || fields[0].0 != field {
            return Err(CodegenError::internal(
                "a union aggregate must initialize exactly its active field",
            ));
        }
        let adt = self.adt_of(def)?;
        let definition = self.tcx.adt(adt);
        if !definition.is_union() {
            return Err(CodegenError::internal(format!(
                "union aggregate {def:?} names the non-union {adt:?}"
            )));
        }
        if !definition
            .fields
            .iter()
            .any(|candidate| candidate.def == field)
        {
            return Err(CodegenError::internal(format!(
                "field {field:?} does not belong to union {adt:?}"
            )));
        }
        let union_type = self.mapper.adt(adt, args)?;
        let storage = self.entry_alloca(union_type.into(), "union.value")?;
        let payload = self.build(
            self.builder
                .build_struct_gep(union_type, storage, 1, "union.payload"),
            "union payload",
        )?;
        let value = self.load_operand(&fields[0].1)?;
        self.build(
            self.builder.build_store(payload, value),
            "union field store",
        )?;
        self.build(
            self.builder.build_load(union_type, storage, "union.load"),
            "union load",
        )
    }

    fn struct_aggregate(
        &self,
        def: DefId,
        args: SubstsId,
        fields: &[(DefId, seal_mir::Operand)],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let adt = self.adt_of(def)?;
        let definition = self.tcx.adt(adt);
        let struct_type = self.mapper.adt(adt, args)?;

        // Field operands are in evaluation order. Reads have no side effects, so
        // collecting them first and inserting in declaration order preserves the
        // meaning while producing a well-formed LLVM struct.
        let mut values = FxHashMap::default();
        for (field, operand) in fields {
            values.insert(*field, self.load_operand(operand)?);
        }
        let mut aggregate = struct_type.get_undef();
        for (index, field) in definition.fields.iter().enumerate() {
            let value = values.remove(&field.def).ok_or_else(|| {
                CodegenError::internal(format!(
                    "aggregate {adt:?} is missing an initializer for {field:?}"
                ))
            })?;
            let next = self.build(
                self.builder
                    .build_insert_value(aggregate, value, index as u32, "field"),
                "aggregate field",
            )?;
            aggregate = match next {
                inkwell::values::AggregateValueEnum::StructValue(value) => value,
                other => {
                    return Err(CodegenError::internal(format!(
                        "aggregate construction produced {other:?}"
                    )));
                }
            };
        }
        Ok(aggregate.into())
    }

    /// Builds one enum variant by writing its discriminant and payload fields.
    ///
    /// The storage is a temporary in the function prologue, so constructing an
    /// enum inside a loop does not grow the stack. The payload is addressed as
    /// bytes: every variant shares one LLVM type, and the language layout gives
    /// each field's absolute offset.
    fn variant_aggregate(
        &self,
        def: DefId,
        variant: VariantIdx,
        args: SubstsId,
        fields: &[(DefId, seal_mir::Operand)],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let adt = self.adt_of(def)?;
        let layout = self.mapper.enum_layout(adt, args)?;
        let definition = self.tcx.adt(adt);
        let variant_def = definition.variant(variant).ok_or_else(|| {
            CodegenError::internal(format!(
                "variant {variant:?} does not belong to enum {adt:?}"
            ))
        })?;
        let enum_type = self.mapper.adt(adt, args)?;
        let storage = self.entry_alloca(enum_type.into(), "enum.value")?;

        let tag_bits = u16::try_from(layout.tag.size() * 8).map_err(|_| {
            CodegenError::internal(format!("enum {adt:?} has a tag too wide for codegen"))
        })?;
        let tag_type = self.mapper.integer_type(tag_bits)?;
        let tag = self.int_constant(tag_type, u128::from(variant.index()));
        let tag_ptr = self.build(
            self.builder
                .build_struct_gep(enum_type, storage, 0, "enum.tag"),
            "enum tag projection",
        )?;
        self.build(self.builder.build_store(tag_ptr, tag), "enum tag store")?;

        let mut values = FxHashMap::default();
        for (field, operand) in fields {
            values.insert(*field, self.load_operand(operand)?);
        }

        let mut field_types = Vec::with_capacity(variant_def.fields.len());
        for field in &variant_def.fields {
            let field_ty = crate::types::erased_field_type(self.tcx, field.ty, args);
            field_types.push(self.mapper.basic(field_ty)?);
        }
        let variant_type = self.context.struct_type(&field_types, false);
        let mut payload = variant_type.get_undef();
        for (index, field) in variant_def.fields.iter().enumerate() {
            let value = values.remove(&field.def).ok_or_else(|| {
                CodegenError::internal(format!(
                    "variant {variant:?} is missing an initializer for {field:?}"
                ))
            })?;
            let next = self.build(
                self.builder
                    .build_insert_value(payload, value, index as u32, "variant.field"),
                "variant field",
            )?;
            payload = match next {
                inkwell::values::AggregateValueEnum::StructValue(value) => value,
                other => {
                    return Err(CodegenError::internal(format!(
                        "variant construction produced {other:?}"
                    )));
                }
            };
        }
        let payload_ptr = self.build(
            self.builder
                .build_struct_gep(enum_type, storage, 2, "enum.payload"),
            "enum payload projection",
        )?;
        self.build(
            self.builder.build_store(payload_ptr, payload),
            "enum payload store",
        )?;

        let value = self.build(
            self.builder.build_load(enum_type, storage, "enum.value"),
            "enum load",
        )?;
        Ok(value)
    }
}
