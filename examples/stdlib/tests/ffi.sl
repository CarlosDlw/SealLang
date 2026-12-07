// Coverage for `std::ffi`: CStr construction, scans, views, UTF-8, lossy
// conversion, and the error vocabulary.

use std::alloc::TestAllocator;
use std::ffi::CStr;
use std::ffi::FromBytesWithNulError;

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
  match overlong_view.to_string_lossy() {
    Result::Ok(value) => {
      assert(value.len() > 0);
    }
    Result::Err(_) => {
      panic("the conversion is total for the global allocator");
    }
  }
  assert(overlong_text.len() >= 3);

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
  assert(surrogate_text.len() >= 3);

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
