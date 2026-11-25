// `Global` is the standard zero-sized `Allocator` backend. It forwards the
// generic allocation contract to the runtime system heap, so alignment,
// zero-size behavior, and allocation failure match `std::alloc::alloc` and
// `std::alloc::dealloc`.
//
// The documented result is 0.

use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Global;
use std::alloc::Layout;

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
  let mut global = Global {};
  let mut score = 0;

  // The backend carries no state.
  if size_of::<Global>() == 0 {
    score += 1;
  }

  // A normal block is non-null, aligned, and writable.
  let layout = match Layout::from_size_align(32, 8) {
    Result::Ok(layout) => layout,
    Result::Err(_) => {
      return 1;
    }
  };
  match allocate_with(&mut global, layout) {
    Result::Ok(pointer) => {
      if !pointer.is_null() {
        score += 2;
      }
      if (pointer as usize) % layout.align() == 0 {
        score += 4;
      }

      unsafe {
        *pointer = 7;
        *(pointer.add(31)) = 9;
        if *pointer == 7 && *(pointer.add(31)) == 9 {
          score += 8;
        }
      }

      release_with(&mut global, pointer, layout);
      score += 16;
    }
    Result::Err(_) => {}
  }

  // The zero-size path returns a non-null, aligned dangling pointer.
  let empty_layout = match Layout::from_size_align(0, 4096) {
    Result::Ok(layout) => layout,
    Result::Err(_) => {
      return 2;
    }
  };
  match allocate_with(&mut global, empty_layout) {
    Result::Ok(pointer) => {
      if !pointer.is_null() {
        score += 32;
      }
      if (pointer as usize) % empty_layout.align() == 0 {
        score += 64;
      }
      release_with(&mut global, pointer, empty_layout);
      score += 128;
    }
    Result::Err(_) => {}
  }

  if score == 255 { 0 } else { score }
}
