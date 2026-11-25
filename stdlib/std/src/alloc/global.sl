module alloc;

use core::result::Result;

/// The standard zero-sized allocator backed by the runtime system heap.
///
/// `Global` forwards `Allocator::allocate` and `Allocator::deallocate` to the
/// module's `alloc` and `dealloc` functions. It therefore has the same
/// alignment, allocation-failure, and zero-size behavior as the global
/// functions, while presenting them through the generic backend contract.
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
}
