// `Box<T>` also owns unsized values. `Box<[T]>`, `Box<str>`, and
// `Box<dyn Trait>` keep the pointer metadata, use it to drop and release the
// allocation, and expose the same safe views as a sized box. The documented
// result is 42.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::boxed::Box;

static mut ALLOCATIONS: usize = 0;
static mut DEALLOCATIONS: usize = 0;
static mut PAYLOAD_DROPS: usize = 0;

struct CountingAllocator {}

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

struct Payload {
  value: i32,
}

impl Drop for Payload {
  func drop(self: *mut Payload) {
    let _ = self;
    unsafe { PAYLOAD_DROPS += 1; }
  }
}

trait Describe {
  func value(self: *Self) -> i32;
}

impl Describe for Payload {
  func value(self: *Payload) -> i32 {
    (*self).value
  }
}

func main() -> i32 {
  // A sized array moves into an owning slice. The allocation is unchanged; only
  // the pointer's metadata word is added by the coercion.
  let array = match Box::new([10, 20, 30]) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 1;
    }
  };
  let slice: Box<[i32]> = array;
  if slice.len() != 3 {
    return 2;
  }
  let slice_view = slice.as_ref();
  if slice_view[1] != 20 {
    return 3;
  }

  // A custom allocator travels with an unsized box. Every element is dropped,
  // then the block is released once with the metadata-derived layout.
  unsafe {
    ALLOCATIONS = 0;
    DEALLOCATIONS = 0;
    PAYLOAD_DROPS = 0;
  }
  {
    let payloads = match Box::new_in(
      [Payload { value: 4 }, Payload { value: 5 }],
      CountingAllocator {},
    ) {
      Result::Ok(boxed) => boxed,
      Result::Err(_) => {
        return 4;
      }
    };
    let payloads: Box<[Payload], CountingAllocator> = payloads;
    if payloads.len() != 2 {
      return 5;
    }
  };
  if unsafe { PAYLOAD_DROPS } != 2
    || unsafe { ALLOCATIONS } != 1
    || unsafe { DEALLOCATIONS } != 1
  {
    return 6;
  }

  // Copying a slice creates an independent allocation. The source stays usable
  // and later mutations do not reach the box.
  let mut source: [i32; 2] = [7, 8];
  let copied = match Box::<[i32]>::copy_from_slice(&source[..]) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 7;
    }
  };
  source[0] = 70;
  if copied.len() != 2 {
    return 8;
  }
  let copied_view = copied.as_ref();
  if copied_view[0] != 7 || copied_view[1] != 8 {
    return 9;
  }

  // `Box<str>` owns UTF-8 bytes and exposes string methods through `Deref`.
  let text = match Box::<str>::from_str("box") {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 10;
    }
  };
  if text.len() != 3 {
    return 11;
  }
  let bytes = text.as_bytes();
  if bytes[0] != 98 || bytes[2] != 120 {
    return 12;
  }

  // A concrete value coerces to an owning trait object; the vtable dispatches
  // the method and later runs the concrete destructor.
  let object: Box<dyn Describe> = match Box::new(Payload { value: 21 }) {
    Result::Ok(boxed) => boxed,
    Result::Err(_) => {
      return 13;
    }
  };
  if object.value() != 21 {
    return 14;
  }

  // Raw ownership preserves the slice metadata word across the round trip.
  let raw_slice = copied.into_raw();
  if raw_slice.len() != 2 {
    return 15;
  }
  let rebuilt_slice = unsafe { Box::from_raw(raw_slice) };
  if rebuilt_slice.len() != 2 {
    return 16;
  }
  let rebuilt_view = rebuilt_slice.as_ref();
  if rebuilt_view[1] != 8 {
    return 17;
  }

  // The same round trip works for a string box.
  let raw_text = text.into_raw();
  let rebuilt_text = unsafe { Box::from_raw(raw_text) };
  if rebuilt_text.len() != 3 {
    return 18;
  }

  42
}
