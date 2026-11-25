// `Allocator` is the backend contract above the global allocation functions.
// A generic caller receives the allocator through a `*mut A` and dispatches to
// its `allocate` and `deallocate` methods. The methods are unsafe because the
// caller owns the raw block and must release it with the exact layout.
//
// The documented result is 0.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;

struct CountingAllocator {
  allocations: usize,
  deallocations: usize,
}

impl Allocator for CountingAllocator {
  unsafe func allocate(
    self: *mut CountingAllocator,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    unsafe {
      match alloc(layout) {
        Result::Ok(pointer) => {
          (*self).allocations += 1;
          Result::Ok(pointer)
        }
        Result::Err(error) => Result::Err(error),
      }
    }
  }

  unsafe func deallocate(
    self: *mut CountingAllocator,
    pointer: *raw mut u8,
    layout: Layout,
  ) {
    unsafe { dealloc(pointer, layout); }
    (*self).deallocations += 1;
  }
}

struct RefusingAllocator {}

impl Allocator for RefusingAllocator {
  unsafe func allocate(
    self: *mut RefusingAllocator,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    let _ = self;
    let _ = layout;
    Result::Err(AllocError {})
  }

  unsafe func deallocate(
    self: *mut RefusingAllocator,
    pointer: *raw mut u8,
    layout: Layout,
  ) {
    let _ = self;
    let _ = pointer;
    let _ = layout;
  }
}

func allocate_with<A: Allocator>(
  allocator: *mut A,
  layout: Layout,
) -> Result<*raw mut u8, AllocError> {
  unsafe { allocator.allocate(layout) }
}

func release_with<A: Allocator>(
  allocator: *mut A,
  pointer: *raw mut u8,
  layout: Layout,
) {
  unsafe { allocator.deallocate(pointer, layout); }
}

func main() -> i32 {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let mut score = 0;

  // A successful allocation is non-null, aligned, and writable through the
  // returned raw pointer.
  let layout = Layout::new::<u64>();
  match allocate_with(&mut allocator, layout) {
    Result::Ok(pointer) => {
      if !pointer.is_null() {
        score += 1;
      }
      if (pointer as usize) % layout.align() == 0 {
        score += 2;
      }

      unsafe { *pointer = 42; }
      if unsafe { *pointer } == 42 {
        score += 4;
      }

      release_with(&mut allocator, pointer, layout);
      score += 8;
    }
    Result::Err(_) => {}
  }
  if allocator.allocations == 1 && allocator.deallocations == 1 {
    score += 16;
  }

  // A zero-size layout still returns a non-null, aligned dangling pointer.
  let empty_layout = match Layout::from_size_align(0, 16) {
    Result::Ok(layout) => layout,
    Result::Err(_) => {
      return 1;
    }
  };
  match allocate_with(&mut allocator, empty_layout) {
    Result::Ok(pointer) => {
      if !pointer.is_null() {
        score += 32;
      }
      if (pointer as usize) % empty_layout.align() == 0 {
        score += 64;
      }
      release_with(&mut allocator, pointer, empty_layout);
      score += 128;
    }
    Result::Err(_) => {}
  }
  if allocator.allocations == 2 && allocator.deallocations == 2 {
    score += 256;
  }

  // Allocation failure is an ordinary value, never a successful null pointer.
  let mut refusing = RefusingAllocator {};
  match allocate_with(&mut refusing, layout) {
    Result::Ok(_) => {}
    Result::Err(_) => {
      score += 512;
    }
  }

  if score == 1023 { 0 } else { score }
}
