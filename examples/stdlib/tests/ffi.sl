// Coverage for `std::ffi`: CStr construction, scans, views, UTF-8, lossy
// conversion, and the error vocabulary.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::alloc::TestAllocator;
use std::ffi::CStr;
use std::ffi::CString;
use std::ffi::CStringError;
use std::ffi::FromBytesWithNulError;
use std::ffi::FromVecWithNulError;
use std::string::String;
use std::vec::Vec;

extern "c" {
  func strlen(text: *raw u8) -> usize;
  func strcmp(left: *raw u8, right: *raw u8) -> c_int;
  func malloc(size: usize) -> *raw mut u8;
  func free(pointer: *raw mut u8);
}

static mut ALLOCATIONS: usize = 0;
static mut DEALLOCATIONS: usize = 0;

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
    unsafe { DEALLOCATIONS += 1; }
    unsafe { dealloc(pointer, layout); }
  }
}

func reset_counts() {
  unsafe {
    ALLOCATIONS = 0;
    DEALLOCATIONS = 0;
  }
}

func allocation_count() -> usize {
  unsafe { ALLOCATIONS }
}

func deallocation_count() -> usize {
  unsafe { DEALLOCATIONS }
}

@test func from_ptr_scans_the_terminated_buffer() {
  let mut buffer: [u8; 6] = [104u8, 101u8, 108u8, 108u8, 111u8, 0u8];
  let view = unsafe { CStr::from_ptr(&buffer[0] as *raw u8) };

  assert(view.len() == 5);
  assert(!view.is_empty());
  assert(view.to_bytes_with_nul().len() == 6);
  let content = view.to_bytes();
  assert(content[0] == 104);
  assert(content[4] == 111);
  assert(!view.as_ptr().is_null());
  assert(!view.as_c_char_ptr().is_null());
}

@test func from_ptr_accepts_an_empty_content() {
  let mut buffer: [u8; 1] = [0u8];
  let view = unsafe { CStr::from_ptr(&buffer[0] as *raw u8) };

  assert(view.len() == 0);
  assert(view.is_empty());
  assert(view.to_bytes().len() == 0);
  assert(view.to_bytes_with_nul().len() == 1);
}

@test func from_ptr_accepts_multibyte_content() {
  // "h" + U+00E9 (C3 A9) + "!" + NUL.
  let mut buffer: [u8; 5] = [104u8, 195u8, 169u8, 33u8, 0u8];
  let view = unsafe { CStr::from_ptr(&buffer[0] as *raw u8) };

  assert(view.len() == 4);
  match view.to_str() {
    Result::Ok(text) => {
      assert(text.len() == 4);
    }
    Result::Err(_) => {
      panic("expected valid UTF-8");
    }
  }
}

@test func from_ptr_with_limit_finds_the_terminator_at_every_in_range_offset() {
  let mut buffer: [u8; 3] = [65u8, 0u8, 66u8];

  match unsafe { CStr::from_ptr_with_limit(&buffer[0] as *raw u8, 3usize) } {
    Option::Some(view) => {
      assert(view.len() == 1);
    }
    Option::None => {
      panic("expected a terminator");
    }
  }

  match unsafe { CStr::from_ptr_with_limit(&buffer[0] as *raw u8, 2usize) } {
    Option::Some(view) => {
      assert(view.len() == 1);
    }
    Option::None => {
      panic("expected a terminator at limit - 1");
    }
  }

  match unsafe { CStr::from_ptr_with_limit(&buffer[0] as *raw u8, 1usize) } {
    Option::Some(_) => {
      panic("the terminator is at the limit, not before it");
    }
    Option::None => {}
  }
}

@test func from_ptr_with_limit_handles_zero_limit_and_null() {
  let mut buffer: [u8; 1] = [0u8];

  match unsafe { CStr::from_ptr_with_limit(&buffer[0] as *raw u8, 0usize) } {
    Option::Some(_) => {
      panic("a zero limit cannot contain a terminator");
    }
    Option::None => {}
  }

  match unsafe { CStr::from_ptr_with_limit(0usize as *raw u8, 8usize) } {
    Option::Some(_) => {
      panic("a null pointer has no readable terminator");
    }
    Option::None => {}
  }
}

@test func from_bytes_with_nul_accepts_a_terminated_slice() {
  let mut buffer: [u8; 2] = [65u8, 0u8];
  match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(view) => {
      assert(view.len() == 1);
      let content = view.to_bytes();
      assert(content[0] == 65);
    }
    Result::Err(_) => {
      panic("expected a valid representation");
    }
  }
}

@test func from_bytes_with_nul_reports_a_missing_terminator() {
  let mut buffer: [u8; 2] = [65u8, 66u8];
  match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(_) => {
      panic("an unterminated slice is not a C string");
    }
    Result::Err(error) => {
      match error {
        FromBytesWithNulError::NotNulTerminated => {}
        FromBytesWithNulError::InteriorNul(_) => {
          panic("expected NotNulTerminated");
        }
      }
    }
  }

  let mut empty: [u8; 1] = [0u8];
  match CStr::from_bytes_with_nul(&empty[0..0]) {
    Result::Ok(_) => {
      panic("an empty slice is not a C string");
    }
    Result::Err(error) => {
      match error {
        FromBytesWithNulError::NotNulTerminated => {}
        FromBytesWithNulError::InteriorNul(_) => {
          panic("expected NotNulTerminated");
        }
      }
    }
  }
}

@test func from_bytes_with_nul_reports_the_first_interior_zero() {
  let mut leading: [u8; 2] = [0u8, 0u8];
  match CStr::from_bytes_with_nul(&leading[..]) {
    Result::Ok(_) => {
      panic("an interior zero is not allowed");
    }
    Result::Err(error) => {
      match error {
        FromBytesWithNulError::InteriorNul(position) => {
          assert(position == 0);
        }
        FromBytesWithNulError::NotNulTerminated => {
          panic("expected InteriorNul");
        }
      }
    }
  }

  // Three bytes: content "A", interior zero at index 1, terminator at index 2.
  let mut inner: [u8; 3] = [65u8, 0u8, 0u8];
  match CStr::from_bytes_with_nul(&inner[..]) {
    Result::Ok(_) => {
      panic("an interior zero is not allowed");
    }
    Result::Err(error) => {
      match error {
        FromBytesWithNulError::InteriorNul(position) => {
          assert(position == 1);
        }
        FromBytesWithNulError::NotNulTerminated => {
          panic("expected InteriorNul");
        }
      }
    }
  }
}

@test func from_bytes_until_nul_stops_at_the_first_zero() {
  let mut buffer: [u8; 4] = [65u8, 0u8, 66u8, 67u8];
  match CStr::from_bytes_until_nul(&buffer[..]) {
    Option::Some(view) => {
      assert(view.len() == 1);
      assert(view.to_bytes_with_nul().len() == 2);
    }
    Option::None => {
      panic("expected a terminator");
    }
  }

  let mut empty: [u8; 1] = [0u8];
  match CStr::from_bytes_until_nul(&empty[0..1]) {
    Option::Some(view) => {
      assert(view.is_empty());
    }
    Option::None => {
      panic("a single zero is an empty C string");
    }
  }

  match CStr::from_bytes_until_nul(&empty[0..0]) {
    Option::Some(_) => {
      panic("an empty slice has no terminator");
    }
    Option::None => {}
  }

  let mut unterminated: [u8; 2] = [65u8, 66u8];
  match CStr::from_bytes_until_nul(&unterminated[..]) {
    Option::Some(_) => {
      panic("an unterminated slice has no terminator");
    }
    Option::None => {}
  }
}

@test func to_str_rejects_invalid_utf8() {
  let mut buffer: [u8; 2] = [255u8, 0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };

  match view.to_str() {
    Result::Ok(_) => {
      panic("0xFF is not valid UTF-8");
    }
    Result::Err(error) => {
      assert(error.valid_up_to() == 0);
    }
  }
}

@test func to_string_lossy_preserves_valid_text() {
  // "h" + U+00E9 (C3 A9) + "!" + NUL.
  let mut buffer: [u8; 5] = [104u8, 195u8, 169u8, 33u8, 0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };

  let text = match view.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  let bytes = text.as_bytes();
  assert(bytes.len() == 4);
  assert(bytes[0] == 104);
  assert(bytes[1] == 195);
  assert(bytes[2] == 169);
  assert(bytes[3] == 33);
}

@test func to_string_lossy_replaces_one_invalid_lead_byte() {
  // 0xFF, then "A", then NUL.
  let mut buffer: [u8; 3] = [255u8, 65u8, 0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };

  let text = match view.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  let bytes = text.as_bytes();
  assert(bytes.len() == 4);
  assert(bytes[0] == 239);
  assert(bytes[1] == 191);
  assert(bytes[2] == 189);
  assert(bytes[3] == 65);
}

@test func to_string_lossy_replaces_an_incomplete_tail_once() {
  // A truncated three-byte sequence (E2 82) and the terminator.
  let mut buffer: [u8; 3] = [226u8, 130u8, 0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };

  let text = match view.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  let bytes = text.as_bytes();
  assert(bytes.len() == 3);
  assert(bytes[0] == 239);
  assert(bytes[1] == 191);
  assert(bytes[2] == 189);
}

@test func to_string_lossy_handles_every_invalid_shape() {
  // Overlong C0 AF.
  let mut overlong: [u8; 3] = [192u8, 175u8, 0u8];
  let overlong_view = match CStr::from_bytes_with_nul(&overlong[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  let overlong_text = match overlong_view.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  assert(overlong_text.len() == 6);

  // UTF-16 surrogate ED A0 80.
  let mut surrogate: [u8; 4] = [237u8, 160u8, 128u8, 0u8];
  let surrogate_view = match CStr::from_bytes_with_nul(&surrogate[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  let surrogate_text = match surrogate_view.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  assert(surrogate_text.len() == 9);

  // A lone continuation byte.
  let mut continuation: [u8; 2] = [128u8, 0u8];
  let continuation_view = match CStr::from_bytes_with_nul(&continuation[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  let continuation_text = match continuation_view.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  assert(continuation_text.len() == 3);
}

@test func to_string_lossy_in_reports_an_allocation_failure() {
  let mut buffer: [u8; 2] = [65u8, 0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };

  let allocator = TestAllocator::failing_after(0);
  match view.to_string_lossy_in(allocator) {
    Result::Ok(_) => {
      panic("the allocator must reject the first allocation");
    }
    Result::Err(_) => {}
  }
}

@test func to_string_lossy_in_does_not_allocate_for_empty_content() {
  let mut buffer: [u8; 1] = [0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };

  let allocator = TestAllocator::failing_after(0);
  match view.to_string_lossy_in(allocator) {
    Result::Ok(text) => {
      assert(text.len() == 0);
    }
    Result::Err(_) => {
      panic("empty content needs no allocation");
    }
  }
}

@test func copies_are_independent_and_shared_views_coexist() {
  let mut buffer: [u8; 3] = [65u8, 66u8, 0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  let copy = view;
  let first = view.to_bytes();
  let second = copy.to_bytes();

  assert(view.len() == 2);
  assert(copy.len() == 2);
  assert(first.len() == 2);
  assert(second.len() == 2);
  assert(first[0] == 65);
  assert(second[1] == 66);
}

@test func new_copies_text_and_appends_the_terminator() {
  let empty = match CString::new("") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the empty string has no interior zero"),
  };
  assert(empty.len() == 0);
  assert(empty.is_empty());
  assert(empty.as_bytes_with_nul().len() == 1);

  let ascii = match CString::new("hello") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  assert(ascii.len() == 5);
  assert(!ascii.is_empty());
  let content = ascii.as_bytes();
  assert(content[0] == 104);
  assert(content[4] == 111);
  let full = ascii.as_bytes_with_nul();
  assert(full.len() == 6);
  assert(full[5] == 0);

  // "h" + U+00E9 (C3 A9) + NUL.
  let multibyte = match CString::new("h\u{e9}") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  assert(multibyte.len() == 3);
}

@test func new_rejects_an_interior_zero() {
  match CString::new("ab\u{0}cd") {
    Result::Ok(_) => panic("an interior zero is not allowed"),
    Result::Err(error) => {
      assert(error.position() == 2);
    }
  }
}

@test func from_bytes_copies_arbitrary_bytes() {
  let mut invalid: [u8; 2] = [255u8, 65u8];
  let value = match CString::from_bytes(&invalid[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("there is no interior zero"),
  };

  assert(value.len() == 2);
  let content = value.as_bytes();
  assert(content[0] == 255);
  assert(content[1] == 65);
  match value.to_str() {
    Result::Ok(_) => panic("0xFF is not valid UTF-8"),
    Result::Err(error) => {
      assert(error.valid_up_to() == 0);
    }
  }
}

@test func try_new_and_try_from_bytes_report_nul_positions() {
  match CString::try_new("ok") {
    Result::Ok(value) => assert(value.len() == 2),
    Result::Err(_) => panic("the text has no interior zero"),
  }

  match CString::try_new("a\u{0}b") {
    Result::Ok(_) => panic("an interior zero is not allowed"),
    Result::Err(error) => match error {
      CStringError::InteriorNul(nul) => assert(nul.position() == 1),
      CStringError::Allocation(_) => {
        panic("the scan runs before the allocation");
      }
    },
  }

  let mut bytes: [u8; 3] = [65u8, 0u8, 66u8];
  match CString::try_from_bytes(&bytes[..]) {
    Result::Ok(_) => panic("an interior zero is not allowed"),
    Result::Err(error) => match error {
      CStringError::InteriorNul(nul) => assert(nul.position() == 1),
      CStringError::Allocation(_) => {
        panic("the scan runs before the allocation");
      }
    },
  }
}

@test func try_new_in_reports_an_allocation_failure() {
  match CString::<TestAllocator>::try_new_in(
    "abc",
    TestAllocator::failing_after(0),
  ) {
    Result::Ok(_) => panic("the allocator must reject the buffer"),
    Result::Err(error) => match error {
      CStringError::Allocation(_) => {}
      CStringError::InteriorNul(_) => panic("the text has no interior zero"),
    },
  }
}

@test func new_in_scans_before_allocating() {
  reset_counts();
  match CString::<CountingAllocator>::new_in(
    "a\u{0}b",
    CountingAllocator {},
  ) {
    Result::Ok(_) => panic("an interior zero is not allowed"),
    Result::Err(error) => {
      assert(error.position() == 1);
    }
  }
  assert(allocation_count() == 0);
  assert(deallocation_count() == 0);
}

@test func custom_allocator_allocates_and_releases_once() {
  reset_counts();
  allocate_and_drop();
  assert(allocation_count() == 1);
  assert(deallocation_count() == 1);
}

func allocate_and_drop() {
  let value = match CString::<CountingAllocator>::new_in(
    "abc",
    CountingAllocator {},
  ) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the counting allocator succeeds"),
  };
  assert(value.len() == 3);
  assert(allocation_count() == 1);
}

@test func from_c_str_copies_the_borrowed_content() {
  let owner = match CString::new("copy") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  let view = owner.as_c_str();

  let copied = match CString::from_c_str(&view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  assert(copied.len() == 4);
  let content = copied.as_bytes();
  assert(content[0] == 99);
  assert(owner.len() == 4);
}

@test func from_c_str_in_reports_an_allocation_failure() {
  let owner = match CString::new("copy") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  let view = owner.as_c_str();

  match CString::<TestAllocator>::from_c_str_in(
    &view,
    TestAllocator::failing_after(0),
  ) {
    Result::Ok(_) => panic("the allocator must reject the buffer"),
    Result::Err(_) => {}
  }
}

@test func from_vec_with_nul_adopts_a_terminated_buffer() {
  let mut values = Vec::<u8>::new();
  values.push(65u8);
  values.push(66u8);
  values.push(0u8);

  let value = match CString::from_vec_with_nul(values) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  assert(value.len() == 2);
  let content = value.as_bytes();
  assert(content[0] == 65);
  assert(content[1] == 66);
}

@test func from_vec_with_nul_returns_the_buffer_on_errors() {
  let empty = Vec::<u8>::new();
  match CString::from_vec_with_nul(empty) {
    Result::Ok(_) => panic("an empty buffer is not a C string"),
    Result::Err(error) => match error {
      FromVecWithNulError::NotNulTerminated(bytes) => {
        assert(bytes.len() == 0);
      }
      FromVecWithNulError::InteriorNul { position, bytes } => {
        let _ = position;
        let _ = bytes;
        panic("expected NotNulTerminated");
      }
    },
  }

  let mut missing = Vec::<u8>::new();
  missing.push(65u8);
  missing.push(66u8);
  match CString::from_vec_with_nul(missing) {
    Result::Ok(_) => panic("an unterminated buffer is not a C string"),
    Result::Err(error) => match error {
      FromVecWithNulError::NotNulTerminated(bytes) => {
        assert(bytes.len() == 2);
      }
      FromVecWithNulError::InteriorNul { position, bytes } => {
        let _ = position;
        let _ = bytes;
        panic("expected NotNulTerminated");
      }
    },
  }

  let mut inner = Vec::<u8>::new();
  inner.push(65u8);
  inner.push(0u8);
  inner.push(0u8);
  match CString::from_vec_with_nul(inner) {
    Result::Ok(_) => panic("an interior zero is not allowed"),
    Result::Err(error) => match error {
      FromVecWithNulError::InteriorNul { position, bytes } => {
        assert(position == 1);
        assert(bytes.len() == 3);
      }
      FromVecWithNulError::NotNulTerminated(_) => {
        panic("expected InteriorNul");
      }
    },
  }
}

@test func from_vec_with_nul_preserves_capacity() {
  let mut wide = Vec::<u8>::with_capacity(8usize);
  wide.push(65u8);
  wide.push(66u8);
  wide.push(0u8);

  let value = match CString::from_vec_with_nul(wide) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  assert(value.len() == 2);
  let full = value.into_bytes_with_nul();
  assert(full.len() == 3);
  assert(full.capacity() == 8);
}

@test func from_vec_with_nul_unchecked_adopts() {
  let mut values = Vec::<u8>::new();
  values.push(65u8);
  values.push(0u8);

  let value = unsafe { CString::from_vec_with_nul_unchecked(values) };
  assert(value.len() == 1);
  let content = value.as_bytes();
  assert(content[0] == 65);
}

@test func into_bytes_and_into_bytes_with_nul_split_the_terminator() {
  let value = match CString::new("split") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  let content = value.into_bytes();
  assert(content.len() == 5);
  assert(content[4] == 116);

  let value = match CString::new("split") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  let full = value.into_bytes_with_nul();
  assert(full.len() == 6);
  assert(full[5] == 0);
}

@test func into_string_succeeds_and_recovers_invalid_content() {
  let valid = match CString::new("seal") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  let text = match valid.into_string() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text is valid UTF-8"),
  };
  assert(text.len() == 4);

  let mut invalid = Vec::<u8>::new();
  invalid.push(255u8);
  invalid.push(0u8);
  let bad = match CString::from_vec_with_nul(invalid) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  match bad.into_string() {
    Result::Ok(_) => panic("0xFF is not valid UTF-8"),
    Result::Err(error) => {
      assert(error.utf8_error().valid_up_to() == 0);
      let recovered = error.into_cstring();
      assert(recovered.len() == 1);
      let bytes = recovered.as_bytes();
      assert(bytes[0] == 255);
      assert(recovered.as_bytes_with_nul().len() == 2);
    }
  }
}

@test func into_raw_round_trips_and_keeps_the_capacity_contract() {
  let empty = match CString::new("") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the empty string has no interior zero"),
  };
  let pointer = empty.into_raw();
  let rebuilt = unsafe { CString::from_raw(pointer) };
  assert(rebuilt.len() == 0);
  assert(rebuilt.as_bytes_with_nul().len() == 1);

  let mut wide = Vec::<u8>::with_capacity(8usize);
  wide.push(65u8);
  wide.push(66u8);
  wide.push(0u8);
  let owned = match CString::from_vec_with_nul(wide) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  let raw = owned.into_raw();
  let rebuilt = unsafe { CString::from_raw(raw) };
  let mut content = rebuilt.into_bytes();
  assert(content.len() == 2);
  content.push(33u8);
  assert(content.len() == 3);
  assert(content[2] == 33);
}

@test func c_functions_read_the_owned_buffer() {
  let left = match CString::new("hello") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  let right = match CString::new("hello") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };

  assert(unsafe { strlen(left.as_ptr()) } == 5);
  assert(unsafe { strlen(right.as_ptr()) } == 5);
  assert(unsafe { strcmp(left.as_ptr(), right.as_ptr()) } == 0);
}

@test func c_owned_buffer_is_observed_and_freed_by_c() {
  let pointer = unsafe { malloc(4usize) };
  assert(!pointer.is_null());
  unsafe {
    pointer.add(0).write(65u8);
    pointer.add(1).write(66u8);
    pointer.add(2).write(67u8);
    pointer.add(3).write(0u8);
  }

  let view = unsafe { CStr::from_ptr(pointer as *raw u8) };
  assert(view.len() == 3);
  let content = view.to_bytes();
  assert(content[0] == 65);
  assert(content[2] == 67);
  assert(unsafe { strlen(pointer as *raw u8) } == 3);
  unsafe { free(pointer); }
}

@test func views_keep_the_owner_borrowed() {
  let owner = match CString::new("borrowed") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };
  let view = owner.as_c_str();
  assert(view.len() == 8);

  let content = owner.as_bytes();
  assert(content[0] == 98);
  assert(owner.as_bytes_with_nul().len() == 9);
}

@test func to_str_rejects_invalid_content() {
  let mut invalid: [u8; 1] = [255u8];
  let value = match CString::from_bytes(&invalid[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("there is no interior zero"),
  };

  match value.to_str() {
    Result::Ok(_) => panic("0xFF is not valid UTF-8"),
    Result::Err(error) => {
      assert(error.valid_up_to() == 0);
    }
  }
}

@test func from_ptr_scans_a_long_buffer() {
  let mut long: [u8; 65] = [97u8; 65];
  long[64] = 0u8;
  let view = unsafe { CStr::from_ptr(&long[0] as *raw u8) };
  assert(view.len() == 64);
  let content = view.to_bytes();
  assert(content[0] == 97);
  assert(content[63] == 97);
}

@test func from_bytes_until_nul_finds_a_last_byte_terminator() {
  let mut buffer: [u8; 3] = [65u8, 66u8, 0u8];
  match CStr::from_bytes_until_nul(&buffer[..]) {
    Option::Some(view) => {
      assert(view.len() == 2);
      assert(view.to_bytes_with_nul().len() == 3);
    }
    Option::None => panic("expected the last byte to terminate"),
  }
}

@test func new_rejects_a_leading_zero() {
  match CString::new("\u{0}ab") {
    Result::Ok(_) => panic("an interior zero is not allowed"),
    Result::Err(error) => {
      assert(error.position() == 0);
    }
  }
}

@test func try_from_bytes_in_reports_an_allocation_failure() {
  let mut bytes: [u8; 3] = [65u8, 66u8, 67u8];
  match CString::<TestAllocator>::try_from_bytes_in(
    &bytes[..],
    TestAllocator::failing_after(0),
  ) {
    Result::Ok(_) => panic("the allocator must reject the buffer"),
    Result::Err(error) => match error {
      CStringError::Allocation(_) => {}
      CStringError::InteriorNul(_) => panic("there is no interior zero"),
    },
  }
}

@test func from_c_str_copies_empty_content() {
  let owner = match CString::new("") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the empty string has no interior zero"),
  };
  let view = owner.as_c_str();
  let copied = match CString::from_c_str(&view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  assert(copied.len() == 0);
  assert(copied.as_bytes_with_nul().len() == 1);
}

@test func from_vec_with_nul_accepts_capacity_equal_to_length() {
  let mut exact = Vec::<u8>::with_capacity(3usize);
  exact.push(65u8);
  exact.push(66u8);
  exact.push(0u8);
  assert(exact.capacity() == 3);

  let value = match CString::from_vec_with_nul(exact) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };
  let full = value.into_bytes_with_nul();
  assert(full.len() == 3);
  assert(full.capacity() == 3);
}

@test func to_string_lossy_in_builds_text_through_the_allocator() {
  let mut buffer: [u8; 6] = [104u8, 101u8, 108u8, 108u8, 111u8, 0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };

  let allocator = TestAllocator::new();
  match view.to_string_lossy_in(allocator) {
    Result::Ok(text) => {
      assert(text.len() == 5);
      let bytes = text.as_bytes();
      assert(bytes[0] == 104);
    }
    Result::Err(_) => panic("the counting allocator succeeds"),
  }
}

@test func to_string_lossy_keeps_a_valid_prefix_before_an_invalid_byte() {
  // "A", 0xFF, "B", NUL.
  let mut buffer: [u8; 4] = [65u8, 255u8, 66u8, 0u8];
  let view = match CStr::from_bytes_with_nul(&buffer[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the buffer is terminated"),
  };

  let text = match view.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation cannot fail here"),
  };
  let bytes = text.as_bytes();
  assert(bytes.len() == 5);
  assert(bytes[0] == 65);
  assert(bytes[1] == 239);
  assert(bytes[2] == 191);
  assert(bytes[3] == 189);
  assert(bytes[4] == 66);
}

@test func c_string_exposes_the_typed_pointer() {
  let value = match CString::new("seal") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the text has no interior zero"),
  };

  assert(!value.as_ptr().is_null());
  assert(!value.as_c_char_ptr().is_null());
  assert(unsafe { strlen(value.as_ptr()) } == 4);
}

@test func c_string_try_from_trait_paths_preserve_allocator_and_bytes() {
  let copied: Result<CString, CStringError> = CString::try_from("seal");
  assert_eq!(copied.unwrap().as_bytes(), "seal".as_bytes());
  let with_zero: [u8; 3] = [0x61u8, 0x00u8, 0x62u8];
  match CString::try_from(&with_zero[..]) {
    Result::Ok(_) => panic("an interior zero must fail"),
    Result::Err(CStringError::InteriorNul(nul)) => assert_eq!(nul.position(), 1usize),
    Result::Err(_) => panic("the interior zero is the expected failure"),
  }

  reset_counts();
  {
    let mut buffer = Vec::<u8, CountingAllocator>::with_capacity_in(3usize, CountingAllocator {});
    buffer.push(0x68u8);
    buffer.push(0x69u8);
    buffer.push(0x00u8);
    let value = match CString::<CountingAllocator>::try_from(buffer) {
      Result::Ok(value) => value,
      Result::Err(_) => panic("the buffer is terminated"),
    };
    assert_eq!(value.as_bytes(), "hi".as_bytes());
    let full = value.into_bytes_with_nul();
    assert_eq!(full.len(), 3usize);
    assert_eq!(full.capacity(), 3usize);
  }
  assert_eq!(allocation_count(), 1usize);
  assert_eq!(deallocation_count(), 1usize);

  reset_counts();
  {
    let mut buffer = Vec::<u8, CountingAllocator>::with_capacity_in(2usize, CountingAllocator {});
    buffer.push(0x68u8);
    buffer.push(0x69u8);
    let failure = match CString::<CountingAllocator>::try_from(buffer) {
      Result::Ok(_) => panic("an unterminated buffer must fail"),
      Result::Err(error) => error,
    };
    let recovered: Vec<u8, CountingAllocator> = failure.into();
    assert_eq!(recovered.len(), 2usize);
    assert_eq!(recovered.capacity(), 2usize);
    assert_eq!(recovered[0], 0x68u8);
  }
  assert_eq!(allocation_count(), 1usize);
  assert_eq!(deallocation_count(), 1usize);

  reset_counts();
  {
    let mut buffer = Vec::<u8, CountingAllocator>::with_capacity_in(3usize, CountingAllocator {});
    buffer.push(0x61u8);
    buffer.push(0xffu8);
    buffer.push(0x00u8);
    let cstring = match CString::<CountingAllocator>::try_from(buffer) {
      Result::Ok(value) => value,
      Result::Err(_) => panic!("the buffer is terminated"),
    };
    let failure = match String::<CountingAllocator>::try_from(cstring) {
      Result::Ok(_) => panic!("invalid UTF-8 must fail"),
      Result::Err(error) => error,
    };
    assert_eq!(failure.utf8_error().valid_up_to(), 1usize);
    let recovered: CString<CountingAllocator> = failure.into();
    let full = recovered.into_bytes_with_nul();
    assert_eq!(full.len(), 3usize);
    assert_eq!(full.capacity(), 3usize);
    assert_eq!(full[1], 0xffu8);
  }
  assert_eq!(allocation_count(), 1usize);
  assert_eq!(deallocation_count(), 1usize);
}
