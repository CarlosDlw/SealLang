// Coverage for the zero-sized `Global` backend. The tests go through the
// `Allocator` contract and check the system heap's alignment and zero-size
// rules.

use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Global;
use std::alloc::Layout;
use std::alloc::LayoutError;

func expect_layout(result: Result<Layout, LayoutError>) -> Layout {
  match result {
    Result::Ok(layout) => layout,
    Result::Err(_) => panic("expected a valid allocation layout"),
  }
}

func expect_pointer(result: Result<*raw mut u8, AllocError>) -> *raw mut u8 {
  match result {
    Result::Ok(pointer) => pointer,
    Result::Err(_) => panic("expected a successful global allocation"),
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

test func global_is_zero_sized_and_allocates_through_a_generic_bound() {
  let mut global = Global {};
  assert(size_of::<Global>() == 0);

  let layout = expect_layout(Layout::from_size_align(32, 8));
  let pointer = expect_pointer(allocate_with(&mut global, layout));

  assert(!pointer.is_null());
  assert((pointer as usize) % layout.align() == 0);

  unsafe {
    *pointer = 3;
    *(pointer.add(31)) = 5;
    assert(*pointer == 3);
    assert(*(pointer.add(31)) == 5);
  }

  release_with(&mut global, pointer, layout);
}

test func global_zero_size_allocation_is_non_null_and_aligned() {
  let mut global = Global {};
  let layout = expect_layout(Layout::from_size_align(0, 4096));
  let pointer = expect_pointer(allocate_with(&mut global, layout));

  assert(!pointer.is_null());
  assert((pointer as usize) % layout.align() == 0);

  release_with(&mut global, pointer, layout);
}

test func global_high_alignment_allocation_is_aligned() {
  let mut global = Global {};
  let layout = expect_layout(Layout::from_size_align(128, 4096));
  let pointer = expect_pointer(allocate_with(&mut global, layout));

  assert((pointer as usize) % 4096 == 0);

  unsafe {
    *pointer = 1;
    *(pointer.add(127)) = 2;
    assert(*pointer == 1);
    assert(*(pointer.add(127)) == 2);
  }

  release_with(&mut global, pointer, layout);
}

test func global_reallocate_preserves_the_prefix_while_growing() {
  let mut global = Global {};
  let old_layout = expect_layout(Layout::from_size_align(8, 4));
  let old = expect_pointer(allocate_with(&mut global, old_layout));
  fill_prefix(old, 8);

  let new_layout = expect_layout(Layout::from_size_align(32, 4));
  let resized = expect_pointer(reallocate_with(&mut global, old, old_layout, new_layout));

  assert(!resized.is_null());
  assert((resized as usize) % new_layout.align() == 0);
  assert_prefix(resized, 8);
  unsafe {
    *(resized.add(31)) = 77;
    assert(*(resized.add(31)) == 77);
  }

  release_with(&mut global, resized, new_layout);
}

test func global_reallocate_shrinks_and_preserves_the_prefix() {
  let mut global = Global {};
  let old_layout = expect_layout(Layout::from_size_align(32, 8));
  let old = expect_pointer(allocate_with(&mut global, old_layout));
  fill_prefix(old, 32);

  let new_layout = expect_layout(Layout::from_size_align(8, 8));
  let resized = expect_pointer(reallocate_with(&mut global, old, old_layout, new_layout));

  assert(!resized.is_null());
  assert((resized as usize) % new_layout.align() == 0);
  assert_prefix(resized, 8);

  release_with(&mut global, resized, new_layout);
}

test func global_reallocate_changes_alignment_through_the_copy_path() {
  let mut global = Global {};
  let old_layout = expect_layout(Layout::from_size_align(8, 4));
  let old = expect_pointer(allocate_with(&mut global, old_layout));
  fill_prefix(old, 8);

  let new_layout = expect_layout(Layout::from_size_align(16, 16));
  let resized = expect_pointer(reallocate_with(&mut global, old, old_layout, new_layout));

  assert(!resized.is_null());
  assert((resized as usize) % 16 == 0);
  assert_prefix(resized, 8);

  release_with(&mut global, resized, new_layout);
}

test func global_reallocate_handles_zero_size_layouts() {
  let mut global = Global {};
  let empty_layout = expect_layout(Layout::from_size_align(0, 4096));
  let empty = expect_pointer(allocate_with(&mut global, empty_layout));

  assert(!empty.is_null());
  assert((empty as usize) % 4096 == 0);

  let layout = expect_layout(Layout::from_size_align(16, 4096));
  let allocated = expect_pointer(reallocate_with(&mut global, empty, empty_layout, layout));

  assert(!allocated.is_null());
  assert((allocated as usize) % 4096 == 0);
  unsafe {
    *allocated = 5;
    assert(*allocated == 5);
  }

  let released = expect_pointer(reallocate_with(&mut global, allocated, layout, empty_layout));

  assert(!released.is_null());
  assert((released as usize) % 4096 == 0);
  release_with(&mut global, released, empty_layout);
}
