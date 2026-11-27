// Coverage for the `Allocator` backend contract. The test allocators wrap the
// global heap so the checks exercise the trait rather than the runtime ABI.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::alloc::LayoutError;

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

func expect_layout(result: Result<Layout, LayoutError>) -> Layout {
  match result {
    Result::Ok(layout) => layout,
    Result::Err(_) => panic("expected a valid allocation layout"),
  }
}

func expect_pointer(result: Result<*raw mut u8, AllocError>) -> *raw mut u8 {
  match result {
    Result::Ok(pointer) => pointer,
    Result::Err(_) => panic("expected a successful allocation"),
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

func reallocate_with<A: Allocator>(
  allocator: *mut A,
  pointer: *raw mut u8,
  old_layout: Layout,
  new_layout: Layout,
) -> Result<*raw mut u8, AllocError> {
  unsafe { allocator.reallocate(pointer, old_layout, new_layout) }
}

func fill_prefix(pointer: *raw mut u8, length: usize) {
  let mut index = 0usize;
  unsafe {
    while index < length {
      *(pointer.add(index)) = (index as u8) + 1;
      index += 1;
    }
  }
}

func assert_prefix(pointer: *raw mut u8, length: usize) {
  let mut index = 0usize;
  unsafe {
    while index < length {
      assert(*(pointer.add(index)) == (index as u8) + 1);
      index += 1;
    }
  }
}

test func allocator_allocates_through_a_generic_bound() {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let layout = expect_layout(Layout::from_size_align(32, 8));
  let pointer = expect_pointer(allocate_with(&mut allocator, layout));

  assert(!pointer.is_null());
  assert((pointer as usize) % layout.align() == 0);

  unsafe {
    *pointer = 10;
    *(pointer.add(31)) = 20;
    assert(*pointer == 10);
    assert(*(pointer.add(31)) == 20);
  }

  release_with(&mut allocator, pointer, layout);
  assert(allocator.allocations == 1);
  assert(allocator.deallocations == 1);
}

test func allocator_zero_size_allocation_is_non_null_and_releases() {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let layout = expect_layout(Layout::from_size_align(0, 4096));
  let pointer = expect_pointer(allocate_with(&mut allocator, layout));

  assert(!pointer.is_null());
  assert((pointer as usize) % layout.align() == 0);

  release_with(&mut allocator, pointer, layout);
  assert(allocator.allocations == 1);
  assert(allocator.deallocations == 1);
}

test func allocator_failure_is_returned_as_a_value() {
  let mut allocator = RefusingAllocator {};
  let layout = Layout::new::<u64>();

  match allocate_with(&mut allocator, layout) {
    Result::Ok(_) => panic("a refusing allocator must not return a pointer"),
    Result::Err(_) => {}
  }
}

test func allocator_reallocate_preserves_the_prefix_while_growing() {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let old_layout = expect_layout(Layout::from_size_align(8, 4));
  let old = expect_pointer(allocate_with(&mut allocator, old_layout));
  fill_prefix(old, 8);

  let new_layout = expect_layout(Layout::from_size_align(24, 4));
  let resized = expect_pointer(reallocate_with(&mut allocator, old, old_layout, new_layout));

  assert(!resized.is_null());
  assert((resized as usize) % new_layout.align() == 0);
  assert_prefix(resized, 8);
  unsafe {
    *(resized.add(23)) = 99;
    assert(*(resized.add(23)) == 99);
  }
  assert(allocator.allocations == 2);
  assert(allocator.deallocations == 1);

  release_with(&mut allocator, resized, new_layout);
  assert(allocator.deallocations == 2);
}

test func allocator_reallocate_shrinks_and_preserves_the_prefix() {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let old_layout = expect_layout(Layout::from_size_align(24, 8));
  let old = expect_pointer(allocate_with(&mut allocator, old_layout));
  fill_prefix(old, 24);

  let new_layout = expect_layout(Layout::from_size_align(8, 8));
  let resized = expect_pointer(reallocate_with(&mut allocator, old, old_layout, new_layout));

  assert(!resized.is_null());
  assert((resized as usize) % new_layout.align() == 0);
  assert_prefix(resized, 8);
  assert(allocator.allocations == 2);
  assert(allocator.deallocations == 1);

  release_with(&mut allocator, resized, new_layout);
  assert(allocator.deallocations == 2);
}

test func allocator_reallocate_changes_alignment_through_the_copy_path() {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let old_layout = expect_layout(Layout::from_size_align(8, 4));
  let old = expect_pointer(allocate_with(&mut allocator, old_layout));
  fill_prefix(old, 8);

  let new_layout = expect_layout(Layout::from_size_align(16, 16));
  let resized = expect_pointer(reallocate_with(&mut allocator, old, old_layout, new_layout));

  assert(!resized.is_null());
  assert((resized as usize) % 16 == 0);
  assert_prefix(resized, 8);
  assert(allocator.allocations == 2);
  assert(allocator.deallocations == 1);

  release_with(&mut allocator, resized, new_layout);
  assert(allocator.deallocations == 2);
}

test func allocator_reallocate_to_zero_releases_the_old_block() {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let old_layout = expect_layout(Layout::from_size_align(8, 4));
  let old = expect_pointer(allocate_with(&mut allocator, old_layout));
  fill_prefix(old, 8);

  let empty_layout = expect_layout(Layout::from_size_align(0, 4));
  let empty = expect_pointer(reallocate_with(&mut allocator, old, old_layout, empty_layout));

  assert(!empty.is_null());
  assert((empty as usize) % empty_layout.align() == 0);
  assert(allocator.allocations == 2);
  assert(allocator.deallocations == 1);

  release_with(&mut allocator, empty, empty_layout);
  assert(allocator.deallocations == 2);
}

test func allocator_reallocate_from_an_empty_layout_allocates() {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let empty_layout = expect_layout(Layout::from_size_align(0, 4));
  let empty = expect_pointer(allocate_with(&mut allocator, empty_layout));

  let layout = expect_layout(Layout::from_size_align(8, 4));
  let resized = expect_pointer(reallocate_with(&mut allocator, empty, empty_layout, layout));

  assert(!resized.is_null());
  assert((resized as usize) % layout.align() == 0);
  assert(allocator.allocations == 2);
  assert(allocator.deallocations == 1);
  unsafe {
    *resized = 11;
    assert(*resized == 11);
  }

  release_with(&mut allocator, resized, layout);
  assert(allocator.deallocations == 2);
}

test func allocator_reallocate_with_the_same_layout_keeps_the_block() {
  let mut allocator = CountingAllocator { allocations: 0, deallocations: 0 };
  let layout = expect_layout(Layout::from_size_align(8, 4));
  let old = expect_pointer(allocate_with(&mut allocator, layout));
  fill_prefix(old, 8);

  let resized = expect_pointer(reallocate_with(&mut allocator, old, layout, layout));

  assert(resized as usize == old as usize);
  assert_prefix(resized, 8);
  assert(allocator.allocations == 1);
  assert(allocator.deallocations == 0);

  release_with(&mut allocator, resized, layout);
  assert(allocator.deallocations == 1);
}
