//! Errors reported while constructing C strings.

module ffi;

/// The position of an interior zero byte rejected while constructing a
/// `CString`.
///
/// The copying constructors borrow their input, so the rejected bytes are still
/// owned by the caller and only the offset is reported.
public struct NulError {
  position: usize,
}

impl NulError {
  /// Returns the byte offset of the first interior zero.
  public func position(self: NulError) -> usize {
    self.position
  }
}

/// Why a byte slice is not a valid C string representation.
public enum FromBytesWithNulError {
  /// The slice is empty or its last byte is not zero.
  NotNulTerminated,
  /// A zero byte appears before the final position, at this offset.
  InteriorNul(usize),
}
