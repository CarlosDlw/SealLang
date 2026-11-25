// `TestAllocator` is a deterministic backend for failure tests. Successful
// allocations use the runtime heap; the configured failure happens before the
// heap is touched. The counters show attempts, successful allocations,
// deallocations, failures, and live blocks.
//
// The documented result is 0.

use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::alloc::TestAllocator;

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
  let mut score = 0;
  let layout = match Layout::from_size_align(16, 8) {
    Result::Ok(layout) => layout,
    Result::Err(_) => {
      return 1;
    }
  };

  // A backend with no injected failure behaves like a normal allocator.
  let mut normal = TestAllocator::new();
  match allocate_with(&mut normal, layout) {
    Result::Ok(pointer) => {
      if !pointer.is_null() {
        score += 1;
      }
      if (pointer as usize) % layout.align() == 0 {
        score += 2;
      }
      unsafe { *pointer = 21; }
      if unsafe { *pointer } == 21 {
        score += 4;
      }
      release_with(&mut normal, pointer, layout);
      score += 8;
    }
    Result::Err(_) => {}
  }
  if normal.attempts() == 1
    && normal.allocations() == 1
    && normal.deallocations() == 1
    && normal.failures() == 0
    && normal.live_blocks() == 0
  {
    score += 16;
  }

  // The failure can be placed on the very first allocation.
  let mut first_failure = TestAllocator::failing_after(0);
  match allocate_with(&mut first_failure, layout) {
    Result::Ok(_) => {}
    Result::Err(_) => {
      score += 32;
    }
  }
  if first_failure.attempts() == 1
    && first_failure.allocations() == 0
    && first_failure.failures() == 1
    && first_failure.live_blocks() == 0
  {
    score += 64;
  }

  // After one successful allocation, the next request fails but the first
  // block remains live and unchanged.
  let mut limited = TestAllocator::failing_after(1);
  let first = match allocate_with(&mut limited, layout) {
    Result::Ok(pointer) => {
      score += 128;
      pointer
    }
    Result::Err(_) => {
      return 2;
    }
  };
  unsafe { *first = 34; }
  match allocate_with(&mut limited, layout) {
    Result::Ok(_) => {}
    Result::Err(_) => {
      score += 256;
    }
  }
  if unsafe { *first } == 34 {
    score += 512;
  }
  release_with(&mut limited, first, layout);
  if limited.attempts() == 2
    && limited.allocations() == 1
    && limited.deallocations() == 1
    && limited.failures() == 1
    && limited.live_blocks() == 0
  {
    score += 1024;
  }

  // Zero-size allocations use the same attempt budget and still return a
  // non-null aligned dangling pointer.
  let empty_layout = match Layout::from_size_align(0, 4096) {
    Result::Ok(layout) => layout,
    Result::Err(_) => {
      return 3;
    }
  };
  let mut zero_size = TestAllocator::failing_after(1);
  match allocate_with(&mut zero_size, empty_layout) {
    Result::Ok(pointer) => {
      if !pointer.is_null() {
        score += 2048;
      }
      if (pointer as usize) % empty_layout.align() == 0 {
        score += 4096;
      }
      release_with(&mut zero_size, pointer, empty_layout);
    }
    Result::Err(_) => {}
  }
  match allocate_with(&mut zero_size, empty_layout) {
    Result::Ok(_) => {}
    Result::Err(_) => {
      score += 8192;
    }
  }
  if zero_size.attempts() == 2
    && zero_size.allocations() == 1
    && zero_size.deallocations() == 1
    && zero_size.failures() == 1
    && zero_size.live_blocks() == 0
  {
    score += 16384;
  }

  if score == 32767 { 0 } else { score }
}
