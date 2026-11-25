// `ManuallyDrop<T>` is the explicit opt-out from drop glue. The tests cover
// construction, extraction, take, explicit destruction, layout, `Copy`, and
// constant evaluation. The `?Sized` form is intentionally not exercised: it
// depends on the dereference traits, and without them only the explicit
// destructor would be usable for an unsized payload.

use core::mem::ManuallyDrop as CoreManuallyDrop;
use std::mem::ManuallyDrop;

struct Payload {
  left: u32,
  right: u32,
}

struct Token {
  value: i32,
}

static mut TOKEN_DROPS: i32 = 0;

impl Drop for Token {
  func drop(self: *mut Token) {
    unsafe {
      TOKEN_DROPS += 1;
    }
  }
}

const WRAPPED: ManuallyDrop<u32> = ManuallyDrop::new(42);
const UNWRAPPED: u32 = WRAPPED.into_inner();
const CORE_WRAPPED: CoreManuallyDrop<u32> = CoreManuallyDrop::new(42);

test func new_and_into_inner_preserve_the_value_and_layout() {
  let wrapper: ManuallyDrop<Payload> =
    ManuallyDrop::new(Payload { left: 7, right: 8 });
  assert(size_of::<ManuallyDrop<Payload>>() == size_of::<Payload>());
  assert(align_of::<ManuallyDrop<Payload>>() == align_of::<Payload>());

  let payload = wrapper.into_inner();
  assert(payload.left == 7);
  assert(payload.right == 8);
}

test func manually_drop_controls_the_destructor() {
  {
    let _wrapper: ManuallyDrop<Token> = ManuallyDrop::new(Token { value: 1 });
  };
  assert(unsafe { TOKEN_DROPS } == 0);

  let mut wrapper: ManuallyDrop<Token> = ManuallyDrop::new(Token { value: 11 });
  let token = unsafe { wrapper.take() };
  assert(token.value == 11);
  assert(unsafe { TOKEN_DROPS } == 0);
  drop(token);
  assert(unsafe { TOKEN_DROPS } == 1);

  let mut wrapper: ManuallyDrop<Token> = ManuallyDrop::new(Token { value: 2 });
  unsafe {
    wrapper.drop();
  }
  assert(unsafe { TOKEN_DROPS } == 2);

  let wrapper: ManuallyDrop<Token> = ManuallyDrop::new(Token { value: 3 });
  let token = wrapper.into_inner();
  assert(token.value == 3);
  drop(token);
  assert(unsafe { TOKEN_DROPS } == 3);
}

test func a_copy_duplicates_the_wrapped_value() {
  let wrapper: ManuallyDrop<i32> = ManuallyDrop::new(42);
  let copy = wrapper;
  assert(copy.into_inner() == 42);
  assert(wrapper.into_inner() == 42);
}

test func constants_evaluate_construction_and_extraction() {
  assert(UNWRAPPED == 42);
  assert(WRAPPED.into_inner() == 42);
  assert(CORE_WRAPPED.into_inner() == 42);
}
