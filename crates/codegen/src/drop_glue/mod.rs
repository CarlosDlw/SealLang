//! Drop glue functions.
//!
//! Dropping a value runs one glue function per concrete type. A glue takes the
//! erased data pointer and, when the pointee is unsized, its metadata word. It
//! calls the type's destructor when it declares one, and then drops its
//! children: the fields of a struct in declaration order, the active variant's
//! fields of an enum, every element of an array or slice, the vtable drop slot
//! of a trait object, or the prefix and tail of a custom DST.
//!
//! Sized glue keeps the vtable's first-slot signature `void(ptr)`, so a trait
//! object can name its concrete type's glue without an adapter. Unsized glue
//! alone takes a second parameter, whose type is the pointee's metadata word:
//! `usize` for a length and a pointer for a vtable. The function is internal
//! and never crosses a user-visible ABI.
//!
//! Glue is declared before vtables are initialized, because a vtable slot
//! points at it, and filled before any body is lowered, because a drop
//! statement calls it.

mod adt;
mod dynamic;
mod sequence;

use inkwell::AddressSpace;
use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::{
    BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue, PointerValue,
};
use seal_hash::FxHashMap;
use seal_hir::Hir;
use seal_llvm_ffi::gep;
use seal_mono::{DropGlueEntry, GlueChildren, MonoProgram};
use seal_ty::{Instance, PointerMetadata, TyId, TyKind};

use crate::error::CodegenError;
use crate::names;
use crate::place::build_fat_pointer_value;
use crate::types::TypeMapper;

/// The declared drop glue functions, keyed by concrete type.
pub(crate) struct DropGlues<'ctx> {
    functions: FxHashMap<TyId, FunctionValue<'ctx>>,
}

impl<'ctx> DropGlues<'ctx> {
    /// Declares one internal glue per collected type.
    ///
    /// A sized type keeps the one-argument signature; an unsized type receives
    /// its length or vtable metadata as a second argument. The symbol carries
    /// the stable type fingerprint, so two types never share a glue and
    /// repeated builds emit the same names.
    pub(crate) fn declare(
        context: &'ctx Context,
        module: &Module<'ctx>,
        mapper: &TypeMapper<'ctx>,
        hir: &Hir,
        mono: &MonoProgram,
    ) -> Result<Self, CodegenError> {
        let pointer = context.ptr_type(AddressSpace::default());
        let mut functions = FxHashMap::default();
        for entry in mono.drop_glues().iter() {
            let mut parameters: Vec<BasicMetadataTypeEnum<'ctx>> = vec![pointer.into()];
            if !hir.ty_ctxt().is_sized(entry.ty) {
                parameters.push(metadata_type(context, mapper, hir, entry.ty)?);
            }
            let function_type = context.void_type().fn_type(&parameters, false);
            let name = names::drop_glue(seal_mono::type_hash(hir, entry.ty));
            let function = module.add_function(&name, function_type, Some(Linkage::Internal));
            functions.insert(entry.ty, function);
        }
        Ok(Self { functions })
    }

    /// Returns the declared glue of `ty`.
    ///
    /// Monomorphization collects one glue per type a drop site, a vtable, or a
    /// dynamic child names, so a missing function is an internal invariant
    /// violation rather than something a user program can cause.
    pub(crate) fn function_for(&self, ty: TyId) -> Result<FunctionValue<'ctx>, CodegenError> {
        self.functions.get(&ty).copied().ok_or_else(|| {
            CodegenError::internal(format!(
                "monomorphization collected no drop glue for `{ty:?}`"
            ))
        })
    }

    /// Calls the glue of `ty` with its data and optional metadata word.
    ///
    /// The caller selects whether the pointee is unsized; a sized call must
    /// pass `None` and an unsized call must pass the word its ABI declared.
    pub(crate) fn call(
        &self,
        builder: &Builder<'ctx>,
        ty: TyId,
        data: PointerValue<'ctx>,
        metadata: Option<BasicValueEnum<'ctx>>,
    ) -> Result<(), CodegenError> {
        let function = self.function_for(ty)?;
        let arguments: Vec<BasicMetadataValueEnum<'ctx>> = match metadata {
            Some(metadata) => vec![data.into(), metadata.into()],
            None => vec![data.into()],
        };
        builder
            .build_call(function, &arguments, "drop")
            .map_err(|error| {
                CodegenError::internal(format!("cannot build drop glue call: {error:?}"))
            })?;
        Ok(())
    }

    /// Fills every declared glue with its destructor call and children.
    pub(crate) fn emit(
        &self,
        context: &'ctx Context,
        hir: &Hir,
        mapper: &TypeMapper<'ctx>,
        mono: &MonoProgram,
        functions: &FxHashMap<Instance, FunctionValue<'ctx>>,
    ) -> Result<(), CodegenError> {
        let builder: Builder<'ctx> = context.create_builder();
        for entry in mono.drop_glues().iter() {
            let function = self.function_for(entry.ty)?;
            let block = context.append_basic_block(function, "entry");
            builder.position_at_end(block);
            GlueBuilder {
                context,
                function,
                builder: &builder,
                hir,
                mapper,
                functions,
                glues: self,
            }
            .emit_entry(entry)?;
        }
        Ok(())
    }
}

/// Returns the LLVM type of one unsized pointee's metadata word.
fn metadata_type<'ctx>(
    context: &'ctx Context,
    mapper: &TypeMapper<'ctx>,
    hir: &Hir,
    ty: TyId,
) -> Result<BasicMetadataTypeEnum<'ctx>, CodegenError> {
    match hir.ty_ctxt().pointer_metadata(ty) {
        PointerMetadata::Length => Ok(mapper.usize_type()?.into()),
        PointerMetadata::Vtable => Ok(context.ptr_type(AddressSpace::default()).into()),
        other => Err(CodegenError::internal(format!(
            "the unsized glue of `{ty:?}` has no metadata word: {other:?}"
        ))),
    }
}

/// Emits one glue function body.
struct GlueBuilder<'a, 'ctx> {
    context: &'ctx Context,
    function: FunctionValue<'ctx>,
    builder: &'a Builder<'ctx>,
    hir: &'a Hir,
    mapper: &'a TypeMapper<'ctx>,
    functions: &'a FxHashMap<Instance, FunctionValue<'ctx>>,
    glues: &'a DropGlues<'ctx>,
}

impl<'a, 'ctx> GlueBuilder<'a, 'ctx> {
    /// Emits the destructor call and the children of one glue.
    fn emit_entry(&self, entry: &DropGlueEntry) -> Result<(), CodegenError> {
        let data = self.data(entry.ty)?;
        let metadata = self.metadata(entry.ty)?;
        if let Some(destructor) = entry.glue.destructor {
            self.call_destructor(destructor, entry.ty, data, metadata)?;
        }
        match &entry.glue.children {
            GlueChildren::None => self.ret(),
            GlueChildren::Fields(fields) => {
                match self.hir.ty_ctxt().kind(entry.ty) {
                    TyKind::Adt { .. } => self.emit_fields(entry.ty, fields)?,
                    TyKind::Tuple(_) => self.emit_tuple(entry.ty, fields)?,
                    other => {
                        return Err(CodegenError::internal(format!(
                            "the drop glue of `{:?}` lists fields for `{other:?}`",
                            entry.ty
                        )));
                    }
                }
                self.ret()
            }
            // Every variant path returns or panics on its own, including the
            // default arm, so the switch never falls through to a shared return.
            GlueChildren::Variants(variants) => self.emit_variants(entry.ty, variants),
            GlueChildren::Elements { element, count } => {
                self.emit_elements(data, *element, *count)?;
                self.ret()
            }
            GlueChildren::SliceElements { element } => {
                let length = metadata.ok_or_else(|| {
                    CodegenError::internal(format!(
                        "the slice glue of `{:?}` has no length metadata",
                        entry.ty
                    ))
                })?;
                self.emit_slice_elements(data, *element, length.into_int_value())?;
                self.ret()
            }
            GlueChildren::DynObject => {
                let table = metadata.ok_or_else(|| {
                    CodegenError::internal(format!(
                        "the trait-object glue of `{:?}` has no vtable metadata",
                        entry.ty
                    ))
                })?;
                self.emit_dyn_object(entry.ty, data, table.into_pointer_value())?;
                self.ret()
            }
            GlueChildren::DstFields { fields, tail } => {
                let word = metadata.ok_or_else(|| {
                    CodegenError::internal(format!(
                        "the custom DST glue of `{:?}` has no metadata word",
                        entry.ty
                    ))
                })?;
                self.emit_dst_fields(entry.ty, fields, *tail, data, word)?;
                self.ret()
            }
        }
    }

    /// Returns the glue's data pointer.
    fn data(&self, ty: TyId) -> Result<PointerValue<'ctx>, CodegenError> {
        self.function
            .get_nth_param(0)
            .map(|parameter| parameter.into_pointer_value())
            .ok_or_else(|| {
                CodegenError::internal(format!("the drop glue of `{ty:?}` has no data parameter"))
            })
    }

    /// Returns the glue's metadata word, when its pointee is unsized.
    fn metadata(&self, ty: TyId) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
        if self.hir.ty_ctxt().is_sized(ty) {
            return Ok(None);
        }
        let parameter = self.function.get_nth_param(1).ok_or_else(|| {
            CodegenError::internal(format!(
                "the unsized drop glue of `{ty:?}` has no metadata parameter"
            ))
        })?;
        Ok(Some(parameter))
    }

    fn ret(&self) -> Result<(), CodegenError> {
        self.build(self.builder.build_return(None), "drop glue return")
            .map(|_| ())
    }

    /// Calls a destructor, building a fat receiver for an unsized type.
    ///
    /// The destructor's first parameter is `*mut Self`. For a sized `Self`
    /// that is the data pointer itself; for an unsized `Self` it is the same
    /// `{ data, metadata }` pair the caller's pointer used, never two scalar
    /// arguments.
    fn call_destructor(
        &self,
        destructor: Instance,
        ty: TyId,
        data: PointerValue<'ctx>,
        metadata: Option<BasicValueEnum<'ctx>>,
    ) -> Result<(), CodegenError> {
        let function = self.functions.get(&destructor).copied().ok_or_else(|| {
            CodegenError::internal(format!(
                "the destructor of `{ty:?}` was never declared as a function"
            ))
        })?;
        let receiver = match metadata {
            None => data.into(),
            Some(metadata) => {
                let pointer_ty = self.hir.ty_ctxt().raw_mut_ptr_ty(ty);
                build_fat_pointer_value(
                    self.builder,
                    self.mapper,
                    pointer_ty,
                    data,
                    metadata,
                    "receiver data",
                    "receiver metadata",
                )?
            }
        };
        self.build(
            self.builder.build_call(function, &[receiver.into()], ""),
            "drop glue destructor call",
        )
        .map(|_| ())
    }

    /// Calls the glue of a child, passing metadata only for an unsized child.
    fn call_child(
        &self,
        ty: TyId,
        data: PointerValue<'ctx>,
        metadata: Option<BasicValueEnum<'ctx>>,
    ) -> Result<(), CodegenError> {
        self.glues.call(self.builder, ty, data, metadata)
    }

    /// Returns the address `offset` bytes past `pointer`.
    ///
    /// Enum variant fields live at absolute offsets from the enum value, given
    /// by the language layout, so the GEP stays inside the enum allocation.
    fn offset(
        &self,
        pointer: PointerValue<'ctx>,
        offset: u64,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let offset = self.mapper.usize_type()?.const_int(offset, false);
        self.build(
            gep(
                self.builder,
                pointer,
                self.context.i8_type(),
                &[offset],
                true,
            ),
            "field pointer",
        )
    }

    /// Returns the address of `index` elements into an array or slice.
    ///
    /// The sequence has a known layout and MIR checks the index, so the GEP is
    /// inbounds and computes the stride from the element type.
    fn index(
        &self,
        pointer: PointerValue<'ctx>,
        index: IntValue<'ctx>,
        element: TyId,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let element_type = self.mapper.basic(element)?;
        self.build(
            gep(self.builder, pointer, element_type, &[index], true),
            "array element address",
        )
    }

    fn build<T>(
        &self,
        result: Result<T, BuilderError>,
        operation: &str,
    ) -> Result<T, CodegenError> {
        result
            .map_err(|error| CodegenError::internal(format!("cannot build {operation}: {error:?}")))
    }
}
