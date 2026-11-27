// Coverage for the deterministic `TestAllocator` backend. The tests check the
// configured failure point, live-block accounting, and zero-size behavior.

use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::alloc::LayoutError;
use std::alloc::TestAllocator;

func expect_layout(result: Result<Layout, LayoutError>) -> Layout {
  match result {
    Result::Ok(layout) => layout,
    Result::Err(_) => panic("expected a valid allocation layout"),
  }
}

func expect_pointer(result: Result<*raw mut u8, AllocError>) -> *raw mut u8 {
  match result {
    Result::Ok(pointer) => pointer,
    Result::Err(_) => panic("expected a successful test allocation"),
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

test func test_allocator_tracks_successful_allocations() {
  let mut allocator = TestAllocator::new();
  let layout = expect_layout(Layout::from_size_align(32, 8));
  let pointer = expect_pointer(allocate_with(&mut allocator, layout));

  assert(!pointer.is_null());
  assert((pointer as usize) % layout.align() == 0);
  assert(allocator.attempts() == 1);
  assert(allocator.allocations() == 1);
  assert(allocator.deallocations() == 0);
  assert(allocator.failures() == 0);
  assert(allocator.live_blocks() == 1);

  unsafe {
    *pointer = 12;
    *(pointer.add(31)) = 34;
    assert(*pointer == 12);
    assert(*(pointer.add(31)) == 34);
  }

  release_with(&mut allocator, pointer, layout);
  assert(allocator.deallocations() == 1);
  assert(allocator.live_blocks() == 0);
}

test func test_allocator_fails_on_the_first_allocation() {
  let mut allocator = TestAllocator::failing_after(0);
  let layout = Layout::new::<u64>();

  match allocate_with(&mut allocator, layout) {
    Result::Ok(_) => panic("the first allocation must fail"),
    Result::Err(_) => {}
  }

  assert(allocator.attempts() == 1);
  assert(allocator.allocations() == 0);
  assert(allocator.deallocations() == 0);
  assert(allocator.failures() == 1);
  assert(allocator.live_blocks() == 0);
}

test func test_allocator_allows_exactly_the_configured_successes() {
  let mut allocator = TestAllocator::failing_after(2);
  let layout = expect_layout(Layout::from_size_align(8, 8));
  let first = expect_pointer(allocate_with(&mut allocator, layout));
  let second = expect_pointer(allocate_with(&mut allocator, layout));

  match allocate_with(&mut allocator, layout) {
    Result::Ok(_) => panic("the third allocation must fail"),
    Result::Err(_) => {}
  }

  assert(allocator.attempts() == 3);
  assert(allocator.allocations() == 2);
  assert(allocator.failures() == 1);
  assert(allocator.live_blocks() == 2);

  release_with(&mut allocator, first, layout);
  release_with(&mut allocator, second, layout);
  assert(allocator.deallocations() == 2);
  assert(allocator.live_blocks() == 0);
}

test func test_allocator_preserves_live_blocks_after_failure() {
  let mut allocator = TestAllocator::failing_after(1);
  let layout = expect_layout(Layout::from_size_align(16, 8));
  let first = expect_pointer(allocate_with(&mut allocator, layout));

  unsafe { *first = 21; }

  match allocate_with(&mut allocator, layout) {
    Result::Ok(_) => panic("the second allocation must fail"),
    Result::Err(_) => {}
  }

  unsafe { assert(*first == 21); }
  assert(allocator.attempts() == 2);
  assert(allocator.allocations() == 1);
  assert(allocator.deallocations() == 0);
  assert(allocator.failures() == 1);
  assert(allocator.live_blocks() == 1);

  release_with(&mut allocator, first, layout);
  assert(allocator.deallocations() == 1);
  assert(allocator.live_blocks() == 0);
}

test func test_allocator_counts_zero_size_allocations() {
  let mut allocator = TestAllocator::failing_after(1);
  let layout = expect_layout(Layout::from_size_align(0, 4096));
  let pointer = expect_pointer(allocate_with(&mut allocator, layout));

  assert(!pointer.is_null());
  assert((pointer as usize) % layout.align() == 0);
  assert(allocator.live_blocks() == 1);

  release_with(&mut allocator, pointer, layout);
  assert(allocator.live_blocks() == 0);

  match allocate_with(&mut allocator, layout) {
    Result::Ok(_) => panic("the zero-size attempt budget must be exhausted"),
    Result::Err(_) => {}
  }

  assert(allocator.attempts() == 2);
  assert(allocator.allocations() == 1);
  assert(allocator.deallocations() == 1);
  assert(allocator.failures() == 1);
  assert(allocator.live_blocks() == 0);
}

test func test_allocator_reallocate_accounts_for_the_copy_path() {
  let mut allocator = TestAllocator::new();
  let old_layout = expect_layout(Layout::from_size_align(8, 8));
  let old = expect_pointer(allocate_with(&mut allocator, old_layout));

  unsafe {
    *old = 7;
    *(old.add(7)) = 8;
  }

  let new_layout = expect_layout(Layout::from_size_align(16, 8));
  let resized = expect_pointer(reallocate_with(&mut allocator, old, old_layout, new_layout));

  unsafe {
    assert(*resized == 7);
    assert(*(resized.add(7)) == 8);
  }
  assert(allocator.attempts() == 2);
  assert(allocator.allocations() == 2);
  assert(allocator.deallocations() == 1);
  assert(allocator.failures() == 0);
  assert(allocator.live_blocks() == 1);

  release_with(&mut allocator, resized, new_layout);
  assert(allocator.deallocations() == 2);
  assert(allocator.live_blocks() == 0);
}

test func test_allocator_reallocate_from_zero_size_keeps_the_accounting_balanced() {
  let mut allocator = TestAllocator::new();
  let empty_layout = expect_layout(Layout::from_size_align(0, 8));
  let empty = expect_pointer(allocate_with(&mut allocator, empty_layout));

  assert(allocator.live_blocks() == 1);

  let layout = expect_layout(Layout::from_size_align(8, 8));
  let resized = expect_pointer(reallocate_with(&mut allocator, empty, empty_layout, layout));

  assert(allocator.attempts() == 2);
  assert(allocator.allocations() == 2);
  assert(allocator.deallocations() == 1);
  assert(allocator.live_blocks() == 1);

  release_with(&mut allocator, resized, layout);
  assert(allocator.deallocations() == 2);
  assert(allocator.live_blocks() == 0);
}

test func test_allocator_failed_reallocate_keeps_the_old_block_live() {
  let mut allocator = TestAllocator::failing_after(1);
  let old_layout = expect_layout(Layout::from_size_align(8, 8));
  let old = expect_pointer(allocate_with(&mut allocator, old_layout));

  unsafe {
    *old = 21;
    *(old.add(7)) = 22;
  }

  let new_layout = expect_layout(Layout::from_size_align(16, 8));
  match reallocate_with(&mut allocator, old, old_layout, new_layout) {
    Result::Ok(_) => panic("the reallocation must fail"),
    Result::Err(_) => {}
  }

  unsafe {
    assert(*old == 21);
    assert(*(old.add(7)) == 22);
  }
  assert(allocator.attempts() == 2);
  assert(allocator.allocations() == 1);
  assert(allocator.deallocations() == 0);
  assert(allocator.failures() == 1);
  assert(allocator.live_blocks() == 1);

  release_with(&mut allocator, old, old_layout);
  assert(allocator.deallocations() == 1);
  assert(allocator.live_blocks() == 0);
}
