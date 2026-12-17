//! Size, alignment, and field offsets.

use std::fmt;

use seal_ty::{AdtId, AdtKind, ParamTyId, PointerMetadata, SubstsId, TyId, TyKind, TypeView};

/// The size and alignment of a type, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    size: u64,
    align: u64,
}

impl Layout {
    /// Creates a layout.
    pub const fn new(size: u64, align: u64) -> Self {
        Self { size, align }
    }

    /// Returns the size in bytes, padding included.
    #[inline]
    pub const fn size(self) -> u64 {
        self.size
    }

    /// Returns the alignment in bytes. Always a power of two.
    #[inline]
    pub const fn align(self) -> u64 {
        self.align
    }
}

/// Where one field lives inside its aggregate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldLayout {
    /// Byte offset from the start of the aggregate.
    pub offset: u64,
    /// The field's own layout.
    pub layout: Layout,
}

/// The static prefix and unsized tail of a custom dynamically sized struct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DstLayout {
    /// The layout of the prefix, before any tail padding.
    pub prefix_layout: Layout,
    /// Prefix fields in declaration order, with offsets from the start.
    pub prefix_fields: Vec<FieldLayout>,
    /// The declaration-order index of the unsized tail field.
    pub tail_field: usize,
    /// The tail field's type.
    pub tail: TyId,
}

/// Where the fields of one enum variant live inside the enum value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantLayout {
    /// Fields in declaration order, with offsets from the start of the enum.
    pub fields: Vec<FieldLayout>,
}

/// The layout of an enum value.
///
/// Every enum value starts with a discriminant (the tag) whose width is the
/// smallest unsigned integer that can address every variant. The payload starts
/// at the next multiple of the payload alignment, so each variant's fields keep
/// their natural alignment; padding inside the payload and at the end is
/// deterministic. Variant field offsets are absolute, measured from the start of
/// the enum value, which is what code generation needs to store them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumLayout {
    /// The layout of the whole enum value.
    pub layout: Layout,
    /// The discriminant's own layout; its size equals its alignment.
    pub tag: Layout,
    /// Byte offset of the payload from the start of the enum value.
    pub payload_offset: u64,
    /// Size of the largest variant payload, in bytes.
    pub payload_size: u64,
    /// Alignment of the largest variant payload field, in bytes.
    pub payload_align: u64,
    /// Per-variant field layouts, in discriminant order.
    pub variants: Vec<VariantLayout>,
}

impl EnumLayout {
    /// Returns the layout of the payload region.
    #[inline]
    pub fn payload(&self) -> Layout {
        Layout::new(self.payload_size, self.payload_align)
    }
}

/// A layout that cannot be computed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// An aggregate contains itself by value, so its size is infinite.
    Recursive(AdtId),
    /// The type has no compile-time size.
    Unsized(TyId),
    /// The selected field is the unsized tail, whose offset is dynamic.
    UnsizedFieldOffset(AdtId, usize),
    /// The type is still an inference variable.
    Unknown(TyId),
    /// The type is a declared parameter and has no layout before instantiation.
    Parameter(ParamTyId),
    /// The type is an associated-type projection that was not normalized.
    ///
    /// Every backend requires a concrete type, so a survivor is an internal
    /// invariant violation; monomorphization normalizes every type it substitutes.
    Projection(TyId),
    /// A pointer's metadata depends on a relaxed parameter's concrete argument.
    Dependent(TyId),
    /// An array length depends on a const parameter that was not instantiated.
    DependentConst(TyId),
    /// The field index does not belong to the aggregate.
    UnknownField(AdtId, usize),
    /// The type's size does not fit in `u64`.
    TooLarge(TyId),
    /// The aggregate is an enum, but a single struct field list was requested.
    NotAStruct(AdtId),
    /// The aggregate is a struct, but an enum layout was requested.
    NotAnEnum(AdtId),
    /// A tuple field list was requested for a non-tuple type.
    NotATuple(TyId),
    /// The enum declares more variants than a `u32` discriminant can address.
    TooManyVariants(AdtId),
    /// A tuple element index does not belong to the tuple.
    UnknownTupleField(TyId, usize),
    /// A field path continues through a type that has no fields.
    InvalidOffsetPath(TyId),
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recursive(adt) => write!(f, "aggregate {adt:?} is recursive by value"),
            Self::Unsized(ty) => write!(f, "type {ty:?} has no static size"),
            Self::UnsizedFieldOffset(adt, index) => {
                write!(
                    f,
                    "field {index} of aggregate {adt:?} is the unsized tail, so its offset is dynamic"
                )
            }
            Self::Unknown(ty) => write!(f, "type {ty:?} was not inferred"),
            Self::Parameter(param) => {
                write!(
                    f,
                    "type parameter {param:?} has no layout before instantiation"
                )
            }
            Self::Projection(ty) => {
                write!(
                    f,
                    "associated type {ty:?} has no layout before it is resolved"
                )
            }
            Self::Dependent(ty) => {
                write!(
                    f,
                    "the pointer type {ty:?} has no layout before its pointee is instantiated"
                )
            }
            Self::DependentConst(ty) => {
                write!(
                    f,
                    "array type {ty:?} has no layout before its const length is instantiated"
                )
            }
            Self::UnknownField(adt, index) => {
                write!(f, "aggregate {adt:?} has no field {index}")
            }
            Self::TooLarge(ty) => write!(f, "type {ty:?} is too large to lay out"),
            Self::NotAStruct(adt) => write!(f, "aggregate {adt:?} is not a struct"),
            Self::NotAnEnum(adt) => write!(f, "aggregate {adt:?} is not an enum"),
            Self::NotATuple(ty) => write!(f, "type {ty:?} is not a tuple"),
            Self::TooManyVariants(adt) => {
                write!(f, "enum {adt:?} has more variants than a `u32` can address")
            }
            Self::UnknownTupleField(ty, index) => {
                write!(f, "tuple {ty:?} has no element {index}")
            }
            Self::InvalidOffsetPath(ty) => {
                write!(f, "type {ty:?} has no field to select")
            }
        }
    }
}

impl std::error::Error for LayoutError {}

/// Computes layouts for one type view and target.
#[derive(Clone, Copy)]
pub struct LayoutCtxt<'a> {
    tcx: &'a dyn TypeView,
    pointer_width: u8,
}

impl<'a> LayoutCtxt<'a> {
    /// Creates a context for a target whose pointers are `pointer_width` bits
    /// wide.
    ///
    /// The layout reads types through the view, not through a context, so a
    /// frozen program computes the same layouts as the live front end does.
    pub fn new(tcx: &'a dyn TypeView, pointer_width: u8) -> Self {
        Self { tcx, pointer_width }
    }

    /// Returns the layout of `ty`.
    pub fn layout_of(&self, ty: TyId) -> Result<Layout, LayoutError> {
        self.layout_inner(ty, &mut Vec::new())
    }

    /// Returns the layouts of every field of the non-generic struct `adt`.
    pub fn field_layouts(&self, adt: AdtId) -> Result<Vec<FieldLayout>, LayoutError> {
        self.field_layouts_with(adt, self.tcx.empty_substs())
    }

    /// Returns the layouts of every field of `adt` instantiated with `args`.
    pub fn field_layouts_with(
        &self,
        adt: AdtId,
        args: SubstsId,
    ) -> Result<Vec<FieldLayout>, LayoutError> {
        if !matches!(
            self.tcx.adt(adt).kind,
            AdtKind::Struct | AdtKind::Union | AdtKind::Closure
        ) {
            return Err(LayoutError::NotAStruct(adt));
        }
        self.aggregate_fields(adt, args, &mut vec![(adt, args)])
    }

    /// Returns the static prefix layout and tail type of a custom DST.
    pub fn dst_layout(&self, adt: AdtId) -> Result<DstLayout, LayoutError> {
        self.dst_layout_with(adt, self.tcx.empty_substs())
    }

    /// Returns the static prefix layout and tail type of `adt` with `args`.
    pub fn dst_layout_with(&self, adt: AdtId, args: SubstsId) -> Result<DstLayout, LayoutError> {
        let ty = self.tcx.adt_ty_with(adt, args);
        let Some(tail) = self.tcx.unsized_tail(adt, args) else {
            return Err(LayoutError::Unsized(ty));
        };
        let definition = self.tcx.adt(adt);
        if !definition.is_struct() {
            return Err(LayoutError::NotAStruct(adt));
        }
        let prefix_fields = self.prefix_field_layouts(adt, args, tail.field_index, ty)?;
        let mut end = 0u64;
        let mut align = 1u64;
        for field in &prefix_fields {
            end = end
                .checked_add(field.layout.size)
                .ok_or(LayoutError::TooLarge(ty))?;
            end = round_up(end, field.layout.align);
            align = align.max(field.layout.align);
        }
        Ok(DstLayout {
            prefix_layout: Layout::new(end, align),
            prefix_fields,
            tail_field: tail.field_index,
            tail: tail.field_ty,
        })
    }

    /// Returns only the prefix fields of a custom DST.
    pub fn prefix_field_layouts_with(
        &self,
        adt: AdtId,
        args: SubstsId,
    ) -> Result<Vec<FieldLayout>, LayoutError> {
        let ty = self.tcx.adt_ty_with(adt, args);
        let Some(tail) = self.tcx.unsized_tail(adt, args) else {
            return Err(LayoutError::Unsized(ty));
        };
        self.prefix_field_layouts(adt, args, tail.field_index, ty)
    }

    fn prefix_field_layouts(
        &self,
        adt: AdtId,
        args: SubstsId,
        tail_field: usize,
        ty: TyId,
    ) -> Result<Vec<FieldLayout>, LayoutError> {
        let definition = self.tcx.adt(adt);
        let mut offset = 0u64;
        let mut fields = Vec::with_capacity(tail_field);
        for field in &definition.fields[..tail_field] {
            let field_ty = self.tcx.substitute(field.ty, args);
            let layout = self.layout_inner(field_ty, &mut vec![(adt, args)])?;
            offset = round_up(offset, layout.align);
            fields.push(FieldLayout { offset, layout });
            offset = offset
                .checked_add(layout.size)
                .ok_or(LayoutError::TooLarge(ty))?;
        }
        Ok(fields)
    }

    /// Returns the tag and payload layout of the non-generic enum `adt`.
    pub fn enum_layout(&self, adt: AdtId) -> Result<EnumLayout, LayoutError> {
        self.enum_layout_with(adt, self.tcx.empty_substs())
    }

    /// Returns the tag and payload layout of `adt` instantiated with `args`.
    pub fn enum_layout_with(&self, adt: AdtId, args: SubstsId) -> Result<EnumLayout, LayoutError> {
        self.enum_layout_inner(adt, args, &mut Vec::new())
    }

    /// Returns the layout of one field of the non-generic `adt`.
    pub fn field_layout(&self, adt: AdtId, index: usize) -> Result<FieldLayout, LayoutError> {
        self.field_layout_with(adt, self.tcx.empty_substs(), index)
    }

    /// Returns the layout of one field of `adt` instantiated with `args`.
    pub fn field_layout_with(
        &self,
        adt: AdtId,
        args: SubstsId,
        index: usize,
    ) -> Result<FieldLayout, LayoutError> {
        self.field_layouts_with(adt, args)?
            .get(index)
            .copied()
            .ok_or(LayoutError::UnknownField(adt, index))
    }

    /// Returns the byte offset of one field path inside `ty`.
    ///
    /// Each index selects a declaration-order field of a struct or union, or a
    /// tuple element. The path is resolved after monomorphization, so a generic
    /// aggregate reports the offset of the concrete instantiation. Every
    /// selected field's layout must be computable for the target.
    pub fn offset_of(&self, ty: TyId, path: &[usize]) -> Result<u64, LayoutError> {
        let mut current = ty;
        let mut offset = 0u64;
        for &index in path {
            let (field_offset, field_ty) = match self.tcx.kind(current) {
                TyKind::Adt { adt, args, .. } => {
                    let field_ty = {
                        let definition = self.tcx.adt(adt);
                        let field = definition
                            .fields
                            .get(index)
                            .ok_or(LayoutError::UnknownField(adt, index))?;
                        self.tcx.substitute(field.ty, args)
                    };
                    let layout = if let Some(tail) = self.tcx.unsized_tail(adt, args) {
                        let dst = self.dst_layout_with(adt, args)?;
                        if index == tail.field_index {
                            return Err(LayoutError::UnsizedFieldOffset(adt, index));
                        }
                        dst.prefix_fields
                            .get(index)
                            .copied()
                            .ok_or(LayoutError::UnknownField(adt, index))?
                    } else {
                        self.field_layout_with(adt, args, index)?
                    };
                    (layout.offset, field_ty)
                }
                TyKind::Tuple(tuple) => {
                    let elements = self.tcx.tuple_elements(tuple);
                    let element = *elements
                        .get(index)
                        .ok_or(LayoutError::UnknownTupleField(current, index))?;
                    let layouts = self.tuple_field_layouts(current)?;
                    (layouts[index].offset, element)
                }
                _ => return Err(LayoutError::InvalidOffsetPath(current)),
            };
            offset = offset
                .checked_add(field_offset)
                .ok_or(LayoutError::TooLarge(ty))?;
            current = field_ty;
        }
        Ok(offset)
    }

    /// Returns the layouts of every element of the tuple `ty`, in order.
    pub fn tuple_field_layouts(&self, ty: TyId) -> Result<Vec<FieldLayout>, LayoutError> {
        let TyKind::Tuple(tuple) = self.tcx.kind(ty) else {
            return Err(LayoutError::NotATuple(ty));
        };
        let elements = self.tcx.tuple_elements(tuple);
        let mut offset = 0;
        let mut fields = Vec::with_capacity(elements.len());
        for element in elements {
            let layout = self.layout_inner(element, &mut Vec::new())?;
            offset = round_up(offset, layout.align);
            fields.push(FieldLayout { offset, layout });
            offset = offset
                .checked_add(layout.size)
                .ok_or(LayoutError::TooLarge(ty))?;
        }
        Ok(fields)
    }

    /// Returns the layout of a pointer to `pointee`.
    ///
    /// References and raw pointers share one shape: one word for thin metadata,
    /// two for a length or vtable, and a recoverable error when the pointee is a
    /// relaxed parameter whose concrete argument is not known yet. The pointer
    /// width is already in bytes.
    fn pointer_layout(&self, pointee: TyId, pointer: u64) -> Result<Layout, LayoutError> {
        match self.tcx.pointer_metadata(pointee) {
            PointerMetadata::Thin => Ok(Layout::new(pointer, pointer)),
            PointerMetadata::Length | PointerMetadata::Vtable => {
                Ok(Layout::new(pointer * 2, pointer))
            }
            PointerMetadata::Dependent(_) => Err(LayoutError::Dependent(pointee)),
            PointerMetadata::Unknown => Err(LayoutError::Unknown(pointee)),
        }
    }

    fn layout_inner(
        &self,
        ty: TyId,
        stack: &mut Vec<(AdtId, SubstsId)>,
    ) -> Result<Layout, LayoutError> {
        let pointer = u64::from(self.pointer_width) / 8;
        if self.tcx.is_custom_dst(ty) {
            return Err(LayoutError::Unsized(ty));
        }
        let layout = match self.tcx.kind(ty) {
            TyKind::Bool => Layout::new(1, 1),
            TyKind::Char => Layout::new(4, 4),
            TyKind::Int(int) => {
                scalar(u64::from(int.bits().unwrap_or(self.pointer_width_u16())) / 8)
            }
            TyKind::Uint(uint) => {
                scalar(u64::from(uint.bits().unwrap_or(self.pointer_width_u16())) / 8)
            }
            TyKind::Float(float) => scalar(u64::from(float.bits()) / 8),
            TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                self.pointer_layout(pointee, pointer)?
            }
            // A Seal function pointer is one machine word. Its signature
            // describes calls, not the storage of the value itself.
            TyKind::FnPtr(_) => Layout::new(pointer, pointer),
            TyKind::Unit | TyKind::Never | TyKind::Error => Layout::new(0, 1),
            TyKind::Array { element, length } => {
                let length = self
                    .tcx
                    .const_to_u64(length)
                    .ok_or(LayoutError::DependentConst(ty))?;
                let element_layout = self.layout_inner(element, stack)?;
                let size = element_layout
                    .size
                    .checked_mul(length)
                    .ok_or(LayoutError::TooLarge(ty))?;
                Layout::new(size, element_layout.align)
            }
            TyKind::Tuple(tuple) => {
                let mut offset = 0;
                let mut align = 1;
                for element in self.tcx.tuple_elements(tuple) {
                    let element_layout = self.layout_inner(element, stack)?;
                    offset = round_up(offset, element_layout.align);
                    offset = offset
                        .checked_add(element_layout.size)
                        .ok_or(LayoutError::TooLarge(ty))?;
                    align = align.max(element_layout.align);
                }
                Layout::new(round_up(offset, align), align)
            }
            TyKind::Str
            | TyKind::Slice { .. }
            | TyKind::Dyn { .. }
            | TyKind::Opaque { .. }
            | TyKind::FnSig(_) => {
                return Err(LayoutError::Unsized(ty));
            }
            TyKind::Infer(_) => return Err(LayoutError::Unknown(ty)),
            TyKind::Param(param) => return Err(LayoutError::Parameter(param)),
            // The declaration says whether a projection is sized. Its
            // representation belongs to the definition, which monomorphization
            // substitutes: when the base and arguments are already concrete the
            // definition decides, and a projection that still names a parameter
            // has no representation to compute.
            TyKind::Projection { .. } => match self.tcx.concrete_definition(ty) {
                Some(definition) => self.layout_inner(definition, stack)?,
                None => return Err(LayoutError::Projection(ty)),
            },
            TyKind::Adt { adt, args, .. } => {
                let definition = self.tcx.adt(adt);
                match definition.kind {
                    // A closure environment is the product of its captures, so it
                    // is laid out exactly like a struct.
                    AdtKind::Struct | AdtKind::Closure => {
                        let key = (adt, args);
                        if stack.contains(&key) {
                            return Err(LayoutError::Recursive(adt));
                        }
                        stack.push(key);
                        let mut offset = 0;
                        let mut align = 1;
                        for field in &definition.fields {
                            let field_ty = self.tcx.substitute(field.ty, args);
                            let field_layout = self.layout_inner(field_ty, stack)?;
                            offset = round_up(offset, field_layout.align);
                            offset = offset
                                .checked_add(field_layout.size)
                                .ok_or(LayoutError::TooLarge(ty))?;
                            align = align.max(field_layout.align);
                        }
                        stack.pop();
                        Layout::new(round_up(offset, align), align)
                    }
                    AdtKind::Union => {
                        let key = (adt, args);
                        if stack.contains(&key) {
                            return Err(LayoutError::Recursive(adt));
                        }
                        stack.push(key);
                        let mut size = 0;
                        let mut align = 1;
                        for field in &definition.fields {
                            let field_ty = self.tcx.substitute(field.ty, args);
                            let field_layout = self.layout_inner(field_ty, stack)?;
                            size = size.max(field_layout.size);
                            align = align.max(field_layout.align);
                        }
                        stack.pop();
                        Layout::new(round_up(size, align), align)
                    }
                    AdtKind::Enum => self.enum_layout_inner(adt, args, stack)?.layout,
                }
            }
        };
        Ok(layout)
    }

    fn enum_layout_inner(
        &self,
        adt: AdtId,
        args: SubstsId,
        stack: &mut Vec<(AdtId, SubstsId)>,
    ) -> Result<EnumLayout, LayoutError> {
        let definition = self.tcx.adt(adt);
        if !definition.is_enum() {
            return Err(LayoutError::NotAnEnum(adt));
        }
        if u32::try_from(definition.variants.len()).is_err() {
            return Err(LayoutError::TooManyVariants(adt));
        }
        let key = (adt, args);
        if stack.contains(&key) {
            return Err(LayoutError::Recursive(adt));
        }

        let ty = self.tcx.adt_ty_with(adt, args);
        let tag = tag_layout(definition.variants.len());
        let mut payload_align = 1;
        let mut payload_size = 0;
        let mut raw = Vec::with_capacity(definition.variants.len());

        stack.push(key);
        for variant in &definition.variants {
            let mut offset = 0;
            let mut fields = Vec::with_capacity(variant.fields.len());
            for field in &variant.fields {
                let field_ty = self.tcx.substitute(field.ty, args);
                let layout = self.layout_inner(field_ty, stack)?;
                offset = round_up(offset, layout.align);
                fields.push(FieldLayout { offset, layout });
                offset = offset
                    .checked_add(layout.size)
                    .ok_or(LayoutError::TooLarge(ty))?;
                payload_align = payload_align.max(layout.align);
            }
            payload_size = payload_size.max(offset);
            raw.push(fields);
        }
        stack.pop();

        let payload_offset = round_up(tag.size, payload_align);
        let variants = raw
            .into_iter()
            .map(|fields| VariantLayout {
                fields: fields
                    .into_iter()
                    .map(|field| FieldLayout {
                        offset: field.offset + payload_offset,
                        layout: field.layout,
                    })
                    .collect(),
            })
            .collect();
        let align = tag.align.max(payload_align);
        let end = payload_offset
            .checked_add(payload_size)
            .ok_or(LayoutError::TooLarge(ty))?;

        Ok(EnumLayout {
            layout: Layout::new(round_up(end, align), align),
            tag,
            payload_offset,
            payload_size,
            payload_align,
            variants,
        })
    }

    fn aggregate_fields(
        &self,
        adt: AdtId,
        args: SubstsId,
        stack: &mut Vec<(AdtId, SubstsId)>,
    ) -> Result<Vec<FieldLayout>, LayoutError> {
        let definition = self.tcx.adt(adt);
        let union = definition.is_union();
        let mut offset = 0;
        let mut fields = Vec::new();
        for field in definition.fields {
            let field_ty = self.tcx.substitute(field.ty, args);
            let layout = self.layout_inner(field_ty, stack)?;
            if !union {
                offset = round_up(offset, layout.align);
            }
            fields.push(FieldLayout {
                offset: if union { 0 } else { offset },
                layout,
            });
            if !union {
                offset += layout.size;
            }
        }
        Ok(fields)
    }

    fn pointer_width_u16(&self) -> u16 {
        u16::from(self.pointer_width)
    }
}

/// Returns the discriminant layout for an enum with `variant_count` variants.
///
/// The tag is the smallest unsigned integer that can address every variant:
/// one byte up to 256 variants, two bytes up to 65536, and four bytes above that.
/// A zero-variant enum still reserves one byte, so its layout stays well-formed
/// even though no value of it can be constructed.
pub fn tag_layout(variant_count: usize) -> Layout {
    let size = if variant_count <= 1usize << 8 {
        1
    } else if variant_count <= 1usize << 16 {
        2
    } else {
        4
    };
    Layout::new(size, size)
}

fn scalar(size: u64) -> Layout {
    Layout::new(size, size.max(1))
}

fn round_up(value: u64, align: u64) -> u64 {
    debug_assert!(align.is_power_of_two());
    (value + align - 1) & !(align - 1)
}

#[cfg(test)]
mod tests {
    use seal_def::DefId;
    use seal_symbol::Interner;

    use super::{Layout, LayoutCtxt, LayoutError, tag_layout};
    use seal_ty::{
        AdtId, AdtKind, AdtRepr, FieldDef, GenericParamDef, Generics, IntTy, Sizedness, TyCtxt,
        TyKind, VariantDef,
    };

    fn def(index: u32) -> DefId {
        DefId::from_u32(index).expect("test definitions are small")
    }

    fn generic_pair(ctxt: &TyCtxt, interner: &Interner) -> (AdtId, seal_ty::TyId, seal_ty::TyId) {
        let owner = def(0);
        let adt = ctxt.push_adt(owner, interner.intern("Pair"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 2);
        let first = ctxt.push_param(def(100), owner, 0, interner.intern("T"));
        let second = ctxt.push_param(def(101), owner, 1, interner.intern("U"));
        let first_ty = ctxt.param_ty(first);
        let second_ty = ctxt.param_ty(second);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("first")),
                    ty: first_ty,
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("second")),
                    ty: second_ty,
                },
            ],
        );
        (adt, first_ty, second_ty)
    }

    fn point(ctxt: &TyCtxt, interner: &Interner) -> AdtId {
        let adt = ctxt.push_adt(def(0), interner.intern("Point"), AdtKind::Struct);
        let int = ctxt.int_ty(IntTy::I32);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("x")),
                    ty: int,
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("y")),
                    ty: int,
                },
            ],
        );
        adt
    }

    /// Builds a trait with one associated type and an implementation that
    /// chooses `chosen` for it.
    fn associated(
        ctxt: &TyCtxt,
        interner: &Interner,
        chosen: seal_ty::TyId,
    ) -> (seal_ty::TyId, seal_ty::TyId) {
        let trait_def = def(300);
        let self_param = ctxt.push_param(def(301), trait_def, 0, interner.intern("Self"));
        let generics = Generics::new(
            trait_def,
            None,
            vec![GenericParamDef::new(def(301), self_param, interner.intern("Self"), 0).as_self()],
        );
        let assoc = def(302);
        let declaration = seal_ty::AssocTypeDef::new(
            assoc,
            interner.intern("Item"),
            Generics::new(assoc, Some(trait_def), Vec::new()),
        );
        ctxt.insert_trait_def(
            seal_ty::TraitDef::new(
                trait_def,
                interner.intern("Container"),
                generics.clone(),
                Vec::new(),
                Vec::new(),
            )
            .with_assoc_types(vec![declaration]),
        );
        let owner = def(303);
        let adt = ctxt.push_adt(owner, interner.intern("Bytes"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 0);
        ctxt.fill_adt(
            adt,
            vec![FieldDef {
                def: def(304),
                name: Some(interner.intern("value")),
                ty: ctxt.int_ty(IntTy::I32),
            }],
        );
        let self_ty = ctxt.adt_ty(adt);
        ctxt.push_trait_impl(
            seal_ty::TraitImplDef::new(
                def(305),
                seal_ty::TraitRef::new(trait_def, self_ty, ctxt.empty_substs()),
                generics,
                Vec::new(),
            )
            .with_assoc_types(vec![(assoc, chosen)]),
        );
        (
            self_ty,
            ctxt.projection_ty(assoc, self_ty, ctxt.empty_substs()),
        )
    }

    #[test]
    fn a_concrete_projection_takes_the_layout_of_its_definition() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (_, projection) = associated(&ctxt, &interner, ctxt.int_ty(IntTy::I32));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(projection),
            Ok(Layout::new(4, 4))
        );
    }

    #[test]
    fn a_parameter_rooted_projection_has_no_layout() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (self_ty, _) = associated(&ctxt, &interner, ctxt.int_ty(IntTy::I32));
        let owner = def(310);
        let parameter = ctxt.push_param(def(311), owner, 0, interner.intern("T"));
        let parameter_ty = ctxt.param_ty(parameter);
        let assoc = ctxt
            .trait_def(def(300))
            .expect("the trait exists")
            .assoc_types[0]
            .def;
        let projection = ctxt.projection_ty(assoc, parameter_ty, ctxt.empty_substs());
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(projection),
            Err(LayoutError::Projection(projection))
        );
        assert_ne!(parameter_ty, self_ty);
    }

    #[test]
    fn a_normalized_projection_has_the_chosen_layout() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (_, projection) = associated(&ctxt, &interner, ctxt.int_ty(IntTy::I32));
        let normalized = ctxt.normalize(projection, &seal_ty::ParamEnv::new());
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(normalized.ty),
            Ok(Layout::new(4, 4))
        );
    }

    #[test]
    fn a_region_list_never_changes_a_layout() {
        use seal_ty::{RefKind, RegionKind, RegionParamId};

        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let held = ctxt.push_adt(def(70), interner.intern("Held"), AdtKind::Struct);
        let first = RegionKind::Param(RegionParamId::new(def(70), 0, interner.intern("a")));
        let second = RegionKind::Param(RegionParamId::new(def(70), 1, interner.intern("b")));
        ctxt.fill_adt(
            held,
            vec![FieldDef {
                def: def(71),
                name: Some(interner.intern("value")),
                ty: ctxt.ref_ty_with_region(RefKind::Shared, first, int),
            }],
        );
        let plain = ctxt.adt_ty_with_regions(held, ctxt.empty_substs(), ctxt.empty_region_list());
        let annotated = ctxt.adt_ty_with_regions(
            held,
            ctxt.empty_substs(),
            ctxt.region_list(&[first, second]),
        );
        let layouts = LayoutCtxt::new(&ctxt, 64);
        assert_eq!(
            layouts
                .layout_of(annotated)
                .expect("the annotated aggregate lays out"),
            layouts
                .layout_of(plain)
                .expect("the plain aggregate lays out")
        );
        assert_eq!(
            layouts
                .layout_of(ctxt.ref_ty_with_region(RefKind::Shared, first, int))
                .expect("the annotated reference lays out"),
            layouts
                .layout_of(ctxt.ref_ty(int))
                .expect("the plain reference lays out")
        );
    }

    #[test]
    fn struct_fields_follow_declaration_order() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = point(&ctxt, &interner);
        let layouts = LayoutCtxt::new(&ctxt, 64)
            .field_layouts(adt)
            .expect("sized");
        assert_eq!(layouts[0].offset, 0);
        assert_eq!(layouts[1].offset, 4);
        assert_eq!(layouts[0].layout, Layout::new(4, 4));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(adt)),
            Ok(Layout::new(8, 4))
        );
    }

    #[test]
    fn a_defaulted_declaration_keeps_the_complete_instance_layout() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(0);
        let adt = ctxt.push_adt(owner, interner.intern("Pair"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 2);
        let first = ctxt.push_param(def(100), owner, 0, interner.intern("T"));
        let second = ctxt.push_param(def(101), owner, 1, interner.intern("U"));
        let first_ty = ctxt.param_ty(first);
        let second_ty = ctxt.param_ty(second);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("first")),
                    ty: first_ty,
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("second")),
                    ty: second_ty,
                },
            ],
        );
        ctxt.insert_generics(Generics::new(
            owner,
            None,
            vec![
                GenericParamDef::new(def(100), first, interner.intern("T"), 0),
                GenericParamDef::new(def(101), second, interner.intern("U"), 1)
                    .with_default(ctxt.int_ty(IntTy::I32)),
            ],
        ));

        let int = ctxt.int_ty(IntTy::I32);
        assert_eq!(
            ctxt.generics(owner).expect("generics").params[1].default,
            Some(seal_ty::GenericArg::Type(int)),
            "the declaration carries the default"
        );
        let first_instance = ctxt.adt_ty_with(adt, ctxt.substs(&[ctxt.bool_ty(), int]));
        let second_instance = ctxt.adt_ty_with(adt, ctxt.substs(&[ctxt.bool_ty(), int]));
        assert_eq!(
            first_instance, second_instance,
            "equal complete lists intern to one type"
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(first_instance),
            Ok(Layout::new(8, 4))
        );
    }

    #[test]
    fn padding_and_alignment_are_deterministic() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt(def(0), interner.intern("Mixed"), AdtKind::Struct);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("flag")),
                    ty: ctxt.bool_ty(),
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("value")),
                    ty: ctxt.int_ty(IntTy::I32),
                },
                FieldDef {
                    def: def(3),
                    name: Some(interner.intern("small")),
                    ty: ctxt.int_ty(IntTy::I8),
                },
            ],
        );
        let layouts = LayoutCtxt::new(&ctxt, 64)
            .field_layouts(adt)
            .expect("sized");
        assert_eq!(layouts[0].offset, 0);
        assert_eq!(layouts[1].offset, 4);
        assert_eq!(layouts[2].offset, 8);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(adt)),
            Ok(Layout::new(12, 4))
        );
    }

    #[test]
    fn empty_structs_are_zero_sized() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt(def(0), interner.intern("Empty"), AdtKind::Struct);
        ctxt.fill_adt(adt, Vec::new());
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(adt)),
            Ok(Layout::new(0, 1))
        );
        assert!(
            LayoutCtxt::new(&ctxt, 64)
                .field_layouts(adt)
                .expect("empty")
                .is_empty()
        );
    }

    #[test]
    fn a_string_reference_is_a_fat_pointer() {
        let ctxt = TyCtxt::new();
        let reference = ctxt.ref_ty(ctxt.str_ty());
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(reference),
            Ok(Layout::new(16, 8))
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 32).layout_of(reference),
            Ok(Layout::new(8, 4))
        );
    }

    #[test]
    fn a_slice_reference_is_a_fat_pointer() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let reference = ctxt.ref_ty(ctxt.slice_ty(int));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(reference),
            Ok(Layout::new(16, 8))
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 32).layout_of(reference),
            Ok(Layout::new(8, 4))
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.slice_ty(int)),
            Err(LayoutError::Unsized(ctxt.slice_ty(int)))
        );
    }

    #[test]
    fn dyn_is_unsized() {
        let ctxt = TyCtxt::new();
        let object = ctxt.dyn_ty(def(0), ctxt.empty_substs());
        for width in [32, 64] {
            assert_eq!(
                LayoutCtxt::new(&ctxt, width).layout_of(object),
                Err(LayoutError::Unsized(object))
            );
        }
    }

    #[test]
    fn shared_dyn_pointer_is_two_words() {
        let ctxt = TyCtxt::new();
        let object = ctxt.dyn_ty(def(0), ctxt.empty_substs());
        let pointer = ctxt.ref_ty(object);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(pointer),
            Ok(Layout::new(16, 8))
        );
    }

    #[test]
    fn exclusive_dyn_pointer_has_the_same_size() {
        let ctxt = TyCtxt::new();
        let object = ctxt.dyn_ty(def(0), ctxt.empty_substs());
        let shared = ctxt.ref_ty(object);
        let exclusive = ctxt.mut_ref_ty(object);
        for width in [32, 64] {
            let layout = LayoutCtxt::new(&ctxt, width);
            assert_eq!(layout.layout_of(exclusive), layout.layout_of(shared));
        }
    }

    #[test]
    fn dyn_layout_uses_the_target_pointer_width() {
        let ctxt = TyCtxt::new();
        let object = ctxt.dyn_ty(def(0), ctxt.empty_substs());
        let pointer = ctxt.ref_ty(object);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 32).layout_of(pointer),
            Ok(Layout::new(8, 4))
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(pointer),
            Ok(Layout::new(16, 8))
        );
    }

    #[test]
    fn references_follow_the_pointer_width() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let reference = ctxt.ref_ty(int);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(reference),
            Ok(Layout::new(8, 8))
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 32).layout_of(reference),
            Ok(Layout::new(4, 4))
        );
    }

    #[test]
    fn raw_pointers_follow_the_pointer_width() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let pointer = ctxt.raw_ptr_ty(int);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(pointer),
            Ok(Layout::new(8, 8))
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 32).layout_of(pointer),
            Ok(Layout::new(4, 4))
        );
    }

    #[test]
    fn raw_pointers_to_unsized_pointees_are_fat() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let text = ctxt.raw_mut_ptr_ty(ctxt.str_ty());
        let slice = ctxt.raw_ptr_ty(ctxt.slice_ty(int));
        let object = ctxt.raw_ptr_ty(ctxt.dyn_ty(def(0), ctxt.empty_substs()));
        for width in [32, 64] {
            let bytes = u64::from(width) / 8;
            let layout = LayoutCtxt::new(&ctxt, width);
            assert_eq!(layout.layout_of(text), Ok(Layout::new(bytes * 2, bytes)));
            assert_eq!(layout.layout_of(slice), Ok(Layout::new(bytes * 2, bytes)));
            assert_eq!(layout.layout_of(object), Ok(Layout::new(bytes * 2, bytes)));
        }
    }

    #[test]
    fn a_pointer_to_a_relaxed_parameter_has_dependent_layout() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(0);
        let param = ctxt.push_param(def(1), owner, 0, interner.intern("T"));
        let param_ty = ctxt.param_ty(param);
        let pointer = ctxt.ref_ty(param_ty);

        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(pointer),
            Ok(Layout::new(8, 8))
        );

        ctxt.set_param_sizedness(param, Sizedness::MaybeUnsized);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(pointer),
            Err(LayoutError::Dependent(param_ty))
        );
    }

    #[test]
    fn a_pointer_holding_relaxed_aggregate_has_thin_and_fat_layouts() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt(def(0), interner.intern("Shared"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let param = ctxt.push_param(def(1), def(0), 0, interner.intern("T"));
        ctxt.set_param_sizedness(param, Sizedness::MaybeUnsized);
        let pointer = ctxt.ref_ty(ctxt.param_ty(param));
        ctxt.fill_adt(
            adt,
            vec![FieldDef {
                def: def(2),
                name: Some(interner.intern("pointer")),
                ty: pointer,
            }],
        );

        let int = ctxt.int_ty(IntTy::I32);
        let slice = ctxt.slice_ty(int);
        let object = ctxt.dyn_ty(def(3), ctxt.empty_substs());
        let concrete = [int, ctxt.str_ty(), slice, object];
        // The documented per-instance sizes: one word for a sized argument and
        // two for a length or vtable at both supported pointer widths.
        for (width, expected) in [
            (
                64,
                [
                    Layout::new(8, 8),
                    Layout::new(16, 8),
                    Layout::new(16, 8),
                    Layout::new(16, 8),
                ],
            ),
            (
                32,
                [
                    Layout::new(4, 4),
                    Layout::new(8, 4),
                    Layout::new(8, 4),
                    Layout::new(8, 4),
                ],
            ),
        ] {
            let layout = LayoutCtxt::new(&ctxt, width);
            for (argument, expected) in concrete.iter().copied().zip(expected) {
                let shared = ctxt.adt_ty_with(adt, ctxt.substs(&[argument]));
                assert_eq!(layout.layout_of(shared), Ok(expected));
            }
        }
    }

    #[test]
    fn pointer_aggregates_to_a_relaxed_parameter_are_dependent() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let param = ctxt.push_param(def(1), def(0), 0, interner.intern("T"));
        ctxt.set_param_sizedness(param, Sizedness::MaybeUnsized);
        let param_ty = ctxt.param_ty(param);
        let pointer = ctxt.ref_ty(param_ty);
        let array = ctxt.array_ty(pointer, 3);
        let tuple = ctxt.tuple_ty(&[pointer, ctxt.int_ty(IntTy::I32)]);
        let adt = ctxt.push_adt(def(2), interner.intern("Holder"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        ctxt.fill_adt(
            adt,
            vec![FieldDef {
                def: def(3),
                name: Some(interner.intern("pointer")),
                ty: pointer,
            }],
        );
        let holder = ctxt.adt_ty_with(adt, ctxt.substs(&[param_ty]));

        let layout = LayoutCtxt::new(&ctxt, 64);
        for ty in [pointer, array, tuple, holder] {
            assert_eq!(
                layout.layout_of(ty),
                Err(LayoutError::Dependent(param_ty)),
                "{ty:?} must not fabricate a size"
            );
        }
    }

    #[test]
    fn opaque_and_c_signature_pointers_are_thin() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let opaque = ctxt.opaque_ty(def(1), interner.intern("Opaque"));
        let signature = ctxt.fn_sig_ty(seal_ty::FnSigDef {
            abi: seal_ty::Abi::C,
            params: Vec::new(),
            ret: ctxt.unit_ty(),
            variadic: false,
        });
        for pointee in [opaque, signature] {
            let pointer = ctxt.raw_ptr_ty(pointee);
            assert_eq!(
                LayoutCtxt::new(&ctxt, 64).layout_of(pointer),
                Ok(Layout::new(8, 8))
            );
        }
    }

    #[test]
    fn scalars_use_natural_alignment() {
        let ctxt = TyCtxt::new();
        let layout = LayoutCtxt::new(&ctxt, 64);
        assert_eq!(
            layout.layout_of(ctxt.int_ty(IntTy::I128)),
            Ok(Layout::new(16, 16))
        );
        assert_eq!(layout.layout_of(ctxt.bool_ty()), Ok(Layout::new(1, 1)));
        assert_eq!(layout.layout_of(ctxt.char_ty()), Ok(Layout::new(4, 4)));
        assert_eq!(layout.layout_of(ctxt.unit_ty()), Ok(Layout::new(0, 1)));
        assert_eq!(
            layout.layout_of(ctxt.str_ty()),
            Err(LayoutError::Unsized(ctxt.str_ty()))
        );
    }

    #[test]
    fn recursive_aggregates_are_rejected() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt(def(0), interner.intern("Bad"), AdtKind::Struct);
        let own = ctxt.adt_ty(adt);
        ctxt.fill_adt(
            adt,
            vec![FieldDef {
                def: def(1),
                name: Some(interner.intern("next")),
                ty: own,
            }],
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(own),
            Err(LayoutError::Recursive(adt))
        );
    }

    #[test]
    fn untouched_context_has_no_aggregates() {
        let ctxt = TyCtxt::new();
        assert_eq!(ctxt.adt_len(), 0);
        assert_eq!(ctxt.kind(ctxt.int_ty(IntTy::I32)), TyKind::Int(IntTy::I32));
    }

    #[test]
    fn tuple_fields_follow_declaration_order_without_reordering() {
        let ctxt = TyCtxt::new();
        let tuple = ctxt.tuple_ty(&[
            ctxt.bool_ty(),
            ctxt.int_ty(IntTy::I32),
            ctxt.int_ty(IntTy::I8),
        ]);
        let layout = LayoutCtxt::new(&ctxt, 64);
        let fields = layout.tuple_field_layouts(tuple).expect("tuple is sized");
        assert_eq!(fields[0].offset, 0);
        assert_eq!(fields[1].offset, 4);
        assert_eq!(fields[2].offset, 8);
        assert_eq!(layout.layout_of(tuple), Ok(Layout::new(12, 4)));
        assert_eq!(
            layout.tuple_field_layouts(ctxt.int_ty(IntTy::I32)),
            Err(LayoutError::NotATuple(ctxt.int_ty(IntTy::I32)))
        );
    }

    #[test]
    fn the_unit_tuple_is_zero_sized() {
        let ctxt = TyCtxt::new();
        let tuple = ctxt.tuple_ty(&[]);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(tuple),
            Ok(Layout::new(0, 1))
        );
        assert_eq!(tuple, ctxt.unit_ty());
    }

    #[test]
    fn arrays_repeat_the_element_size_and_alignment() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let array = ctxt.array_ty(int, 3);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(array),
            Ok(Layout::new(12, 4))
        );
        let empty = ctxt.array_ty(int, 0);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(empty),
            Ok(Layout::new(0, 4))
        );
        let nested = ctxt.array_ty(array, 2);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(nested),
            Ok(Layout::new(24, 4))
        );
    }

    #[test]
    fn an_array_that_overflows_the_size_is_rejected() {
        let ctxt = TyCtxt::new();
        let u16_ty = ctxt.uint_ty(seal_ty::UintTy::U16);
        let array = ctxt.array_ty(u16_ty, u64::MAX);
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(array),
            Err(LayoutError::TooLarge(array))
        );
    }

    fn variant(
        interner: &Interner,
        base: u32,
        name: &str,
        fields: Vec<(&str, seal_ty::TyId)>,
    ) -> VariantDef {
        VariantDef {
            def: def(base),
            name: interner.intern(name),
            fields: fields
                .into_iter()
                .enumerate()
                .map(|(index, (name, ty))| FieldDef {
                    def: def(base + index as u32 + 1),
                    name: Some(interner.intern(name)),
                    ty,
                })
                .collect(),
        }
    }

    fn enum_with(
        ctxt: &TyCtxt,
        interner: &Interner,
        name: &str,
        variants: Vec<VariantDef>,
    ) -> AdtId {
        let adt = ctxt.push_adt(def(0), interner.intern(name), AdtKind::Enum);
        ctxt.fill_variants(adt, variants);
        adt
    }

    #[test]
    fn unit_only_enums_reserve_one_tag_byte() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = enum_with(
            &ctxt,
            &interner,
            "Status",
            vec![
                variant(&interner, 10, "Ready", Vec::new()),
                variant(&interner, 20, "Busy", Vec::new()),
            ],
        );

        let layout = LayoutCtxt::new(&ctxt, 64)
            .enum_layout(adt)
            .expect("the enum is sized");
        assert_eq!(layout.tag, Layout::new(1, 1));
        assert_eq!(layout.payload_offset, 1);
        assert_eq!(layout.payload_size, 0);
        assert_eq!(layout.payload_align, 1);
        assert_eq!(layout.layout, Layout::new(1, 1));
        assert!(
            layout
                .variants
                .iter()
                .all(|variant| variant.fields.is_empty())
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.adt_ty(adt)),
            Ok(Layout::new(1, 1))
        );
    }

    #[test]
    fn an_enum_payload_starts_at_the_payload_alignment() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = enum_with(
            &ctxt,
            &interner,
            "Number",
            vec![
                variant(
                    &interner,
                    10,
                    "Small",
                    vec![("value", ctxt.uint_ty(seal_ty::UintTy::U8))],
                ),
                variant(
                    &interner,
                    20,
                    "Large",
                    vec![("value", ctxt.uint_ty(seal_ty::UintTy::U64))],
                ),
            ],
        );

        let layout = LayoutCtxt::new(&ctxt, 64)
            .enum_layout(adt)
            .expect("the enum is sized");
        assert_eq!(layout.tag, Layout::new(1, 1));
        assert_eq!(layout.payload_offset, 8);
        assert_eq!(layout.payload_size, 8);
        assert_eq!(layout.payload_align, 8);
        assert_eq!(layout.layout, Layout::new(16, 8));
        assert_eq!(layout.variants[0].fields[0].offset, 8);
        assert_eq!(layout.variants[0].fields[0].layout, Layout::new(1, 1));
        assert_eq!(layout.variants[1].fields[0].offset, 8);
        assert_eq!(layout.variants[1].fields[0].layout, Layout::new(8, 8));
    }

    #[test]
    fn a_small_payload_keeps_the_enum_tight() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = enum_with(
            &ctxt,
            &interner,
            "Cell",
            vec![variant(
                &interner,
                10,
                "Int",
                vec![("value", ctxt.int_ty(IntTy::I32))],
            )],
        );

        let layout = LayoutCtxt::new(&ctxt, 64)
            .enum_layout(adt)
            .expect("the enum is sized");
        assert_eq!(layout.payload_offset, 4);
        assert_eq!(layout.payload_size, 4);
        assert_eq!(layout.layout, Layout::new(8, 4));
        assert_eq!(layout.variants[0].fields[0].offset, 4);
    }

    #[test]
    fn an_enum_payload_can_repeat_fields_and_name_collisions_are_per_variant() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = enum_with(
            &ctxt,
            &interner,
            "Shape",
            vec![
                variant(
                    &interner,
                    10,
                    "Circle",
                    vec![("radius", ctxt.int_ty(IntTy::I32))],
                ),
                variant(
                    &interner,
                    20,
                    "Ring",
                    vec![
                        ("radius", ctxt.int_ty(IntTy::I32)),
                        ("width", ctxt.int_ty(IntTy::I32)),
                    ],
                ),
            ],
        );

        let layout = LayoutCtxt::new(&ctxt, 64)
            .enum_layout(adt)
            .expect("the enum is sized");
        assert_eq!(layout.variants[0].fields.len(), 1);
        assert_eq!(layout.variants[1].fields.len(), 2);
        assert_eq!(layout.variants[1].fields[0].offset, 4);
        assert_eq!(layout.variants[1].fields[1].offset, 8);
        assert_eq!(layout.layout, Layout::new(12, 4));
    }

    #[test]
    fn an_enum_that_contains_itself_by_value_is_rejected() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt(def(0), interner.intern("Tree"), AdtKind::Enum);
        let own = ctxt.adt_ty(adt);
        ctxt.fill_variants(
            adt,
            vec![variant(&interner, 10, "Leaf", vec![("value", own)])],
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(own),
            Err(LayoutError::Recursive(adt))
        );
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).enum_layout(adt),
            Err(LayoutError::Recursive(adt))
        );
    }

    #[test]
    fn struct_only_and_enum_only_layout_queries_reject_the_other_kind() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let structure = ctxt.push_adt(def(0), interner.intern("Point"), AdtKind::Struct);
        ctxt.fill_adt(structure, Vec::new());
        let enumeration = enum_with(
            &ctxt,
            &interner,
            "Status",
            vec![variant(&interner, 10, "Ready", Vec::new())],
        );

        let layout = LayoutCtxt::new(&ctxt, 64);
        assert_eq!(
            layout.field_layouts(enumeration),
            Err(LayoutError::NotAStruct(enumeration))
        );
        assert_eq!(
            layout.enum_layout(structure),
            Err(LayoutError::NotAnEnum(structure))
        );
        assert!(
            layout
                .field_layouts(structure)
                .expect("an empty struct")
                .is_empty()
        );
    }

    #[test]
    fn function_pointers_and_closure_environments_are_sized() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let boolean = ctxt.bool_ty();
        let function = ctxt.fn_ptr_ty(seal_ty::FnPtrDef {
            params: vec![int],
            ret: boolean,
            is_unsafe: false,
        });
        let layouts = LayoutCtxt::new(&ctxt, 64);
        assert_eq!(layouts.layout_of(function), Ok(Layout::new(8, 8)));

        let environment = ctxt.push_adt(def(1), interner.intern("closure"), AdtKind::Closure);
        ctxt.fill_adt(
            environment,
            vec![
                FieldDef {
                    def: def(2),
                    name: None,
                    ty: int,
                },
                FieldDef {
                    def: def(3),
                    name: None,
                    ty: boolean,
                },
            ],
        );
        let fields = layouts
            .field_layouts(environment)
            .expect("a closure environment lays out like a struct");
        assert_eq!(fields[0].offset, 0);
        assert_eq!(fields[1].offset, 4);
        assert_eq!(
            layouts.layout_of(ctxt.adt_ty(environment)),
            Ok(Layout::new(8, 4))
        );

        let empty = ctxt.push_adt(def(4), interner.intern("empty"), AdtKind::Closure);
        ctxt.fill_adt(empty, Vec::new());
        assert!(
            layouts
                .field_layouts(empty)
                .expect("an empty environment")
                .is_empty()
        );
    }

    #[test]
    fn the_tag_is_the_smallest_unsigned_integer_that_fits_every_variant() {
        assert_eq!(tag_layout(0), Layout::new(1, 1));
        assert_eq!(tag_layout(1), Layout::new(1, 1));
        assert_eq!(tag_layout(256), Layout::new(1, 1));
        assert_eq!(tag_layout(257), Layout::new(2, 2));
        assert_eq!(tag_layout(65_536), Layout::new(2, 2));
        assert_eq!(tag_layout(65_537), Layout::new(4, 4));
    }

    #[test]
    fn generic_struct_layouts_instantiate_fields_and_padding() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (adt, _, _) = generic_pair(&ctxt, &interner);
        let u8_ty = ctxt.uint_ty(seal_ty::UintTy::U8);
        let int = ctxt.int_ty(IntTy::I32);

        let pair_ui = ctxt.adt_ty_with(adt, ctxt.substs(&[u8_ty, int]));
        let layouts = LayoutCtxt::new(&ctxt, 64)
            .field_layouts_with(adt, ctxt.substs(&[u8_ty, int]))
            .expect("the instantiation is sized");
        assert_eq!(layouts[0].offset, 0);
        assert_eq!(layouts[0].layout, Layout::new(1, 1));
        assert_eq!(layouts[1].offset, 4);
        assert_eq!(layouts[1].layout, Layout::new(4, 4));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(pair_ui),
            Ok(Layout::new(8, 4))
        );

        let bool_ty = ctxt.bool_ty();
        let pair_ib = ctxt.adt_ty_with(adt, ctxt.substs(&[int, bool_ty]));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(pair_ib),
            Ok(Layout::new(8, 4))
        );

        let nested = ctxt.adt_ty_with(adt, ctxt.substs(&[pair_ib, u8_ty]));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(nested),
            Ok(Layout::new(12, 4))
        );
    }

    #[test]
    fn generic_enum_layouts_instantiate_payload_fields() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(0);
        let adt = ctxt.push_adt(owner, interner.intern("Choice"), AdtKind::Enum);
        ctxt.set_generic_count(adt, 2);
        let first = ctxt.push_param(def(100), owner, 0, interner.intern("T"));
        let second = ctxt.push_param(def(101), owner, 1, interner.intern("U"));
        ctxt.fill_variants(
            adt,
            vec![
                variant(
                    &interner,
                    10,
                    "First",
                    vec![("value", ctxt.param_ty(first))],
                ),
                variant(
                    &interner,
                    20,
                    "Second",
                    vec![("value", ctxt.param_ty(second))],
                ),
            ],
        );

        let u8_ty = ctxt.uint_ty(seal_ty::UintTy::U8);
        let int = ctxt.int_ty(IntTy::I32);
        let args = ctxt.substs(&[u8_ty, int]);
        let layout = LayoutCtxt::new(&ctxt, 64)
            .enum_layout_with(adt, args)
            .expect("the instantiation is sized");
        assert_eq!(layout.tag, Layout::new(1, 1));
        assert_eq!(layout.payload_offset, 4);
        assert_eq!(layout.payload_size, 4);
        assert_eq!(layout.layout, Layout::new(8, 4));
        assert_eq!(layout.variants[0].fields[0].layout, Layout::new(1, 1));
        assert_eq!(layout.variants[1].fields[0].layout, Layout::new(4, 4));

        let ty = ctxt.adt_ty_with(adt, args);
        assert_eq!(LayoutCtxt::new(&ctxt, 64).layout_of(ty), Ok(layout.layout));
    }

    #[test]
    fn generic_by_value_recursion_uses_the_instantiation_as_its_key() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(0);
        let adt = ctxt.push_adt(owner, interner.intern("Bad"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 2);
        let first = ctxt.push_param(def(100), owner, 0, interner.intern("T"));
        let second = ctxt.push_param(def(101), owner, 1, interner.intern("U"));
        let first_ty = ctxt.param_ty(first);
        let second_ty = ctxt.param_ty(second);
        let swapped = ctxt.adt_ty_with(adt, ctxt.substs(&[second_ty, first_ty]));
        ctxt.fill_adt(
            adt,
            vec![FieldDef {
                def: def(1),
                name: Some(interner.intern("next")),
                ty: swapped,
            }],
        );

        let int = ctxt.int_ty(IntTy::I32);
        let bool_ty = ctxt.bool_ty();
        let ty = ctxt.adt_ty_with(adt, ctxt.substs(&[int, bool_ty]));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(ty),
            Err(LayoutError::Recursive(adt))
        );
    }

    #[test]
    fn generic_recursion_through_a_reference_is_accepted() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(0);
        let adt = ctxt.push_adt(owner, interner.intern("Node"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let param = ctxt.push_param(def(100), owner, 0, interner.intern("T"));
        let param_ty = ctxt.param_ty(param);
        let args = ctxt.substs(&[param_ty]);
        let node = ctxt.adt_ty_with(adt, args);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("value")),
                    ty: param_ty,
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("next")),
                    ty: ctxt.ref_ty(node),
                },
            ],
        );

        let int = ctxt.int_ty(IntTy::I32);
        let concrete = ctxt.adt_ty_with(adt, ctxt.substs(&[int]));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 64).layout_of(concrete),
            Ok(Layout::new(16, 8))
        );
        assert!(ctxt.contains_reference(concrete));
    }

    #[test]
    fn an_uninstantiated_parameter_has_no_layout() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let param = ctxt.push_param(def(100), def(0), 0, interner.intern("T"));
        assert!(matches!(
            LayoutCtxt::new(&ctxt, 64).layout_of(ctxt.param_ty(param)),
            Err(LayoutError::Parameter(found)) if found == param
        ));
    }

    #[test]
    fn positional_variant_fields_use_declaration_order_offsets() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt(def(0), interner.intern("Pair"), AdtKind::Enum);
        ctxt.fill_variants(
            adt,
            vec![VariantDef {
                def: def(1),
                name: interner.intern("Both"),
                fields: vec![
                    FieldDef {
                        def: def(2),
                        name: None,
                        ty: ctxt.int_ty(IntTy::I32),
                    },
                    FieldDef {
                        def: def(3),
                        name: None,
                        ty: ctxt.uint_ty(seal_ty::UintTy::U8),
                    },
                ],
            }],
        );

        let layout = LayoutCtxt::new(&ctxt, 64)
            .enum_layout(adt)
            .expect("positional fields lay out");
        assert_eq!(layout.payload_offset, 4);
        assert_eq!(layout.variants[0].fields[0].offset, 4);
        assert_eq!(layout.variants[0].fields[1].offset, 8);
        assert_eq!(layout.payload_size, 5);
        assert_eq!(layout.layout, Layout::new(12, 4));
    }

    #[test]
    fn a_c_repr_struct_uses_the_c_field_offsets() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let adt = ctxt.push_adt_with_repr(
            def(0),
            interner.intern("Mixed"),
            AdtKind::Struct,
            AdtRepr::C,
        );
        let small = ctxt.int_ty(IntTy::I8);
        let wide = ctxt.int_ty(IntTy::I64);
        let real = ctxt.float_ty(seal_ty::FloatTy::F64);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("small")),
                    ty: small,
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("wide")),
                    ty: wide,
                },
                FieldDef {
                    def: def(3),
                    name: Some(interner.intern("real")),
                    ty: real,
                },
            ],
        );
        let ty = ctxt.adt_ty(adt);
        let layouts = LayoutCtxt::new(&ctxt, 64);
        let fields = layouts.field_layouts(adt).expect("fields lay out");
        assert_eq!(fields[0].offset, 0);
        assert_eq!(fields[1].offset, 8);
        assert_eq!(fields[2].offset, 16);
        assert_eq!(layouts.layout_of(ty), Ok(Layout::new(24, 8)));
    }

    fn generic_tail_struct(
        ctxt: &TyCtxt,
        interner: &Interner,
        owner: u32,
        name: &str,
        prefix: &[FieldDef],
    ) -> seal_ty::TyId {
        let adt = ctxt.push_adt(def(owner), interner.intern(name), AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let param = ctxt.push_param(def(owner + 100), def(owner), 0, interner.intern("T"));
        ctxt.set_param_sizedness(param, Sizedness::MaybeUnsized);
        let mut fields = prefix.to_vec();
        fields.push(FieldDef {
            def: def(owner + 50),
            name: Some(interner.intern("tail")),
            ty: ctxt.param_ty(param),
        });
        ctxt.fill_adt(adt, fields);
        let slice = ctxt.slice_ty(ctxt.int_ty(IntTy::I32));
        ctxt.adt_ty_with(adt, ctxt.substs(&[slice]))
    }

    #[test]
    fn a_custom_dst_splits_into_prefix_and_tail() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let owner = 20;
        let adt = ctxt.push_adt(def(owner), interner.intern("SliceBox"), AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let param = ctxt.push_param(def(120), def(owner), 0, interner.intern("T"));
        ctxt.set_param_sizedness(param, Sizedness::MaybeUnsized);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(21),
                    name: Some(interner.intern("head")),
                    ty: int,
                },
                FieldDef {
                    def: def(22),
                    name: Some(interner.intern("tail")),
                    ty: ctxt.param_ty(param),
                },
            ],
        );
        let slice = ctxt.slice_ty(int);
        let ty = ctxt.adt_ty_with(adt, ctxt.substs(&[slice]));
        let layouts = LayoutCtxt::new(&ctxt, 64);
        let dst = layouts
            .dst_layout_with(adt, ctxt.substs(&[slice]))
            .expect("the tail is legal");
        assert_eq!(dst.prefix_layout, Layout::new(4, 4));
        assert_eq!(dst.prefix_fields.len(), 1);
        assert_eq!(dst.prefix_fields[0].offset, 0);
        assert_eq!(dst.tail_field, 1);
        assert_eq!(dst.tail, slice);
        assert_eq!(layouts.layout_of(ty), Err(LayoutError::Unsized(ty)));
        let reference = ctxt.ref_ty_with(seal_ty::RefKind::Shared, ty);
        assert_eq!(layouts.layout_of(reference), Ok(Layout::new(16, 8)));
        assert_eq!(
            LayoutCtxt::new(&ctxt, 32).layout_of(reference),
            Ok(Layout::new(8, 4))
        );
        assert_eq!(layouts.offset_of(ty, &[0]), Ok(0));
        assert_eq!(
            layouts.offset_of(ty, &[1]),
            Err(LayoutError::UnsizedFieldOffset(adt, 1))
        );
    }

    #[test]
    fn a_tail_only_struct_and_nested_tail_keep_their_static_prefix() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let int = ctxt.int_ty(IntTy::I32);
        let bare = generic_tail_struct(&ctxt, &interner, 30, "Bare", &[]);
        let TyKind::Adt { adt, args, .. } = ctxt.kind(bare) else {
            panic!("the test type is an aggregate");
        };
        let layouts = LayoutCtxt::new(&ctxt, 64);
        let dst = layouts
            .dst_layout_with(adt, args)
            .expect("the tail is legal");
        assert_eq!(dst.prefix_layout, Layout::new(0, 1));
        assert!(dst.prefix_fields.is_empty());

        let inner = generic_tail_struct(
            &ctxt,
            &interner,
            40,
            "Inner",
            &[FieldDef {
                def: def(41),
                name: Some(interner.intern("flag")),
                ty: ctxt.uint_ty(seal_ty::UintTy::U8),
            }],
        );
        let TyKind::Adt {
            adt: inner_adt,
            args: inner_args,
            ..
        } = ctxt.kind(inner)
        else {
            panic!("the nested tail is an aggregate");
        };
        let outer_adt = ctxt.push_adt(def(50), interner.intern("Outer"), AdtKind::Struct);
        ctxt.fill_adt(
            outer_adt,
            vec![
                FieldDef {
                    def: def(51),
                    name: Some(interner.intern("head")),
                    ty: int,
                },
                FieldDef {
                    def: def(52),
                    name: Some(interner.intern("inner")),
                    ty: ctxt.adt_ty_with(inner_adt, inner_args),
                },
            ],
        );
        let outer = ctxt.adt_ty(outer_adt);
        let dst = layouts
            .dst_layout_with(outer_adt, ctxt.empty_substs())
            .expect("the nested tail is legal");
        assert_eq!(dst.prefix_layout, Layout::new(4, 4));
        assert_eq!(dst.prefix_fields[0].offset, 0);
        assert_eq!(dst.tail_field, 1);
        assert_eq!(dst.tail, ctxt.adt_ty_with(inner_adt, inner_args));
        assert_eq!(layouts.layout_of(outer), Err(LayoutError::Unsized(outer)));
    }

    #[test]
    fn array_layouts_require_a_concrete_const_length() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let layouts = LayoutCtxt::new(&ctxt, 64);
        let u16_ty = ctxt.uint_ty(seal_ty::UintTy::U16);
        let u8_ty = ctxt.uint_ty(seal_ty::UintTy::U8);
        let three = ctxt.array_ty(u16_ty, 3);
        assert_eq!(layouts.layout_of(three), Ok(Layout::new(6, 2)));
        let zero = ctxt.array_ty(u8_ty, 0);
        assert_eq!(layouts.layout_of(zero), Ok(Layout::new(0, 1)));

        let usize_ty = ctxt.uint_ty(seal_ty::UintTy::Usize);
        let param = ctxt.push_const_param(def(60), def(61), 0, interner.intern("N"), usize_ty);
        let cases = [
            seal_ty::ConstArg::Param(param),
            seal_ty::ConstArg::Unevaluated {
                def: def(62),
                args: ctxt.empty_substs(),
            },
            seal_ty::ConstArg::Hole { ty: usize_ty },
            seal_ty::ConstArg::Infer(
                seal_ty::ConstInferId::from_u32(0).expect("zero is representable"),
            ),
        ];
        for argument in cases {
            let symbolic = ctxt.array_ty_with(u8_ty, argument);
            assert_eq!(
                layouts.layout_of(symbolic),
                Err(LayoutError::DependentConst(symbolic)),
                "layout must reject the unresolved length {argument:?}"
            );
        }
    }
}
