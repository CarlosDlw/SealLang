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

  /// Resizes a block returned by `allocate` or a previous `reallocate`.
  ///
  /// The default implementation allocates `new_layout`, copies the first
  /// `min(old_size, new_size)` bytes, and releases the old block only after
  /// the allocation succeeds. A backend may override it to resize in place.
  ///
  /// `pointer` and `old_layout` must identify a live block from this allocator
  /// with the exact layout that created it, or `old_layout.size()` must be
  /// zero. The returned pointer is non-null and aligned to
  /// `new_layout.align()`. The preserved prefix is
  /// `min(old_layout.size(), new_layout.size())` bytes, and a grown tail is
  /// uninitialized.
  ///
  /// A zero-size `new_layout` releases the old block and returns the
  /// allocator's non-null dangling pointer. A zero-size `old_layout` performs
  /// a fresh allocation and copies nothing, then releases the previous
  /// allocation, whose release is a no-op. The alignment may change; a
  /// backend that cannot resize in place falls back to the copy path.
  ///
  /// On failure the old block is still live and unchanged, and the caller
  /// still owns it. The default implementation never panics or aborts.
  ///
  /// # Safety
  ///
  /// `pointer` and `old_layout` must follow the contract above. After a
  /// successful call the old pointer is invalid and must not be used or
  /// released again. The caller must not access the block through another
  /// alias while this call runs.
  unsafe func reallocate(
    self: *mut Self,
    pointer: *raw mut u8,
    old_layout: Layout,
    new_layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    unsafe { reallocate_by_copy(self, pointer, old_layout, new_layout) }
  }
}

/// The portable resize path shared by the default method and backend fallbacks.
///
/// # Safety
///
/// `allocator`, `pointer`, `old_layout`, and `new_layout` must satisfy
/// `Allocator::reallocate`.
internal unsafe func reallocate_by_copy<A: Allocator>(
  allocator: *mut A,
  pointer: *raw mut u8,
  old_layout: Layout,
  new_layout: Layout,
) -> Result<*raw mut u8, AllocError> {
  let old_size = old_layout.size();
  let new_size = new_layout.size();

  if old_size == new_size && new_size != 0 && old_layout.align() == new_layout.align() {
    return Result::Ok(pointer);
  }

  match unsafe { allocator.allocate(new_layout) } {
    Result::Ok(new_pointer) => {
      let copied = if old_size < new_size { old_size } else { new_size };
      if copied != 0 {
        unsafe { new_pointer.copy_nonoverlapping(pointer as *raw u8, copied); }
      }
      unsafe { allocator.deallocate(pointer, old_layout); }
      Result::Ok(new_pointer)
    }
    Result::Err(error) => Result::Err(error),
  }
}
