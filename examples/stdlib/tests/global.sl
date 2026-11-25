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
