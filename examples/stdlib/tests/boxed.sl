// Coverage for `std::boxed::Box`: the default and custom allocators, safe
// views, extraction, destructor order, allocation failure, raw ownership,
// leak, zero-sized payloads, raw pointers, and nesting.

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

func reset_counters() {
  unsafe {
    ALLOCATIONS = 0;
    DEALLOCATIONS = 0;
    ALLOCATOR_DROPS = 0;
    PAYLOAD_DROPS = 0;
  }
}

func new_payload(value: i32) -> Payload {
  Payload { value: value }
}

test func box_default_new_uses_global_and_views_work() {
  let mut boxed = match Box::new(41) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a global box allocation"),
  };

  assert(*boxed.as_ref() == 41);
  unsafe { *boxed.as_mut() = 42; }
  assert(*boxed.as_ref() == 42);
  assert(boxed.into_inner() == 42);
}

test func box_drop_runs_payload_destructor_once() {
  reset_counters();
  let boxed = match Box::new(new_payload(1)) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a global box allocation"),
  };
  drop(boxed);
  assert(unsafe { PAYLOAD_DROPS } == 1);
}

test func box_custom_allocator_tracks_allocation_and_deallocation() {
  reset_counters();
  let boxed = match Box::new_in(new_payload(2), CountingAllocator { tag: 1 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a custom box allocation"),
  };
  drop(boxed);
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);
  assert(unsafe { PAYLOAD_DROPS } == 1);
}

test func box_into_inner_moves_before_drop_and_releases_the_allocator() {
  reset_counters();
  let boxed = match Box::new_in(new_payload(3), DroppingAllocator { tag: 2 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a dropping allocator allocation"),
  };
  let payload = boxed.into_inner();
  assert(unsafe { ALLOCATOR_DROPS } == 1);
  assert(unsafe { PAYLOAD_DROPS } == 0);
  drop(payload);
  assert(unsafe { PAYLOAD_DROPS } == 1);
}

test func box_allocation_failure_returns_error_and_drops_the_value() {
  reset_counters();
  match Box::new_in(new_payload(4), TestAllocator::failing_after(0)) {
    Result::Ok(_) => panic("a refusing allocator must not return a box"),
    Result::Err(_) => {}
  }
  assert(unsafe { PAYLOAD_DROPS } == 1);
}

test func box_zero_sized_payload_allocates_and_releases() {
  reset_counters();
  {
    let _zst = match Box::new_in((), CountingAllocator { tag: 3 }) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected a zero-sized allocation"),
    };
  };
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);
}

test func box_zero_sized_into_inner_releases_the_block() {
  reset_counters();
  let zst = match Box::new_in((), CountingAllocator { tag: 5 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a zero-sized allocation"),
  };
  let _ = zst.into_inner();
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);
}

test func box_into_raw_and_from_raw_round_trip() {
  let raw = match Box::new(7) {
    Result::Ok(boxed) => boxed.into_raw(),
    Result::Err(_) => panic("expected a global box allocation"),
  };
  assert(unsafe { *raw } == 7);
  let rebuilt = unsafe { Box::from_raw(raw) };
  assert(rebuilt.into_inner() == 7);
}

test func box_leak_returns_a_checked_mutable_view_without_dropping() {
  reset_counters();
  let leaked = match Box::new(new_payload(9)) {
    Result::Ok(boxed) => boxed.leak(),
    Result::Err(_) => panic("expected a global box allocation"),
  };
  assert(unsafe { (*leaked).value } == 9);
  assert(unsafe { PAYLOAD_DROPS } == 0);
}

test func box_raw_pointer_access_does_not_create_a_loan() {
  let mut boxed = match Box::new(11) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a global box allocation"),
  };
  assert(unsafe { *boxed.as_ptr() } == 11);
  unsafe { *boxed.as_mut_ptr() = 12; }
  assert(*boxed.as_ref() == 12);
}

test func box_nested_owners_extract_in_order() {
  let inner = match Box::new(13) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a global inner allocation"),
  };
  let nested = match Box::new(inner) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a global outer allocation"),
  };

  let inner_view = nested.as_ref();
  assert(*(*inner_view).as_ref() == 13);
  assert(nested.into_inner().into_inner() == 13);
}

test func box_default_type_argument_is_global() {
  let boxed: Box<i32> = match Box::new(15) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a global box allocation"),
  };
  assert(*boxed.as_ref() == 15);
}

test func box_dropping_allocator_runs_on_the_drop_path() {
  reset_counters();
  {
    let _boxed = match Box::new_in(new_payload(5), DroppingAllocator { tag: 4 }) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected a dropping allocator allocation"),
    };
  };
  assert(unsafe { PAYLOAD_DROPS } == 1);
  assert(unsafe { ALLOCATOR_DROPS } == 1);
}
