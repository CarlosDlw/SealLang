# Memory utilities

`core::mem` is the compiler-backed memory module. Its public surface is ordinary
Seal source: a function whose ownership effect has no source syntax calls a
private `core`-only intrinsic, while callers see a safe function. The module
exposes the ownership-transfer functions `swap`, `replace`, and `take`, the
leak operation `forget`, the dropless wrapper `ManuallyDrop<T>`, and the
uninitialized-storage type `MaybeUninit<T>`. `swap`, `replace`, and `take` are
library code over initialized raw reads and writes; `forget` and the two
wrappers build on the compiler boundary.

## `forget`

`core::mem::forget<T>(value: T)` takes ownership of a value and runs no
destructor. `std::mem` is a re-export of the same module, so `std::mem::forget`
and `core::mem::forget` name the same function. The operation is safe, consumes
a non-`Copy` value like a move, and leaves a `Copy` value usable:

```seal
use std::mem::forget;

struct Buffer {
  pointer: *raw mut u8,
}

func release_by_leaking(buffer: Buffer) {
  forget(buffer);
}

func keep_a_copy_usable() -> i32 {
  let number = 7;
  forget(number);
  number
}
```

For a non-`Copy` value the call is a move: the argument is initialized before
the call, the callee owns it afterwards, and the caller cannot read, borrow, or
move the place again. Using it afterwards is `E5005`, the same diagnostic as
any other use after a move. For a `Copy` value the call copies the value and
emits no ownership operation, so the source remains usable.

Forgetting is a deliberate leak. The operation is safe because a leaked value
cannot make a live reference dangling, read uninitialized memory, or violate
aliasing; no `unsafe` block is required. It is still a leak: the value's fields
and any allocation it owns are never released, and no later operation can
recover the forgotten owner. A direct call compiles to no work after its
argument is evaluated; a call through the function value still consumes the
argument at the wrapper boundary and runs no destructor.

`forget` is not a `const func`. A call in a constant initializer is `E4011`,
and a call from a `const func` is `E4018`: constant evaluation has no runtime
owner to transfer. The complete model is in
[`../../memory-model.md`](../../memory-model.md) (D27), and
[`examples/054_mem_forget.sl`](../../../examples/054_mem_forget.sl) is a runnable
program with the destructor and `Copy` results asserted.

## `swap`, `replace`, and `take`

These three safe functions move initialized values without running a destructor
for the value they remove:

```seal
use std::mem::{replace, swap, take};

func main() -> i32 {
  let mut left = 1;
  let mut right = 2;

  swap(&mut left, &mut right);       // left = 2, right = 1
  let old = replace(&mut left, 3);   // old = 2, left = 3
  let previous = take(&mut left);    // previous = 3, left = i32::default()

  if old != 2 || previous != 3 || left != 0 { return 1; }
  0
}
```

| Operation | Contract |
|-----------|----------|
| `swap<T>(left: *mut T, right: *mut T)` | exchanges two initialized values; equal pointers are a no-op |
| `replace<T>(dest: *mut T, src: T) -> T` | moves `src` into `dest` and returns the old value |
| `take<T: Default>(dest: *mut T) -> T` | replaces `dest` with `T::default()` and returns the old value |

All three operations move values; they do not copy and do not schedule a
destructor for the value removed from its place. The returned value is an
ordinary owner and is dropped normally unless it moves again. Both places must
be initialized, aligned, and valid for reads and writes. The caller must not
use another alias while an exclusive view is live; `swap` requires two
distinct places unless the pointers are equal.

`take` is `replace(dest, T::default())`. If constructing the default panics, the
destination is untouched. It requires `T: Default` and uses the bounded
`T::default()` form. It is not the same operation as the unsafe
`ManuallyDrop::take`: `ManuallyDrop::take` moves the wrapped value out and
leaves the wrapper without an active value, while `mem::take` always writes a
new default value before returning.

## `ManuallyDrop`

`core::mem::ManuallyDrop<T>` stores a `T` and suppresses its destructor. It has
the size and alignment of `T`, owns no separate storage, and is `Copy` when `T`
is `Copy`. `std::mem::ManuallyDrop` is the same nominal type re-exported by the
hosted package. The field is private; the only ways to observe the value are
`into_inner`, `take`, and the explicit `drop` method.

```seal
use std::mem::ManuallyDrop;

struct Token {
  value: i32,
}

impl Drop for Token {
  func drop(self: *mut Token) {
    // Release the resource here.
  }
}

func main() -> i32 {
  let wrapper: ManuallyDrop<Token> = ManuallyDrop::new(Token { value: 7 });
  let token = wrapper.into_inner();
  if token.value != 7 { return 1; }
  drop(token);
  0
}
```

| Operation | Contract |
|-----------|----------|
| `new(value)` | const, safe; wraps `value` and schedules no destructor |
| `into_inner(self: ManuallyDrop<T>) -> T` | const, safe; consumes the wrapper and returns the value |
| `take(self: *mut ManuallyDrop<T>) -> T` | unsafe; moves the value out without consuming the wrapper |
| `drop(self: *mut ManuallyDrop<T>)` | unsafe; runs the wrapped destructor in place |

`into_inner` is the ordinary ownership exit: the returned value is dropped
normally. `take` is a move out of borrowed storage, so the caller must not read
or drop the same value again unless it first stores a new one. `drop` is the
explicit destructor that `ManuallyDrop` otherwise suppresses; calling it twice,
or calling it after `into_inner`/`take`, is undefined behavior. `new` and
`into_inner` are `const`; `take` and `drop` are not because they operate through
a mutable raw pointer.

The compiler recognizes this exact `core::mem` declaration and marks the
aggregate dropless: the wrapper cannot implement `Drop` itself (`E2116`), and
nesting it in a union does not require the payload to be dropless. `MaybeUninit`
uses it as the active-field substrate.

Currently `T` must be `Sized`. Custom DSTs and trailing unsized fields are now
part of the language, but `ManuallyDrop<T: ?Sized>` remains a separate
container API in item 11/25 of the project order. Its `Sized` requirement is a
deliberate container limitation, not a property of the `ManuallyDrop` contract.

## `MaybeUninit`

`core::mem::MaybeUninit<T>` stores a `T` that may not be initialized yet. It has
the size and alignment of `T` and never runs `T`'s destructor, including when
the `MaybeUninit` itself is dropped. `std::mem::MaybeUninit` is the same nominal
type re-exported by the hosted package.

```seal
use std::mem::MaybeUninit;

struct Payload {
  left: u32,
  right: u32,
}

func main() -> i32 {
  let mut slot: MaybeUninit<Payload> = MaybeUninit::uninit();
  slot.write(Payload { left: 40, right: 2 });
  let view = unsafe { slot.assume_init_ref() };
  let total = (*view).left + (*view).right;
  let payload = unsafe { slot.assume_init() };
  if total != 42 || payload.right != 2 { return 1; }
  0
}
```

The two union fields are private, so `MaybeUninit` is constructed only through
its methods. It is `Copy` when `T` is `Copy`, and a copy duplicates the stored
bytes without running a destructor. The wrapper never tracks initialization at
run time; `unsafe` is the proof obligation, not a runtime check.

| Operation | Contract |
|-----------|----------|
| `uninit()` | const; creates storage with no active value |
| `new(value)` | const; stores `value` without dropping its previous contents |
| `zeroed()` | unsafe, run time; writes an all-zero byte pattern |
| `write(self: *mut MaybeUninit<T>, value)` | overwrites without dropping the old value |
| `as_ptr(self: *MaybeUninit<T>) -> *raw T` | const; shared raw view, safe to form |
| `as_mut_ptr(self: *mut MaybeUninit<T>) -> *raw mut T` | exclusive raw view |
| `assume_init(self: MaybeUninit<T>) -> T` | unsafe, const; moves the value out and consumes the slot |
| `assume_init_read(self: *MaybeUninit<T>) -> T` | unsafe, const; moves the value out without consuming the slot |
| `assume_init_ref(self: *MaybeUninit<T>) -> *T` | unsafe, const; borrows the initialized value |
| `assume_init_mut(self: *mut MaybeUninit<T>) -> *mut T` | unsafe; borrows it exclusively |
| `assume_init_drop(self: *mut MaybeUninit<T>)` | unsafe; drops the value in place |

`assume_init_read` is a move for a non-`Copy` `T`: the caller must not read,
move, or drop the same stored value again unless it first reinitializes the
slot. `assume_init` consumes the `MaybeUninit` and is the simplest way to
recover an owned value. `assume_init_drop` runs the destructor and leaves the
slot without an active value. `zeroed` is not a `const func` because it writes
through a raw pointer; it is unsafe because the all-zero pattern is not valid
for every type. `MaybeUninit` is a primitive storage tool, not an allocator and
not a container: it owns no heap block and adds no runtime tag.
