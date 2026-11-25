module alloc;

use core::result::Result;

/// A memory backend for raw allocation.
///
/// An allocator owns the policy that turns a validated [`Layout`] into a block
/// of bytes and releases that block later. The trait is deliberately separate
/// from the global heap functions: a container or caller can be generic over
/// the backend while `Layout`, `AllocError`, and the raw pointer vocabulary
/// stay unchanged.
///
/// The methods are `unsafe` because the caller must keep the allocation
/// contract. An implementation must never panic, abort, or report a null
/// pointer as a successful allocation. [`Global`] is the standard zero-sized
/// backend over the runtime heap.
public trait Allocator {
  /// Allocates one uninitialized block for `layout`.
  ///
  /// The allocator must return a non-null pointer aligned to `layout.align()`
  /// and valid for `layout.size()` bytes, or `AllocError` without changing any
  /// live block. A zero-size layout must return a non-null, aligned dangling
  /// pointer that is never dereferenced; releasing it is a no-op.
  ///
  /// # Safety
  ///
  /// The caller must treat the returned block as uninitialized, keep it live
  /// until `deallocate`, and use only this allocator to release it.
  unsafe func allocate(
    self: *mut Self,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError>;

  /// Releases a block returned by `allocate`.
  ///
  /// `pointer` and `layout` must identify a live block from this allocator,
  /// with the exact layout used to create it. The pointer is invalid after the
  /// call. Releasing a zero-size allocation is a no-op.
  ///
  /// # Safety
  ///
  /// The block must be live, must have been returned by this allocator, and
  /// must not be used or released again after this call. The caller must also
  /// pass the exact layout that created the current pointer.
  unsafe func deallocate(
    self: *mut Self,
    pointer: *raw mut u8,
    layout: Layout,
  );
}
