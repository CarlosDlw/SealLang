// Coverage for `core::convert`, `core::borrow`, and `core::error`: the blanket
// `Into` implementation, user-defined conversions and views, the standard
// library implementations on owned and borrowed types, and error reporting
// through both user-facing and developer formatting.

use core::borrow::Borrow;
use core::convert::AsMut;
use core::convert::AsRef;
use core::convert::CharTryFromError;
use core::convert::From;
use core::convert::Infallible;
use core::convert::Into;
use core::convert::TryFrom;
use core::convert::TryFromFloatError;
use core::convert::TryFromIntError;
use core::convert::TryInto;
use core::error::Error;
use core::fmt::Developer;
use core::fmt::Format;
use core::fmt::Human;
use core::str::from_utf8_checked;
use core::str::Utf8Error;
use std::alloc::alloc;
use std::alloc::dealloc;
use std::alloc::AllocError;
use std::alloc::Allocator;
use std::alloc::Global;
use std::alloc::Layout;
use std::ffi::CStr;
use std::ffi::CStringError;
use std::ffi::FromBytesWithNulError;
use std::ffi::FromVecWithNulError;
use std::ffi::IntoStringError;
use std::ffi::NulError;
use std::ffi::OsIntoStringError;
use std::ffi::OsStringError;
use std::vec::TryReserveError;
use std::borrow::Borrow as StdStdBorrow;
use std::convert::AsRef as StdAsRef;
use std::convert::From as StdFrom;
use std::boxed::Box;
use std::ffi::CString;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::io::Error as IoError;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;
use std::string::FromUtf8Error;
use std::string::String;
use std::time::ClockError;

struct Code {
  value: i32,
}

impl From<i32> for Code {
  func from(value: i32) -> Code {
    Code { value: value }
  }
}

struct Even {
  value: i32,
}

struct NotEven {
  value: i32,
}

impl TryFrom<i32> for Even {
  type Error = NotEven;

  func try_from(value: i32) -> Result<Even, NotEven> {
    if value % 2 == 0 {
      Result::Ok(Even { value: value })
    } else {
      Result::Err(NotEven { value: value })
    }
  }
}

impl AsRef<i32> for Code {
  func as_ref(self: *Code) -> *i32 {
    &(*self).value
  }
}

impl AsMut<i32> for Code {
  func as_mut(self: *mut Code) -> *mut i32 {
    &mut (*self).value
  }
}

impl<'a> Borrow<'a, i32> for Code {
  func borrow(self: *'a Code) -> *'a i32 {
    &(*self).value
  }
}

func converted<U, T: Into<U>>(value: T) -> U {
  value.into()
}

func made<U, T: From<U>>(value: U) -> T {
  T::from(value)
}

func std_made<U, T: StdFrom<U>>(value: U) -> T {
  T::from(value)
}

func tried<U, T: TryFrom<U>>(value: U) -> Result<T, <T as TryFrom<U>>::Error> {
  T::try_from(value)
}

func tried_into<U, T: TryInto<U>>(value: T) -> Result<U, <T as TryInto<U>>::Error> {
  value.try_into()
}

func assert_conversion_error<E: Error<'static>>() {}

func assert_error_format<E: Format<Human> + Format<Developer>>() {}

func assert_infallible_try<T: TryFrom<i32, Error = Infallible>>(
  value: i32,
) -> Result<T, Infallible> {
  T::try_from(value)
}

func read_ref<T: AsRef<i32>>(value: *T) -> i32 {
  *value.as_ref()
}

func write_ref<T: AsMut<i32>>(value: *mut T, next: i32) {
  *value.as_mut() = next;
}

func borrowed_i32<'a, T: Borrow<'a, i32>>(value: *'a T) -> i32 {
  *value.borrow()
}

func as_text<T: AsRef<str>>(value: *T) -> *str {
  value.as_ref()
}

func std_text<T: StdAsRef<str>>(value: *T) -> *str {
  value.as_ref()
}

func as_bytes<T: AsRef<[u8]>>(value: *T) -> *[u8] {
  value.as_ref()
}

func as_ints<T: AsRef<[i32]>>(value: *T) -> *[i32] {
  value.as_ref()
}

func mutate_ints<T: AsMut<[i32]>>(value: *mut T) -> *mut [i32] {
  let view = value.as_mut();
  view
}

func borrowed_str<'a, T: Borrow<'a, str>>(value: *'a T) -> *'a str {
  value.borrow()
}

func std_borrowed_str<'a, T: StdStdBorrow<'a, str>>(value: *'a T) -> *'a str {
  value.borrow()
}

func borrowed_ints<'a, T: Borrow<'a, [i32]>>(value: *'a T) -> *'a [i32] {
  value.borrow()
}

func os_bytes<T: AsRef<OsStr>>(value: *T) -> *OsStr {
  value.as_ref()
}

func error_source<'a, E: Error<'a>>(value: *'a E) -> Option<*'a dyn Error<'a>> {
  value.source()
}

static mut CONVERT_ALLOCATIONS: usize = 0;
static mut CONVERT_DEALLOCATIONS: usize = 0;

struct ConvertAllocator {}

impl Allocator for ConvertAllocator {
  unsafe func allocate(
    self: *mut ConvertAllocator,
    layout: Layout,
  ) -> Result<*raw mut u8, AllocError> {
    let _ = self;
    match unsafe { alloc(layout) } {
      Result::Ok(pointer) => {
        unsafe { CONVERT_ALLOCATIONS += 1; }
        Result::Ok(pointer)
      }
      Result::Err(error) => Result::Err(error),
    }
  }

  unsafe func deallocate(
    self: *mut ConvertAllocator,
    pointer: *raw mut u8,
    layout: Layout,
  ) {
    let _ = self;
    unsafe {
      dealloc(pointer, layout);
      CONVERT_DEALLOCATIONS += 1;
    }
  }
}

func reset_convert_allocations() {
  unsafe {
    CONVERT_ALLOCATIONS = 0;
    CONVERT_DEALLOCATIONS = 0;
  }
}

func hosted_string<A: Allocator>(bytes: Vec<u8, A>) -> Result<String<A>, FromUtf8Error<A>> {
  <String<A> as TryFrom<Vec<u8, A>>>::try_from(bytes)
}

func byte_vec(bytes: *[u8]) -> Vec<u8> {
  match Vec::<u8>::from_slice(bytes) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("expected a successful byte copy"),
  }
}

test func user_conversions_and_views_use_the_traits() {
  let by_from = Code::from(7);
  assert_eq(by_from.value, 7);
  let by_into: Code = converted(11);
  assert_eq(by_into.value, 11);
  let by_made: Code = made(13);
  assert_eq(by_made.value, 13);
  let by_std: Code = std_made(17);
  assert_eq(by_std.value, 17);
  let identical: i32 = converted(19);
  assert_eq(identical, 19);
  assert_eq(i32::from(23), 23);

  let mut code = Code { value: 29 };
  assert_eq(read_ref(&code), 29);
  write_ref(&mut code, 31);
  assert_eq(code.value, 31);
  assert_eq(borrowed_i32(&code), 31);
}

test func std_and_core_paths_name_the_same_traits() {
  let text = String::from_str("shared").unwrap();
  assert_eq(text.as_str(), "shared");
  assert_eq(std_text(&text), "shared");
  assert_eq(std_borrowed_str(&text), "shared");
  let bytes = as_bytes(&text);
  assert_eq(bytes.len(), 6);
}

test func string_and_vec_expose_views_and_borrows() {
  let text = String::from_str("seal").unwrap();
  assert_eq(text.as_str(), "seal");
  assert_eq(as_text(&text), "seal");
  assert_eq(borrowed_str(&text), "seal");
  let text_bytes = as_bytes(&text);
  assert_eq(text_bytes.len(), 4);
  assert_eq(text_bytes[0], 115u8);

  let mut values = Vec::<i32>::new();
  values.push(1);
  values.push(2);
  values.push(3);
  let view = as_ints(&values);
  assert_eq(view.len(), 3);
  assert_eq(view[2], 3);
  let borrowed = borrowed_ints(&values);
  assert_eq(borrowed.len(), 3);
  assert_eq(borrowed[1], 2);
  let mutable = mutate_ints(&mut values);
  mutable[0] = 9;
  assert_eq(values[0], 9);
  let updated = as_ints(&values);
  assert_eq(updated[0], 9);
}

test func box_exposes_shared_exclusive_and_borrowed_views() {
  let mut boxed = Box::new(41).unwrap();
  assert_eq(read_ref(&boxed), 41);
  assert_eq(borrowed_i32(&boxed), 41);
  write_ref(&mut boxed, 43);
  assert_eq(*boxed.as_ref(), 43);
  assert_eq(read_ref(&boxed), 43);
  assert_eq(borrowed_i32(&boxed), 43);
}

test func from_conversions_reuse_owned_allocations() {
  let text = String::from_str("owned").unwrap();
  let bytes: Vec<u8> = text.into();
  assert_eq(bytes.len(), 5);
  assert_eq(bytes[0], 111u8);

  let mut raw = Vec::<u8>::new();
  raw.push(0xffu8);
  let failure: FromUtf8Error = match String::from_utf8(raw) {
    Result::Ok(_) => panic("expected invalid UTF-8"),
    Result::Err(error) => error,
  };
  let recovered: Vec<u8> = failure.into();
  assert_eq(recovered.len(), 1);
  assert_eq(recovered[0], 255u8);

  let os = OsString::from_str("os").unwrap();
  let os_bytes: Vec<u8> = os.into();
  assert_eq(os_bytes.len(), 2);
  assert_eq(os_bytes[0], 111u8);

  let c_string = CString::new("c").unwrap();
  let c_bytes: Vec<u8> = c_string.into();
  assert_eq(c_bytes.len(), 1);
  assert_eq(c_bytes[0], 99u8);
}

test func os_and_path_types_implement_views_and_from() {
  let os = OsString::from_str("native").unwrap();
  assert_eq(as_bytes(&os).len(), 6);
  let os_view = os.as_os_str();
  assert_eq(as_bytes(&os_view).len(), 6);
  let os_from_str: OsStr = "text".into();
  assert_eq(as_bytes(&os_from_str).len(), 4);

  let c_string = CString::new("cstr").unwrap();
  let c_view = c_string.as_c_str();
  assert_eq(as_bytes(&c_view).len(), 4);

  let path_buffer = PathBuf::from_os_string(OsString::from_str("dir/file").unwrap());
  let path = path_buffer.as_path();
  let as_os = os_bytes(&path);
  assert_eq(as_os.len(), 8);

  let path_from_str = Path::new("a/b");
  assert_eq(os_bytes(&path_from_str).len(), 3);
  let from_os_str: Path = OsStr::from_str("xyz").into();
  assert_eq(from_os_str.len(), 3);
  let from_string: Path = "abc".into();
  assert_eq(from_string.len(), 3);

  let owned_os: OsString = path_buffer.into();
  let rebuilt: PathBuf = owned_os.into();
  assert_eq(rebuilt.len(), 8);
}

test func error_kind_converts_into_io_error() {
  let from_trait = IoError::from(ErrorKind::NOT_FOUND);
  assert_eq(from_trait.kind(), ErrorKind::NOT_FOUND);
  let via_into: IoError = ErrorKind::PERMISSION_DENIED.into();
  assert_eq(via_into.kind(), ErrorKind::PERMISSION_DENIED);
  let generic: IoError = generic_from(ErrorKind::ALREADY_EXISTS);
  assert_eq(generic.kind(), ErrorKind::ALREADY_EXISTS);
}

func generic_from<U, T: From<U>>(value: U) -> T {
  T::from(value)
}

test func try_conversions_use_blankets_and_custom_errors() {
  let from_try: Result<Code, Infallible> = Code::try_from(9);
  let from_code = from_try.unwrap();
  assert_eq!(from_code.value, 9);
  let via_try_into: Result<Code, Infallible> = 11i32.try_into();
  let via_code = via_try_into.unwrap();
  assert_eq!(via_code.value, 11);
  let identity: Result<i32, Infallible> = 13i32.try_into();
  assert_eq!(identity.unwrap(), 13);
  let generic_try: Result<Code, Infallible> = tried(17);
  let generic_code = generic_try.unwrap();
  assert_eq!(generic_code.value, 17);
  let generic_try_into: Result<Code, Infallible> = tried_into(19);
  let generic_into_code = generic_try_into.unwrap();
  assert_eq!(generic_into_code.value, 19);
  let bounded: Result<Code, Infallible> = assert_infallible_try::<Code>(23);
  let bounded_code = bounded.unwrap();
  assert_eq!(bounded_code.value, 23);

  let even: Result<Even, NotEven> = tried(24);
  match even {
    Result::Ok(value) => assert_eq!(value.value, 24),
    Result::Err(_) => panic("24 is even"),
  }
  let odd: Result<Even, NotEven> = tried_into(25);
  match odd {
    Result::Ok(_) => panic("25 is not even"),
    Result::Err(error) => assert_eq!(error.value, 25),
  }
}

test func conversion_errors_format_and_satisfy_the_error_contract() {
  assert_conversion_error::<Infallible>();
  assert_conversion_error::<TryFromIntError>();
  assert_conversion_error::<CharTryFromError>();
  assert_conversion_error::<TryFromFloatError>();
  assert_conversion_error::<Utf8Error>();
  assert_error_format::<Infallible>();
  assert_error_format::<TryFromIntError>();
  assert_error_format::<CharTryFromError>();
  assert_error_format::<TryFromFloatError>();
  assert_error_format::<Utf8Error>();

  let not_finite = TryFromFloatError::NotFinite;
  assert_eq!(
    format!("{}", not_finite).as_str(),
    "cannot convert a non-finite float to an integer",
  );
  assert_eq!(
    format!("{:?}", not_finite).as_str(),
    "TryFromFloatError::NotFinite",
  );
  assert(error_source(&not_finite).is_none());
  let overflow = TryFromFloatError::Overflow;
  assert_eq!(
    format!("{}", overflow).as_str(),
    "float value out of range for this integer type",
  );
  assert_eq!(
    format!("{:?}", overflow).as_str(),
    "TryFromFloatError::Overflow",
  );
  assert(error_source(&overflow).is_none());

  let invalid_bytes: [u8; 1] = [0xffu8];
  let invalid = match from_utf8_checked(&invalid_bytes[..]) {
    Result::Ok(_) => panic("0xff is not valid UTF-8"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", invalid).as_str(),
    "invalid UTF-8 at byte 0",
  );
  assert_eq!(
    format!("{:?}", invalid).as_str(),
    "Utf8Error { valid_up_to: 0, error_len: Some(1) }",
  );
  assert(error_source(&invalid).is_none());

  let truncated_bytes: [u8; 1] = [0xc2u8];
  let truncated = match from_utf8_checked(&truncated_bytes[..]) {
    Result::Ok(_) => panic("a lone lead byte is incomplete UTF-8"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{:?}", truncated).as_str(),
    "Utf8Error { valid_up_to: 0, error_len: None }",
  );
}

test func shipped_errors_satisfy_the_error_trait() {
  let io_error = IoError::from_kind(ErrorKind::NOT_FOUND);
  assert(error_source(&io_error).is_none());

  let clock_error = ClockError::Unavailable;
  assert(error_source(&clock_error).is_none());

  let parse_error = "x".parse::<i32>().unwrap_err();
  assert(error_source(&parse_error).is_none());
  assert_eq(
    format!("{}", parse_error).as_str(),
    "invalid character at byte 0",
  );
  assert_eq(
    format!("{:?}", parse_error).as_str(),
    "ParseError::InvalidDigit at byte 0",
  );
}

test func hosted_try_from_converts_text_and_ffi_values() {
  let copied: Result<String, TryReserveError> = String::try_from("é");
  let text = match copied {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("the global allocation succeeds"),
  };
  assert_eq!(text.as_str(), "é");

  let bytes: [u8; 2] = [0xc3u8, 0xa9u8];
  let valid = match Vec::<u8>::from_slice(&bytes[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("expected a byte copy"),
  };
  let from_vec: Result<String, FromUtf8Error> = String::try_from(valid);
  assert_eq!(from_vec.unwrap().as_str(), "é");

  let invalid_bytes: [u8; 2] = [0x61u8, 0xffu8];
  let invalid = match Vec::<u8>::from_slice(&invalid_bytes[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("expected a byte copy"),
  };
  let failure = match String::try_from(invalid) {
    Result::Ok(_) => panic!("invalid UTF-8 must fail"),
    Result::Err(error) => error,
  };
  let failure_bytes = failure.as_bytes();
  assert_eq!(failure_bytes.len(), 2usize);
  assert_eq!(failure_bytes[1], 0xffu8);
  let recovered = failure.into_bytes();
  assert_eq!(recovered.len(), 2usize);
  assert_eq!(recovered[0], 0x61u8);
  assert_eq!(recovered[1], 0xffu8);

  let c_string: Result<CString, CStringError> = CString::try_from("seal");
  assert_eq!(c_string.unwrap().as_bytes().len(), 4usize);
  match CString::try_from("a\u{0}b") {
    Result::Ok(_) => panic!("an interior zero must fail"),
    Result::Err(CStringError::InteriorNul(nul)) => assert_eq!(nul.position(), 1usize),
    Result::Err(_) => panic!("the interior zero is the expected failure"),
  }
  let with_zero: [u8; 3] = [0x61u8, 0x00u8, 0x62u8];
  match CString::try_from(&with_zero[..]) {
    Result::Ok(_) => panic!("an interior zero must fail"),
    Result::Err(CStringError::InteriorNul(nul)) => assert_eq!(nul.position(), 1usize),
    Result::Err(_) => panic!("the interior zero is the expected failure"),
  }

  let mut terminated = Vec::<u8>::with_capacity(3usize);
  terminated.push(0x68u8);
  terminated.push(0x69u8);
  terminated.push(0x00u8);
  let adopted: Result<CString, FromVecWithNulError> = CString::try_from(terminated);
  let adopted = adopted.unwrap();
  assert_eq!(adopted.as_bytes().len(), 2usize);
  assert_eq!(adopted.as_bytes_with_nul().len(), 3usize);

  let mut missing = Vec::<u8>::with_capacity(2usize);
  missing.push(0x68u8);
  missing.push(0x69u8);
  let not_terminated = match CString::try_from(missing) {
    Result::Ok(_) => panic!("an unterminated buffer must fail"),
    Result::Err(error) => error,
  };
  let recovered_bytes: Vec<u8> = not_terminated.into();
  assert_eq!(recovered_bytes.len(), 2usize);
  assert_eq!(recovered_bytes.capacity(), 2usize);
  assert_eq!(recovered_bytes[0], 0x68u8);

  let mut interior = Vec::<u8>::with_capacity(4usize);
  interior.push(0x68u8);
  interior.push(0x00u8);
  interior.push(0x69u8);
  interior.push(0x00u8);
  let interior_error = match CString::try_from(interior) {
    Result::Ok(_) => panic!("an interior zero must fail"),
    Result::Err(error) => error,
  };
  let recovered_interior: Vec<u8> = interior_error.into();
  assert_eq!(recovered_interior.len(), 4usize);
  assert_eq!(recovered_interior.capacity(), 4usize);
  assert_eq!(recovered_interior[1], 0x00u8);

  let mut invalid_c = Vec::<u8>::with_capacity(3usize);
  invalid_c.push(0x61u8);
  invalid_c.push(0xffu8);
  invalid_c.push(0x00u8);
  let c_value = match CString::from_vec_with_nul(invalid_c) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("the buffer is terminated"),
  };
  let into_error = match String::try_from(c_value) {
    Result::Ok(_) => panic!("invalid UTF-8 must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(into_error.utf8_error().valid_up_to(), 1usize);
  let recovered_cstring: CString = into_error.into();
  let c_bytes = recovered_cstring.as_bytes();
  assert_eq!(c_bytes.len(), 2usize);
  assert_eq!(c_bytes[1], 0xffu8);
  let full = recovered_cstring.into_bytes_with_nul();
  assert_eq!(full.len(), 3usize);
  assert_eq!(full.capacity(), 3usize);
}

test func hosted_try_from_converts_os_and_path_values() {
  let os_from_str: Result<OsString, TryReserveError> = OsString::try_from("native");
  let os_text = os_from_str.unwrap();
  assert_eq!(os_text.as_bytes(), "native".as_bytes());

  let raw: [u8; 3] = [0x61u8, 0x62u8, 0x63u8];
  let os_from_bytes: Result<OsString, OsStringError> = OsString::try_from(&raw[..]);
  assert_eq!(os_from_bytes.unwrap().as_bytes(), &raw[..]);

  let mut raw_vec = Vec::<u8>::new();
  raw_vec.push(0x64u8);
  raw_vec.push(0x65u8);
  let os_from_vec: Result<OsString, OsStringError> = OsString::try_from(raw_vec);
  assert_eq!(os_from_vec.unwrap().as_bytes(), "de".as_bytes());

  let text: Result<String, OsIntoStringError> = String::try_from(os_text);
  assert_eq!(text.unwrap().as_str(), "native");

  let borrowed_path = Path::new("alpha/beta");
  let copied: Result<PathBuf, TryReserveError> = PathBuf::try_from(&borrowed_path);
  let copied = copied.unwrap();
  assert_eq!(copied.as_path().to_str().unwrap(), "alpha/beta");

  let from_text: Result<PathBuf, TryReserveError> = PathBuf::try_from("dir/file");
  let from_text = from_text.unwrap();
  assert_eq!(from_text.len(), 8usize);
  let path_text: Result<String, OsIntoStringError> = String::try_from(from_text);
  assert_eq!(path_text.unwrap().as_str(), "dir/file");
}

test func text_try_from_tracks_allocator_ownership() {
  reset_convert_allocations();
  {
    let mut bytes = Vec::<u8, ConvertAllocator>::new_in(ConvertAllocator {});
    bytes.push(0x61u8);
    bytes.push(0xc3u8);
    bytes.push(0xa9u8);
    let text = match hosted_string(bytes) {
      Result::Ok(value) => value,
      Result::Err(_) => panic!("the bytes are valid UTF-8"),
    };
    assert_eq!(text.as_str(), "aé");
    assert(unsafe { CONVERT_ALLOCATIONS } == 1);
    assert(unsafe { CONVERT_DEALLOCATIONS } == 0);
  };
  assert(unsafe { CONVERT_ALLOCATIONS } == 1);
  assert(unsafe { CONVERT_DEALLOCATIONS } == 1);

  reset_convert_allocations();
  {
    let mut bytes = Vec::<u8, ConvertAllocator>::new_in(ConvertAllocator {});
    bytes.push(0xffu8);
    let failure = match hosted_string(bytes) {
      Result::Ok(_) => panic!("0xff is not valid UTF-8"),
      Result::Err(error) => error,
    };
    assert_eq!(failure.as_bytes().len(), 1usize);
    assert(unsafe { CONVERT_ALLOCATIONS } == 1);
    assert(unsafe { CONVERT_DEALLOCATIONS } == 0);
    let recovered = failure.into_bytes();
    assert_eq!(recovered.len(), 1usize);
    assert(unsafe { CONVERT_DEALLOCATIONS } == 0);
  };
  assert(unsafe { CONVERT_ALLOCATIONS } == 1);
  assert(unsafe { CONVERT_DEALLOCATIONS } == 1);
}

test func hosted_conversion_errors_satisfy_the_error_contract() {
  assert_conversion_error::<TryReserveError>();
  assert_conversion_error::<FromUtf8Error<Global>>();
  assert_conversion_error::<NulError>();
  assert_conversion_error::<CStringError>();
  assert_conversion_error::<IntoStringError<Global>>();
  assert_conversion_error::<FromVecWithNulError<Global>>();
  assert_conversion_error::<FromBytesWithNulError>();
  assert_conversion_error::<OsStringError>();
  assert_conversion_error::<OsIntoStringError<Global>>();

  assert_error_format::<TryReserveError>();
  assert_error_format::<FromUtf8Error<Global>>();
  assert_error_format::<NulError>();
  assert_error_format::<CStringError>();
  assert_error_format::<IntoStringError<Global>>();
  assert_error_format::<FromVecWithNulError<Global>>();
  assert_error_format::<FromBytesWithNulError>();
  assert_error_format::<OsStringError>();
  assert_error_format::<OsIntoStringError<Global>>();

  let capacity = TryReserveError::CapacityOverflow;
  assert_eq!(
    format!("{}", capacity).as_str(),
    "the requested capacity is too large",
  );
  assert_eq!(
    format!("{:?}", capacity).as_str(),
    "TryReserveError::CapacityOverflow",
  );
  assert(error_source(&capacity).is_none());
  let failed = TryReserveError::AllocationFailed;
  assert_eq!(
    format!("{}", failed).as_str(),
    "the allocator could not provide memory",
  );
  assert_eq!(
    format!("{:?}", failed).as_str(),
    "TryReserveError::AllocationFailed",
  );
  assert(error_source(&failed).is_none());

  let nul = match CString::new("a\u{0}b") {
    Result::Ok(_) => panic!("an interior zero must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", nul).as_str(),
    "interior zero byte at position 1",
  );
  assert_eq!(format!("{:?}", nul).as_str(), "NulError { position: 1 }");
  assert(error_source(&nul).is_none());

  let interior_error = match CString::try_from("a\u{0}b") {
    Result::Ok(_) => panic!("an interior zero must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", interior_error).as_str(),
    "interior zero byte at position 1",
  );
  assert_eq!(
    format!("{:?}", interior_error).as_str(),
    "CStringError::InteriorNul(NulError { position: 1 })",
  );
  assert(error_source(&interior_error).is_none());

  let allocation_error = CStringError::Allocation(TryReserveError::AllocationFailed);
  assert_eq!(
    format!("{}", allocation_error).as_str(),
    "the allocator could not provide memory",
  );
  assert_eq!(
    format!("{:?}", allocation_error).as_str(),
    "CStringError::Allocation(TryReserveError::AllocationFailed)",
  );
  assert(error_source(&allocation_error).is_none());

  let mut bad_utf8 = Vec::<u8>::new();
  bad_utf8.push(0xffu8);
  let utf8_error = match String::try_from(bad_utf8) {
    Result::Ok(_) => panic!("0xff is not valid UTF-8"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", utf8_error).as_str(),
    "invalid UTF-8 at byte 0",
  );
  assert_eq!(
    format!("{:?}", utf8_error).as_str(),
    "FromUtf8Error { valid_up_to: 0, error_len: Some(1) }",
  );
  assert(error_source(&utf8_error).is_none());

  let mut invalid_c = Vec::<u8>::new();
  invalid_c.push(0x61u8);
  invalid_c.push(0xffu8);
  invalid_c.push(0x00u8);
  let c_value = match CString::from_vec_with_nul(invalid_c) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("the buffer is terminated"),
  };
  let into_error = match String::try_from(c_value) {
    Result::Ok(_) => panic!("invalid UTF-8 must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", into_error).as_str(),
    "invalid UTF-8 at byte 1",
  );
  assert_eq!(
    format!("{:?}", into_error).as_str(),
    "IntoStringError { valid_up_to: 1, error_len: Some(1) }",
  );
  assert(error_source(&into_error).is_none());

  let mut unterminated = Vec::<u8>::new();
  unterminated.push(0x61u8);
  let vec_not_terminated = match CString::try_from(unterminated) {
    Result::Ok(_) => panic!("an unterminated buffer must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", vec_not_terminated).as_str(),
    "buffer is not NUL-terminated",
  );
  assert_eq!(
    format!("{:?}", vec_not_terminated).as_str(),
    "FromVecWithNulError::NotNulTerminated",
  );
  assert(error_source(&vec_not_terminated).is_none());

  let mut vec_interior = Vec::<u8>::new();
  vec_interior.push(0x61u8);
  vec_interior.push(0x00u8);
  vec_interior.push(0x62u8);
  vec_interior.push(0x00u8);
  let vec_interior_error = match CString::try_from(vec_interior) {
    Result::Ok(_) => panic!("an interior zero must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", vec_interior_error).as_str(),
    "interior zero byte at position 1",
  );
  assert_eq!(
    format!("{:?}", vec_interior_error).as_str(),
    "FromVecWithNulError::InteriorNul { position: 1 }",
  );
  assert(error_source(&vec_interior_error).is_none());

  let unterminated_slice: [u8; 1] = [0x61u8];
  let slice_not_terminated = match CStr::from_bytes_with_nul(&unterminated_slice[..]) {
    Result::Ok(_) => panic!("an unterminated slice must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", slice_not_terminated).as_str(),
    "buffer is not NUL-terminated",
  );
  assert_eq!(
    format!("{:?}", slice_not_terminated).as_str(),
    "FromBytesWithNulError::NotNulTerminated",
  );
  assert(error_source(&slice_not_terminated).is_none());

  let interior_slice: [u8; 4] = [0x61u8, 0x00u8, 0x62u8, 0x00u8];
  let slice_interior = match CStr::from_bytes_with_nul(&interior_slice[..]) {
    Result::Ok(_) => panic!("an interior zero must fail"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", slice_interior).as_str(),
    "interior zero byte at position 1",
  );
  assert_eq!(
    format!("{:?}", slice_interior).as_str(),
    "FromBytesWithNulError::InteriorNul(1)",
  );
  assert(error_source(&slice_interior).is_none());

  let invalid_encoding = OsStringError::InvalidEncoding;
  assert_eq!(
    format!("{}", invalid_encoding).as_str(),
    "bytes are not valid for the platform OS string encoding",
  );
  assert_eq!(
    format!("{:?}", invalid_encoding).as_str(),
    "OsStringError::InvalidEncoding",
  );
  assert(error_source(&invalid_encoding).is_none());
  let os_allocation = OsStringError::Allocation(TryReserveError::CapacityOverflow);
  assert_eq!(
    format!("{}", os_allocation).as_str(),
    "the requested capacity is too large",
  );
  assert_eq!(
    format!("{:?}", os_allocation).as_str(),
    "OsStringError::Allocation(TryReserveError::CapacityOverflow)",
  );
  assert(error_source(&os_allocation).is_none());
}

@cfg(target.os != "windows")
test func unix_hosted_try_from_preserves_non_utf8_bytes() {
  let raw: [u8; 3] = [0x66u8, 0xffu8, 0x6fu8];
  let os = match OsString::try_from(&raw[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("Unix accepts non-UTF-8 bytes"),
  };
  assert_eq!(os.as_bytes(), &raw[..]);
  let failure = match String::try_from(os) {
    Result::Ok(_) => panic!("the bytes are not valid UTF-8"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", failure).as_str(),
    "invalid UTF-8 at byte 1",
  );
  assert_eq!(
    format!("{:?}", failure).as_str(),
    "OsIntoStringError { valid_up_to: 1, error_len: Some(1) }",
  );
  assert(error_source(&failure).is_none());
  let recovered = failure.into_os_string();
  assert_eq!(recovered.as_bytes(), &raw[..]);

  let os_again = match OsString::try_from(&raw[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("Unix accepts non-UTF-8 bytes"),
  };
  let failure_again = match String::try_from(os_again) {
    Result::Ok(_) => panic!("the bytes are not valid UTF-8"),
    Result::Err(error) => error,
  };
  let recovered_again: OsString = failure_again.into();
  assert_eq!(recovered_again.as_bytes(), &raw[..]);

  let mut path_bytes = Vec::<u8>::with_capacity(3usize);
  path_bytes.push(0x66u8);
  path_bytes.push(0xffu8);
  path_bytes.push(0x6fu8);
  let path_os = match OsString::from_vec(path_bytes) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("Unix accepts non-UTF-8 bytes"),
  };
  let path_buf = PathBuf::from_os_string(path_os);
  let path_failure = match String::try_from(path_buf) {
    Result::Ok(_) => panic!("the path is not valid UTF-8"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", path_failure).as_str(),
    "invalid UTF-8 at byte 1",
  );
  let recovered_path_os = path_failure.into_os_string();
  assert_eq!(recovered_path_os.as_bytes(), &raw[..]);
  let recovered_path_bytes = recovered_path_os.into_bytes();
  assert_eq!(recovered_path_bytes.capacity(), 3usize);
  let rebuilt_os = match OsString::from_vec(recovered_path_bytes) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("the recovered bytes are valid on Unix"),
  };
  let rebuilt = PathBuf::from(rebuilt_os);
  assert_eq!(rebuilt.as_path().to_str().is_none(), true);
}

@cfg(target.os == "windows")
test func windows_hosted_try_from_validates_platform_encoding() {
  let invalid: [u8; 2] = [0xc3u8, 0x28u8];
  match OsString::try_from(&invalid[..]) {
    Result::Ok(_) => panic!("malformed WTF-8 must fail"),
    Result::Err(OsStringError::InvalidEncoding) => {},
    Result::Err(_) => panic!("invalid encoding is the expected failure"),
  }

  let surrogate: [u8; 3] = [0xedu8, 0xa0u8, 0x80u8];
  let os = match OsString::try_from(&surrogate[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic!("unpaired surrogate WTF-8 is accepted"),
  };
  let failure = match String::try_from(os) {
    Result::Ok(_) => panic!("a surrogate encoding is not UTF-8"),
    Result::Err(error) => error,
  };
  assert_eq!(
    format!("{}", failure).as_str(),
    "invalid UTF-8 at byte 0",
  );
  assert_eq!(
    format!("{:?}", failure).as_str(),
    "OsIntoStringError { valid_up_to: 0, error_len: Some(1) }",
  );
  assert(error_source(&failure).is_none());
  let recovered = failure.into_os_string();
  assert_eq!(recovered.as_bytes(), &surrogate[..]);
}
