// Coverage for `std::string::String`: construction, UTF-8 validation, views,
// growth, scalar insertion and removal, splitting, allocators, and `Deref`.

use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Layout;
use std::alloc::TestAllocator;
use std::cmp::Ordering;
use std::hash::BuildHasher;
use std::hash::DefaultBuildHasher;
use std::hash::Hash;
use std::string::FromUtf8Error;
use std::vec::TryReserveError;

static mut ALLOCATIONS: usize = 0;
static mut DEALLOCATIONS: usize = 0;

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

func reset_counters() {
  unsafe {
    ALLOCATIONS = 0;
    DEALLOCATIONS = 0;
  }
}

func expect_string(result: Result<String, TryReserveError>) -> String {
  match result {
    Result::Ok(text) => text,
    Result::Err(_) => panic("expected a successful string operation"),
  }
}

func expect_utf8(result: Result<String, FromUtf8Error>) -> String {
  match result {
    Result::Ok(text) => text,
    Result::Err(_) => panic("expected valid UTF-8"),
  }
}

func bytes_of(text: *str) -> Vec<u8> {
  match Vec::<u8>::from_slice(text.as_bytes()) {
    Result::Ok(bytes) => bytes,
    Result::Err(_) => panic("expected a successful byte copy"),
  }
}

func assert_utf8_error(data: *[u8], valid_up_to: usize, expected: Option<usize>) {
  match std::str::from_utf8_checked(data) {
    Result::Ok(_) => panic("expected invalid UTF-8"),
    Result::Err(error) => {
      assert_eq(error.valid_up_to(), valid_up_to);
      match error.error_len() {
        Option::Some(actual) => match expected {
          Option::Some(wanted) => assert_eq(actual, wanted),
          Option::None => panic("expected a truncated sequence"),
        },
        Option::None => match expected {
          Option::None => {}
          Option::Some(_) => panic("expected a malformed sequence length"),
        },
      }
    }
  }
}

test func string_new_is_empty_and_push_str_grows() {
  let mut text = String::new();
  assert(text.is_empty());
  assert_eq(text.len(), 0);
  assert_eq(text.capacity(), 0);

  text.push_str("seal");
  assert_eq(text.len(), 4);
  assert(text.capacity() >= 4);
  assert(text.as_str() == "seal");
  assert(text.as_bytes().len() == 4);
}

test func string_default_and_from_str_are_independent_copies() {
  let empty = String::default();
  assert(empty.is_empty());

  let source: *str = "aé🦀";
  let text = expect_string(String::from_str(source));
  assert(text.as_str() == source);
  assert_eq(text.len(), 7);

  let mut changed = expect_string(String::from_str("seal"));
  changed.push('!');
  assert(changed.as_str() == "seal!");
  assert(source == "aé🦀");
}

test func string_push_encodes_every_utf8_width() {
  let mut text = String::new();
  text.push('a');
  text.push('é');
  text.push('€');
  text.push('🦀');

  assert(text.as_str() == "aé€🦀");
  assert_eq(text.len(), 1 + 2 + 3 + 4);
}

test func string_pop_decodes_every_utf8_width() {
  let mut text = expect_string(String::from_str("aé€🦀"));
  assert_eq(text.pop().unwrap(), '🦀');
  assert_eq(text.pop().unwrap(), '€');
  assert_eq(text.pop().unwrap(), 'é');
  assert_eq(text.pop().unwrap(), 'a');
  assert(text.pop().is_none());
  assert(text.is_empty());
}

test func string_insert_and_remove_respect_boundaries() {
  let mut text = expect_string(String::from_str("aé"));
  text.insert(1, 'b');
  assert(text.as_str() == "abé");
  text.insert(0, 'x');
  assert(text.as_str() == "xabé");
  let end = text.len();
  text.insert(end, '!');
  assert(text.as_str() == "xabé!");

  assert_eq(text.remove(1), 'a');
  assert(text.as_str() == "xbé!");
  assert_eq(text.remove(1), 'b');
  assert(text.as_str() == "xé!");
  assert_eq(text.remove(1), 'é');
  assert(text.as_str() == "x!");
}

test func string_truncate_and_clear_preserve_the_prefix() {
  let mut text = expect_string(String::from_str("aé🦀"));
  text.truncate(3);
  assert(text.as_str() == "aé");
  text.truncate(99);
  assert(text.as_str() == "aé");
  text.clear();
  assert(text.is_empty());
  assert_eq(text.len(), 0);
}

test func string_split_off_preserves_both_halves() {
  let mut text = expect_string(String::from_str("aé🦀"));
  let tail = text.split_off(3);
  assert(text.as_str() == "aé");
  assert(tail.as_str() == "🦀");

  let mut empty = expect_string(String::from_str("seal"));
  let whole = empty.split_off(0);
  assert(empty.is_empty());
  assert(whole.as_str() == "seal");
}

test func string_try_reserve_and_try_shrink_to_fit_are_fallible() {
  let mut text = String::with_capacity(8);
  text.push_str("seal");
  assert(text.try_reserve(16).is_ok());
  assert(text.capacity() >= 20);
  assert(text.try_shrink_to_fit().is_ok());
  assert(text.capacity() >= 4);
  assert(text.as_str() == "seal");

  let mut huge = String::with_capacity(4);
  huge.push_str("seal");
  assert(huge.try_reserve(18446744073709551615usize).is_err());
  assert(huge.try_reserve_exact(18446744073709551615usize).is_err());
  assert(huge.as_str() == "seal");
  assert_eq(huge.len(), 4);
}

test func string_capacity_reserve_and_shrink_work() {
  let mut text = String::with_capacity(16);
  assert(text.capacity() >= 16);
  text.push_str("seal");
  text.reserve(8);
  assert(text.capacity() >= 12);
  text.shrink_to_fit();
  assert(text.capacity() >= 4);
  assert(text.as_str() == "seal");

  let empty = String::try_with_capacity(4);
  assert(empty.is_ok());
}

test func string_from_utf8_accepts_valid_bytes() {
  let bytes = bytes_of("aé🦀");
  let text = expect_utf8(String::from_utf8(bytes));
  assert(text.as_str() == "aé🦀");
  assert_eq(text.len(), 7);
}

test func string_from_utf8_rejects_invalid_bytes_and_returns_them() {
  let source = [0x61u8, 0x80u8];
  let bytes = match Vec::<u8>::from_slice(&source[..]) {
    Result::Ok(bytes) => bytes,
    Result::Err(_) => panic("expected a successful byte copy"),
  };
  match String::from_utf8(bytes) {
    Result::Ok(_) => panic("invalid UTF-8 must not become a String"),
    Result::Err(error) => {
      assert_eq(error.utf8_error().valid_up_to(), 1);
      assert_eq(error.utf8_error().error_len().unwrap(), 1);
      assert_eq(error.as_bytes().len(), 2);
      let recovered = error.into_bytes();
      assert_eq(recovered.len(), 2);
      assert_eq(recovered[0], 0x61u8);
      assert_eq(recovered[1], 0x80u8);
    }
  }
}

test func string_from_utf8_unchecked_trusts_the_caller() {
  let bytes = bytes_of("🦀");
  let text = unsafe { String::from_utf8_unchecked(bytes) };
  assert(text.as_str() == "🦀");
}

test func from_utf8_checked_reports_positions_and_lengths() {
  let lone: [u8; 2] = [0x61u8, 0x80u8];
  let truncated: [u8; 2] = [0x61u8, 0xc2u8];
  let bad_third: [u8; 3] = [0xe2u8, 0x82u8, 0x28u8];
  let overlong: [u8; 3] = [0xe0u8, 0x80u8, 0x80u8];
  let surrogate: [u8; 3] = [0xed, 0xa0u8, 0x80u8];
  let bad_fourth: [u8; 4] = [0xf0, 0x9fu8, 0xa6u8, 0x28u8];

  assert_utf8_error(&lone[..], 1, Option::Some(1));
  assert_utf8_error(&truncated[..], 1, Option::None);
  assert_utf8_error(&bad_third[..], 0, Option::Some(2));
  assert_utf8_error(&overlong[..], 0, Option::Some(1));
  assert_utf8_error(&surrogate[..], 0, Option::Some(1));
  assert_utf8_error(&bad_fourth[..], 0, Option::Some(3));
}

test func string_deref_exposes_the_read_only_str_surface() {
  let text = expect_string(String::from_str(" one two "));
  assert(text.trim() == "one two");
  assert(text.contains("two"));
  assert_eq(text.find("two").unwrap(), 5);
  assert(text.starts_with(" one"));
  assert(text.ends_with("two "));

  let mut words = 0;
  for word in text.split_whitespace() {
    assert(!word.is_empty());
    words += 1;
  }
  assert_eq(words, 2);

  let mut scalars = 0;
  for scalar in text.chars() {
    let _ = scalar;
    scalars += 1;
  }
  assert_eq(scalars, 9);
}

test func string_as_mut_vec_and_into_bytes_keep_the_allocation() {
  let mut text = expect_string(String::from_str("seal"));
  unsafe {
    let bytes = text.as_mut_vec();
    (*bytes).push(33u8);
  }
  assert(text.as_str() == "seal!");

  let bytes = text.into_bytes();
  assert_eq(bytes.len(), 5);
  assert_eq(bytes[4], 33u8);
}

test func string_custom_allocator_receives_every_block() {
  reset_counters();
  {
    let mut text = String::<CountingAllocator>::new_in(CountingAllocator { tag: 1 });
    text.push_str("seal");
    text.reserve(8);
    assert(text.as_str() == "seal");
  };
  assert(unsafe { ALLOCATIONS } >= 1);
  assert(unsafe { ALLOCATIONS } == unsafe { DEALLOCATIONS });
}

test func string_split_off_in_uses_the_supplied_allocator() {
  reset_counters();
  {
    let text = String::<CountingAllocator>::from_str_in(
      "aé",
      CountingAllocator { tag: 1 },
    );
    let mut text = match text {
      Result::Ok(text) => text,
      Result::Err(_) => panic("expected a successful string copy"),
    };
    let tail = match text.try_split_off_in(1, CountingAllocator { tag: 2 }) {
      Result::Ok(tail) => tail,
      Result::Err(_) => panic("expected a successful string split"),
    };
    assert(text.as_str() == "a");
    assert(tail.as_str() == "é");
  };
  assert(unsafe { ALLOCATIONS } == 2);
  assert(unsafe { DEALLOCATIONS } == 2);
}

test func string_failed_reservations_leave_contents_unchanged() {
  let mut text = String::<TestAllocator>::new_in(TestAllocator::failing_after(0));
  match text.try_push_str("seal") {
    Result::Ok(_) => panic("a refusing allocator must not grow the string"),
    Result::Err(_) => {}
  }
  assert(text.is_empty());

  match String::<TestAllocator>::from_str_in("seal", TestAllocator::failing_after(0)) {
    Result::Ok(_) => panic("a refusing allocator must not copy the string"),
    Result::Err(_) => {}
  }
}

// `PartialEq`, `Eq`, and `Hash` read the text, so two strings with the same
// bytes compare equal and hash the same.

func digest<T: Hash>(value: *T) -> u64 {
  let factory = DefaultBuildHasher::default();
  let mut hasher = factory.build_hasher();
  value.hash(&mut hasher);
  hasher.finish()
}

test func strings_compare_by_their_text() {
  let left = String::from_str("seal").unwrap();
  let right = String::from_str("seal").unwrap();
  let other = String::from_str("seal!").unwrap();
  assert(left == right);
  assert(!(left == other));
  assert(left != other);
  assert(!(left != right));
  // The assertions compare exactly like the operator.
  assert_eq(left, right);
  assert_ne(left, other);
}

test func strings_order_lexicographically_by_utf8_bytes() {
  let empty = String::new();
  let upper = String::from_str("Seal").unwrap();
  let lower = String::from_str("seal").unwrap();
  let longer = String::from_str("seal!").unwrap();
  let accented = String::from_str("é").unwrap();
  assert(empty.lt(&upper));
  assert(upper.cmp(&lower) == Ordering::Less);
  assert(lower.cmp(&longer) == Ordering::Less);
  assert(longer.cmp(&accented) == Ordering::Less);
  assert(empty.cmp(&upper) == Ordering::Less);
  assert(lower.cmp(&upper) == Ordering::Greater);
  assert(lower.cmp(&lower) == Ordering::Equal);
  assert(lower.partial_cmp(&longer) == Option::Some(Ordering::Less));
  assert(lower.partial_cmp(&lower) == Option::Some(Ordering::Equal));
  assert(lower.le(&lower));
  assert(longer.ge(&lower));
}

test func equal_strings_hash_the_same() {
  let left = String::from_str("seal").unwrap();
  let right = String::from_str("seal").unwrap();
  assert_eq(digest(&left), digest(&right));
  let other = String::from_str("seal!").unwrap();
  assert(digest(&left) != digest(&other));
}

test func string_try_from_trait_paths_copy_and_recover_bytes() {
  let copied = match String::try_from("é") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation succeeds"),
  };
  assert_eq!(copied.as_str(), "é");

  let mut valid = Vec::<u8>::with_capacity(2usize);
  valid.push(0xc3u8);
  valid.push(0xa9u8);
  let from_vec = match String::try_from(valid) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the bytes are valid UTF-8"),
  };
  assert_eq!(from_vec.as_str(), "é");

  let mut invalid = Vec::<u8>::with_capacity(2usize);
  invalid.push(0x61u8);
  invalid.push(0xffu8);
  let failure = match String::try_from(invalid) {
    Result::Ok(_) => panic!("invalid UTF-8 must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(failure.utf8_error().valid_up_to(), 1usize);
  assert_eq!(failure.as_bytes().len(), 2usize);
  let recovered = failure.into_bytes();
  assert_eq!(recovered.len(), 2usize);
  assert_eq!(recovered.capacity(), 2usize);
  assert_eq!(recovered[1], 0xffu8);
}

test func a_string_hashes_like_the_view_of_its_text() {
  let text = String::from_str("view").unwrap();
  let view = text.as_str();
  assert_eq(digest(&text), digest(&view));
}
