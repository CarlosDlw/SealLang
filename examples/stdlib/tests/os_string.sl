// Coverage for `std::ffi::OsStr` and `std::ffi::OsString`: lossless native
// bytes, text conversion, mutation, traits, formatting, and allocation
// failures.

use std::alloc::TestAllocator;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::ffi::OsStringError;
use std::hashmap::HashMap;
use std::string::String;
use std::vec::Vec;

test func os_string_constructors_and_accessors_round_trip_bytes() {
  let mut empty = OsString::new();
  assert(empty.is_empty());
  assert_eq!(empty.len(), 0usize);
  let bytes = empty.as_bytes();
  assert_eq!(bytes.len(), 0usize);
  empty.clear();
  assert(empty.is_empty());

  let mut built = OsString::with_capacity(8usize);
  assert(built.is_empty());
  match built.push("sea") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("push allocates"),
  }
  match built.push("led") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("push grows"),
  }
  assert_eq!(built.len(), 6usize);
  assert_eq!(built.as_bytes(), "sealed".as_bytes());
  let text = match built.to_str() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("UTF-8 stays UTF-8"),
  };
  assert_eq!(text, "sealed");

  let borrowed = built.as_os_str();
  assert_eq!(borrowed.as_bytes(), "sealed".as_bytes());
  assert_eq!(borrowed.len(), 6usize);

  let from_text = match OsString::from_str("cloned") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_str allocates"),
  };
  let from_view = match OsString::from_os_str(&borrowed) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_os_str allocates"),
  };
  assert_eq!(from_text.as_bytes(), "cloned".as_bytes());
  assert_eq!(from_view.as_bytes(), "sealed".as_bytes());

  let defaulted = OsString::default();
  assert(defaulted.is_empty());
}

test func os_str_validates_bytes_and_preserves_views() {
  let bytes: [u8; 4] = [97u8, 98u8, 99u8, 0u8];
  let view = match OsStr::from_bytes(&bytes[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("NUL is a valid in-memory OS string byte"),
  };
  assert_eq!(view.len(), 4usize);
  let view_bytes = view.as_bytes();
  assert_eq!(view_bytes[3], 0u8);
  assert(!view.is_empty());
  let checked = match view.to_str() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("ASCII with NUL is valid UTF-8"),
  };
  assert_eq!(checked.len(), 4usize);

  let from_string = OsStr::from_str("path");
  let mut owned = match from_string.to_os_string() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("copy allocates"),
  };
  match owned.push_bytes(&bytes[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("push_bytes accepts NUL"),
  }
  let owned_bytes = owned.as_bytes();
  assert_eq!(owned_bytes[0], 112u8);
  assert_eq!(owned_bytes[7], 0u8);
  assert_eq!(owned.len(), 8usize);

  let unchecked = unsafe { OsStr::from_bytes_unchecked(&bytes[..]) };
  assert_eq!(unchecked.as_bytes(), &bytes[..]);
}

test func os_string_into_bytes_and_into_string_preserve_content() {
  let source = match OsString::from_str("hello") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_str allocates"),
  };
  let converted = match source.into_string() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("ASCII converts into String"),
  };
  assert_eq!(converted.as_str(), "hello");

  let mut buffer: Vec<u8> = Vec::new();
  buffer.push(65u8);
  buffer.push(0u8);
  let owned = match OsString::from_vec(buffer) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("NUL bytes are valid"),
  };
  let raw = owned.into_bytes();
  assert_eq!(raw.as_slice(), &[65u8, 0u8][..]);
}

@cfg(target.os != "windows")
test func unix_os_strings_keep_non_utf8_bytes_and_lossy_text() {
  let bytes: [u8; 3] = [102u8, 0xffu8, 111u8];
  let mut owned = match OsString::from_bytes(&bytes[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("Unix accepts arbitrary non-NUL bytes"),
  };
  assert_eq!(owned.len(), 3usize);
  let owned_bytes = owned.as_bytes();
  assert_eq!(owned_bytes[1], 0xffu8);
  match owned.to_str() {
    Result::Ok(_) => panic("0xff is not valid UTF-8"),
    Result::Err(_) => {}
  }
  let lossy = match owned.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("lossy text allocates"),
  };
  let expected = String::from_str("f\u{FFFD}o").unwrap();
  assert_eq!(lossy.as_str(), expected.as_str());
  assert_eq!(owned.len(), 3usize);
  let owned_bytes_again = owned.as_bytes();
  assert_eq!(owned_bytes_again[1], 0xffu8);

  let view = owned.as_os_str();
  match view.to_str() {
    Result::Ok(_) => panic("the view keeps the same invalid bytes"),
    Result::Err(_) => {}
  }
  let view_lossy = match view.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("view lossy text allocates"),
  };
  assert_eq!(view_lossy.as_str(), expected.as_str());
  assert_eq!(view.as_bytes(), &bytes[..]);

  let failed = match owned.into_string() {
    Result::Ok(_) => panic("invalid UTF-8 cannot become a String"),
    Result::Err(error) => error,
  };
  let _utf8 = failed.utf8_error();
  let recovered = failed.into_os_string();
  assert_eq!(recovered.as_bytes(), &bytes[..]);
}

@cfg(target.os == "windows")
test func windows_os_strings_reject_malformed_wtf8() {
  let invalid: [u8; 2] = [0xC0u8, 0x80u8];
  match OsStr::from_bytes(&invalid[..]) {
    Result::Ok(_) => panic("overlong UTF-8 is not canonical WTF-8"),
    Result::Err(OsStringError::InvalidEncoding) => {}
    Result::Err(_) => panic("validation reports invalid encoding"),
  }
  match OsString::from_bytes(&invalid[..]) {
    Result::Ok(_) => panic("overlong UTF-8 is not canonical WTF-8"),
    Result::Err(OsStringError::InvalidEncoding) => {}
    Result::Err(_) => panic("validation reports invalid encoding"),
  }
}

test func os_string_mutation_and_clear_keep_validity() {
  let mut value = match OsString::from_str("a") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_str allocates"),
  };
  let part = match OsString::from_str("bc") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_str allocates"),
  };
  let view = part.as_os_str();
  match value.push_os_str(&view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("push_os_str allocates"),
  }
  assert_eq!(value.as_bytes(), "abc".as_bytes());
  value.clear();
  assert(value.is_empty());
  assert_eq!(value.len(), 0usize);
  match value.push_bytes("xyz".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("push_bytes allocates"),
  }
  assert_eq!(value.as_bytes(), "xyz".as_bytes());
}

test func os_string_clone_equality_hash_and_formatting() {
  let original = match OsString::from_str("alpha") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_str allocates"),
  };
  let copy = original.clone();
  assert!(original == copy);
  let different = match OsString::from_str("beta") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_str allocates"),
  };
  assert(!(original == different));

  let human = format!("{}", original);
  assert_eq!(human.as_str(), "alpha");
  let developer = format!("{:?}", original);
  assert_eq!(developer.as_str(), "\"alpha\"");
  let view = original.as_os_str();
  let view_human = format!("{}", view);
  assert_eq!(view_human.as_str(), "alpha");
  let view_developer = format!("{:?}", view);
  assert_eq!(view_developer.as_str(), "\"alpha\"");

  let mut map = HashMap::<OsString, i32>::new();
  map.insert(original, 7);
  let probe = match OsString::from_str("alpha") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_str allocates"),
  };
  assert!(map.contains_key(&probe));
  assert_eq!(*map.get(&probe).unwrap(), 7);
  let other = match OsString::from_str("beta") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("from_str allocates"),
  };
  assert!(!map.contains_key(&other));
}

test func os_string_allocation_failures_are_reported_without_panicking() {
  match OsString::<TestAllocator>::from_str_in("abc", TestAllocator::failing_after(0)) {
    Result::Ok(_) => panic("the allocator is configured to fail"),
    Result::Err(_) => {}
  }
  match OsString::<TestAllocator>::from_bytes_in(
    "abc".as_bytes(),
    TestAllocator::failing_after(0),
  ) {
    Result::Ok(_) => panic("the allocator is configured to fail"),
    Result::Err(OsStringError::Allocation(_)) => {}
    Result::Err(_) => panic("copy failure reports an allocation error"),
  }
  match OsStr::from_str("abc")
    .to_os_string_in(TestAllocator::failing_after(0))
  {
    Result::Ok(_) => panic("the allocator is configured to fail"),
    Result::Err(_) => {}
  }
  match OsStr::from_str("abc")
    .to_string_lossy_in(TestAllocator::failing_after(0))
  {
    Result::Ok(_) => panic("the allocator is configured to fail"),
    Result::Err(_) => {}
  }
  let empty_lossy = match OsStr::from_str("")
    .to_string_lossy_in(TestAllocator::failing_after(0))
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("empty lossy text does not allocate"),
  };
  assert(empty_lossy.is_empty());

  let mut owned = OsString::<TestAllocator>::new_in(TestAllocator::failing_after(0));
  match owned.push("abc") {
    Result::Ok(_) => panic("the allocator is configured to fail"),
    Result::Err(_) => {}
  }
  assert(owned.is_empty());
  match owned.push_bytes("abc".as_bytes()) {
    Result::Ok(_) => panic("the allocator is configured to fail"),
    Result::Err(OsStringError::Allocation(_)) => {}
    Result::Err(_) => panic("copy failure reports an allocation error"),
  }
  assert(owned.is_empty());
}

test func os_string_try_from_trait_paths_copy_and_adopt_bytes() {
  let from_str = match OsString::try_from("native") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the global allocation succeeds"),
  };
  assert_eq!(from_str.as_bytes(), "native".as_bytes());

  let raw: [u8; 3] = [0x61u8, 0x62u8, 0x63u8];
  let from_bytes = match OsString::try_from(&raw[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("ASCII bytes are valid"),
  };
  assert_eq!(from_bytes.as_bytes(), &raw[..]);

  let mut vector = Vec::<u8, TestAllocator>::with_capacity_in(3usize, TestAllocator::new());
  vector.push(0x78u8);
  vector.push(0x79u8);
  vector.push(0x7au8);
  let adopted = match OsString::<TestAllocator>::try_from(vector) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("the bytes are valid on this platform"),
  };
  assert_eq!(adopted.as_bytes(), "xyz".as_bytes());
  let recovered = adopted.into_bytes();
  assert_eq!(recovered.len(), 3usize);
  assert_eq!(recovered.capacity(), 3usize);
  assert_eq!(recovered[2], 0x7au8);
}

@cfg(target.os != "windows")
test func os_string_try_from_string_recovers_non_utf8_bytes() {
  let raw: [u8; 3] = [0x66u8, 0xffu8, 0x6fu8];
  let os = match OsString::try_from(&raw[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("Unix accepts non-UTF-8 bytes"),
  };
  let failure = match String::try_from(os) {
    Result::Ok(_) => panic!("the bytes are not valid UTF-8"),
    Result::Err(error) => error,
  };
  assert_eq!(failure.utf8_error().valid_up_to(), 1usize);
  let recovered: OsString = failure.into();
  assert_eq!(recovered.as_bytes(), &raw[..]);
}
