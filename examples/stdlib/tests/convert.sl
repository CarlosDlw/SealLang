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
