// The sized tour of `std::boxed::Box`. Its default allocator is `Global`, and
// every ownership path releases the block exactly once. Example 076 covers
// unsized pointees. The documented result is 0.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::alloc::TestAllocator;
use std::boxed::Box;

static mut ALLOCATIONS: usize = 0;
static mut DEALLOCATIONS: usize = 0;
static mut ALLOCATOR_DROPS: usize = 0;
static mut PAYLOAD_DROPS: usize = 0;

struct CountingAllocator {
  tag: usize,
}

impl Allocator for CountingAllocator {
  unsafe func allocate(
    self: *mut CountingAllocator,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    let _ = self;
    match unsafe { alloc(layout) } {
      Result::Ok(pointer) => {
        unsafe { ALLOCATIONS += 1; }
        Result::Ok(pointer)
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  unsafe func deallocate(
    self: *mut CountingAllocator,
    pointer: *raw mut u8,
    layout: Layout,
  ) {
    let _ = self;
    unsafe {
      dealloc(pointer, layout);
      DEALLOCATIONS += 1;
    }
  }
}

struct DroppingAllocator {
  tag: usize,
}

impl Drop for DroppingAllocator {
  func drop(self: *mut DroppingAllocator) {
    let _ = self;
    unsafe { ALLOCATOR_DROPS += 1; }
  }
}

impl Allocator for DroppingAllocator {
  unsafe func allocate(
    self: *mut DroppingAllocator,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    let _ = self;
    unsafe { alloc(layout) }
  }

  unsafe func deallocate(
    self: *mut DroppingAllocator,
    pointer: *raw mut u8,
    layout: Layout,
  ) {
    let _ = self;
    unsafe { dealloc(pointer, layout); }
  }
}

struct Payload {
  value: i32,
}

impl Drop for Payload {
  func drop(self: *mut Payload) {
    let _ = self;
    unsafe { PAYLOAD_DROPS += 1; }
  }
}

func main() -> i32 {
  // Default `Global` allocation, shared and exclusive views, and extraction.
  let mut boxed = match Box::new(41) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 1;
    }
  };
  if *boxed.as_ref() != 41 {
    return 2;
  }
  unsafe { *boxed.as_mut() = 42; }
  if *boxed.as_ref() != 42 {
    return 3;
  }
  if boxed.into_inner() != 42 {
    return 4;
  }

  // Dropping a box runs the payload destructor exactly once.
  let payload_box = match Box::new(Payload { value: 1 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 5;
    }
  };
  drop(payload_box);
  if unsafe { PAYLOAD_DROPS } != 1 {
    return 6;
  }

  // A custom allocator stays with the box and releases exactly one block.
  let custom = match Box::new_in(Payload { value: 2 }, CountingAllocator { tag: 1 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 7;
    }
  };
  drop(custom);
  if unsafe { PAYLOAD_DROPS } != 2
    || unsafe { ALLOCATIONS } != 1
    || unsafe { DEALLOCATIONS } != 1
  {
    return 8;
  }

  // The allocator itself is dropped on both the normal and extraction paths.
  let dropped = match Box::new_in(Payload { value: 3 }, DroppingAllocator { tag: 2 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 9;
    }
  };
  drop(dropped);
  if unsafe { ALLOCATOR_DROPS } != 1 || unsafe { PAYLOAD_DROPS } != 3 {
    return 10;
  }

  let moved = match Box::new_in(Payload { value: 4 }, DroppingAllocator { tag: 3 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 11;
    }
  };
  let payload = moved.into_inner();
  if unsafe { ALLOCATOR_DROPS } != 2 || unsafe { PAYLOAD_DROPS } != 3 {
    return 12;
  }
  drop(payload);
  if unsafe { PAYLOAD_DROPS } != 4 {
    return 13;
  }

  // Allocation failure returns `Err` and drops the value it received.
  match Box::new_in(Payload { value: 5 }, TestAllocator::failing_after(0)) {
    Result::Ok(_) => {
      return 14;
    }
    Result::Err(_) => {}
  }
  if unsafe { PAYLOAD_DROPS } != 5 {
    return 15;
  }

  // A zero-sized payload still allocates and releases with its layout.
  {
    let _zst = match Box::new_in((), CountingAllocator { tag: 4 }) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => {
        return 16;
      }
    };
  };
  if unsafe { ALLOCATIONS } != 2 || unsafe { DEALLOCATIONS } != 2 {
    return 17;
  }

  // Raw ownership round-trips through `into_raw` and `from_raw`.
  let raw = match Box::new(7) {
    Result::Ok(boxed) => boxed.into_raw(),
    Result::Err(_) => {
      return 18;
    }
  };
  if unsafe { *raw } != 7 {
    return 19;
  }
  let rebuilt = unsafe { Box::from_raw(raw) };
  if rebuilt.into_inner() != 7 {
    return 20;
  }

  // `leak` keeps the allocation alive and returns a checked mutable view.
  let leaked = match Box::new(9) {
    Result::Ok(boxed) => boxed.leak(),
    Result::Err(_) => {
      return 21;
    }
  };
  if unsafe { *leaked } != 9 {
    return 22;
  }
  unsafe { *leaked = 10; }
  if unsafe { *leaked } != 10 {
    return 23;
  }

  // Raw address access does not create a loan.
  let mut boxed = match Box::new(11) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 24;
    }
  };
  if unsafe { *boxed.as_ptr() } != 11 {
    return 25;
  }
  unsafe { *boxed.as_mut_ptr() = 12; }
  if *boxed.as_ref() != 12 {
    return 26;
  }

  // Nested boxes own one allocation per level and extract in order.
  let inner_value = match Box::new(13) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 27;
    }
  };
  let nested = match Box::new(inner_value) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 28;
    }
  };
  let inner_box = nested.as_ref();
  if *(*inner_box).as_ref() != 13 {
    return 29;
  }
  let inner = nested.into_inner();
  if inner.into_inner() != 13 {
    return 30;
  }

  // The default type argument makes `Box<i32>` mean `Box<i32, Global>`.
  let annotated: Box<i32> = match Box::new(15) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 31;
    }
  };
  if *annotated.as_ref() != 15 {
    return 32;
  }

  0
}
