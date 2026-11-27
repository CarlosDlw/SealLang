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

trait Describe {
  func value(self: *Self) -> i32;
}

impl Describe for Payload {
  func value(self: *Payload) -> i32 {
    (*self).value
  }
}

test func box_array_coerces_to_slice_and_drops_every_element() {
  reset_counters();
  {
    let array = match Box::new_in(
      [new_payload(1), new_payload(2), new_payload(3)],
      CountingAllocator { tag: 6 },
    ) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected a slice allocation"),
    };
    let slice: Box<[Payload], CountingAllocator> = array;
    assert(slice.len() == 3);
    let view = slice.as_ref();
    assert(view[1].value == 2);
  };
  assert(unsafe { PAYLOAD_DROPS } == 3);
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);
}

test func box_slice_copy_is_independent_and_releases_through_its_allocator() {
  reset_counters();
  let mut values: [i32; 3] = [4, 5, 6];
  {
    let boxed = match Box::<[i32], CountingAllocator>::copy_from_slice_in(
      &values[..],
      CountingAllocator { tag: 7 },
    ) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected a copied slice allocation"),
    };
    values[0] = 40;
    assert(boxed.len() == 3);
    let view = boxed.as_ref();
    assert(view[0] == 4);
    assert(view[2] == 6);
  };
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);
}

test func box_empty_and_zero_sized_slices_release_their_blocks() {
  reset_counters();
  {
    let empty: [i32; 0] = [];
    let boxed = match Box::<[i32], CountingAllocator>::copy_from_slice_in(
      &empty[..],
      CountingAllocator { tag: 8 },
    ) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected an empty slice allocation"),
    };
    assert(boxed.len() == 0);
  };
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);

  reset_counters();
  {
    let units: [(); 2] = [(), ()];
    let boxed = match Box::<[()], CountingAllocator>::copy_from_slice_in(
      &units[..],
      CountingAllocator { tag: 9 },
    ) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected a zero-sized slice allocation"),
    };
    assert(boxed.len() == 2);
  };
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);
}

test func box_str_copies_text_and_releases_through_its_allocator() {
  reset_counters();
  {
    let text = match Box::<str, CountingAllocator>::from_str_in(
      "seal",
      CountingAllocator { tag: 10 },
    ) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected a string allocation"),
    };
    assert(text.len() == 4);
    let bytes = text.as_bytes();
    assert(bytes[0] == 115);
    assert(bytes[3] == 108);
  };
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);
}

test func box_empty_str_allocates_and_releases_a_zero_sized_block() {
  reset_counters();
  {
    let text = match Box::<str, CountingAllocator>::from_str_in(
      "",
      CountingAllocator { tag: 11 },
    ) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected an empty string allocation"),
    };
    assert(text.len() == 0);
  };
  assert(unsafe { ALLOCATIONS } == 1);
  assert(unsafe { DEALLOCATIONS } == 1);
}

test func box_trait_object_dispatches_and_drops_its_concrete_value() {
  reset_counters();
  {
    let object: Box<dyn Describe> = match Box::new(new_payload(21)) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => panic("expected a trait-object allocation"),
    };
    assert(object.value() == 21);
  };
  assert(unsafe { PAYLOAD_DROPS } == 1);
}

test func box_copy_constructors_return_alloc_error_without_copying() {
  let values: [i32; 3] = [1, 2, 3];
  match Box::<[i32], TestAllocator>::copy_from_slice_in(
    &values[..],
    TestAllocator::failing_after(0),
  ) {
    Result::Ok(_) => panic("a refusing allocator must not return a copied slice"),
    Result::Err(_) => {}
  }
  assert(values[0] == 1 && values[2] == 3);

  match Box::<str, TestAllocator>::from_str_in("failure", TestAllocator::failing_after(0)) {
    Result::Ok(_) => panic("a refusing allocator must not return a copied string"),
    Result::Err(_) => {}
  }
}

test func box_leak_preserves_unsized_metadata() {
  let leaked_text = match Box::<str>::from_str("leak") {
    Result::Ok(boxed) => boxed.leak(),
    Result::Err(_) => panic("expected a string allocation"),
  };
  let text: *raw str = leaked_text as *raw str;
  assert(text.len() == 4);

  let values: [i32; 2] = [41, 42];
  let leaked_slice = match Box::<[i32]>::copy_from_slice(&values[..]) {
    Result::Ok(boxed) => boxed.leak(),
    Result::Err(_) => panic("expected a slice allocation"),
  };
  let slice: *raw [i32] = leaked_slice as *raw [i32];
  assert(slice.len() == 2);
}

test func box_raw_round_trips_preserve_slice_str_and_trait_metadata() {
  let values: [i32; 2] = [31, 32];
  let copied = match Box::<[i32]>::copy_from_slice(&values[..]) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a copied slice allocation"),
  };
  let raw_slice = copied.into_raw();
  assert(raw_slice.len() == 2);
  let rebuilt_slice = unsafe { Box::from_raw(raw_slice) };
  assert(rebuilt_slice.len() == 2);
  let slice_view = rebuilt_slice.as_ref();
  assert(slice_view[1] == 32);

  let text = match Box::<str>::from_str("raw") {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a string allocation"),
  };
  let raw_text = text.into_raw();
  let rebuilt_text = unsafe { Box::from_raw(raw_text) };
  assert(rebuilt_text.len() == 3);

  let object: Box<dyn Describe> = match Box::new(Payload { value: 33 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => panic("expected a trait-object allocation"),
  };
  let raw_object = object.into_raw();
  let rebuilt_object = unsafe { Box::from_raw(raw_object) };
  assert(rebuilt_object.value() == 33);
}
