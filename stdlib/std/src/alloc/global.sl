module alloc;

use core::clone::Clone;
use core::default::Default;
use core::result::Result;

/// The standard zero-sized allocator backed by the runtime system heap.
///
/// `Global` forwards `Allocator::allocate` and `Allocator::deallocate` to the
/// module's `alloc` and `dealloc` functions, and forwards `reallocate` to the
/// module's `realloc` when the alignment is unchanged and both layouts are
/// non-zero. It therefore has the same alignment, allocation-failure, and
/// zero-size behavior as the global functions, while presenting them through
/// the generic backend contract.
///
/// The type carries no state and is constructed as `Global {}`. A generic
/// caller can receive it through `A: Allocator` without special-casing the
/// global heap:
///
/// ```seal
/// use std::alloc::Allocator;
/// use std::alloc::Global;
/// use std::alloc::Layout;
///
/// func allocate<A: Allocator>(allocator: *mut A, layout: Layout) {
///   unsafe {
///     match allocator.allocate(layout) {
///       Result::Ok(pointer) => allocator.deallocate(pointer, layout),
///       Result::Err(_) => {}
///     }
///   }
/// }
///
/// func main() {
///   let mut global = Global {};
///   allocate(&mut global, Layout::new::<u64>());
/// }
/// ```
public struct Global {}

// The backend carries no state, so copying or cloning it cannot duplicate one.
impl Copy for Global {}

impl Clone for Global {
  func clone(self: *Global) -> Global {
    Global {}
  }
}

impl Default for Global {
  func default() -> Global {
    Global {}
  }
}

impl Allocator for Global {
  /// Allocates through the runtime system heap.
  unsafe func allocate(
    self: *mut Global,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    let _ = self;
    unsafe { alloc(layout) }
  }

  /// Releases a block previously returned by `Global::allocate`.
  unsafe func deallocate(
    self: *mut Global,
    pointer: *raw mut u8,
    layout: Layout,
  ) {
    let _ = self;
    unsafe { dealloc(pointer, layout); }
  }

  /// Resizes through the runtime heap.
  ///
  /// When the alignment is unchanged and both layouts have a non-zero size,
  /// this calls the runtime `realloc`, which may resize in place. A zero-size
  /// layout, or a different alignment, uses the portable allocate-copy-release
  /// path instead. On failure the old block is unchanged and still live.
  unsafe func reallocate(
    self: *mut Global,
    pointer: *raw mut u8,
    old_layout: Layout,
    new_layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    let _ = self;
    let old_size = old_layout.size();
    let new_size = new_layout.size();

    if new_size == 0 || old_size == 0 || new_layout.align() != old_layout.align() {
      return unsafe { reallocate_by_copy(self, pointer, old_layout, new_layout) };
    }

    unsafe { realloc(pointer, old_layout, new_size) }
  }
}
