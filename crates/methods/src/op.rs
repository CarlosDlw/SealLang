//! Semantic operations implemented by the compiler-owned methods.

/// A compiler operation behind a method.
///
/// The variants are intentionally semantic: code generation chooses the LLVM
/// instruction, intrinsic, or loop that implements the documented behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntrinsicOp {
    /// Signed integer absolute value, wrapping at `MIN`.
    IntAbs,
    /// Signed integer sign: -1, 0, or 1.
    IntSignum,
    /// Smaller of two integers.
    IntMin,
    /// Larger of two integers.
    IntMax,
    /// Clamp an integer between two bounds.
    IntClamp,
    /// Wrapping integer addition.
    IntWrappingAdd,
    /// Wrapping integer subtraction.
    IntWrappingSub,
    /// Wrapping integer multiplication.
    IntWrappingMul,
    /// Saturating integer addition.
    IntSaturatingAdd,
    /// Saturating integer subtraction.
    IntSaturatingSub,
    /// Saturating integer multiplication.
    IntSaturatingMul,
    /// Number of set bits.
    IntCountOnes,
    /// Number of leading zero bits.
    IntLeadingZeros,
    /// Number of trailing zero bits.
    IntTrailingZeros,
    /// Rotate left by a `u32` amount.
    IntRotateLeft,
    /// Rotate right by a `u32` amount.
    IntRotateRight,
    /// Reverse the bytes of the integer.
    IntSwapBytes,
    /// Integer addition returning `(wrapped, overflowed)`.
    IntOverflowingAdd,
    /// Convert the integer to big-endian bytes.
    IntToBeBytes,
    /// Build the integer from big-endian bytes.
    IntFromBeBytes,
    /// Reinterpret the bit pattern as the same-width signed integer.
    IntCastSigned,
    /// Multiply two unsigned integers and widen the result to twice the width.
    IntWideningMul,
    /// Whether the unsigned byte is an ASCII uppercase letter.
    IntIsAsciiUppercase,
    /// Convert an ASCII lowercase byte to uppercase in place.
    IntMakeAsciiUppercase,
    /// Reinterpret an ASCII byte as a character under an unsafe contract.
    IntAsAsciiUnchecked,
    /// Floating-point absolute value.
    FloatAbs,
    /// Smaller floating-point value, choosing the non-NaN operand.
    FloatMin,
    /// Larger floating-point value, choosing the non-NaN operand.
    FloatMax,
    /// Clamp a float between two bounds.
    FloatClamp,
    /// Whether the value is NaN.
    FloatIsNan,
    /// Whether the value is finite.
    FloatIsFinite,
    /// Whether the value is an infinity.
    FloatIsInfinite,
    /// Square root.
    FloatSqrt,
    /// Round toward negative infinity.
    FloatFloor,
    /// Round toward positive infinity.
    FloatCeil,
    /// Round to the nearest integer, halfway away from zero.
    FloatRound,
    /// Round toward zero.
    FloatTrunc,
    /// Fractional part, `self - trunc(self)`.
    FloatFract,
    /// Raise to an integer power.
    FloatPowi,
    /// Reinterpret a float as its unsigned bit pattern.
    FloatToBits,
    /// Reinterpret an unsigned bit pattern as a float.
    FloatFromBits,
    /// Boolean negation.
    BoolNot,
    /// Convert `false`/`true` to `0`/`1`.
    BoolToI32,
    /// Negate a mutable boolean in place.
    BoolToggle,
    /// Whether a char is ASCII.
    CharIsAscii,
    /// Whether a char is an ASCII letter.
    CharIsAsciiAlphabetic,
    /// Whether a char is an ASCII digit.
    CharIsAsciiDigit,
    /// Whether a char is ASCII whitespace.
    CharIsAsciiWhitespace,
    /// Uppercase an ASCII letter, leaving other chars unchanged.
    CharToAsciiUppercase,
    /// Lowercase an ASCII letter, leaving other chars unchanged.
    CharToAsciiLowercase,
    /// Number of bytes in the UTF-8 encoding.
    CharLenUtf8,
    /// The Unicode scalar value as `u32`.
    CharToU32,
    /// Number of elements in an array or slice.
    Len,
    /// Number of bytes in a string.
    StrLen,
    /// Whether a byte index is a UTF-8 scalar boundary. Indexes past the
    /// string length are not boundaries.
    StrIsCharBoundary,
    /// Decode the scalar at a byte index.
    StrCharAt,
    /// Create a checked substring view.
    StrSlice,
    /// Create a byte view of a string.
    StrAsBytes,
    /// Reinterpret a byte slice as a string under an unsafe contract.
    SliceAsStrUnchecked,
    /// Whether an array or slice has no elements.
    IsEmpty,
    /// Swap two elements by index, panicking when either index is out of range.
    Swap,
    /// Reverse all elements in place.
    Reverse,
    /// Copy one value into every element; the type checker requires `Copy`.
    Fill,
    /// Advance a raw pointer by `count` elements.
    PtrAdd,
    /// Move a raw pointer back by `count` elements.
    PtrSub,
    /// Move a raw pointer by a signed element count.
    PtrOffset,
    /// Advance a raw pointer by `count` bytes.
    PtrByteAdd,
    /// Move a raw pointer by a signed byte count.
    PtrByteOffset,
    /// Distance between two pointers in elements.
    PtrOffsetFrom,
    /// Wrapping element advance.
    PtrWrappingAdd,
    /// Wrapping element retreat.
    PtrWrappingSub,
    /// Wrapping signed element offset.
    PtrWrappingOffset,
    /// Whether the data address is zero.
    PtrIsNull,
    /// The data address without exposing provenance.
    PtrAddr,
    /// The data address, exposing provenance for reconstruction.
    PtrExposeAddr,
    /// Replace the address while preserving provenance and metadata.
    PtrWithAddr,
    /// Metadata length of a raw slice or string pointer.
    PtrLen,
    /// Thin data pointer, discarding metadata.
    PtrData,
    /// Build a raw slice pointer from a thin pointer and a length.
    PtrWithLen,
    /// Reinterpret a byte slice pointer as a raw string pointer.
    PtrAsStr,
    /// Read a value through a raw pointer.
    PtrRead,
    /// Write a value through a raw pointer.
    PtrWrite,
    /// Read a potentially unaligned value.
    PtrReadUnaligned,
    /// Write a potentially unaligned value.
    PtrWriteUnaligned,
    /// Copy elements, allowing overlap.
    PtrCopy,
    /// Copy elements that do not overlap.
    PtrCopyNonOverlapping,
    /// One of the extended numeric arithmetic, bit, byte-order, or ASCII
    /// operations selected by an [`IntNumericOp`].
    IntNumeric(IntNumericOp),
    /// Convert an ASCII uppercase byte to lowercase in place.
    IntMakeAsciiLowercase,
}

/// The arithmetic operation selected by a mode-qualified integer method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntArithmeticOp {
    /// Addition.
    Add,
    /// Subtraction.
    Sub,
    /// Multiplication.
    Mul,
    /// Addition with a same-width signed operand.
    AddSigned,
    /// Subtraction with a same-width signed operand.
    SubSigned,
    /// Truncating division.
    Div,
    /// Euclidean division.
    DivEuclid,
    /// Truncating remainder.
    Rem,
    /// Euclidean remainder.
    RemEuclid,
    /// Two's-complement negation.
    Neg,
    /// Left shift by a `u32` amount.
    Shl,
    /// Right shift by a `u32` amount.
    Shr,
    /// Exponentiation by a `u32` exponent.
    Pow,
}

/// The overflow contract of an integer arithmetic operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntNumericMode {
    /// Wrap modulo `2^N`.
    Wrapping,
    /// Clamp to the representable range.
    Saturating,
    /// Return `(wrapped_value, overflowed)`.
    Overflowing,
    /// Panic on overflow, zero divisor, or invalid shift.
    Strict,
    /// Require a full-domain precondition; violating it is unsafe.
    Unchecked,
}

/// Compiler operations shared by arithmetic, bit, byte-order, and ASCII methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntNumericOp {
    /// Mode-qualified arithmetic operation.
    Arithmetic(IntNumericMode, IntArithmeticOp),
    /// Absolute difference without overflow.
    AbsDiff,
    /// Overflow-free midpoint.
    Midpoint,
    /// Ceiling division.
    DivCeil,
    /// Next multiple, wrapping on overflow.
    NextMultipleOf,
    /// Divisibility query that treats a zero divisor as non-panicking.
    IsMultipleOf,
    /// Smallest power of two at least the value, wrapping on overflow.
    NextPowerOfTwo,
    /// Whether exactly one bit is set.
    IsPowerOfTwo,
    /// Floor square root.
    Isqrt,
    /// Integer logarithm in a general base.
    Ilog,
    /// Base-two integer logarithm.
    Ilog2,
    /// Base-ten integer logarithm.
    Ilog10,
    /// Number of zero bits.
    CountZeros,
    /// Number of leading one bits.
    LeadingOnes,
    /// Number of trailing one bits.
    TrailingOnes,
    /// Bit length, zero for zero.
    BitWidth,
    /// Isolate the highest set bit.
    IsolateHighestOne,
    /// Isolate the lowest set bit.
    IsolateLowestOne,
    /// Reverse all bits.
    ReverseBits,
    /// Shift left, yielding zero for an amount at least the width.
    UnboundedShl,
    /// Shift right, yielding zero or sign fill for an amount at least the width.
    UnboundedShr,
    /// Convert to big-endian representation.
    ToBe,
    /// Convert to little-endian representation.
    ToLe,
    /// Convert from big-endian representation.
    FromBe,
    /// Convert from little-endian representation.
    FromLe,
    /// Little-endian bytes.
    ToLeBytes,
    /// Native-endian bytes.
    ToNeBytes,
    /// Integer from little-endian bytes.
    FromLeBytes,
    /// Integer from native-endian bytes.
    FromNeBytes,
    /// Addition with a carry input.
    CarryingAdd,
    /// Subtraction with a borrow input.
    BorrowingSub,
    /// Full-width multiplication with a carry input.
    CarryingMul,
    /// Full-width multiply-add with carry and addend.
    CarryingMulAdd,
    /// Whether the byte is ASCII.
    IsAscii,
    /// Convert an ASCII lowercase byte to uppercase.
    AsciiToUpper,
    /// Convert an ASCII uppercase byte to lowercase.
    AsciiToLower,
    /// Compare two ASCII bytes ignoring case.
    EqIgnoreAsciiCase,
    /// Whether the byte is an ASCII alphabetic letter.
    IsAsciiAlphabetic,
    /// Whether the byte is an ASCII lowercase letter.
    IsAsciiLowercase,
    /// Whether the byte is an ASCII letter or digit.
    IsAsciiAlphanumeric,
    /// Whether the byte is an ASCII decimal digit.
    IsAsciiDigit,
    /// Whether the byte is an ASCII hexadecimal digit.
    IsAsciiHexdigit,
    /// Whether the byte is ASCII punctuation.
    IsAsciiPunctuation,
    /// Whether the byte is an ASCII graphic character.
    IsAsciiGraphic,
    /// Whether the byte is ASCII whitespace.
    IsAsciiWhitespace,
    /// Whether the byte is an ASCII control character.
    IsAsciiControl,
}
