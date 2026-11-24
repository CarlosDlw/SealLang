// `MaybeUninit<T>` has the layout of `T`, never drops its contents, and makes
// every observation of the stored value explicit through `unsafe`. The tests
// cover construction, writing, all assume-init forms, drop-in-place, zeroing,
// `Copy`, layout, and constant evaluation.

use std::mem::MaybeUninit;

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

const func constant_sum() -> u32 {
  let slot: MaybeUninit<Payload> = MaybeUninit::new(Payload { left: 19, right: 23 });
  let value = unsafe { slot.assume_init() };
  value.left + value.right
}

const func constant_read() -> u32 {
  let slot: MaybeUninit<Payload> = MaybeUninit::new(Payload { left: 20, right: 22 });
  let value = unsafe { slot.assume_init_read() };
  value.left + value.right
}

const func constant_pointer() -> u32 {
  let slot: MaybeUninit<u32> = MaybeUninit::new(42);
  unsafe { slot.as_ptr().read() }
}

const func constant_view() -> u32 {
  let slot: MaybeUninit<Payload> = MaybeUninit::new(Payload { left: 21, right: 21 });
  let view = unsafe { slot.assume_init_ref() };
  (*view).left + (*view).right
}

const CONST_SUM: u32 = constant_sum();
const CONST_READ: u32 = constant_read();
const CONST_POINTER: u32 = constant_pointer();
const CONST_VIEW: u32 = constant_view();

test func constructors_store_the_value_and_keep_the_layout() {
  let slot: MaybeUninit<Payload> = MaybeUninit::new(Payload { left: 40, right: 2 });
  assert(size_of::<MaybeUninit<Payload>>() == size_of::<Payload>());
  assert(align_of::<MaybeUninit<Payload>>() == align_of::<Payload>());
  let value = unsafe { slot.assume_init() };
  assert(value.left == 40);
  assert(value.right == 2);
}

test func uninit_then_write_and_read() {
  let mut slot: MaybeUninit<Payload> = MaybeUninit::uninit();
  slot.write(Payload { left: 30, right: 12 });
  let view = unsafe { slot.assume_init_ref() };
  assert((*view).left == 30);
  let value = unsafe { slot.assume_init() };
  assert(value.left + value.right == 42);
}

test func assume_init_read_copies_without_consuming_the_slot() {
  let slot: MaybeUninit<i32> = MaybeUninit::new(42);
  assert(unsafe { slot.assume_init_read() } == 42);
  assert(unsafe { slot.assume_init_read() } == 42);
}

test func as_mut_ptr_writes_and_as_ptr_reads() {
  let mut slot: MaybeUninit<u32> = MaybeUninit::uninit();
  unsafe {
    slot.as_mut_ptr().write(42u32);
  }
  unsafe {
    assert(slot.as_ptr().read() == 42u32);
  }
}

test func assume_init_mut_and_ref_view_the_same_value() {
  let mut slot: MaybeUninit<i32> = MaybeUninit::new(41);
  unsafe {
    let view = slot.assume_init_mut();
    *view += 1;
    let shared = slot.assume_init_ref();
    assert(*shared == 42);
  }
}

test func maybe_uninit_never_drops_its_contents() {
  let mut slot: MaybeUninit<Token> = MaybeUninit::uninit();
  slot.write(Token { value: 1 });
  slot.write(Token { value: 2 });
  assert(unsafe { TOKEN_DROPS } == 0);

  unsafe {
    slot.assume_init_drop();
  }
  assert(unsafe { TOKEN_DROPS } == 1);

  slot.write(Token { value: 3 });
  assert(unsafe { TOKEN_DROPS } == 1);
  unsafe {
    slot.assume_init_drop();
  }
  assert(unsafe { TOKEN_DROPS } == 2);
}

test func zeroed_writes_zero_bytes() {
  let mut slot: MaybeUninit<Payload> = unsafe { MaybeUninit::zeroed() };
  let bytes = unsafe { slot.as_mut_ptr() as *raw mut u8 };
  unsafe {
    let mut index = 0usize;
    while index < size_of::<Payload>() {
      assert(bytes.add(index).read() == 0u8);
      index += 1;
    }
  }

  let value = unsafe { slot.assume_init() };
  assert(value.left == 0);
  assert(value.right == 0);
}

test func a_copy_duplicates_the_value() {
  let slot: MaybeUninit<i32> = MaybeUninit::new(42);
  let copy = slot;
  assert(unsafe { copy.assume_init() } == 42);
  assert(unsafe { slot.assume_init() } == 42);
}

test func constants_evaluate_every_const_operation() {
  assert(CONST_SUM == 42);
  assert(CONST_READ == 42);
  assert(CONST_POINTER == 42);
  assert(CONST_VIEW == 42);
}

test func a_mutable_static_starts_uninitialized() {
  static mut SLOT: MaybeUninit<i32> = MaybeUninit::uninit();

  unsafe {
    SLOT.write(42);
    assert((*SLOT.assume_init_ref()) == 42);
  }
}
