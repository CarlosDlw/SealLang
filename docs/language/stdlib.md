# Standard library

The standard library is ordinary Seal source split into two packages:

| Package | Contents | Availability |
|---------|----------|--------------|
| `core` | `option`, `result`, `str`, `ptr`, `mem`, an internal `char` helper, and the core prelude | dependency-free; no operating system or runtime |
| `std` | a facade over `core`, the hosted prelude, and `std::alloc` | hosted targets |

A package chooses one mode in its manifest:

```toml
[package]
name = "app"
version = "0.1.0"
stdlib = "std"   # "std" | "core" | "none"
```

`std` injects `core` and `std`, `core` injects only `core`, and `none` injects
neither. Without the field, a hosted target defaults to `std` and a target with
`runtime = "none"` defaults to `core`. See
[`../project/stdlib.md`](../project/stdlib.md) for location, digests, cache,
and diagnostics. The `core` and `std` dependency aliases are reserved by the
compiler.

## Option and Result

`core::option` declares:

```seal
module option;

public enum Option<T> {
  Some(T),
  None,
}
```

`core::result` declares:

```seal
module result;

public enum Result<T, E> {
  Ok(T),
  Err(E),
}
```

Both are nominal enums. They are **not** `Copy`: assigning one, passing it by
value, or returning it moves the whole value. `match` takes a payload out of a
non-`Copy` variant, and `?` takes the success payload out after checking the
failure variant. Variants are always qualified by the enum:

```seal
func option_or(value: Option<i32>, fallback: i32) -> i32 {
  match value {
    Option::Some(inner) => inner,
    Option::None => fallback,
  }
}

func main() -> i32 {
  let some = Option::Some(41);
  let none = Option::<i32>::None;
  let ok = Result::<i32, i32>::Ok(1);
  let err = Result::<i32, i32>::Err(0);
  option_or(some, 0) + option_or(none, 0)
}
```

`Some`, `None`, `Ok`, and `Err` are never in scope by themselves. The prelude
puts the type names `Option` and `Result` in scope; it does not add the
variants.

### Propagation

The accepted protocol is [RFC 0002](../rfcs/0002-postfix-propagation.md). The
canonical implementations make `?` work without a user carrier:

```seal
impl<T> Try<T, OptionResidual> for Option<T> {
  func branch(self: Option<T>) -> ControlFlow<OptionResidual, T>;
}

impl<T> FromResidual<OptionResidual> for Option<T>;

impl<T, E> Try<T, ResultResidual<E>> for Result<T, E> {
  func branch(self: Result<T, E>) -> ControlFlow<ResultResidual<E>, T>;
}

impl<T, E> FromResidual<ResultResidual<E>> for Result<T, E>;
```

The marker types live in `core::try_residual` and are re-exported as
`std::try_residual`:

```seal
public enum OptionResidual {
  Missing,
}

public enum ResultResidual<E> {
  Err(E),
}
```

`Option` propagates only into another `Option`; `Result` propagates only into
a `Result` with the same error type. There is no implicit error conversion. The
explicit bridges are inherent methods:

```seal
impl<T> Option<T> {
  public func ok_or<E>(self: Option<T>, error: E) -> Result<T, E>;
}

impl<T, E> Result<T, E> {
  public func map_err<F, G: Fn(E) -> F>(self: Result<T, E>, f: G) -> Result<T, F>;
  public func ok(self: Result<T, E>) -> Option<T>;
}
```

`ok_or` moves the option and supplies the error for `Option::None`. `map_err`
moves the result and maps only `Result::Err`; the mapping function does not run
for `Result::Ok`. `ok` discards the error and drops it when the result is
`Result::Err`.

`?` evaluates its operand once, calls `branch` by value, and either continues
with the `ControlFlow::Continue` payload or calls `from_residual` with the
`ControlFlow::Break` marker and returns early. The early return runs the same
scope drops as a written `return`, and `?` inside a closure exits that closure,
not the enclosing function. `?` is not supported as a `main`, test, or benchmark
return path; put the fallible work in a helper that returns the carrier. A
constant context cannot use `?` (`E3113`). Selection and diagnostic codes are
specified in
[`../spec/static-semantics.md`](../spec/static-semantics.md#s75-postfix-propagation).

```seal
func parse(value: i32) -> Result<i32, i32> {
  if value < 0 { Result::Err(value) } else { Result::Ok(value) }
}

func required(value: Option<i32>) -> Result<i32, i32> {
  let number = value.ok_or(9)?;
  Result::Ok(number)
}

func doubled(value: i32) -> Result<i32, i32> {
  let number = parse(value)?;
  Result::Ok(number * 2)
}

func optional(value: Result<i32, i32>) -> Option<i32> {
  value.ok()
}
```

## Strings

`core::str` owns the borrowed `str` surface. It exposes inherent methods for
substrings, UTF-8 scalar decoding, iteration, search, splitting, trimming, and
ASCII case comparison; `std::str` is a re-export of the same module, so both
paths name the same functions.

```seal
func main() -> i32 {
  let text: *str = "a🦀é";
  let crab = text.get(1, 5);
  let separator = text.find("🦀");
  let words = " one\ttwo ".trim().split_whitespace();
  0
}
```

All indices are byte offsets, and every returned view borrows its source. The
core operations are:

- `len`, `is_empty`, `is_char_boundary`, and `char_at` for scalar boundaries;
- `slice` (panics on an invalid range) and `get` (returns
  `Option<*str>` instead);
- `split_at`, `as_bytes`, `bytes`, `chars`, and `char_indices`;
- `starts_with`, `ends_with`, `contains`, and `find`; search is Two-Way with a
  worst-case `O(n + m)` bound;
- `split`, `split_once`, `lines`, and `split_whitespace`;
- `trim`, `trim_start`, and `trim_end` over Unicode whitespace;
- `eq_ignore_ascii_case`.

`from_utf8(*[u8]) -> Option<*str>` validates external bytes in place and returns
a borrowing view; `from_utf8_unchecked` is an `unsafe func` for bytes the caller
already validated. Neither constructor allocates. The full byte-index,
panic-message, empty-pattern, and line-ending rules live in
[`../types.md#string-methods`](../types.md#string-methods). The raw-pointer
`as_str` reinterpretation and its distinction from the safe constructor are in
[`raw-pointers.md`](raw-pointers.md#raw-string-pointers).

## Memory utilities

`core::mem` is the compiler-backed memory module. Its public surface is ordinary
Seal source: a function whose ownership effect has no source syntax calls a
private `core`-only intrinsic, while callers see a safe function. The module
exposes `forget`, the dropless wrapper `ManuallyDrop<T>`, and the
uninitialized-storage type `MaybeUninit<T>`; all three build on the same
compiler boundary.

### `forget`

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
[`../memory-model.md`](../memory-model.md) (D27), and
[`examples/054_mem_forget.sl`](../../examples/054_mem_forget.sl) is a runnable
program with the destructor and `Copy` results asserted.

### `ManuallyDrop`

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

Currently `T` must be `Sized`. The `?Sized` form requires an unsized last field
and depends on the language's DST support, which is not implemented yet. This is
a deliberate temporary limitation, not a property of the `ManuallyDrop`
contract; it will be removed together with unsized fields.

### `MaybeUninit`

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

## Non-null pointers

`core::ptr` declares `NonNull<T: ?Sized>`, a private-field wrapper around
`*raw mut T` whose data word is never null. `std::ptr::NonNull` is the same
nominal type re-exported by the hosted package. The wrapper is not in the
prelude; import it explicitly from either path.

The safe constructor rejects null and returns an `Option`:

```seal
use std::ptr::NonNull;

func main() -> i32 {
  let mut value = 41;
  let mut pointer = match NonNull::new(&mut value as *raw mut i32) {
    Option::Some(pointer) => pointer,
    Option::None => {
      return 1;
    }
  };

  unsafe { *pointer.as_mut() = 42; }
  if value != 42 { return 2; }
  0
}
```

The complete surface is `new`, `new_unchecked`, `as_ptr`, `as_ref`, and
`as_mut`. `new` is safe; `new_unchecked` and the two view methods are
`unsafe func` operations. `as_ptr` returns the stored raw pointer, while
`as_ref` and `as_mut` use `raw_view` and therefore carry no owner loan. The
wrapper is `Copy` for every pointee, keeps the thin or fat pointer shape, never
owns the pointee, and runs no destructor. It removes only the null obligation:
alignment, initialization, lifetime, and aliasing remain the caller's contract.
`Option<NonNull<T>>` has no promised niche layout, and no allocation is
involved. The raw-pointer guide covers the safety contract in
[`raw-pointers.md#non-null-pointers`](raw-pointers.md#non-null-pointers).

## Allocation

Heap allocation is hosted-only and explicit. A package reaches the allocator
as `std::alloc` only in `stdlib = "std"` mode; `core`, `--no-stdlib`, and a
`runtime = "none"` target have no allocation module to import. Nothing in the
language allocates implicitly, and the allocator does not special-case `?`:
fallible allocation results are ordinary `Result` values, so they propagate with
`?` or are matched explicitly.

`std::alloc` has three layers:

- `Layout` and `LayoutError` validate a size and alignment before any call
  reaches the runtime. `Layout::new::<T>()` is infallible; `Layout::array` uses
  checked multiplication; `from_size_align` rejects a zero or non-power-of-two
  alignment and a rounded size above the portable maximum object size.
- `alloc`, `alloc_zeroed`, `realloc`, and `dealloc` are `unsafe` raw functions.
  They return `Result<_, AllocError>` (except `dealloc`) and never turn `NULL`
  into a successful pointer. `realloc` requires `new_size > 0`, preserves the
  prefix and alignment, and leaves the old block valid when it fails.
  `dealloc` accepts the exact layout that created the current pointer and is a
  no-op for a null pointer or zero size.
- `RawBuffer` is the safe, non-`Copy` owner of one untyped block. It stores the
  exact layout, preserves its bytes and layout on a failed resize, and releases
  the block exactly once on `drop`. `as_ptr` exposes a raw pointer, so every
  dereference remains `unsafe`, and the pointer is invalid after `resize`,
  `drop`, or moving the owner.

```seal
use std::alloc::Layout;
use std::alloc::RawBuffer;

func main() -> i32 {
  let layout = match Layout::from_size_align(8, 8) {
    Result::Ok(layout) => layout,
    Result::Err(_) => {
      return 1;
    }
  };
  let mut buffer = match RawBuffer::new(layout) {
    Result::Ok(buffer) => buffer,
    Result::Err(_) => {
      return 2;
    }
  };

  unsafe { *buffer.as_ptr() = 7; }
  match buffer.resize(16) {
    Result::Ok(_) => {}
    Result::Err(_) => {
      return 3;
    }
  }
  unsafe {
    if *buffer.as_ptr() != 7 {
      return 4;
    }
  }

  drop(buffer);
  0
}
```

A zero-size `alloc` returns the runtime's non-null dangling pointer, which must
never be dereferenced; `RawBuffer` normalizes an empty block to a null pointer
with capacity zero. The two forms are intentionally different: the raw
functions mirror the runtime ABI, while the owner presents a clearer empty
value. Neither form permits passing a Seal block to C `free`; the matching
`dealloc` or `RawBuffer::drop` is the only release path. `RawBuffer` owns bytes,
not typed values, so it exposes no safe typed view and no container. Future
`Box<T>`, `Vec<T>`, and `String` wrappers will keep their allocation private
and use the compiler's `owned_view` primitive for `as_ref`, `as_slice`, and
`as_str`, so those methods can return checked references without exposing a raw
pointer to safe code.

## Paths and identity

`core` exposes its `root`, `option`, `result`, `try_residual`, `str`, `ptr`, `mem`,
and `prelude` modules. `std` re-exports `core::option`, `core::result`,
`core::try_residual`, `core::str`, `core::ptr`, and `core::mem` from its root,
and exposes `alloc` as its own module, so these paths all name the same canonical
declarations:

```seal
core::option::Option<T>
core::result::Result<T, E>
core::try_residual::OptionResidual
core::try_residual::ResultResidual<E>
core::str::from_utf8
core::ptr::NonNull<T>
core::mem::forget
core::mem::ManuallyDrop<T>
core::mem::MaybeUninit<T>
std::option::Option<T>
std::result::Result<T, E>
std::try_residual::OptionResidual
std::try_residual::ResultResidual<E>
std::str::from_utf8
std::ptr::NonNull<T>
std::mem::forget
std::mem::ManuallyDrop<T>
std::mem::MaybeUninit<T>
std::alloc::Layout
std::alloc::RawBuffer
```

The prelude aliases are canonical too:

```seal
core::prelude::Option<T>
core::prelude::Result<T, E>
std::prelude::Option<T>
std::prelude::Result<T, E>
```

A value of `core::option::Option<i32>` can be returned as
`std::option::Option<i32>` without a conversion, and the same holds for
`Result`. Re-exports are aliases, not new nominal types.

Explicit imports remain valid and take precedence over the prelude:

```seal
use core::option::Option;
use std::result::Result;
```

Importing the same name that the prelude provides is not a collision. The
import wins, and an unused import that only shadows a prelude name still
produces the usual unused-import warning.

## Prelude

`core::prelude` re-exports `Option` and `Result`. `std::prelude` re-exports the
same two names through `core`. `NonNull` is not a prelude name. A package with
`implicit-prelude = true` (the default) can therefore write `Option` and
`Result` without an import in both `std` and `core` modes:

```seal
func main() -> i32 {
  let value = Option::Some(1); // no `use` in std or core mode
  0
}
```

`implicit-prelude = false` and `--no-prelude` remove those implicit names while
keeping the library dependency. With `stdlib = "none"` or `--no-stdlib`, bare
`Option` and `Result` are unresolved unless the file declares or imports them.

## std as a facade

`std` is not a second copy of the core types. Its root re-exports the modules:

```seal
// std/src/lib.sl
public use core::option as option;
public use core::result as result;
public use core::try_residual as try_residual;
public use core::str as str;
public use core::ptr as ptr;
public use core::mem as mem;
```

Its prelude re-exports the item aliases:

```seal
// std/src/prelude.sl
module prelude;

public use core::option::Option;
public use core::result::Result;
```

This keeps one definition of `Option` and `Result` in the program, whether a
file reaches them through `core`, `std`, or the prelude. It also keeps the
bootstrap honest: `core` and `std` select `stdlib = "none"` and
`implicit-prelude = false`, so neither library injects itself.

## Examples

- [`examples/052_strings.sl`](../../examples/052_strings.sl) is a self-contained
  program over the primitive string operations, including a checked UTF-8
  constructor.
- [`examples/057_non_null.sl`](../../examples/057_non_null.sl) is a
  self-contained `NonNull` program over null rejection, copying, both
  constructors, and thin and fat pointees.
- [`examples/060_try_operator.sl`](../../examples/060_try_operator.sl) exercises
  `?` on `Option` and `Result`, nested propagation, and the `ok_or`, `map_err`,
  and `ok` conversions.
- [`examples/stdlib`](../../examples/stdlib/) selects `std`, uses the hosted
  prelude, and exercises the `core::str`, `core::ptr`, and `core::mem` surfaces
  from its main program and tests.
- [`examples/core-only`](../../examples/core-only/) selects `core` and uses the
  same names without the hosted package.

Both projects run with `seal run --bin <name> --project .` and test `Some`,
`None`, `Ok`, `Err`, canonical propagation, and the explicit conversions with
`seal test --project .`. `--bin` selects the program when the package also has
test targets.
