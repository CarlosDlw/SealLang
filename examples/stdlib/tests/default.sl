// `Default` is a prelude trait. The tests cover both scalar and container
// implementations, the absence of a payload bound for `Option` and
// `MaybeUninit`, explicit user implementations, tuples, pointers, and the
// canonical `core`/`std` paths.

use core::default::Default as CoreDefault;
use std::default::Default as StdDefault;
use std::mem::ManuallyDrop;
use std::mem::MaybeUninit;

struct NoDefault {
  value: i32,
}

struct Config {
  retries: u32,
  enabled: bool,
}

impl Default for Config {
  func default() -> Config {
    Config { retries: 3, enabled: true }
  }
}

func make<T: Default>() -> T {
  T::default()
}

func make_core<T: CoreDefault>() -> T {
  T::default()
}

func make_std<T: StdDefault>() -> T {
  T::default()
}

test func scalar_defaults_are_canonical() {
  assert(i8::default() == 0i8);
  assert(i16::default() == 0i16);
  assert(i32::default() == 0i32);
  assert(i64::default() == 0i64);
  assert(i128::default() == 0i128);
  assert(isize::default() == 0isize);
  assert(u8::default() == 0u8);
  assert(u16::default() == 0u16);
  assert(u32::default() == 0u32);
  assert(u64::default() == 0u64);
  assert(u128::default() == 0u128);
  assert(usize::default() == 0usize);
  assert(f32::default() == 0.0f32);
  assert(f64::default() == 0.0f64);
  assert(!bool::default());
  assert(char::default() == '\0');

  let unit: () = make();
  let _ = unit;
}

test func option_default_is_none_without_a_payload_bound() {
  let absent: Option<NoDefault> = make();
  match absent {
    Option::Some(_) => {
      panic("Option<NoDefault> must default to None");
    }
    Option::None => {}
  }
}

test func maybe_uninit_default_is_uninitialized_without_a_payload_bound() {
  let mut slot: MaybeUninit<NoDefault> = make();
  assert(size_of::<MaybeUninit<NoDefault>>() == size_of::<NoDefault>());
  slot.write(NoDefault { value: 42 });
  let value = unsafe { slot.assume_init() };
  assert(value.value == 42);
}

test func manually_drop_default_wraps_the_payload_default() {
  let wrapped: ManuallyDrop<Config> = make();
  let config = wrapped.into_inner();
  assert(config.retries == 3);
  assert(config.enabled);
}

test func user_types_implement_default_explicitly() {
  let config = Config::default();
  assert(config.retries == 3);
  assert(config.enabled);

  let inferred: Config = make();
  assert(inferred.retries == 3);
}

test func tuples_default_each_element() {
  let one: (i32,) = make();
  assert(one.0 == 0);

  let pair: (i32, bool) = make();
  assert(pair.0 == 0);
  assert(!pair.1);

  let twelve: (i32, i32, i32, i32, i32, i32, i32, i32, i32, i32, i32, i32) =
    make();
  assert(twelve.0 == 0);
  assert(twelve.5 == 0);
  assert(twelve.11 == 0);
}

test func pointer_defaults_are_empty_or_null() {
  let text: *str = make();
  assert(text == "");

  let shared: *raw i32 = make();
  assert(shared.is_null());

  let mutable: *raw mut i32 = make();
  assert(mutable.is_null());
}

test func canonical_paths_export_the_same_trait() {
  let from_core: i32 = make_core();
  let from_std: i32 = make_std();
  assert(from_core == 0);
  assert(from_std == 0);

  let absent: Option<NoDefault> = make_core();
  match absent {
    Option::Some(_) => {
      panic("core::default::Default must resolve to the canonical trait");
    }
    Option::None => {}
  }
}
