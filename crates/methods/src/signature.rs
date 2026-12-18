//! Method signature, receiver, and applicability descriptors.

/// The family of types a method belongs to.
///
/// Integer and float methods are shared by every width in the family; the
/// receiver type instantiates `Self`. Arrays and slices are distinct owners so
/// their storage models never become confused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MethodOwner {
    /// Signed integer types.
    Int,
    /// Unsigned integer types.
    Uint,
    /// Floating-point types.
    Float,
    /// `bool`.
    Bool,
    /// `char`.
    Char,
    /// Fixed-size arrays `[T; N]`.
    Array,
    /// Slice pointees `[T]`, reached through `*[T]` or `*mut [T]`.
    Slice,
    /// String pointees `str`, reached through `*str`.
    Str,
    /// Raw pointers `*raw T` and `*raw mut T`.
    RawPtr,
}

impl MethodOwner {
    /// Returns the source-level name of the owner family.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Int => "signed integer",
            Self::Uint => "unsigned integer",
            Self::Float => "floating-point",
            Self::Bool => "bool",
            Self::Char => "char",
            Self::Array => "array",
            Self::Slice => "slice",
            Self::Str => "string",
            Self::RawPtr => "raw pointer",
        }
    }
}

/// How a method receives its receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiverMode {
    /// Takes the receiver by value. The receiver must be `Copy`; all scalar
    /// owners in the catalog are.
    Value,
    /// Reads through a shared reference.
    Shared,
    /// Reads and writes through an exclusive reference.
    Exclusive,
}

/// One parameter type in a method signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamKind {
    /// The receiver's base type: the scalar type, or the array/slice element
    /// type for `fill`.
    SelfValue,
    /// The array or slice element type.
    Element,
    /// `usize`.
    Usize,
    /// `i32`.
    I32,
    /// `u32`.
    U32,
    /// `isize`.
    Isize,
    /// A read-only raw pointer to the receiver's pointee, used by `offset_from`
    /// and `copy`.
    Pointer,
    /// The unsigned integer with the receiver float's width, used by
    /// `from_bits`.
    FloatBits,
    /// `bool`.
    Bool,
    /// The signed integer with the receiver's width.
    SignedSame,
    /// The unsigned integer with the receiver's width.
    UnsignedSame,
    /// The fixed byte array matching the receiver's width, `[u8; N/8]`.
    ByteArray,
}

/// The result type of a method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReturnKind {
    /// The receiver's base type.
    Same,
    /// `bool`.
    Bool,
    /// `usize`.
    Usize,
    /// `i32`.
    I32,
    /// `u32`.
    U32,
    /// `isize`.
    Isize,
    /// The unit type.
    Unit,
    /// The receiver's pointer type.
    Pointer,
    /// A raw slice pointer to the receiver's pointee.
    SlicePointer,
    /// A raw string pointer with the receiver's mutability.
    StrPointer,
    /// A shared reference to the unsized pointee `str`.
    StrReference,
    /// A shared reference to the byte slice `[u8]`.
    SliceReference,
    /// A Unicode scalar value.
    Char,
    /// The unsigned integer with the receiver float's width, used by `to_bits`.
    FloatBits,
    /// The signed integer with the receiver's width.
    SignedSame,
    /// The unsigned integer with the receiver's width.
    UnsignedSame,
    /// The fixed byte array matching the receiver's width, `[u8; N/8]`.
    ByteArray,
    /// The unsigned integer with twice the receiver's fixed width.
    WidenedSame,
    /// A tuple whose elements are named by the slice, in order.
    Tuple(&'static [ReturnKind]),
}

/// The receiver widths for which a catalog entry is available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodDomain {
    /// Every receiver in the owner family.
    Any,
    /// Exactly these fixed widths; pointer-sized receivers are excluded.
    FixedWidths(&'static [u16]),
    /// Fixed-width receivers up to and including this width; pointer-sized
    /// receivers are excluded.
    FixedWidthAtMost(u16),
    /// Fixed width 8 with an unsigned integer owner.
    U8Only,
    /// Pointer-sized integer receivers only.
    PointerSized,
    /// Every receiver except pointer-sized integers.
    NotPointerSized,
}

/// Backwards-compatible name for a method's applicability domain.
pub type Availability = MethodDomain;

impl MethodDomain {
    /// Returns whether this domain admits `shape`.
    pub const fn applies(self, shape: PrimitiveShape) -> bool {
        match self {
            Self::Any => true,
            Self::FixedWidths(widths) => {
                if shape.pointer_sized {
                    return false;
                }
                let mut index = 0;
                while index < widths.len() {
                    if widths[index] == shape.bits {
                        return true;
                    }
                    index += 1;
                }
                false
            }
            Self::FixedWidthAtMost(maximum) => !shape.pointer_sized && shape.bits <= maximum,
            Self::U8Only => {
                matches!(shape.owner, MethodOwner::Uint) && !shape.pointer_sized && shape.bits == 8
            }
            Self::PointerSized => shape.pointer_sized,
            Self::NotPointerSized => !shape.pointer_sized,
        }
    }
}

/// The concrete receiver shape used to test a method's domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimitiveShape {
    /// The method owner family of the receiver.
    pub owner: MethodOwner,
    /// The receiver bit width.
    pub bits: u16,
    /// Whether the receiver is `isize` or `usize`.
    pub pointer_sized: bool,
}

impl PrimitiveShape {
    /// Creates a receiver shape.
    pub const fn new(owner: MethodOwner, bits: u16, pointer_sized: bool) -> Self {
        Self {
            owner,
            bits,
            pointer_sized,
        }
    }
}

/// One compiler-provided method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MethodDef {
    /// The type family this method belongs to.
    pub owner: MethodOwner,
    /// The source-level method name.
    pub name: &'static str,
    /// How the receiver is passed.
    pub receiver: ReceiverMode,
    /// Argument types after the receiver.
    pub params: &'static [ParamKind],
    /// Result type.
    pub ret: ReturnKind,
    /// The operation that implements the method.
    pub intrinsic: crate::op::IntrinsicOp,
    /// Whether `fill` requires `Copy` on the element type.
    pub requires_copy_element: bool,
    /// Whether calling the method requires an `unsafe` block.
    pub unsafe_op: bool,
    /// The receiver widths and owners for which the method applies.
    pub domain: MethodDomain,
}

impl MethodDef {
    /// Returns whether this method is available for `shape`.
    pub const fn applies(&self, shape: PrimitiveShape) -> bool {
        self.domain.applies(shape)
    }

    /// Returns whether the receiver is modified in place.
    pub const fn is_mutating(&self) -> bool {
        matches!(self.receiver, ReceiverMode::Exclusive)
    }

    /// Returns whether the result is an aggregate tuple or byte array.
    pub const fn returns_aggregate(&self) -> bool {
        matches!(
            self.ret,
            ReturnKind::Tuple(_) | ReturnKind::ByteArray | ReturnKind::WidenedSame
        )
    }
}
