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
}
