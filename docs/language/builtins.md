# Control-flow and introspection built-ins

Status: implemented in the current language version.

Seal provides fourteen built-in expressions beyond `len`, `drop`, and `assert`:

| Built-in | Result | Availability |
|----------|--------|--------------|
| `location()` | `core::source::Location` | every build |
| `module_path()` | `*str` | every build |
| `panic(message)` | `!` | every build |
| `exit(code)` | `!` | every build |
| `assert_eq(left, right[, message])` | `()` | `cfg(test)` and `cfg(bench)` |
| `assert_ne(left, right[, message])` | `()` | `cfg(test)` and `cfg(bench)` |
| `type_name::<T>()` | `*str` | every build |
| `type_of(value)` | `*str` | every build |
| `size_of::<T>()` | `usize` | every build |
| `align_of::<T>()` | `usize` | every build |
| `size_of_val(value)` | `usize` | every build |
| `align_of_val(value)` | `usize` | every build |
| `needs_drop::<T>()` | `bool` | every build |
| `offset_of::<T>(field.path)` | `usize` | every build |

All of them are expressions, not functions. A user function or a local binding
with the same name shadows the built-in, exactly like `len`, `drop`, and
`assert`. Calls use ordinary argument syntax; the type-taking forms use the
ordinary turbofish syntax.

## 1. `panic(message)`

`panic` takes one `*str` value, reports it to standard error, and terminates the
process with status `101`. It never returns, so its type is `!` and it fits any
expression position, including the tail of a function with a non-unit result:

```seal
func load() -> i32 {
  let reason: *str = "configuration is missing";
  panic(reason)
}
```

A hosted target writes one line:

```text
panic: configuration is missing at src/lib.sl:3:3
```

The location is the span of the call. Panic never unwinds, never allocates, and
never runs implicit cleanup. Run destructors with `drop` before panicking when
their effects matter. A `runtime = "none"` target has no reporting runtime, so
the call lowers to a trap instead of writing a message; the process still does
not continue.

The message is not required to be a literal, so a computed `*str` is accepted:

```seal
let code = 7;
let reason = if code > 0 { "positive" } else { "non-positive" };
panic(reason);
```

A non-`*str` operand is `E3001`. The wrong number of arguments is `E3008`, and
explicit type arguments on this non-generic built-in are `E2053`.

## 2. `exit(code)`

`exit` takes one `i32` status and terminates the process immediately:

```seal
func stop() -> i32 {
  let status = 7;
  exit(status)
}
```

It does not return and has type `!`. Like `panic`, it performs no implicit
cleanup: call `drop(value)` first if a destructor must run. On a hosted target
the runtime uses the process-exit primitive directly; a freestanding target
calls the `exit` implementation supplied by the freestanding link. The status is
the exact `i32` value supplied, although POSIX shells expose only its low eight
bits.

Any integer type that is not `i32` is `E3001`; convert explicitly when needed.
The wrong number of arguments is `E3008`.

## 3. `assert_eq` and `assert_ne`

The equality assertions are available only in test and benchmark builds, like
`assert`. Using either in a normal build is `E8105`.

```seal
@test
func arithmetic_works() {
  assert_eq(2 + 2, 4);
  assert_ne(2 + 2, 5, "addition changed");
}
```

Both operands are checked with the ordinary equality rules and must have the
same supported type. The comparison reads its operands; it does not move them,
so both owners remain responsible for dropping their values. On success the
call produces `()`. On failure it reaches the ordinary panic path with the call
site and the optional message:

```text
FAIL arithmetic_works
     panic: assertion `left == right` failed at src/lib.sl:2:3
```

The default message names the failing operator. The optional third argument
must be a string literal; a non-literal message is `E8106`. Two or three
arguments are required, and any other count is `E3008`.

`assert_eq` is exactly `left == right` and `assert_ne` is exactly `left !=
right`; see the equality section in [`types.md`](../types.md) for the supported
types. There is no debug formatting of the operands, so a failed assertion
reports the message and source location without allocating.

## 4. Type introspection

The six type queries answer static questions at compile time. The two
value-layout queries read the same target layout, but take an evaluated pointer
so unsized values can supply their runtime metadata. Neither allocates.
`type_name` and `type_of` materialize an interned string constant; `size_of`
and `align_of` produce an integer constant; `needs_drop` produces a boolean
constant; and `offset_of` produces a byte offset.

### `type_name::<T>()`

```seal
let integer = type_name::<i32>();          // "i32"
let array = type_name::<[u8; 4]>();        // "[u8; 4]"
let pointer = type_name::<*mut bool>();    // "*mut bool"
let named = type_name::<Pair<i32, u8>>();  // "Pair<i32, u8>"
```

The name uses the same source spelling as compiler diagnostics. A type
parameter is substituted before the name is produced, so a generic function
reports the concrete type of each instantiation:

```seal
func label<T>() -> *str {
  type_name::<T>()
}

let name = label::<u64>(); // "u64"
```

The type argument is required: omitting it is `E2052`. Value arguments are
rejected with `E3008`. Unsized types such as `str`, `[T]`, and `dyn Trait` are
accepted because only their name is needed.

### `type_of(value)`

```seal
let value = 42;
let name = type_of(value); // "i32"
```

`type_of` reports the static type the compiler assigned to its operand. The
operand is checked and evaluated for its effects but is read without being
moved, like an equality operand. A non-`Copy` value therefore remains usable:

```seal
let token = Token { tag: 7 };
let name = type_of(token); // "Token"
drop(token);                // still valid
```

The operand's type is exactly the type the compiler assigned to the value
expression. `type_of` takes no type arguments and exactly one value argument; a
type argument is `E2053`, and a wrong value count is `E3008`.

### `size_of::<T>()` and `align_of::<T>()`

```seal
let size = size_of::<u64>();     // 8
let align = align_of::<Mixed>(); // 8
```

Both return `usize` and use the target layout, including the target pointer
width for `isize`, `usize`, and references. They follow the same layout rules
as storage, so `size_of` and `align_of` agree with field offsets and allocation
sizes.

The queried type must be sized. `size_of::<str>()`, `align_of::<[T]>()`,
`align_of::<dyn Trait>()`, and `size_of::<S<[T]>>()` for a custom DST are
rejected with `E3010`; a type whose array size exceeds the target address space
is `E3023`. A concrete aggregate is valid even when it is generic, and a type
parameter is substituted per instantiation. A custom DST has no single
type-level size, so its value queries use `size_of_val`/`align_of_val`.

### `size_of_val(value)` and `align_of_val(value)`

`size_of_val` and `align_of_val` return `usize` for the value reached through a
reference or raw pointer. [`examples/063_size_of_val.sl`](../../../examples/063_size_of_val.sl)
is a runnable tour of the supported cases:

```seal
let value = 1u64;
size_of_val(&value); // 8

let values = [1u32, 2, 3];
let slice: *[u32] = &values;
size_of_val(slice);  // 12

let text: *str = "seal";
size_of_val(text);   // 4
align_of_val(text);  // 1
```

For a sized pointee, both queries equal `size_of::<T>()` and `align_of::<T>()`
and may be folded during constant evaluation. For an unsized pointee, the
pointer's metadata supplies the answer:

| Pointee | Size | Alignment |
|---------|------|-----------|
| `[T]` | length × `size_of::<T>()` | `align_of::<T>()` |
| `str` | byte length | `1` |
| `dyn Trait` | concrete size from the vtable | concrete alignment from the vtable |
| custom DST `S<Tail>` | prefix formula with the tail's runtime size | prefix formula with the tail's runtime alignment |

Empty slices and strings keep their alignment and report size zero. A custom
DST's tail offset is rounded to the tail alignment, and a `dyn` tail reads both
answers from the concrete vtable. The operand
must be a reference or raw pointer; a bare value is `E3118`. Opaque types and C
function signatures are also rejected with `E3118` because C owns their layout.
A type argument is `E2053`, and a wrong argument count is `E3008`.

### `needs_drop::<T>()`

`needs_drop` reports whether dropping a value of `T` runs any destructor or
drop glue. [`examples/062_needs_drop.sl`](../../../examples/062_needs_drop.sl)
is a runnable tour of the query:

```seal
needs_drop::<u64>()          // false
needs_drop::<*mut Handle>()  // false
needs_drop::<Handle>()       // true when Handle implements Drop
needs_drop::<(u8, Handle)>() // true: a tuple propagates from its fields
```

Arrays and tuples propagate from their elements. Scalars and references are
`false`; `str` is `false`; a slice propagates from its element; a trait object
is `true` because its vtable owns the drop decision. A custom DST is `true`
when its declared destructor, any prefix field, or its tail needs drop.
`ManuallyDrop<T>` and `MaybeUninit<T>` are `false` because they never run the
wrapped destructor; a union without a declared `Drop` implementation is also
`false`.

In a generic function the answer is resolved for each concrete instantiation.
The query needs no layout, so unsized types are accepted. A missing type
argument is `E2052`, and value arguments are rejected with `E3008`.

### `offset_of::<T>(field.path)`

`offset_of` reports the byte offset of a field from the beginning of `T`.
[`examples/061_offset_of.sl`](../../../examples/061_offset_of.sl) is a runnable
tour of the supported paths:

```seal
struct Header {
  tag: u8,
  length: u64,
}

struct Packet {
  header: Header,
  payload: u32,
}

let tag = offset_of::<Header>(tag);                 // 0
let length = offset_of::<Header>(length);           // 8
let payload = offset_of::<Packet>(payload);         // 16
let nested = offset_of::<Packet>(header.length);    // 8
let tuple_element = offset_of::<(u8, u32)>(1);      // 4
```

The selector is a field path, not a value expression. It starts with a field
name and continues with `.` for nested named or tuple fields. A tuple element
may also be selected by a bare integer, so
`offset_of::<(u8, u32)>(1)` selects element 1. Array indices are not part of a
field path and are rejected with `E3117`. Structs, unions, and tuples are
supported; every union field reports offset zero. An enum has no fields outside
its variants, so selecting one directly is rejected with `E3015`.

The field must be visible at the call site, exactly as in a normal field access.
The result is a compile-time constant and follows the target layout, including
pointer width and padding, and the tail's runtime offset is never guessed. A
generic query records the field path and applies the layout after instantiation,
so `offset_of::<Pair<T>>(tail)` reports the offset for each concrete `T`.

The container may be a custom DST when the selected field is a sized prefix
field; the offset is then static and independent of the tail. Selecting the
unsized tail is `E3122`, because a `dyn` tail's offset comes from the vtable and
a relaxed tail's alignment is not known at the declaration. A sized container
that overflows the address space is `E3023`. A missing field is `E2007`, and an
out-of-bounds tuple index is `E3036`.

### Compile-time evaluation

The six type queries are constants. The value-layout queries are also constant
when their pointer operand and metadata are known, so all eight may appear in a
`const` or `static` initializer:

```seal
const INTEGER_NAME: *str = type_name::<i32>();
const POINTER_SIZE: usize = size_of::<*mut u8>();
const HEADER_NEEDS_DROP: bool = needs_drop::<Header>();
const HEADER_LENGTH: usize = offset_of::<Header>(length);
const TEXT_BYTES: usize = size_of_val("seal");
static WORD: u64 = 0;
const WORD_SIZE: usize = size_of_val(&WORD);

@test
func layout_is_stable() {
  assert_eq(POINTER_SIZE, size_of::<usize>());
  assert_eq(INTEGER_NAME, "i32");
}
```

`panic` and `exit` cannot complete constant evaluation. A compile-time path that
reaches either reports `E4027`, because a constant must produce a value without
ending the compiler process.

## 5. Source position and module path

The source queries report where a call was written. Both are compiler-backed
functions in `core::source`:

```seal
use core::source::location;
use core::source::module_path;

func report() {
  let here = location();
  let package = module_path();
  let _ = here;
  let _ = package;
}
```

`location()` returns `core::source::Location`:

```seal
public struct Location {
  public file: *str,
  public line: u32,
  public column: u32,
}
```

`file` is the displayed path of the source file, `line` and `column` are
one-based, and the column points at the call expression. The values are
resolved by the compiler, so no file or line table is read at run time.

`module_path()` returns the invocation's package name followed by its module
path, joined with `::`. An item in the package root reports the package name
alone, as in `my_app`; an item in module `db` reports `my_app::db`.

Inside a macro expansion both queries report the invocation, not the macro
definition. A call generated from the caller's tokens keeps the caller's
module and position, which is what makes a macro-based log or panic name the
user's call site.

Both functions are shadowable by a user item, like the other built-ins. They
take no arguments and are not generic, so a value argument is `E3008` and an
explicit type argument is `E2053`.
