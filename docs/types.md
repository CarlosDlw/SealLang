# Seal types

Status: accepted. This document is the reference for every type the compiler
knows, the properties later phases query, and the layout code generation relies
on. The semantic representation lives in `seal-ty`; sizes, alignments, and field
offsets are computed by `seal-layout`. The ownership rules behind these types are
decided in [`memory-model.md`](memory-model.md).

## Type list

Sizes and alignments are for a 64-bit target. `isize`, `usize`, and every
reference follow the target pointer width — 4 bytes on a 32-bit target — while
`*str` and a trait-object pointer are always two words.

| Type | Spelling | Size (bytes) | Align | `Copy` | `Sized` | Destructor |
|------|----------|-------------:|------:|:------:|:-------:|:----------:|
| Boolean | `bool` | 1 | 1 | yes | yes | no |
| Character | `char` | 4 | 4 | yes | yes | no |
| Signed integer | `i8` | 1 | 1 | yes | yes | no |
| | `i16` | 2 | 2 | yes | yes | no |
| | `i32` | 4 | 4 | yes | yes | no |
| | `i64` | 8 | 8 | yes | yes | no |
| | `i128` | 16 | 16 | yes | yes | no |
| | `isize` | pointer | pointer | yes | yes | no |
| Unsigned integer | `u8` | 1 | 1 | yes | yes | no |
| | `u16` | 2 | 2 | yes | yes | no |
| | `u32` | 4 | 4 | yes | yes | no |
| | `u64` | 8 | 8 | yes | yes | no |
| | `u128` | 16 | 16 | yes | yes | no |
| | `usize` | pointer | pointer | yes | yes | no |
| Float | `f32` | 4 | 4 | yes | yes | no |
| | `f64` | 8 | 8 | yes | yes | no |
| Shared reference | `*T` | pointer | pointer | yes | yes | no |
| Exclusive reference | `*mut T` | pointer | pointer | yes | yes | no |
| String reference | `*str` | 2 × pointer | pointer | yes | yes | no |
| String pointee | `str` | unsized | unsized | no | no | no |
| Slice reference | `*[T]`, `*mut [T]` | 2 × pointer | pointer | yes | yes | no |
| Slice pointee | `[T]` | unsized | unsized | no | no | no |
| Trait-object reference | `*dyn Trait`, `*mut dyn Trait` | 2 × pointer | pointer | yes | yes | no |
| Trait-object pointee | `dyn Trait` | unsized | unsized | no | no | no |
| Raw pointer | `*raw T`, `*raw mut T` | pointer | pointer | yes | yes | no |
| Raw string pointer | `*raw str`, `*raw mut str` | 2 × pointer | pointer | yes | yes | no |
| Raw slice pointer | `*raw [T]`, `*raw mut [T]` | 2 × pointer | pointer | yes | yes | no |
| Raw trait-object pointer | `*raw dyn Trait`, `*raw mut dyn Trait` | 2 × pointer | pointer | yes | yes | no |
| Raw custom DST pointer | `*raw S<Tail>`, `*raw mut S<Tail>` | 2 × pointer | pointer | yes | yes | no |
| C function signature | not written alone | unsized | unsized | no | no | no |
| C function pointer | `*raw extern "c" func(...) -> R` | pointer | pointer | yes | yes | no |
| Seal function pointer | `func(...) -> R`, `unsafe func(...) -> R` | pointer | pointer | yes | yes | no |
| Closure | inferred, not nameable | computed | computed | structural | yes | no |
| Aggregate | `S` | computed | computed | no | yes, if every field is | no |
| Custom DST | `S<Tail>` with a trailing unsized field | metadata-dependent | metadata-dependent | no | no | no |
| Custom DST reference | `*S<Tail>`, `*mut S<Tail>` | 2 × pointer | pointer | yes | yes | no |
| C-layout aggregate | `extern struct S` | computed | computed | opt-in | yes, if every field is | opt-in |
| Opaque type | `extern type T`, `c_void` | unsized | unsized | no | no | no |
| Enum | `E` | computed | computed | no | yes, if every variant field is | no |
| Union | `union U` | computed | computed | opt-in | yes, if every field is | opt-in |
| Tuple | `(T, U)`, `(T,)` | computed | computed | yes, if every element is | yes, if every element is | no |
| Array | `[T; N]` | N × size(T) | align(T) | yes, if `T` is | yes, if `T` is | no |
| Unit | `()` | 0 | 1 | yes | yes | no |
| Never | not writable | 0 | 1 | yes | yes | no |
| Error | internal | 0 | 1 | yes | yes | no |
| Inference variable | internal | unknown | unknown | no | no | no |
| Type parameter | `T` | after instantiation | after instantiation | by bound | yes | no |

The type introspection built-ins `type_name`, `type_of`, `size_of`, and
`align_of` report these names, sizes, and alignments; their rules are in
[`language/builtins.md`](language/builtins.md).

The C scalar names described under [C scalar types](#c-scalar-types) are
transparent aliases of the integer and float types above. Their width and
signedness come from the target's C ABI, so `c_int` is `i32` everywhere and
`c_long` is `i64` on LP64 targets and `i32` on 64-bit Windows.

A type runs a destructor when it declares `impl Drop`; otherwise it inherits
destructors from its fields or elements. Scalars, references, `str`, `()`, and
`!` are trivially disposable, so dropping them runs nothing. A `static` is never
dropped, and constant evaluation rejects a drop that would run a destructor
(`E4028`).

## Type aliases

A type alias is a transparent name for a type:

```seal
type Score = i32;
type Pair<T> = (T, T);
type PointAlias = Point;
```

An alias has no entry of its own in the type table above. After substituting its
type arguments, every use is the target type, with the same size, alignment,
`Copy`/`Sized` properties, destructor, layout, trait implementations, and ABI.
`type PointAlias = Point;` can therefore be used in `PointAlias { ... }`,
`PointAlias::new()`, and struct patterns exactly like `Point`.

Aliases are file-scope items and share the type namespace with structs, enums,
opaque types, and traits. They accept visibility, `cfg`, `deprecated(...)`, and
the `@cfg`/`@deprecated` attribute spellings, but not `@test` or `@bench`
(`E2120`), `export`, or `unsafe`. A bound on an alias parameter is rejected
(`E2096`), and an expansion cycle is rejected (`E2095`).

## Generic types

A generic declaration introduces type parameters, const parameters, or both,
and is checked once against those parameters treated as rigid values or types.
Every use instantiates it with concrete arguments, and code generation emits
one instance per reachable `(definition, arguments)` pair.

### Declarations and bounds

```seal
struct Pair<T, U> {
  first: T,
  second: U,
}

func read<T, U>(value: *T) -> U where T: Convert<U> {
  value.convert()
}

trait Convert<T> {
  func convert(self: *Self) -> T;
}

impl<T: Copy> Convert<T> for Labeled<T> {
  func convert(self: *Labeled<T>) -> T {
    (*self).label
  }
}
```

- Parameters are declared as `<T, U: Bound>` after an item, impl, or method
  name. A `where` clause after the header declares the same bounds.
- A const parameter is written `const N: usize` in the same ordered list.
  Its type must be a concrete scalar: an integer type, `usize`, `bool`, or
  `char`. A const argument is a scalar literal (an integer, a signed literal
  such as `-3`, `true`/`false`, or a character), a bare const parameter name,
  or a braced constant expression `{ ... }` evaluated in a constant context.
  Type and const parameters mix in declaration order, and a duplicate name
  across either kind is `E2051`.
- A struct, enum, union, trait, or type alias may give a trailing parameter a
  default: `struct Pair<T, U = i32>` or `struct Buffer<const N: usize = 3>`.
  Defaults must form a suffix across the whole list (`T, U = i32` is legal;
  `T = i32, U` is not), may name only earlier parameters (including earlier
  const parameters), and may use `Self` in a trait. Functions, methods, and
  impls cannot declare one (`E3119`). A default is lowered in the declaration's
  scope and must satisfy the parameter's bounds or scalar type there (`E3120`);
  a cyclic expansion is `E3119`. A default on a public declaration must name a
  type consumers can name (`E3121`). A missing const argument is `E3156`, a
  supplied argument of the wrong kind is `E3157`, and a const argument of the
  wrong scalar type is `E3155`.
- Bounds are `Sized`/`?Sized`, `Copy` (structural, checked against the concrete
  type), or a trait reference such as `Convert<U>` (closed-world: the program
  must contain one matching impl). `?Sized` lets a parameter accept `str`, slices,
  and trait objects behind a pointer; it never makes the value storable, because
  it relaxes only the pointer's metadata. An opaque `extern type` may be named
  as a type argument, but the instantiation is rejected (`E3108`) when a safe
  `*T` or `*mut T` would point at it; a `*raw T` stays legal.
- `Self` is the implicit first parameter of a trait and the concrete self type
  in an impl; it is rejected in a free function. Inside an impl of a struct,
  enum, or union, `Self` also names that concrete aggregate in construction and
  patterns (`Self { ... }`, `Self::Variant`, `Self::Variant(...)`,
  `Self::Variant { ... }`), and `Self::NAME` / `Self::func(...)` access
  associated constants and functions; generic arguments and regions come from
  the impl header. Construction or patterns where no concrete aggregate exists
  are `E2128`, `Self` outside a trait or impl is `E2059`, and `Self<T>` is
  `E2053`.
- A method inside an impl or trait inherits its parent's parameters; it may
  declare its own after them.
- Type parameters are `Sized` by default. `?Sized` relaxes that requirement;
  an explicit `Sized` bound or a `Copy` bound makes it sized again. Const
  parameters have no bounds. There is no specialization. A trait may declare
  an associated type, however: it is a type chosen per implementation, not a
  parameter, and it is named as `T::Item` or `<T as Trait>::Item` (see
  [`language/associated-types.md`](language/associated-types.md)).

### Inference and explicit arguments

- A type annotation must supply every argument without a default. Trailing
  defaults are filled: with `struct Pair<T, U = i32>`, `Pair<bool>` means
  `Pair<bool, i32>`, and a bare `Pair` is still an error because `T` has no
  default. A missing argument without a default and an extra argument are both
  `E2052`.
- A trait object cannot omit an argument whose default names `Self`, because the
  object has no concrete self type; writing that argument explicitly is
  required, as in `*dyn Add<Point>` (`E3119`).
- An expression may omit arguments; they are inferred from argument types,
  struct field initializers, an enum variant payload, the receiver type, and the
  expected return or binding type. Inference runs both directions, so
  `let x: i32 = make();` instantiates `make<T>` with `i32`.
- Turbofish makes an argument explicit: `identity::<i32>(value)`,
  `Pair::<i32, bool> { … }`, `Option::<i32>::None`, `value.method::<u8>(…)`. On a
  struct literal, enum variant, associated function, or alias constructor, a
  written list may omit trailing defaults: `Pair::<bool> { … }` and
  `Pair::<bool>::new(…)` mean `Pair<bool, i32>`.
- A bare expression path writes no turbofish and still infers every argument
  from fields, payloads, arguments, receivers, and the expected type. A default
  is not consulted as an inference fallback: `Pair { … }` and `Pair::new(…)`
  infer `U` like any other parameter.
- Function and method turbofish still spell every declared argument; those
  declarations cannot have defaults.
- If no source determines a parameter, the program is rejected naming it; it is
  never defaulted or erased.

### Layout and cost

Each instantiation is a distinct concrete type. `Pair<i32, bool>` and
`Pair<u8, i32>` have their own field types, sizes, alignments, and offsets;
`Option<Pair<i32, bool>>` gets a payload sized for that pair. Recursion must go
through a reference (`*Node<T>` or an enum holding one), so every layout stays
finite. Type arguments have no runtime representation: they cost nothing at run
time and are not stored in the value.

A pointer to a relaxed parameter has no single layout. `*T` is one word when the
instance supplies a sized argument and two words when it supplies `str`, a
slice, a trait object, or a custom DST, so the instance decides the size,
alignment, and ABI.
The generic body never guesses: `size_of::<*T>()` and `align_of::<*T>()` are
per-instance constants, `size_of::<T>()` stays rejected (`E3010`), and a layout
that only overflows the target address space after substitution is `E3023`.
Every other pre-instantiation query that would need the size returns
`LayoutError::Dependent` instead of a word count.

The costs are compile time and binary size. Every reachable instance is emitted
once, a generic call resolves to a direct call, and no allocation, boxing, or
dictionary is introduced. A trait object is the separate opt-in dynamic path:
its vtable is built at compile time for the concrete instance and adds no
runtime allocation. Monomorphization is bounded: a recursive instantiation chain
deeper than 64 (`E7001`) or more than 4096 distinct instances (`E7004`) is rejected
with the instance chain. As a reference measurement, the five generic examples
link to about 16 KiB each at `-O2` on 64-bit Linux, and a stress program with
100 distinct instances stays under 1 MiB; the test suite enforces that bound.

### Compatibility with non-generic code

Generics are additive. A program without type parameters keeps its symbols
(`seal.<name>` and `seal.<Type>.<name>`), ABI, layouts, diagnostics, and
output; no instance suffix is added and no extra MIR body or LLVM function is
emitted. A generic definition that is never instantiated is not emitted at all.
Existing non-generic code needs no migration; adding a type parameter changes
only that item's symbol, which is internal to one compilation.

## Function types and closures

A Seal function pointer is written `func(A, B) -> R`; the result may be omitted
for `()`. It is a sized, `Copy`, one-word value with no destructor, no null
value, no equality, and no casts to or from integers or raw pointers. `unsafe`
is part of the type, and calling an `unsafe func` value requires an `unsafe`
block. These are the internal Seal ABI, never the C ABI; a C signature is a
separate `FnSig` type behind `*raw`.

`FnPtrDef` is interned by its ordered parameters, result, and safety marker, so
two spellings of the same signature share one `TyId`. Function items coerce to
the matching pointer type. A capture-free closure coerces too, through an
internal trampoline; a closure with captures is rejected (`E3098`). Safe
functions convert to safe or unsafe pointers, but unsafe pointers never convert
back to safe ones.

A closure is represented as a synthetic nominal aggregate whose fields are its
captures, plus a lifted body. The type is anonymous and cannot be written, but
it behaves like any other `Adt`: it is `Sized`, it is `Copy` exactly when every
field is, and it needs no destructor of its own because the environment drops
its fields. A shared capture stores `*T`; an exclusive capture stores `*mut T`
and makes the closure non-`Copy`; a `move` capture stores the value. The kind
(`Fn`, `FnMut`, or `FnOnce`) is a property of the closure, not of its layout.

The trait bounds `Fn(A, B) -> R`, `FnMut(A)`, and `FnOnce() -> R` are callable
contracts, not storable trait objects. A value satisfying them is either a
closure or a safe function pointer; `dyn Fn` and `impl Fn` are not part of the
type surface. See
[`language/first-class-functions.md`](language/first-class-functions.md) for the
full rules.

## Scalar types

### Signed integers

Six widths, all two's complement. A value of width `n` ranges from `−2^(n−1)` to
`2^(n−1) − 1`.

| Type | Bits | Range |
|------|-----:|-------|
| `i8` | 8 | `−128 ..= 127` |
| `i16` | 16 | `−32_768 ..= 32_767` |
| `i32` | 32 | `−2_147_483_648 ..= 2_147_483_647` |
| `i64` | 64 | `−9_223_372_036_854_775_808 ..= 9_223_372_036_854_775_807` |
| `i128` | 128 | `−2^127 ..= 2^127 − 1` |
| `isize` | target | `−2^(n−1) ..= 2^(n−1) − 1`, with `n` the pointer width |

### Unsigned integers

| Type | Bits | Range |
|------|-----:|-------|
| `u8` | 8 | `0 ..= 255` |
| `u16` | 16 | `0 ..= 65_535` |
| `u32` | 32 | `0 ..= 4_294_967_295` |
| `u64` | 64 | `0 ..= 18_446_744_073_709_551_615` |
| `u128` | 128 | `0 ..= 2^128 − 1` |
| `usize` | target | `0 ..= 2^n − 1`, with `n` the pointer width |

### Floating point

`f32` is IEEE 754 binary32 and `f64` is IEEE 754 binary64. Arithmetic and
comparisons follow IEEE semantics: ordered comparisons are false when either
operand is NaN, and `!=` is true when either operand is NaN.

### Numeric constants

Every numeric primitive exposes inherent associated constants from the `core`
package's `numeric` module: `MIN` and `MAX` of type `Self`, and `BITS` of type
`u32`. They are values, not places, so `&u8::MAX` is `E3013`.

| Types | `MIN` | `MAX` | `BITS` |
|-------|-------|-------|--------|
| `i8`, `i16`, `i32`, `i64`, `i128`, `isize` | smallest signed value | largest signed value | bit width |
| `u8`, `u16`, `u32`, `u64`, `u128`, `usize` | `0` | all-ones value | bit width |
| `f32`, `f64` | most negative finite value | largest finite value | `32` / `64` |

`MIN` for a float is the most negative finite value (`-MAX`), never negative
infinity or NaN. `isize` and `usize` select their values and `BITS` from the
target pointer width with `@cfg(target.pointer_width == 32)` and
`@cfg(target.pointer_width == 64)`. The C scalar aliases inherit the constants
of their underlying type, so `c_int::MAX`, `size_t::BITS`, and `c_char::MIN`
resolve without separate declarations. All integer types also keep the legacy
`min_value()` and `max_value()` associated functions as `const func` aliases
returning `MIN` and `MAX`. `bool` and `char` have no numeric constants, and a
`--no-stdlib` build has none because the `core` package is absent.

### C scalar types

The C scalar names resolve to the integer or float type with the width and
signedness the target's C ABI uses. They are transparent aliases: `c_int` is
`i32` on every supported target, and a value of one type is accepted wherever
the other is expected.

| Name | C type | Seal type |
|------|--------|-----------|
| `c_char` | `char` | `i8` or `u8`, according to the target |
| `c_schar` | `signed char` | `i8` |
| `c_uchar` | `unsigned char` | `u8` |
| `c_short` | `short` | `i16` |
| `c_ushort` | `unsigned short` | `u16` |
| `c_int` | `int` | `i32` |
| `c_uint` | `unsigned int` | `u32` |
| `c_long` | `long` | `i64` on LP64, `i32` on LLP64 and 32-bit targets |
| `c_ulong` | `unsigned long` | `u64` on LP64, `u32` on LLP64 and 32-bit targets |
| `c_longlong` | `long long` | `i64` |
| `c_ulonglong` | `unsigned long long` | `u64` |
| `c_float` | `float` | `f32` |
| `c_double` | `double` | `f64` |
| `c_bool` | `_Bool` inside an aggregate | `u8`, holding 0 or 1 |
| `c_wchar` | `wchar_t` | `u16` on Windows; `i32` elsewhere |
| `size_t` | `size_t` | `usize` |
| `ssize_t` | `ssize_t` | `isize` |
| `ptrdiff_t` | `ptrdiff_t` | `isize` |
| `intptr_t` | `intptr_t` | `isize` |
| `uintptr_t` | `uintptr_t` | `usize` |

Plain `char` is signed on Windows, Darwin, and the x86 family, and unsigned on
the ARM, AArch64, RISC-V, and WebAssembly ABIs. `wchar_t` is a 16-bit unsigned
type on Windows and a 32-bit signed type elsewhere. The opaque `c_void` type is
not a scalar; it belongs to the C interop layer.

These names are type names, not literal suffixes: write `1 as c_int` or annotate
the binding, never `1c_int`. Declaring C functions and statics that use these
types is covered in [`language/ffi.md`](language/ffi.md).

## C interop types and layout

`extern struct` produces an ordinary aggregate with `AdtRepr::C`. Its fields
keep declaration order, each starts at the C alignment of its type, and the
whole struct is padded to its maximum alignment. Those are the same offsets the
host C compiler computes, so the language layout and the C layout are checked by
the fixture instead of being assumed. A nested `extern struct` and a fixed-size
array of C-safe elements are laid out recursively.

The field types form the following matrix:

| C declaration | Seal spelling | LLVM representation |
|---------------|---------------|---------------------|
| `struct S { ... }` | `extern struct S { ... }` | named struct in declaration order |
| `union U` | `union U { ... }` (Seal union) | rejected by value: no declared C ABI; pass `*raw U` |
| `enum E` | `c_int`/`c_uint` plus constants | a C integer |
| incomplete `struct T` | `extern type T` | no value type; only `ptr` |
| `void` pointee | `c_void` | no value type; only `ptr` |
| `_Bool` | `c_bool` (field) / `bool` (direct parameter or result) | `i8` / `i1` |
| `char` | `c_char` | `i8` or `u8` per target |
| `size_t` | `size_t` | pointer-sized integer |

An `extern type` and `c_void` are unsized: they have no fields, no layout, no
`Copy`, no destructor, and no by-value use. They appear behind `*raw` and
`*raw mut`; the pointer is one word and is FFI-safe. They may also be named as
a generic type argument, which keeps `*raw T` generic over a C handle; a safe
`*T` instantiated with one is rejected (`E3108`). A by-value use, a safe
reference, or a dereference is `E3087`.

At a C boundary, a small `extern struct` is not passed with its raw LLVM struct
type. Code generation classifies it with the target ABI and coerces it to
integer or floating-point pieces; a struct larger than the target's register
limit is passed with `byval` and returned through `sret` on System V, or passed
and returned indirectly on Microsoft x64. A coerced integer keeps its exact
width: a 3-byte struct becomes `i24`, never a padded `i32`, so the register
contains only the bytes C placed there. The complete struct remains a normal
Seal aggregate inside the program, so field access, construction, pattern
matching, and drop glue do not depend on the boundary representation.

A Seal struct without `extern` keeps `AdtRepr::Rust`, is still rejected at the
boundary with `E3084`, and the diagnostic suggests declaring it with
`extern struct`. A struct field that is `bool`, zero-sized, or not FFI-safe is
rejected in the declaration (`E3085`/`E3084`), so an invalid C layout can never
reach code generation.

### Explicit numeric casts

`value as Type` converts a value between primitive numeric types. The operator
binds tighter than the multiplicative operators and looser than prefix
operators, and chains associate left to right:

```seal
let truncated = 300 as u8;        // 44: narrowing keeps the low bits
let extended = -5 as i64;         // -5: signed widening sign-extends
let scaled = 7 as f64;            // 7.0: integer to float rounds
let rounded = 3.9 as i32;         // 3: float to integer truncates toward zero
let chained = 200 as i8 as i64;   // -56
```

Only these pairs are accepted:

| Source | Target | Result |
|--------|--------|--------|
| any integer | any integer | Same width preserves the bit pattern; narrowing truncates; widening sign-extends a signed source and zero-extends an unsigned one |
| any integer | `f32`/`f64` | The mathematical value rounded to nearest, ties to even; a value beyond the destination range becomes infinity of the same sign |
| `f32`/`f64` | any integer | Truncates toward zero; NaN becomes `0`; values above the maximum saturate to the maximum; values below the minimum saturate to the minimum |
| `f32` | `f64` | Exact widening, including signed zero and NaN |
| `f64` | `f32` | Rounded to nearest, ties to even; overflow becomes infinity of the same sign |
| numeric `T` | the same `T` | A no-op |

A cast is infallible and pure: it never panics, allocates, moves a non-`Copy`
value, creates a loan, or changes the operand's initialization state. The
operand is inferred without the target as an expectation, so `1 as u8` first
types `1` as `i32` and then truncates; the literal is not silently a `u8` that
must fit. A cast that loses information is legal — that is why it must be
written explicitly.

Reference, raw-pointer, and pointer-sized integer casts are a separate family
described under [Raw pointers](#raw-pointers). They are not numeric conversions:
going through `usize` and back is an explicit round trip, and a raw pointer's
address is not available in a constant (`E4030`).

`bool`, `char`, enums, slices, arrays, tuples, structs, trait objects, `str`,
unit, and the never type have no numeric cast (`E3048`); a reference converts
only to a raw pointer. Use
`bool.to_i32()` and `char.to_u32()` for those two named conversions. A cast
whose source or target is a type parameter is rejected (`E3049`), because there
is no numeric-bound trait from which to select a concrete conversion.

### Quick reference

| Property | Behavior |
|----------|----------|
| Integer arithmetic | Wraps in two's complement; no overflow check |
| Division and remainder | Panic on a zero divisor, and on `MIN / -1` for signed integers; exit status 101 |
| Shift amounts | Masked to the operand width, so an oversized shift is defined |
| Implicit numeric conversions | None; operands must already have the expected type |
| Explicit numeric conversion | `value as Type`, numeric pairs only; may lose information |
| Unsuffixed integer literal | Defaults to `i32` |
| Unsuffixed float literal | Defaults to `f64` |

## Literals

### Integers

- Decimal (`42`), binary (`0b1010`), octal (`0o755`), and hexadecimal (`0xFF`).
- `_` may separate digits (`1_000_000`, `0xdead_BEEF`). Separators are allowed
  between digits, including several in a row, but never at the start or end, next
  to the decimal point, next to the exponent marker, or next to the suffix.
- Every built-in numeric type is a valid suffix: `0u8`, `-1i64`, `42usize`,
  `0xFFFFu16`. The C scalar names are not suffixes.
- An integer literal with an `f32` or `f64` suffix is a floating-point literal.
- A negative literal is unary minus applied to a positive literal.

### Floating point

`1.5`, `1.`, `1e10`, `2.5e-3`, and `1.5f32` are valid. A float literal accepts
only the `f32` and `f64` suffixes; an integer suffix on a float is rejected.

### Boolean and character

`true` and `false` are the only `bool` literals. A `char` literal contains
exactly one Unicode scalar value, written directly (`'a'`, `'🦀'`) or as an
escape.

### Strings

A string literal is a `*str`: a pointer and a length into static read-only
memory. `str` itself is unsized, so it only appears behind a reference.

| Escape | Meaning |
|--------|---------|
| `\0` | NUL |
| `\t` | Tab |
| `\n` | Line feed |
| `\r` | Carriage return |
| `\"` | Double quote |
| `\'` | Single quote |
| `\\` | Backslash |
| `\xNN` | One byte in `0x00..=0x7F`, exactly two hexadecimal digits |
| `\u{…}` | One Unicode scalar value, one to six hexadecimal digits |

A raw line break is not allowed inside a string literal; it must be escaped.

### C strings

`c"..."` is a C string literal. Its type is `*raw u8`: a thin, read-only raw
pointer to static bytes followed by a NUL terminator. It carries no length and
is not a `*str`, so it cannot call `str` methods or be used where `*str` is
expected. It is the direct spelling for a C `const char *` parameter.

```seal
let text: *raw u8 = c"value=%d";
let empty: *raw u8 = c"";
```

The same escape table applies. A NUL written inside the literal (`c"a\0b"`)
is `E3090`, because C would stop at the first NUL and the rest of the literal
would be unreachable; end the string instead. An empty C string is valid and
points at one NUL byte.

### String methods

Methods on `str` are called through a `*str` and never allocate. Every index is
a **byte offset**, never a scalar count. A valid index is in `0..=len`; an index
at `len` names the end, while any index past it is invalid. A slice is
end-exclusive, so `slice(start, end)` covers `end - start` bytes.

| Method | Signature | Behavior |
|--------|-----------|----------|
| `len` | `(self) -> usize` | Byte length |
| `is_empty` | `(self) -> bool` | Whether the byte length is zero |
| `is_char_boundary` | `(self, index: usize) -> bool` | Whether `index` is a scalar boundary; true at `0` and `len` |
| `char_at` | `(self, index: usize) -> char` | Decodes the scalar starting at a boundary; panics otherwise |
| `slice` | `(self, start: usize, end: usize) -> *str` | Checked borrowed substring; panics on an invalid range |
| `get` | `(self, start: usize, end: usize) -> Option<*str>` | Total counterpart of `slice`; returns `Option::None` instead of panicking |
| `split_at` | `(self, index: usize) -> (*str, *str)` | Two borrowed halves at a boundary; panics otherwise |
| `as_bytes` | `(self) -> *[u8]` | Borrowed byte view with the same loan |
| `bytes` | `(self) -> Bytes` | Iterator over the exact UTF-8 bytes |
| `chars` | `(self) -> Chars` | Iterator over Unicode scalar values |
| `char_indices` | `(self) -> CharIndices` | Iterator over `(byte offset, char)` pairs |
| `starts_with` | `(self, prefix: *str) -> bool` | Prefix test; the empty prefix matches |
| `ends_with` | `(self, suffix: *str) -> bool` | Suffix test; the empty suffix matches |
| `contains` | `(self, needle: *str) -> bool` | Whether `find` succeeds |
| `find` | `(self, needle: *str) -> Option<usize>` | First byte index, or `Option::None` |
| `rfind` | `(self, needle: *str) -> Option<usize>` | Last byte index, or `Option::None` |
| `find_byte` | `(self, byte: u8) -> Option<usize>` | First occurrence of one byte, or `Option::None` |
| `rfind_byte` | `(self, byte: u8) -> Option<usize>` | Last occurrence of one byte, or `Option::None` |
| `strip_prefix` | `(self, prefix: *str) -> Option<*str>` | Remaining view after a matching prefix, or `Option::None` |
| `strip_suffix` | `(self, suffix: *str) -> Option<*str>` | Remaining view after a matching suffix, or `Option::None` |
| `get_char` | `(self, offset: usize) -> Option<char>` | Scalar at a byte boundary, or `Option::None` |
| `char_len` | `(self) -> usize` | Number of Unicode scalar values |
| `split` | `(self, separator: *str) -> Split` | Iterator over the pieces between separators |
| `split_once` | `(self, separator: *str) -> Option<(*str, *str)>` | The first split only |
| `lines` | `(self) -> Lines` | Iterator over `\n`-separated lines |
| `line_indices` | `(self) -> LineIndices` | Iterator over `(byte offset, line)` pairs |
| `split_whitespace` | `(self) -> SplitWhitespace` | Iterator over Unicode-whitespace-separated words |
| `trim` | `(self) -> *str` | Both ends trimmed of Unicode whitespace |
| `trim_start` | `(self) -> *str` | Leading Unicode whitespace trimmed |
| `trim_end` | `(self) -> *str` | Trailing Unicode whitespace trimmed |
| `eq_ignore_ascii_case` | `(self, other: *str) -> bool` | ASCII-only case folding; non-ASCII bytes compare exactly |

`slice` panics only for a range that is reversed, ends past `len`, or starts or
ends inside a multibyte scalar. The messages are `slice range starts after it
ends`, `slice range end is out of bounds`, `slice range starts inside a
character`, and `slice range ends inside a character`. `get` performs the same
checks and accepts every `usize` pair without panicking. `char_at` panics with
`char_at index is out of bounds` at or past `len` and with `char_at index is
not a char boundary` inside a scalar. `split_at` panics with `split_at index is
out of bounds` or `split_at index is not a char boundary`.

Every view returned by `slice`, `get`, `split_at`, `strip_prefix`, `strip_suffix`,
`split`, `split_once`, `lines`, `split_whitespace`, or `trim` borrows the source
storage and cannot outlive it. `get_char` returns a copy of the scalar and
accepts only offsets inside the string that lie on a scalar boundary;
`char_len` counts scalars without allocating. `line_indices` reports each
line's starting byte offset and text with the same `\n` and `\r\n` rules as
`lines`; a trailing newline adds no final empty line. Iterator `next` is called
only while `has_next` is true; `for` maintains that contract. `Split`, `Lines`,
and `LineIndices` panic with `split iterator is exhausted`, `lines iterator is
exhausted`, and `line_indices iterator is exhausted` if `next` is called
directly after exhaustion. Search uses Two-Way, so `find` and `rfind` are
`O(n + m)` in the worst case with constant preprocessing space; `rfind` scans
the same bytes in reverse without allocating. `find_byte` and `rfind_byte` scan
for one byte. `find("")` is `Option::Some(0)` and `rfind("")` is
`Option::Some(len)`. `strip_prefix` and `strip_suffix` return `Option::Some(self)`
for an empty pattern and `Option::None` when the pattern does not match. A
non-empty separator preserves leading, trailing, and consecutive empty pieces;
the empty separator visits every scalar with an empty piece at each end, so
splitting an empty string on `""` yields two empty pieces. `lines` removes a
`\r` immediately before `\n` and does not produce a final empty line for a
trailing newline. `split_whitespace` uses the Unicode `White_Space` property and
never yields empty items.

`from_utf8_checked(*[u8]) -> Result<*str, Utf8Error>` validates the complete
encoding and reports the first invalid position. `Utf8Error::valid_up_to()` is
the byte index where the invalid sequence starts, and `Utf8Error::error_len()`
is `Option<usize>`: the malformed prefix length, or `None` when the input ended
before the sequence was complete. The validator rejects lone continuation
bytes, truncated sequences, overlong encodings, surrogates, and values above
`U+10FFFF`. `from_utf8(*[u8]) -> Option<*str>` is the `Option`-returning wrapper
and returns a view whose loan keeps the bytes alive. The unsafe function
`from_utf8_unchecked(*[u8]) -> *str` skips validation and is valid only when the
caller has already established UTF-8; it still returns a borrowing view. `*[u8].as_str_unchecked()` is the
underlying unsafe intrinsic. The raw-pointer operation `*raw [u8].as_str()` is
different: it produces a `*raw str` with no checked loan, and it also trusts the
caller's UTF-8 promise. Safe code should use `from_utf8` or
`from_utf8_checked`.

No method on `str` allocates, formats, or copies the text. The owning string is
`std::string::String<A = Global>`, which stores a `Vec<u8, A>` and keeps it
valid UTF-8. It implements `Deref<Target = str>` for read-only `str` methods and
provides `as_str()` as the explicit borrowing accessor. The field is private, so
safe mutation goes through `String` methods; `as_mut_vec` is the unsafe escape
hatch. See [`language/stdlib/string.md`](language/stdlib/string.md) for the full
surface.

## References

| Kind | Spelling | Read | Write | Overlap rule | Codegen attribute |
|------|----------|:----:|:-----:|--------------|-------------------|
| Shared | `*T` | yes | no | Any number of shared loans may overlap | `readonly` on pointer parameters (not `*str` or `*dyn Trait`) |
| Exclusive | `*mut T` | yes | yes | No other loan may overlap while live | `noalias` when the whole-program proof holds |

Both kinds are non-null, non-owning, and `Copy`; copying the pointer copies the
loan, so the pointee stays borrowed until the last use of every copy. Neither
kind supports arithmetic, pointer casts, or null values. A reference is a machine
pointer, except `*str`, `*[T]`, and `*mut [T]`, which are two-word fat pointers
holding a data address and a length, and `*dyn Trait`/`*mut dyn Trait`, whose
second word addresses the vtable. A pointer to a custom DST is also two words;
its metadata is the metadata of the tail, recursively. A pointer to a `?Sized`
parameter takes the shape of its concrete instance: thin for `i32` or an opaque
handle, `{ data, length }` for `str` or a slice, and `{ data, vtable }` for a
trait object.

Borrowing writes the place, not the type: `&place` creates `*T` and
`&mut place` creates `*mut T`. `&mut place` requires a writable place — a `mut`
binding or a `*mut T` dereference (`E3017`). Dereferencing a checked reference
or a raw pointer is explicit (`*r`). Field and tuple access through checked
references and `Deref` implementors follows the implicit lookup described in
[`language/deref.md`](language/deref.md); a raw pointer is never peeled, so a
field behind one is written `(*p).field`.

Regions are inferred from liveness, so no lifetime syntax exists. A shared loan
conflicts with writes and moves (`E5001`, `E5002`); an exclusive loan conflicts
with every other loan and with reads, writes, and moves of the same storage
(`E5007`, `E5008`). Loans are tracked by place prefix, so `&mut p.x` leaves
`p.y` usable. A reborrow records the loans that authorized it: using the
reborrow does not conflict with them, while using the parent conflicts with the
reborrow.

A call is an access through every reference argument. Passing an exclusive
argument that overlaps a live loan is `E5009`, and a call whose reference
arguments may name the same storage when one is exclusive is `E5010`. The
`noalias` attribute is emitted only when the function body never reaches storage
through an unknown pointer or a dynamic call and every call site proves the
contract; `readonly` on pointer parameters other than `*str` or `*dyn Trait`
needs no such proof because the type system already forbids writes through them.
A trait-object pointer carries the same loan as its concrete source, so passing
one is an access through every reference argument like any other.

### Raw pointers

Raw pointers are the opt-in unsafe pointer type. They are written `*raw T` and
`*raw mut T`: `raw` is contextual after `*`, so it remains an ordinary
identifier elsewhere. The type is nullable and supports arithmetic and casts;
it is not a reference and never unifies with `*T` or `*mut T`. A raw pointer is
`Copy`, `Sized`, has no destructor, and carries no borrow-checked loan. Its
layout is one word for a sized pointee and two words for `str`, a slice, a trait
object, or a custom DST; the second word is the length or vtable metadata.
`len()` accepts a custom DST whose tail has length metadata, and `data()`
returns a thin `*raw ()`/`*raw mut ()` for it, matching the trait-object case.

```seal
static VALUE: i32 = 7;

const READ_ONLY: *raw i32 = &VALUE as *raw i32;
const NULL: *raw i32 = 0usize as *raw i32;

func writable(value: *mut i32) -> *raw mut i32 {
  value as *raw mut i32
}
```

A `const` may hold a read-only pointer into a static; a writable pointer is
formed at runtime, because constant evaluation cannot contain a mutable
reference (`E4012`) or write a static (`E4015`).

A reference can become a raw pointer with the same pointee and no more
permission: `&place as *raw T`, `&mut place as *raw mut T`, and the downgrade
`&mut place as *raw T` are accepted. A shared reference cannot become a mutable
raw pointer (`E3074`). Raw-to-raw casts may change the pointee and may discard
or acquire mutability; they may not turn a thin pointer into a fat pointer or
the reverse. Only `usize` and `isize` convert to and from a thin raw pointer;
other integer widths and floats are `E3074`. A raw pointer to `str`, a slice,
or a trait object is a fat value and cannot be forged from an integer.

Raw pointer equality compares the data address, not the value it points to and
not the metadata word. `==` and `!=` are available without `unsafe`; ordering
operators are not. `is_null()`, `addr()`, `expose_addr()`, and `with_addr()` are
safe queries. `len()` is available on raw slice and string pointers, and
`data()` discards metadata, producing a thin pointer with the same mutability
(element type for a slice, `u8` for a string, and `()` for a trait object).
Pointer arithmetic (`add`, `sub`, `offset`, `byte_add`, `byte_offset`,
`wrapping_add`, `wrapping_sub`, `wrapping_offset`, and `offset_from`) requires a
sized pointee; call `data()` first for a fat pointer.

A C function pointer is a thin raw pointer whose pointee is a C function
signature: `*raw extern "c" func(i32) -> c_int`. The signature is unsized and
never appears by value. The pointer is one word, `Copy`, and FFI-safe. It is
always read-only (`*raw mut extern func` is `E3089`), and every fixed parameter
and result must be FFI-safe. A Seal function converts to it with an explicit
cast whose instantiated signature matches exactly; the compiler emits a C-ABI
trampoline when the internal ABI differs. Taking the address, forging the
pointer from an integer, and calling through it require `unsafe`. See
[External functions and statics](language/ffi.md#c-function-pointer-types).

Dereferencing, reading, writing, copying, and non-wrapping arithmetic are unsafe
operations and require an `unsafe { ... }` block. `*raw T` is read-only for
writes and `*raw mut T` permits them (`E3075`). `read`, `read_unaligned`,
`write`, `write_unaligned`, `copy`, and `copy_nonoverlapping` lower to the
corresponding memory operations; `copy` has `memmove` semantics and
`copy_nonoverlapping` has `memcpy` semantics. Writing through a raw pointer does
not run a destructor for the old value.

The full language guide is [`docs/language/raw-pointers.md`](language/raw-pointers.md).

## Constants, statics, and global data

A `const` is a compile-time value with no storage of its own: each use is
replaced by the value. A `static` is one allocation with program lifetime,
created before the program starts and addressable through a reference. Both must
have an explicit type and an initializer, and both are evaluated at compile time.

```seal
const LIMIT: usize = 1 << 20;

static GREETING: *str = "hello";
static TABLE: [i32; 4] = [1, 2, 3, 4];
static mut COUNTER: i32 = 0;

const func twice(value: i32) -> i32 {
    value * 2
}
```

The type of a `const` or `static` must be `Sized` (`E3056`, `E3057`); `str`,
`[T]`, and bare trait objects are only usable behind a reference. Neither item
may declare generic parameters or mention one from the enclosing scope
(`E3060`): there is exactly one value per declaration.

`const` and `static` live in the value namespace together with functions,
parameters, and bindings. A const/static name may collide with a type name but
not with another value name (`E2068`). Items are order-independent: a `const`
may refer to a `static` declared later, subject to cycle detection.

Reading a `static` by value copies it, so the type must be `Copy`; a struct or
enum with an opt-in implementation follows the same rule. `drop(STATIC)` is a
no-op for a `Copy` static and `E3058` for a non-`Copy` one. A non-`Copy` static
can be borrowed or read field by field but not moved. A
`const`, by contrast, produces a fresh value at every use, so reading a
non-`Copy` const by value is allowed; `&CONST` borrows one compiler-owned
constant allocation. The checker records each path as a place rooted at a
binding, a const, or a static, and only a binding root participates in
definite-initialization tracking: a const or static is always initialized.
Every reference to the same static denotes the same allocation, and a static is
never dropped. Immutable statics are read-only after initialization (`E3059`); mutable
storage is written `static mut` and is only accessible inside an `unsafe { ... }`
block (`E3063`).

```seal
func increment() {
    unsafe {
        COUNTER = COUNTER + 1;
    }
}
```

`unsafe { ... }` is an expression whose value is the block's value. In this
feature it unlocks `static mut` places only; it does not relax type checking,
borrow checking, initialization checking, or the global effect analysis, and it
has no runtime representation. The checker tracks the number of enclosing
`unsafe` blocks, so an access is gated by the innermost context rather than by
whether an `unsafe` appears anywhere in the function.

A `const` or `static` initializer and every `const func` body are constant
contexts. Besides the `const func` restrictions below, such a context cannot
call a non-`const` function (`E4011`), use dynamic dispatch (`E4016`) or a custom
iteration/indexing protocol (`E4017`), use an intrinsic outside the const
whitelist (`E4022`), write a static (`E4015`), or read a mutable static
(`E4026`). A constant value cannot contain `*mut T` (`E4012`). The checks run at
the use site during type checking, before constant evaluation.

A block-scope declaration is a statement and follows lexical scope:

```seal
func example() -> i32 {
    const SCALE: i32 = 3;
    static CALLS: i32 = 0;

    SCALE * 2 + CALLS
}
```

A block-scope `const` is visible from its declaration to the end of the block,
including later type-level constant expressions and array lengths, and is not
visible in its own initializer. Both local forms are evaluated
compile-time values: their type and initializer cannot capture the enclosing
function's parameters or bindings, and cannot mention its type parameters or
`Self` (`E3060`). A block-scope `static` has a single allocation shared by every
call and every instantiation of the enclosing function. A local `const func`
does not exist.

`const func` declares a function that may run at compile time and at runtime. It
may declare type parameters, but a compile-time call must supply concrete type
arguments. Like any function it has a signature; a `const` or `static` body
also has one, with no parameters and the declared type as its return type, so
consumers never read an initializer outside its body. A `const func` signature
and body cannot mention `*mut` (`E3062`), call a
non-`const` function (`E4018`), use dynamic dispatch or a trait-bound call
(`E4021`), or access a mutable static (`E4020`). Ordinary functions can call a
`const func` like any other function.

Constant evaluation is bounded and deterministic. It reports a typed diagnostic
for division or remainder by zero (`E4002`, `E4003`), signed division overflow
(`E4004`), out-of-bounds indexing and slicing (`E4005`, `E4006`), dependency
cycles (`E4007`), step, depth, allocation, and size limits (`E4008`–`E4010`,
`E4025`), and forbidden operations in a constant context (`E4011`–`E4027`).

An associated constant is read as a value. The read records the trait reference
that selects an implementation, and evaluation runs the selected initializer
with that implementation's arguments, so each concrete argument list owns its
value. A cycle that runs through those instances reports `E4038`, and a read
with no implementation to evaluate reports `E7009`.

A `const` item is a value, not a bare type-level argument:
`const N: usize = 4` cannot appear unbraced where a generic const argument or
an array length is expected. A braced expression `{ ... }` is a constant
context: it can read `const` items, call `const func` functions, evaluate casts
and associated constants, and use const parameters in scope. A closed
expression normalizes to its value; a symbolic expression stays structural and
is compared without algebraic rewriting, so `N + 1` and `1 + N` differ until
substitution makes them concrete. A braced expression in an implementation
header must be closed (`E3160`), a const parameter declared by an
implementation must occur in its self type or trait arguments (`E3159`), and a
layout query that needs a concrete value from a symbolic expression is `E3159`.

A `const` or `static` may name a trait object, a slice, or a string through a
reference, because those pointees are `Sized` behind the pointer. A trait-object
static records the concrete type and principal trait reference, which is what
lets monomorphization collect the vtable its initializer points at; a static
never needs a runtime type search.

#### Compile-time calls

A call from a constant context to a `const func` is interpreted directly from
its MIR body. Arguments are evaluated in source order, the body runs with its
own frame, and `return` copies the return place into the caller. Direct
recursion and mutual calls are ordinary call-stack frames bounded by the depth
and step limits, not dependency cycles. A generic call substitutes the
instance's concrete type arguments into every local and rvalue type before
interpretation; a call that still mentions a type parameter or inference
variable is rejected (`E4027`) because no layout exists for it. A callee that
is not a `const func` is an error (`E4011` in an initializer, `E4018` in a
`const func`), and a trait-bound or dynamic call is likewise rejected (`E4016`,
`E4021`). Panics and limit failures include the compile-time call chain.

The intrinsic whitelist is closed and mirrors runtime code generation: `len`
and `is_empty`, `swap`/`reverse`/`fill` on local arrays and slices, every
integer and float method, `bool`/`char` conversions and predicates, and
`char::len_utf8`. An intrinsic outside the whitelist reports `E4022` during
type checking; the evaluator never guesses at an operation it cannot reproduce
exactly.

### Constant evaluation

The evaluator interprets each `const` and `static` initializer's MIR before
borrow checking. A value is a typed tree, never a byte blob: integers keep their
truncated width, floats keep their IEEE bits, and aggregates keep declaration
order. A reference is an allocation index plus a byte offset and the pointee
type; a slice adds its length and element type; a trait object adds its concrete
type and principal trait reference. Byte offsets and layouts never decide the
meaning of a value, because the evaluator walks the typed tree when it reads a
projected place.

Taking a reference to a temporary in a constant context preserves the value in
a compiler-owned promoted allocation, so `&CONST` and `&[1, 2][..]` have program
lifetime. Taking a reference to a binding instead points at the initializer's
frame allocation; if the resulting value escapes, evaluation fails with
`E4013`, because that storage dies with the frame. A static's allocation exists
before its initializer runs, which is what makes address-only cycles between
statics (`A` points at `B` and `B` points back at `A`) legal. Reading a value
from an item still being evaluated is a value cycle and reports `E4007` with the
chain of item names. Limits and step counting are deterministic, so the same
program always produces the same diagnostics and the same allocation order.

Array lengths and const arguments accept a scalar literal, a const generic
parameter in scope, or a braced expression `{ ... }` such as
`[u8; { BASE + 3 }]`, `Buffer<{ N * 2 }>`, or `[u8; { Fixed::WIDTH }]`. A bare
`const N: usize = 4; [i32; N]` still reads a value item and is rejected; use
it inside the braced expression. Associated constants and `extern` statics are
legal inside braced expressions when evaluation can resolve them.

## Structs

```seal
struct Point {
  x: i32,
  y: i32,
}

func origin() -> Point {
  Point { x: 0, y: 0 }
}
```

A field initializer may omit the value when a binding or item with the field's
name is in scope: `Point { x, y }` is the same as `Point { x: x, y: y }`. Mixed
explicit and shorthand initializers, trailing commas, generic and
module-qualified literals, and `Self { x, y }` all work; the shorthand resolves
and evaluates exactly like the explicit value path.

A struct is a **nominal** aggregate: its name defines a distinct type, field
order is part of the declaration, and field initializers may appear in any
order. A struct owns its fields. It is `Copy` only after an explicit
`impl Copy for Point {}` that covers the declaration, and only when every field
is `Copy`; without that implementation, assignment, argument passing, and
return move it. A `Copy` struct is duplicated bitwise by those operations.
Reading a `Copy` field copies only that field. The implementation is validated
once during HIR lowering and is not a layout or ABI change.
Fields initialize independently: `let mut p: Point; p.x = 1; p.y = 2;` is valid,
reading `p.x` before assigning it is an error, and a whole assignment initializes
every field at once. A field access on a reference requires an explicit
dereference and does not move out of the reference.

An aggregate may contain itself only behind a reference. A recursive field by
value has no finite size and is rejected during type checking before layout
runs.

A named `struct` may declare exactly one trailing field whose type is unsized.
The fields before it form the static prefix, and the struct becomes a custom
DST. The tail may be `str`, `[T]`, `dyn Trait`, a `?Sized` parameter, or a
nested legal custom DST; an enum, union, `extern struct`, tuple, or array cannot
use this form. A custom DST value is never stored; only its pointer is a value.
The complete rules are in
[`language/dynamically-sized-types.md`](language/dynamically-sized-types.md).

Two sized instantiations of one struct can opt into owning unsizing with
`impl CoerceUnsized<Target>`. `CoerceUnsized<Target>` is a compiler-provided
marker trait with no methods or associated types; the name is reserved, and one
type argument is required. The implementation must keep the same struct
definition, both instantiations sized, exactly one changed field, equal
siblings, and a changed field that is either a pointer pair of one kind or a
nested accepted wrapper. A generic or associated-type pointee is normalized
before the plan is chosen. The plan follows the changed fields to an
array-to-slice or concrete-to-`dyn` terminal, is bounded at sixteen levels, and
rejects cycles (`E3136`). The target wrapper is rebuilt field by field: the data
address is preserved, metadata is added, unchanged fields are copied, and no
allocation or pointee copy occurs. A non-`Copy` source is moved once; a `Copy`
source remains usable. Constant contexts reject the operation with `E3137`.
The complete guide is [`language/unsizing.md`](language/unsizing.md).

## Enums

```seal
enum Shape {
  Empty,
  Circle { radius: i32 },
  Ring { inner: i32, width: i32 },
  Dot(i32, i32),
}

func unit() -> Shape {
  Shape::Empty
}

func circle() -> Shape {
  Shape::Circle { radius: 3 }
}

func dot() -> Shape {
  Shape::Dot(3, 4)
}
```

An enum is a **nominal sum type**: a value is exactly one variant. A variant
carries no fields (a *unit* variant, written `Enum::Variant`), positional fields
(written `Enum::Variant(T, U)`), or named fields (written
`Enum::Variant { field: value, ... }`, with the same bare-field shorthand as
structs, as in `Shape::Circle { radius }`). The three forms are exclusive: a
variant cannot mix positional and named fields. Positional fields are written as types
only and bind by position; named fields are resolved by name. `Variant()` is not
a fourth form: an empty positional list is a unit variant and is rejected
(`E2039`), so the canonical spelling stays the bare path `Variant`. Two enums
with the same variants are distinct types, and a variant name is only meaningful
through its enum.

Construction initializes the discriminant and every field of the chosen variant
exactly once. An unknown variant is `E2032`, a struct used with `::Variant` is
`E2031`, an enum used as a struct literal is `E2035`, a unit variant given fields
is `E2033`, and a payload variant written as a bare path is `E2034`. A positional
variant written with braces is `E2036`, a named variant called with parentheses
is `E2037`, the wrong number of positional arguments is `E2038`, and a unit
variant called with `()` is `E2039`. A malformed declaration field list is
`E1010`. Named-field mistakes reuse the struct codes: an unknown field is
`E2007`, a repeated field is `E2008`, and a missing field is `E2009`. Duplicate
variant and field names are rejected at declaration (`E2029`, `E2006`).

Variants and associated functions share the `Type::name` namespace, so a variant
may not have the same name as an inherent or trait associated function of its
enum (`E2030`). An `impl` block may target an enum, which is how an associated
constructor such as `Shape::unit()` is declared; methods receive `self`exactly as on a struct, and a trait may be implemented for an enum. A method reads
the payload with `match` and can construct and return variants.

An enum owns its payload. It is `Copy` only after an explicit
`impl Copy for Shape {}` that covers the declaration, and only when every field
of every variant is `Copy`; without that implementation, assignment, argument
passing, and return move the whole value. A `Copy` enum is duplicated bitwise by
those operations. It is `Sized` when every field of every variant is; an unsized
variant field is `E3010`, and a variant field that makes the enum recursive by
value is `E3016`. A raw pointer field breaks the recursion because the pointer
itself is `Copy`. Moving a payload variant moves its fields as a unit; `match`
performs the only partial move out of a non-`Copy` variant, by binding one of its
fields.

## Unions

```seal
union Word {
  integer: u32,
  float: f32,
}

func bits() -> Word {
  Word { integer: 42u32 }
}
```

A union is a **nominal untagged sum**: it stores exactly one of its fields, and
every field starts at offset zero. Its layout is the largest field size rounded
up to the strictest field alignment; a union of zero-sized fields has size 0 and
alignment 1. There is no discriminant, so the compiler proves the active field
from the program's own constructions and writes. Reading, borrowing, or moving
that field is safe; reading another one is a reinterpretation and needs
`unsafe` (`E3110`), and `unsafe` never makes an uninitialized or moved union
readable (`E3011`).

Fields are named like struct fields and must be unique, `Sized`, non-recursive
by value, and dropless: a field whose type may run a destructor is `E2112`,
because a union has no tag at drop time. A type parameter used as a field needs
a `Copy` bound for the same reason. A union literal names exactly one field
(`E2111`) and accepts the same bare-field shorthand as structs (`Word { integer }`
means `Word { integer: integer }`); a write selects the field it writes, and a
pattern names exactly one field (`E2115`). A union is `Sized` when every field
is, is `Copy` only after `impl Copy` with every field `Copy`, and may declare
`impl Drop`, which runs once
for the whole value; moving a field out of a dropping union is `E2114`. The
language defines no built-in equality for unions (`E3002`). A union is not
FFI-safe by value (`E3084`) and `extern union` is rejected (`E1015`).

The complete contract is in [`language/unions.md`](language/unions.md).

## Patterns and `match`

`match` is an expression. It evaluates its scrutinee once into an internal
temporary and then tries the arms in source order; the first arm whose pattern
matches and whose guard succeeds supplies the result, and every arm must have
that result type. A `match` whose arms never fall through has the `never` type.

`return`, `break`, and `continue` are expressions as well as statements, so a
match arm may branch away instead of producing a value: `0 => return 10` or
`_ => continue`. The expression forms have type `never`; `return` accepts an
optional value and checks it against the function's return type, and `break` and
`continue` follow the same loop-context rules as their statement forms.

```seal
enum Command {
  Stop,
  Move(i32),
  Write { code: i32 },
}

func classify(command: Command) -> i32 {
  match command {
    Command::Stop => 0,
    Command::Move(step) if step > 10 => 2,
    Command::Move(step) => step,
    Command::Write { code } => code,
  }
}
```

| Pattern | Matches |
|---------|---------|
| `_` | any value, binding nothing |
| `name` | any value, binding it under `name` |
| `mut name` | binds like `name`, with a mutable local |
| `ref name` | any value, binding a shared `*T` to the matched place |
| `ref mut name` | a place with exclusive access, binding `*mut T` |
| `&p` | a reference value, peeling one layer with shared access |
| `&mut p` | an exclusive reference reached through exclusive access, peeling one layer |
| `0`, `-1`, `2.5`, `'x'`, `true` | a scalar equal to the literal |
| `Enum::Variant` | a unit variant |
| `Enum::Variant(p, q)` | a positional variant, one pattern per field |
| `Enum::Variant { field: p, other }` | a named variant; a bare name is shorthand for `other: other` |
| `Struct { field: p, other, .. }` | a struct; a bare name is shorthand for `other: other`, and `..` ignores the remaining fields |
| `(p, q)`, `()` | a tuple; one pattern per element, in positional order |
| `a..=b`, `a..b` | an integer or `char` value inside the range |
| `name @ p` | any value matching `p`, also bound as `name` |
| `[p, q]`, `[first, .., last]` | a fixed-size array; `..` skips the elements between the fixed patterns |
| the same forms on `*[T]` | a slice; without `..` the pattern tests the exact runtime length |
| `p \| q` | either alternative |

An unmodified pattern name is always a binding: an enum variant is written with
its enum (`Mode::On`), never bare. `mut`, `ref`, and `ref mut` are binding
modifiers: `mut name` makes only the local mutable, `ref name` binds a shared
reference even for a `Copy` value, and `ref mut name` binds an exclusive
reference and requires exclusive access at every layer (`E2127`). Any other
combination or placement is `E2125`. Strings are not patterns (`E1011`), because
comparing borrowed text would need a runtime operation the language does not
define. A name may be bound once per pattern (`E2040`), and every alternative of
`|` must bind the same names with the same types, binding modes, and mutability,
because the arm body runs once for all of them (`E2041`). A
pattern mirrors the declaration: fields cannot be written on a unit
variant (`E2042`), a positional variant needs exactly one pattern per field
(`E2043`), and a named pattern must use declared field names, written in any
order (`E2044`). A struct pattern has the same rules with its own codes: an
unknown field is `E2046`, a field written twice is `E2047`, and an omitted field
is `E2048` unless the pattern ends with `..`, which ignores every field it did
not name. A named variant follows the same rule (`E2043` without `..`). An
array pattern writes one pattern per element, or uses a single
`..` to skip the elements between its fixed patterns; a pattern with more fixed
elements than the array has is `E2049`. A tuple pattern writes exactly one
subpattern per element and has no rest form, so a different arity is `E3037`. On a slice reference (`*[T]` or
`*mut [T]`) the same forms test a runtime length: without `..` the length must
match exactly, and with `..` it must be at least the number of fixed patterns.
The length itself is not part of the type, so coverage partitions the length
domain: `[]`, `[only]`, and `[first, .., last]` together are exhaustive, and a
missing length is reported with a slice witness. Binding an element follows the
same rule as any other binding: a `Copy` element is copied, while a non-`Copy`
element reached through a reference binds as `*T` or `*mut T` instead of moving.
A range whose start is past its end matches nothing (`E2050`). Lowering reorders
named fields into declaration order, so every later phase sees one canonical
shape. An `@` binding is a binding with a subpattern: the subpattern must match
before the name is stored, and the name is available in the arm body and guard
under the same rules as any other binding. When `p` contains `|`, the binding
applies to every alternative. An outer by-value binding of a non-`Copy` value
cannot contain another by-value binding that moves part of that same value
(`E2124`); bind the outer name by reference, or leave moving subbindings out.

A struct, tuple, variant, or array pattern also matches through any number of
references (`*T`, `*mut T`): the pattern reads the tag and the fields or
elements through the reference. A `Copy` field or element binds by value. A
non-`Copy` one binds by reference instead of moving out of borrowed storage: a
shared layer anywhere in the path binds `*T`, and only an entirely exclusive
path binds `*mut T`. Literal and range patterns also match through any number of
references by comparing the dereferenced scalar value. A binding pattern
matches the reference value itself, so write `&name` to peel one layer and bind
the pointee.

A reference pattern matches a reference value and peels exactly one reference
layer: `&p` accepts `*T` or `*mut T` and gives the inner pattern shared access,
while `&mut p` accepts only `*mut T` reached through exclusive access and
preserves exclusive access. `&` and `&mut` stop automatic dereferencing at that
layer; the inner pattern then follows the normal rules, including automatic
dereferencing of any remaining reference layers. Applying a reference pattern to
a non-reference value is `E2126`, and using `&mut` or `ref mut` through a shared
or immutable layer is `E2127`. Nested reference patterns write `&&p`, and `&`
binds tighter than `|`, so `&1 | &2` has two reference alternatives while
`&(1 | 2)` peels one layer and then tries both alternatives.

A guard is an `if` expression after the pattern. It must have type `bool`
(`E3003`). It runs on the pre-move state: a guard may read any pattern binding,
read a `Copy` field through a non-`Copy` binding, shared-borrow it, and call
methods with a shared receiver, but it cannot move a binding, write through it,
take an exclusive borrow, or consume it by value (`E2045`), because a failed
guard must leave the scrutinee available for the next arm. A non-`Copy` payload
bound through a reference has reference type, so it is `Copy` and may be read
or copied in a guard. A `ref` or `ref mut` binding holds a `Copy` pointer; the
guard may read or copy that pointer value, but writing through it or taking an
exclusive borrow of the matched place is rejected (`E2045`). Bindings are
materialized only after the whole pattern matched: no binding local is assigned
before the guard, and all bindings are assigned only after it succeeds.

Coverage uses the usefulness algorithm from the pattern literature: an arm is
reachable when some value matches it and no earlier unguarded arm, and a match is
exhaustive when no value escapes every arm. It works on the concrete scrutinee
type: generic fields are replaced with the scrutinee's type arguments, arrays
and slices use their instantiated element and length, and references to
aggregates stay concrete. `bool` and enums have finitely many constructors, so
covering every variant is enough; a struct, tuple, or array is a single
constructor, so its fields or elements decide coverage, and an unnamed field
left by `..` is a wildcard for that purpose.

Integer ranges partition the exact domain of the type, including the full
`i128` and `u128` ranges and the active pointer width for `usize` and `isize`.
Character ranges partition the valid Unicode scalar values, so the surrogate gap
`U+D800..=U+DFFF` is never queried or named and witnesses such as `'\u{e000}'`
are valid characters. Adjacent ranges cover the domain without a catch-all,
overlapping ranges still detect unreachable arms, and an uncovered gap is
reported as a concrete range such as `10..=19`. Floats have no usable
constructor order, so a float match needs `_` or a binding. An or-pattern is
kept as one structured set of alternatives instead of being expanded into a
Cartesian product, so large nested alternatives have no fixed combination
limit. A guard never contributes coverage. A missing value is `E3032` and names
a witness such as `Mode::Off`; an arm that no value can reach is `E3033`.

A `match` may have zero arms. It is accepted when the scrutinee type is
uninhabited, such as an empty enum or `never`, and the expression diverges after
evaluating the scrutinee once. For an inhabited type an empty match is rejected
with `E3032` and an uncovered value witness, just like any other non-exhaustive
match.

Matching is place-based. A scrutinee that denotes a place is tested in place,
so a wildcard, literal, range, or reference test does not move it. A value
expression is evaluated once into a temporary owned by the match scope; the
temporary drops its remaining unmoved data once when the match ends, on an arm
binding's exit, on an early return, or when the arm diverges. A by-value
non-`Copy` binding moves only the path it binds: a field of a variant or struct,
tuple element, or array element. Sibling fields stay initialized and usable;
using the moved path or moving the whole scrutinee afterward is rejected. A
`Copy` binding copies and a reference binding borrows without moving. Moving a
field out of a type that implements `Drop` remains rejected (`E5014`), and a
union's active-field proof still propagates to a by-value binding and is cleared
when a loop or merge can change it. `if let` and `while let` follow the same
place rules: a failed match leaves the scrutinee available, a successful
non-`Copy` binding moves only its bound path, and a temporary scrutinee drops
exactly once on failure or after the iteration. Reading a variant field is valid
only after the discriminant proved that variant active, which is why the
projection exists only inside an arm.

### Binding patterns: `let`, parameters, and `let ... else`

Every pattern form in the table works in a binding position: `let`, `let ... else`,
function/method/trait-default parameters, closure parameters, and `for`
(the loop position keeps its irrefutability rule). The binding positions share
one pattern engine, so fields, variants, tuples, arrays, slices through a
reference, aliases, `Self`, generic aggregates, and custom DST fixed prefixes
behave the same way everywhere.

```seal
struct Point { x: i32, y: i32 }
enum Maybe { Some(i32), None }

type Pair = (i32, i32);

func unpack((left, right): Pair, Point { x, y }: Point) -> i32 {
  left + right + x + y
}

func main() {
  let (first, mut second) = (1, 2);
  let Point { x, ref y } = Point { x: 3, y: 4 };

  let Maybe::Some(value) = Maybe::Some(5) else {
    return;
  };

  let closure = |(a, b): (i32, i32)| a + b;
  second = first + *y;
  unpack((second, value), Point { x: x, y: *y }) + closure((1, 2))
}
```

A `let` without `else` MUST use an irrefutable pattern (`E3161`); function
parameters reject refutability with `E3162` and closures with `E3163`. A
`let ... else` pattern may be refutable, and its `else` block MUST diverge
(`E3164`) with `return`, `break`, `continue`, `panic(...)`, or another `never`
expression. The pattern names are visible only after the initializer or the
`else` block, never inside the initializer or the failure block. On failure, an
owned temporary initializer drops before the `else` body, while a place
initializer stays usable there. A `let` without an initializer accepts only one
plain binding (`E3165`): `let value: Point;` is valid, but `let Point { x, y }: Point;`
is not. Binding modifiers `mut`, `ref`, and `ref mut` follow the same rules as
in a `match` arm; a binding carries its own type, mutability, and binding mode.
A parameter pattern declares one argument in the ABI and binds ordinary locals in
the body; a declaration without a body accepts only a single name or `_`
(`E1021`). A closure parameter list closes at the first top-level `|`, so an
or-pattern in a parameter needs parentheses (`E1023`). Structured parameters are
irrefutable at every nesting level; a refutable parameter is rejected even when
its type has one value.

A custom DST prefix can be destructured through a reference: fixed prefix fields
bind normally and a trailing unsized field binds only through `ref`/`ref mut`
with its metadata preserved. A `str`, `dyn Trait`, function pointer, closure,
opaque type, or raw pointer has no structural pattern; such types remain
rejected by the type diagnostics instead of miscompiling. Raw pointers never
dereference automatically in a pattern; write an unsafe dereference first. A
binding or wildcard of a value type still works where the type is allowed.
All bindings live in ordinary local scope, including macro-generated bindings;
the compiler's hidden ABI parameter for a structural parameter is not a
user-visible local and never appears in diagnostics, debug names, or editor
features.

| Diagnostic | Meaning |
|------------|---------|
| `E1021` | parameter pattern in a bodyless declaration |
| `E1022` | `let ... else` without an initializer |
| `E1023` | unparenthesized or-pattern in a closure parameter |
| `E3161` | refutable pattern in a `let` binding |
| `E3162` | refutable pattern in a function parameter |
| `E3163` | refutable pattern in a closure parameter |
| `E3164` | `let ... else` block does not diverge |
| `E3165` | `let` without an initializer binds more than one name |

### Conditional `if let`

`if let pattern = scrutinee { ... } else { ... }` is an expression that tests
one refutable pattern. The scrutinee is evaluated once, exactly as in `match`;
when the pattern matches, its bindings are initialized for the then block only.
The else block starts from the state before the pattern, so those bindings are
not visible there. An `else if let` chain is represented like an ordinary
`else if`: the else block's tail is the nested conditional.

```seal
enum Option {
  None,
  Some(i32),
}

func value_or(option: Option, fallback: i32) -> i32 {
  if let Option::Some(inner) = option {
    inner
  } else {
    fallback
  }
}
```

The pattern follows the same rules as a match arm, including struct, variant,
array, slice, reference, range, binding, `@`, and `|` patterns. It may be
refutable, so no exhaustiveness check applies. Without `else`, the expression
has type `()` and the then branch must also produce `()`; with `else`, both
branches must agree on the result type. Matching a non-`Copy` field moves only
that field into its binding exactly as a match arm does, so the matched path is
moved afterward while sibling fields stay usable. The failure branch starts from
the pre-pattern state and can still use the scrutinee. A temporary scrutinee
drops remaining unmoved fields once. A pattern on a reference follows the
reference, so a non-`Copy` field binds as `*T` or `*mut T` and is not moved.

## Tuples

A tuple is a **structural** product type: its identity is the ordered list of
element types, so `(i32, bool)` written in two places is the same type. It is
not nominal and has no declaration, name, or fields. Tuples are written with
parentheses and commas:

```seal
let pair: (i32, bool) = (1, true);
let single: (i32,) = (7,);
let grouped = (pair.0);   // parentheses, not a tuple
let unit: () = ();
```

`(T)` groups a type and `(value)` groups an expression; a one-element tuple
requires the trailing comma. `()` is the unit type, not a distinct empty tuple,
so a tuple with no elements *is* `()`. There is no tuple rest pattern: a tuple
pattern writes exactly one pattern per element.

Elements are accessed by position with `.0`, `.1`, and so on. A tuple field is a
place, so it can be read, written, borrowed, moved, or projected further
(`nested.0.1`). Access requires a place base and follows checked-reference
layers and `Deref` targets like a named field; a raw pointer still requires
`(*pointer).0`. An index outside the arity is `E3036`, and positional access on
a non-tuple is `E3015`. Elements are evaluated in source order, and construction
initializes every element exactly once.

A tuple pattern is written `(p, q)` and follows the same rules as other
structural patterns: every element gets one subpattern, and it may follow
references without an explicit dereference. A non-`Copy` element reached through
a reference binds as `*T` or `*mut T` instead of moving. A tuple is a single
constructor for exhaustiveness, so coverage depends on its element patterns.

The layout keeps declaration order with natural alignment and no reordering.
The size is the end of the last element rounded up to the tuple's alignment; a
one-element tuple has the same size and alignment as its element, and `()` is
zero-sized with alignment 1. A tuple is `Copy` when every element is, and
`Sized` when every element is. It has no destructor of its own; its elements
decide whether a future destructor is needed.

## Arrays

A fixed-size array is written `[T; N]`: one element type and one non-negative
length. The length is an integer literal, unsuffixed or suffixed `usize`, a
const generic parameter or visible `const` item in scope, or a braced constant
expression `{ ... }` evaluated in a constant context, and cannot exceed
`u32::MAX` (LLVM's array length limit). The length is part of the type: `[i32; 2]` and `[i32; 3]` never
unify. In `struct Buffer<const N: usize> { data: [u8; N] }`, the length stays
symbolic in the declaration and every field type is computed for each concrete
`Buffer<k>` instance. A negative length or one above the limit is `E3158`; a
symbolic length of a non-`usize` parameter or a braced expression of the wrong
scalar type is `E3155`. A symbolic repeat count is legal in a generic body, and
`[u8; _]` infers its length from the expected type or the argument that types
the value.

```seal
struct Buffer<const N: usize> {
  data: [u8; N],
}

let mut values: [i32; 4] = [1, 2, 3, 4];
values[1] = 20;
let zeros = [0; 8];
let empty: [i32; 0] = [];
```

An array literal keeps source order. `[value; N]` evaluates `value` once and
copies it into every element, so the element type must be `Copy`; this is checked
even when `N` is zero. `[]` has no element from which to infer a type, so it needs
an expected array type (`E3019`). A literal whose element or length disagrees
with its annotation is a normal type mismatch.

Indexing is written `base[index]` and selects a place, so it can be read,
assigned, borrowed, or projected further. Arrays and slices keep built-in
indexing: the index type is exactly `usize`, an unsuffixed integer literal
adopts `usize`, a constant out-of-range array index is `E3022` at compile time,
and a runtime index is evaluated once and bounds-checked before the access. An
out-of-range value panics with status 101.

A custom base instead implements `Index<Key>` for reads and `IndexMut<Key>` for
writes, compound assignments, and exclusive borrows. `Index` declares the
element as the associated type `Output`; `IndexMut` extends `Index<Key>`, so an
implementation supplies both and reuses the same output. The index expression
selects the `Key` type and must select exactly one implementation (`E3053`),
while the implementation's `Output` definition fixes the element type (`E3129`
when it stays unresolved). Both methods return a reference into the base, so the
result is still a place and can be nested. A write without `IndexMut` is
`E3054`. A type with neither built-in indexing nor a matching protocol is
`E3021`, and indexing a value that is not a place is `E2013`.

A simple assignment evaluates its value before the target place, so
`grid[0] = grid[0] + 1` ends the shared read before `IndexMut` borrows the
base. A compound assignment or update evaluates the target place once first,
because it reads the old value through that place; the right-hand side follows.

The size is `N × size(T)` and the alignment is `align(T)`. A zero-length array
occupies no bytes but keeps the element alignment. Nested arrays multiply their
sizes. A type whose size overflows or exceeds the target address space is
`E3023`. Arrays derive `Copy`, `Sized`, and `Drop` from their element: an array
of references is `Copy`, an array of structs without a `Copy` implementation is
not, and an array of `str` is unsized.

Initialization is tracked per element. `let mut a: [i32; 2]; a[0] = 1; a[1] = 2;`
initializes the array field by field, reading `a[0]` before its assignment is an
error, and a whole assignment initializes every element at once. A write through
a runtime index requires the whole array to be initialized, because the compiler
cannot prove which element remains untouched.

## Slices

A slice is an unsized view over a contiguous sequence: it is written `[T]` and
only appears behind a reference. `*[T]` and `*mut [T]` are fat pointers holding
the element address and the element count, so the length is available in O(1)
without a terminator or a second parameter.

```seal
func sum(values: *[i32]) -> i32 {
  let mut index: usize = 0;
  let mut total = 0;
  while index < len(values) {
    total = total + values[index];
    index = index + 1;
  }
  total
}

func main() -> i32 {
  let values = [1, 2, 3, 4];
  let all: *[i32] = &values;       // array-to-slice coercion
  let middle = &values[1..3];      // bounded range
  let tail = &values[2..];         // open end
  let head = &values[..2];         // open start
  sum(all) + sum(middle) + sum(tail) + sum(head)
}
```

A range is written `base[start..end]`, with either bound optional. It denotes an
unsized place; it must be borrowed, and the borrow creates the fat reference.
Both bounds are `usize`. For an array, literal bounds are checked against the
length at compile time (`E3022`); a start greater than the end is `E3026`. At
run time, `start <= end <= length` is checked once, before the reference is
built, and a violation panics with status 101. A full `[..]` range needs no
check. Ranges work on arrays and on existing slice references, so `&tail[1..]`
reborrows a smaller view.

An array reference coerces to a slice reference when the expected type requires
one: `let s: *[i32] = &values;` accepts `&[i32; N]`, while `let r = &values;`
keeps the full array type. Slicing `&mut values[..]` requires a writable source:
a `mut` binding, an array field of one, or a `*mut [T]` reference (`E3017`).
Indexing a slice reference auto-dereferences it, so `values[index]` works for
`*[T]` and `*mut [T]`; the index is evaluated once and checked against the
runtime length before the access. Reading `*slice` as a value is rejected
because `[T]` is unsized (`E3024`), and a bare range is rejected for the same
reason.

`len(slice)` is the built-in length operator. It takes exactly one `*[T]` or
`*mut [T]` and returns `usize`; other types are `E3025`, and the wrong argument
count is `E2014`. A user function named `len` shadows the built-in. `slice.len()`
is the method form and returns the same value from the fat pointer's length
member. A slice is neither `Copy` nor `Sized` nor owning: the reference is
`Copy`, and creating or copying it extends the loan of the underlying storage
like any other reference.

## Operator and propagation protocols

Seal installs nine compiler-owned traits: six for operators and propagation,
`Deref` and `DerefMut` for dereference ([`language/deref.md`](language/deref.md)),
and `EntryReturn` for the entry point's return conversion
([`language/entry-return.md`](language/entry-return.md)). They cannot be
redeclared (`E2066`), and a sequence implementation cannot target an array,
slice, or reference to one (`E2067`): built-in sequences keep their
bounds-checked behavior.

```text
Try<Output, Residual> { func branch(self: Self) -> ControlFlow<Residual, Output>; }
FromResidual<Residual> { func from_residual(residual: Residual) -> Self; }
IntoIterator {
  type Item;
  type IntoIter: Iterator<Item = Self::Item>;
  func iter(self: Self) -> Self::IntoIter;
}
Iterator {
  type Item;
  func has_next(self: *Self) -> bool;
  func next(self: *mut Self) -> Self::Item;
  // Default cursor methods, inherited by every implementation:
  func all<P: FnMut(Self::Item) -> bool>(self: *mut Self, predicate: P) -> bool
    where Self: Sized;
  func any<P: FnMut(Self::Item) -> bool>(self: *mut Self, predicate: P) -> bool
    where Self: Sized;
  func count(self: *mut Self) -> usize;
  func fold<B, P: FnMut(B, Self::Item) -> B>(self: *mut Self, init: B, f: P) -> B
    where Self: Sized;
  func for_each<P: FnMut(Self::Item)>(self: *mut Self, f: P) -> ()
    where Self: Sized;
  func find<P: FnMut(*Self::Item) -> bool>(self: *mut Self, predicate: P) -> Option<Self::Item>
    where Self: Sized;
  func find_map<B, P: FnMut(Self::Item) -> Option<B>>(self: *mut Self, f: P) -> Option<B>
    where Self: Sized;
  func position<P: FnMut(*Self::Item) -> bool>(self: *mut Self, predicate: P) -> Option<usize>
    where Self: Sized;
  func last(self: *mut Self) -> Option<Self::Item>;
  func nth(self: *mut Self, n: usize) -> Option<Self::Item>;
  func reduce<P: FnMut(Self::Item, Self::Item) -> Self::Item>(self: *mut Self, f: P)
    -> Option<Self::Item> where Self: Sized;
}
Index<Key> {
  type Output: ?Sized;
  func index(self: *Self, key: Key) -> *Self::Output;
}
IndexMut<Key>: Index<Key> {
  func index_mut(self: *mut Self, key: Key) -> *mut <Self as Index<Key>>::Output;
}
Deref {
  type Target: ?Sized;
  func deref(self: *Self) -> *Self::Target;
}
DerefMut: Deref {
  func deref_mut(self: *mut Self) -> *mut <Self as Deref>::Target;
}
EntryReturn {
  func into_exit_code(self: Self) -> i32;
}
```

`ControlFlow` is a compiler-owned enum and cannot be redeclared (`E2118`):

```text
enum ControlFlow<B, C> { Break(B), Continue(C) }
```

`Try::branch` takes its receiver by value and returns the two propagation
outcomes. A carrier has exactly one `Try` implementation (`E2117`), because `?`
must not choose an output or residual from context. `FromResidual` may have
several implementations for one destination, one for each residual type.

The standard library declares one marker per canonical carrier in
`core::try_residual` (`std::try_residual` re-exports it):

```text
enum OptionResidual { Missing }
enum ResultResidual<E> { Err(E) }
```

`Option<T>` implements `Try<T, OptionResidual>` and
`FromResidual<OptionResidual>`; `Result<T, E>` implements
`Try<T, ResultResidual<E>>` and `FromResidual<ResultResidual<E>>`. The markers
are ordinary enums, not carriers with a hole, and they preserve the original
error value when the destination rebuilds it. No `Residual` trait, generic
associated type, or never type is involved.

The explicit conversions are inherent methods:

```text
Option<T>::ok_or<E>(self, error: E) -> Result<T, E>
Result<T, E>::map_err<F, G: Fn(E) -> F>(self, f: G) -> Result<T, F>
Result<T, E>::ok(self) -> Option<T>
```

`ok_or` supplies the error for `Option::None`, `map_err` runs only for
`Result::Err`, and `ok` discards the error. They move the receiver and are the
only supported bridges between the two carriers: `?` never applies an implicit
`From` conversion. A `Result` destination with a different error type needs a
`map_err` before `?`, and an `Option` source needs `ok_or`.

A postfix `?` requires the operand type `C` to implement `Try<O, R>` and the
destination type `D` to implement `FromResidual<R>`; its type is `O`. The
destination comes from the innermost function or closure return type, not from
an expected type at the expression. The operand is evaluated once and moved
into `branch`. `ControlFlow::Continue` yields its payload;
`ControlFlow::Break` calls `from_residual` and returns that value from the
innermost function or closure.

A `for` loop tries the built-in ranges, arrays, and slices first. For another
source `S`, it peels reference layers and looks for `S: IntoIterator`; if there
is none, it accepts `S: Iterator` directly. When both are available,
`IntoIterator` wins. The associated `IntoIter` type must implement
`Iterator<Item = Self::Item>`, which is checked at the implementation (`E3128`);
the loop reads the selected `Item` without guessing. Duplicate implementations
for one self type are coherence errors (`E2021`); if more than one protocol
candidate still remains, the loop reports `E3050` or `E3052`, and a type that
leaves `Item` or `IntoIter` unresolved is `E3055`.

The source is evaluated once. Its impl may take it by value, by shared
reference, or by exclusive reference, so `for value in &collection` and
`for value in &mut collection` are ordinary protocol selections. The cursor is
stored for the loop's lifetime. `has_next` does not mutate it, `next` advances
it, and the item is moved into the pattern. A non-`Copy` item therefore moves
once per iteration, and a refutable pattern filters elements according to the
normal `for` pattern rules. `break` leaves the loop, while `continue` returns to
`has_next` without calling `next` twice.

Custom indexing is selected by the shape of the place. Reads use `Index`;
writes, compound assignments, increment/decrement, and exclusive borrows use
`IndexMut`. The key expression is evaluated once and its type selects the
implementation, while that implementation's `Output` fixes the element type.
`IndexMut` extends `Index<Key>`: an implementation must also supply `Index`,
and the inherited declaration serves reads. Implementing only `Index` still
rejects writes with `E3054`. Unlike built-in arrays and slices, the compiler
does not add a bounds check to a custom implementation; the implementation owns
the validity and lifetime of the reference it returns. A returned reference
keeps the base loan alive through the ordinary call and borrow rules.

Protocol methods are ordinary trait methods. Static calls are direct after
monomorphization, and `*dyn Index<Key, Output = Value>` or `*mut dyn
IndexMut<Key, Output = Value>` uses the existing vtable dispatch. `Iterator` is
object-safe when its `Item` is bound, while `IntoIterator` is not dyn-compatible
because `iter` takes `self` by value, so forming `dyn IntoIterator` is `E2065`
before monomorphization.

The default `Iterator` methods advance the same cursor through `has_next` and
`next`. `all` stops at the first item that makes its predicate return `false`,
and `any` stops at the first item that makes its predicate return `true`; both
return `true` and `false` respectively for an empty or exhausted cursor. `count`
consumes every remaining item and returns the count as `usize`. `fold` starts
with `init` and replaces the accumulator with `f(acc, item)` for each item;
`for_each` calls its closure once per item and returns `()`. `find` returns the
first accepted item, borrowing the current item as `*Item` for the predicate so
the item stays available to return. `find_map` stops at the first call that
returns `Option::Some`; `position` returns the zero-based index of the first
accepted item. `last` returns the final remaining item or `Option::None`,
`nth(n)` consumes and skips `n` items and returns the next one, and `reduce`
returns `Option::None` for an empty cursor or folds the first item with the rest
using `f(acc, item)`. Every method leaves the cursor advanced past the items it
consumed and stops without another `next` call after exhaustion.

Generic defaults require `Self: Sized` because their extra type parameters
cannot be stored in a vtable. They are absent from trait-object vtables, and a
call through `*dyn Iterator` reports `E3027` naming the `Self: Sized`
requirement instead of an internal layout error. The non-generic defaults
`count`, `last`, and `nth` stay dispatchable through `*dyn Iterator`, so dynamic
callers can use them alongside `has_next` and `next`. When compiling without a
core package that declares `Option`, only the self-contained defaults
(`all`, `any`, `count`, `fold`, `for_each`) are installed; `find`, `find_map`,
`position`, `last`, `nth`, and `reduce` are added once the core `Option` enum
exists.

`EntryReturn` is not an operator protocol: it is the process entry point's
return contract. An entry point may return `()`, `i32`, or a sized concrete type
with exactly one implementation; the compiler calls `into_exit_code` once with
the returned value and uses its `i32` as the exit status. `i32` and `()` are
direct forms and are not implementors, so a scalar entry needs no library.
`into_exit_code` takes `Self` by value, so `EntryReturn` is not
object-safe (`E2065`), and its name is reserved (`E2066`). `core` implements it
for `Result<T, E>`, where `Ok` exits `0` and `Err` exits `1`; see
[`language/entry-return.md`](language/entry-return.md).

## The `Drop` trait

`Drop` is the compiler-owned trait that decides what happens when a value's
scope ends. It is installed like the protocols and cannot be redeclared
(`E2066`):

```text
Drop { func drop(self: *mut Self); }
```

The receiver is `*mut Self`, the method takes no other parameter, and the return
type is `()`; any other shape is `E2024`. An implementation must cover the whole
declaration: `impl Drop for Pair<T>` is valid, while a specialized
`impl Drop for Pair<i32>` and a second implementation for the same type are
`E3067`. A `Copy` type cannot implement `Drop` (`E3068`), because assignment
would duplicate the value and its destructor, and a `const func drop` is
`E3069`, because a destructor only runs while the program runs.

The trait is not a requirement a generic function can ask for: a bound or a
supertrait naming `Drop` is `E3064`, and `*dyn Drop` is `E3066`. The destructor
is not part of the callable interface either: `value.drop()` and
`Drop::drop(&mut value)` are `E3065`, because the compiler has already decided
when the value is released.

The built-in `drop(value)` releases a value early. It returns `()` and consumes
its operand exactly like a move: a non-`Copy` place is moved, so the destructor
runs at the call and any later use is `E5005`, while a `Copy` value, a
reference, or a raw pointer is accepted and does nothing. Moving a field out of
a type that implements `Drop` stays `E5014`. The name is not reserved: a user
function or binding named `drop` shadows the built-in, as with `len`.

A validated implementation is recorded on the type context. The drop glue of
the concrete type calls the destructor first and then drops the fields that need
dropping, in the order the memory model defines. Generic code uses the
destructor without naming it: monomorphization instantiates the recorded method
for each concrete argument list, and code generation calls that instance from
the glue.

A `static` is initialized before the program starts and is never released, so
its destructor never runs; only a value a scope owns is dropped. Constant
evaluation has no scope to leave either, so a constant initializer or a
`const func` that drops a value whose type declares a destructor is `E4028`.
Constructing such a value and initializing a `const` or `static` with it, or
returning it from a `const func`, is allowed.

## Methods

A method call has the postfix form `.name(arguments)` and resolves from the
receiver's type. On a struct or `str`, an inherent method declared in an `impl`
block is tried first; on scalars, sequences, strings, and references to them,
lookup uses the closed compiler-owned intrinsic catalog. Checked-reference
layers and `Deref` targets are followed before lookup when the receiver has no
such member itself, so `(*reference).abs()` and `reference.abs()` resolve to the
same scalar method, and a `*Point` can call a `Point` method written for `*Point`.
There is no method value. A call on a nominal type, a type parameter, or an
intrinsic receiver is static: a trait method on a concrete type is a direct call
to the implementing function or to the trait's default body when the impl omits
it, and a method declared by a trait bound records the trait method until
monomorphization selects the implementation or default. A call through
`*dyn Trait` or `*mut dyn Trait` is dynamic and loads the function from the
receiver's vtable, as described under trait objects below. Methods and impls may
declare type parameters in both cases. An unknown name is `E3027`, an associated
function written as a method is `E2019`, and a method written as `Type::name` is
`E2019` as well.

```seal
func main() -> i32 {
  let mut values = [3, -1, 2];
  values.reverse();
  values.fill(7);
  (-5).abs().clamp(0, 3) + values.len().to_i32()
}
```

A method call evaluates its receiver first, then its arguments left to right, and
then performs the operation. Arguments must match the selected signature
exactly; the wrong count is `E3028`. Methods chain without temporaries in the
syntax, and an array, slice, or struct expression may be a temporary receiver. A
modifying method requires a writable place: a `mut` binding, a field reached
through one, or a `*mut T` reference. A shared reference, a shared slice, or an
immutable binding is `E3029`. Calling a modifying method on a temporary is
accepted because the temporary's storage does not outlive the call.

### User-defined inherent methods

An `impl` block attaches functions to one nominal struct declared in the same
module. A function whose first parameter is named `self` is an instance method;
its receiver type is written explicitly and must be the struct, `*Struct`, or
`*mut Struct`. The shorthand `self`, `*self`, `*mut self`, and region forms
`*'a self` and `*mut 'a self` write the same receiver without repeating the
type: they mean `self: Self`, `self: *Self`, `self: *mut Self`, `self: *'a Self`,
and `self: *mut 'a Self`, with the same receiver and region rules. Raw-pointer
shorthand (`*raw self`, `*raw mut self`) parses the same way and is rejected by
receiver validation (`E2016`). A function without `self` is associated and is
called through the type with `Struct::name(...)`.

```seal
struct Point {
  x: i32,
  y: i32,
}

impl Point {
  func new(x: i32, y: i32) -> Point {
    Point { x: x, y: y }
  }

  func sum(self: *Point) -> i32 {
    (*self).x + (*self).y
  }

  func shift(self: *mut Point, dx: i32, dy: i32) {
    (*self).x += dx;
    (*self).y += dy;
  }
}

func main() -> i32 {
  let mut point = Point::new(19, 22);
  point.shift(1, 2);
  point.sum()
}
```

A value receiver (`self` or `self: Point`) moves or copies the receiver as an
ordinary argument. A shared receiver (`*self` or `self: *Point`) borrows it
shared; an exclusive receiver (`*mut self` or `self: *mut Point`) borrows it
exclusively and requires a writable place. When the receiver expression already
has the declared reference type it is passed unchanged; otherwise a receiver of
the struct type is borrowed automatically. A receiver of another type is
`E3031`.

Inside an `impl`, `Self` is the concrete self type. `Self { ... }` constructs a
struct or union, `Self::Variant`, `Self::Variant(...)`, and
`Self::Variant { ... }` construct enum variants, and the same paths match
values in patterns; field, arity, visibility, and exhaustiveness checks are the
same as for the written type. `Self::CONST` and `Self::func(...)` read
associated constants and call associated functions, including through a trait
implemented for the self type. Generic impls substitute their own type and
region arguments, and an impl through a type alias uses the underlying
declaration. A trait default body has no concrete self type, so constructing or
matching `Self` there is `E2128`; `Self::CONST` and `Self::func(...)` keep their
symbolic trait meaning. A primitive impl reaches associated functions on the
primitive, such as `Self::default()`, but cannot construct an aggregate.

Methods and associated functions share one namespace per type, so two impls may
not define the same name and a function may not be both associated and an
instance method (`E2017`). Different types may use the same method names; the
receiver's type selects the impl, and the generated symbol includes the type.
`self` must be the first parameter (`E2016`), and the impl target must be a
struct (`E2015`); the compiler-owned `core::str` module is the reserved
exception that supplies the inherent string surface. The ordinary borrow checker
sees the automatic receiver borrow as a real loan, so a live conflicting loan is
`E5008`.

### Traits and static dispatch

A trait declares a set of methods, each with a signature and optionally a
default body. `Self` in a signature stands for the implementing struct,
including in the receiver, so one declaration describes every implementor.
A default body may use `Self::Item`, `Self::CONST`, and `Self::func(...)` for
the trait's associated members, but it cannot construct or pattern-match `Self`
as an aggregate (`E2128`).
`impl Trait for Struct` supplies a function for each required method; a method
with a default body may be omitted, and the implementation then inherits that
body.

```seal
struct Circle {
  radius: i32,
}

trait Shape {
  func area(self: *Self) -> i32;
  func unit() -> i32;
}

impl Shape for Circle {
  func area(self: *Circle) -> i32 {
    (*self).radius * (*self).radius
  }

  func unit() -> i32 {
    1
  }
}

func main() -> i32 {
  let circle = Circle { radius: 3 };
  circle.area() + Circle::unit()
}
```

Traits and impls may declare type parameters. An impl header is matched
structurally: `impl<K> Keyed<K> for Pair<K, K>` applies to `Pair<i32, i32>`, and
`impl<T> Keyed<i32> for Pair<T, i32>` fixes the trait argument while leaving the
self argument open. A trait impl may target a sized primitive, array, tuple, or
reference. An inherent impl in a user package targets a struct, enum, or union
(`E2056`); a standard-library package may also declare inherent members on a
primitive scalar, which is how `core` supplies the built-in methods and the
numeric constants. A user package that writes an inherent impl for a primitive
is `E2082`.

A trait may require other traits with `trait Sub: Super` (or in its `where`
clause). Every `T: Sub` therefore also proves `Super`, and the requirement is
transitive. A cycle in that relation is rejected (`E2064`), and a duplicate
requirement is kept once.

Lookup is ordered: an inherent method on the struct or `str` wins, then the
bounds visible on a type parameter, then the trait methods implemented for a
concrete type, and finally the intrinsic catalog for receivers with no user
method. For `str`, the registered inherent methods are checked before trait
impls and the catalog. A concrete candidate is either the function an impl
supplies or, when the impl omits a method that has a default body, that default
body, so a static trait call is a direct call with no vtable involved. A call through a type parameter
has no known impl yet; it records the trait method and its arguments for
monomorphization instead. When two implemented traits declare the same method
name and nothing earlier resolves it, the call is ambiguous (`E2028`). Seal has
no syntax for naming the trait at a call, so the fix is to rename one of the
methods; an inherent method with the name resolves the call instead.

A default body is checked once, with `Self` as a parameter and with the
implicit `Self: Trait` bound. It may call required methods, other defaults, and
associated functions through `self`; those calls are symbolic and
monomorphization selects the override or the default for the concrete `Self`.
An impl that supplies a method with the same name overrides the default. The
override must have the same receiver, parameter types, and return type after
`Self` and the trait arguments are replaced (`E2024`).

```seal
struct Circle { radius: i32 }

trait Shape {
  func area(self: *Self) -> i32;
  func twice(self: *Self) -> i32 { self.area() * 2 }
  func unit() -> i32 { 1 }
}

impl Shape for Circle {
  func area(self: *Circle) -> i32 {
    (*self).radius * (*self).radius
  }
}

func main() -> i32 {
  let circle = Circle { radius: 3 };
  circle.twice() + Circle::unit()
}
```

Here `twice` dispatches to the override of `area`, and `Circle::unit()` uses
the default associated function because the impl omits it. `Self::unit()`
inside a default body is symbolic in the same way: it selects the override when
the concrete impl supplies one. An inherent associated function with the same
name still wins over the trait default. An associated function with a default
body is not dispatchable through `dyn Trait`; object safety still rejects every
associated function without a receiver (`E2065`).

A primitive scalar can qualify an associated function as well. `i32::zero()`
resolves the trait method through the implementation registered for the
canonical `i32` type; `c_int::zero()` and `size_t::zero()` select the same
implementations as `i32` and `usize`. The primitive itself has no type
parameters, so `i32::<u8>::zero()` is `E2053`. A method declared with a
receiver remains a method and is `E2019` when written as `i32::method()`.

Implementing a trait is checked as a complete contract. Every declared method
without a default body must be present (`E2022`), nothing else may appear in the
block (`E2023`), and the receiver, parameter types, and return type must match
the declaration after `Self` and the trait arguments are replaced (`E2024`). A
trait receiver uses one of the three `Self` forms or their shorthand (`self`,
`*self`, `*mut self`; `E2016`), while an impl writes the concrete type or the
same shorthand. A type implements a trait once: an identical header is
`E2021`, and two headers that can describe the same instance are rejected as
overlapping (`E2058`), with the unifying substitution in the message. Bounds on
an impl do not make it disjoint, so `impl<T: Copy> Trait for Pair<T, T>`
overlaps `impl<T> Trait for Pair<T, T>`. A trait name is neither a type nor a
value (`E2027`), and `Self` outside a trait or impl is `E2059`.

A method that declares `self: *Struct` (or the shorthand `*self`) can also be
called through a `*mut Struct` receiver: the compiler reborrows it as `*Struct`, a shared loan of
the pointee, so the borrow checker sees the same access a written `&*reference`
would create. The conversion is one-way; a `*Struct` never reaches an exclusive
receiver (`E3031`). A trait may declare an associated function with no receiver,
which is called as `Struct::name()` like an inherent one and may also have a
default body.

#### Associated types

A trait may declare a type that every implementation chooses. The declaration is
written with `type Name;` inside the trait body and may carry bounds, including
`?Sized`. An implementation supplies exactly one definition, either as
`type Name = Type;` in the body or as `Trait<Name = Type>` in the header:

```seal
struct Numbers { value: i32 }

trait Container {
  type Item;
  func first(self: *Self) -> Self::Item;
}

impl Container for Numbers {
  type Item = i32;
  func first(self: *Numbers) -> i32 { (*self).value }
}

func read<T: Container>(value: *T) -> T::Item {
  value.first()
}
```

`Self::Name` names the projection inside the trait, `T::Name` resolves it
through a bound, and `<T as Trait>::Name` is the qualified form that always
resolves. The shorthand requires exactly one visible trait that declares the
name; zero or several candidates are `E3129`. A projection on a concrete base
with no implementation is also `E3129` rather than a failed proof inside a body.

A declaration is `Sized` unless it is written `?Sized`; a `Copy` or trait bound
is an obligation on every definition (`E3128`). Monomorphization replaces every
projection with the chosen type before layout, so no representation, ABI, or
vtable slot is added. The declaration cannot have a default type and the
parameter list is reserved (`E3123`); the complete rules are in
[`language/associated-types.md`](language/associated-types.md).

### Trait objects and dynamic dispatch

`dyn Trait` is an unsized type denoting any value of a concrete type implementing
`Trait`. It can only appear behind a reference: `*dyn Trait` gives shared access
and `*mut dyn Trait` gives exclusive access. Both are `Copy` fat pointers of two
words, `{ data, vtable }`, with the data address first and the vtable address
second. The mutability is static in the reference kind; both forms share one
representation.

```seal
trait Shape {
  func area(self: *Self) -> i32;
}

struct Circle { radius: i32 }
struct Square { side: i32 }

impl Shape for Circle {
  func area(self: *Circle) -> i32 { (*self).radius * (*self).radius }
}

impl Shape for Square {
  func area(self: *Square) -> i32 { (*self).side * (*self).side }
}

func area(shape: *dyn Shape) -> i32 {
  shape.area()
}

func main() -> i32 {
  let circle = Circle { radius: 3 };
  let square = Square { side: 4 };
  area(&circle) + area(&square)
}
```

A trait argument after `dyn` must be fully written, so a generic trait object
spells its arguments (`dyn Convert<i32>`). Coercion happens at an expression
with an expected trait-object type: `*S` becomes `*dyn Trait`, `*mut S` becomes
`*mut dyn Trait`, `*raw S` becomes `*raw dyn Trait`, and `*raw mut S` becomes
`*raw mut dyn Trait` when `S` implements the trait. The pointer family and
mutability are preserved, so a `*mut S` does not implicitly become `*dyn Trait`
(`E3047`); write `&*pointer` to reborrow it as shared. A concrete type that does
not implement the trait is `E3046`. Coercion keeps the data address and records
the original loan, so it neither copies the value nor allocates.

The source pointee must be sized. A `T: ?Sized` parameter has no vtable to
attach even when `T: Trait`, because the instance may be a slice, `str`, or a
custom DST; the compiler reports `E3047`. Require `T: Sized` to coerce, or keep
the pointer relaxed and obtain a checked view with `unsafe raw_view(pointer)`
when the concrete metadata is already known.

A trait is usable as a trait object only when every method is dispatchable: a
receiver of `*Self` or `*mut Self`, no bare `Self` in any other parameter or
return type, no generic method type parameters, and no associated function.
A `Self`-rooted projection such as `*Self::Item` is allowed, because the object
binds the type. Violations are `E2065` when the `dyn` type is formed, not when
the trait is declared; the same trait remains usable for static dispatch.
Supertraits must themselves be dispatchable, and their methods are part of the
principal object's vtable.

A trait object of a trait with associated types must write every one of them as
a binding: `*dyn Container<Item = i32>`. A missing binding is `E3130`, an
unknown name is `E3125`, and a coercion whose implementation chooses another
type is `E3131`. A supertrait's associated type is determined by the
supertrait declaration (`trait Sub: Container<Item = i32>`) or by the object's
own bindings. The binding is part of the object's type identity and its vtable
key, so two objects that differ only in an associated type never share a vtable.

Lookup on a trait object starts with the principal trait, then its supertraits
depth-first in declaration order, with duplicate methods kept once. A method
only a supertrait declares is callable through `*dyn Sub` because `Sub: Super`
proves it. Two traits that declare the same method and are not resolved earlier
make the call ambiguous (`E2028`). A method taking `self: *mut Self` requires a
`*mut dyn Trait` receiver; calling it through `*dyn Trait` is `E3029`. A shared
receiver called through `*mut dyn Trait` is reborrowed as shared, so the callee
cannot write while the shared loan is live.

Each `(concrete type, fully substituted trait reference)` pair has one vtable,
emitted as a constant in the program. Its layout is compiler-private, not a
stable external ABI:

```text
slot 0: drop_in_place  fn(*mut u8)
slot 1: size           usize
slot 2: align          usize
slot 3..: method pointers
```

Method slots follow the principal trait's methods in declaration order, then
supertrait methods depth-first in declaration order, deduplicated by method
identity on first occurrence. The slot is fixed at compile time and shared by
type checking, MIR, monomorphization, and code generation. A dynamic call loads
the slot from the vtable already embedded in the receiver; it never searches for
the concrete type at runtime. The drop slot names the concrete type's drop
glue, an internal function that runs the declared destructor and then drops the
fields; it is empty for a type that declares none. The size and alignment slots
complete the header. A reference to a trait object is still a borrowed view:
converting to it, copying it, and reborrowing it copy only the two pointer
words.

### Signed and unsigned integers

Both families share these methods on every width (`u8` through `u128`, `usize`,
`i8` through `i128`, `isize`); `Self` is the receiver's exact type and `N` its
bit width. Integer methods receive the value by copy unless a row says the
receiver is exclusive. All pure methods are available in constant contexts.

#### Arithmetic, comparison, and rounding

| Method | Signature | Behavior |
|--------|-----------|----------|
| `min` | `(other: Self) -> Self` | Smaller value, signed comparison for `Int` |
| `max` | `(other: Self) -> Self` | Larger value, signed comparison for `Int` |
| `clamp` | `(min: Self, max: Self) -> Self` | Panics unless `min <= max` |
| `abs_diff` | `(other: Self) -> UnsignedSame` | `abs(self - other)` without overflow; signed inputs return the unsigned same-width type |
| `midpoint` | `(other: Self) -> Self` | Floor average `(self & other) + ((self ^ other) >> 1)` |
| `pow` | `(exp: u32) -> Self` | Exponentiation by squaring; wraps on overflow, `exp = 0` yields `1` |
| `isqrt` | `() -> Self` | Floor square root; panics when the receiver is negative |
| `div_euclid` | `(rhs: Self) -> Self` | Euclidean quotient; panics on zero divisor or signed overflow |
| `rem_euclid` | `(rhs: Self) -> Self` | Euclidean remainder; panics on zero divisor or signed overflow |
| `div_ceil` | `(rhs: Self) -> Self` | Ceiling quotient; panics on zero divisor, wraps on overflow |
| `next_multiple_of` | `(rhs: Self) -> Self` | Smallest multiple `>= self` when `rhs > 0`, or largest multiple `<= self` when `rhs < 0`; panics on zero divisor, wraps on overflow |
| `is_multiple_of` | `(rhs: Self) -> bool` | `self % rhs == 0`; `0.is_multiple_of(0)` is true and any non-zero value modulo zero is false |
| `is_power_of_two` | `() -> bool` | True for an unsigned value with one set bit, or a positive signed power of two |
| `next_power_of_two` | `() -> Self` (unsigned only) | Smallest power of two `>= self`; `0` and `1` map to `1`, and overflow wraps to `0` |
| `ilog` | `(base: Self) -> u32` | Floor logarithm; panics unless `self > 0` and `base >= 2` |
| `ilog2` | `() -> u32` | Floor base-2 logarithm; panics unless `self > 0` |
| `ilog10` | `() -> u32` | Floor base-10 logarithm; panics unless `self > 0` |

`div_ceil`, `pow`, `next_multiple_of`, and `next_power_of_two` follow Seal's
wrapping integer arithmetic when the mathematical result exceeds `Self`'s range.
Unlike Rust, this does not depend on the optimization level or on debug versus
release builds. `div_euclid` and `rem_euclid` are checked like ordinary division:
zero divisor and signed `MIN / -1` panic. `midpoint` rounds toward negative
infinity for signed operands.

#### Wrapping, saturating, overflowing, strict, and unchecked forms

`wrapping_*` covers `add`, `sub`, `mul`, `div`, `div_euclid`, `rem`, `rem_euclid`,
`neg`, `shl`, `shr`, and `pow`; `saturating_*` covers `add`, `sub`, `mul`, `div`,
and `pow`; `overflowing_*` covers `add`, `sub`, `mul`, `div`, `div_euclid`, `rem`,
`rem_euclid`, `neg`, `shl`, `shr`, and `pow`; `strict_*` covers `add`, `sub`,
`mul`, `div`, `div_euclid`, `rem`, `rem_euclid`, `neg`, `shl`, `shr`, and `pow`.
`pow` is also available as the ordinary `pow` method above.
Unsigned integers additionally provide `wrapping_add_signed`,
`wrapping_sub_signed`, `saturating_add_signed`, `saturating_sub_signed`,
`overflowing_add_signed`, `overflowing_sub_signed`, `strict_add_signed`, and
`strict_sub_signed`, whose parameter is the signed integer of the same width
(`u16` takes `i16`). Their right-hand side is interpreted as a signed value and
the result is clamped or wrapped to the unsigned receiver's range.

| Family | Signature | Behavior |
|--------|-----------|----------|
| `wrapping_add/sub/mul/neg/shl/shr/pow` | `(rhs: Self) -> Self` or `() -> Self` | Result modulo 2^N; shift counts are masked by `N - 1` |
| `wrapping_div/div_euclid/rem/rem_euclid` | `(rhs: Self) -> Self` | Panics on zero divisor; signed `MIN / -1` wraps |
| `saturating_add/sub/mul/div/pow` | `(rhs: Self) -> Self` | Clamps to the receiver's bounds; division by zero still panics |
| `overflowing_add/sub/mul/div/div_euclid/rem/rem_euclid/neg/shl/shr/pow` | `(rhs: Self) -> (Self, bool)` or `() -> (Self, bool)` | Wrapped value and an overflow flag; division by zero panics, signed `MIN / -1` reports overflow with wrapped value, and shift flags are true when the unmasked count is `>= N` |
| `strict_add/sub/mul/div/div_euclid/rem/rem_euclid/neg/shl/shr/pow` | `(rhs: Self) -> Self` or `() -> Self` | Panics on any overflow, zero divisor, or shift count `>= N`; never wraps |
| `unchecked_add/sub/mul` | `(rhs: Self) -> Self` | Unsafe; requires no overflow |
| `unchecked_shl/shr` | `(rhs: u32) -> Self` | Unsafe; requires `rhs < N` |

`wrapping_*`, `saturating_*`, `overflowing_*`, and `strict_*` division and
remainder methods still panic on a zero divisor, and the Euclid variants keep
the Euclidean remainder in `0..|rhs|`. The `unchecked_*` methods require an
`unsafe` block and an explicit documented precondition. Const evaluation and
the VM report a deterministic precondition violation; code generation emits the
unchecked operation without guards, so violating the precondition there is
undefined behavior, like other unsafe operations.

`strict_*` panics are never disabled by optimization flags. The panic messages
are `attempt to divide by zero`, `attempt to compute an overflow`,
`attempt to shift by an out-of-range amount`, and
`unchecked integer operation precondition violated`; the logarithm messages are
`argument of integer logarithm must be positive` and
`base of integer logarithm must be at least 2`, and the square-root message is
`argument of integer square root cannot be negative`.

#### Checked Option-returning forms

The following `const func` methods are provided by `core::numeric` on every
integer width, including the C scalar aliases. They return `Option::Some` with
the result or `Option::None` for the failure named in the table; they never
panic on overflow or a zero divisor and work in constant contexts.

| Method | Signature | `Option::None` when |
|--------|-----------|---------------------|
| `checked_add`, `checked_sub`, `checked_mul` | `(rhs: Self) -> Option<Self>` | the mathematical result is outside `Self` |
| `checked_add_signed`, `checked_sub_signed` | `(rhs: SignedSame) -> Option<Self>` (unsigned only) | the signed right-hand side moves the result outside the unsigned range |
| `checked_div`, `checked_div_euclid`, `checked_rem`, `checked_rem_euclid` | `(rhs: Self) -> Option<Self>` | `rhs == 0`, or signed `MIN / -1` for the division and remainder overflow case |
| `checked_neg` | `() -> Option<Self>` | the negation overflows (`MIN` for signed, non-zero for unsigned) |
| `checked_shl`, `checked_shr` | `(rhs: u32) -> Option<Self>` | `rhs >= N` |
| `checked_pow` | `(exp: u32) -> Option<Self>` | the power overflows |
| `checked_next_multiple_of` | `(rhs: Self) -> Option<Self>` | `rhs == 0` or the next multiple overflows; positive `rhs` rounds toward positive infinity, negative `rhs` toward negative infinity, and `rhs` equal to `1` or `-1` returns `self` even for `MIN` |
| `checked_next_power_of_two` | `() -> Option<Self>` (unsigned only) | the result does not fit in `Self` |
| `checked_signed_diff` | `(rhs: Self) -> Option<SignedSame>` (unsigned only) | `self - rhs` does not fit in the signed same-width type |
| `checked_cast_signed` | `() -> Option<SignedSame>` (unsigned only) | `self` is greater than the signed same-width maximum |
| `checked_ilog` | `(base: Self) -> Option<u32>` | `self <= 0` or `base < 2` |
| `checked_ilog2`, `checked_ilog10` | `() -> Option<u32>` | `self <= 0` |
| `highest_one`, `lowest_one` | `() -> Option<u32>` | `self == 0`; otherwise the index of the highest or lowest set bit |
| `checked_div_exact` | `(rhs: Self) -> Option<Self>` | `rhs == 0`, signed `MIN / -1`, or the quotient overflows; also returns `Option::None` when the remainder is non-zero |

#### Parsing

Every integer type exposes three associated `const func` parsers from
`core::numeric`; they work in constant and run-time contexts and reuse
`ParseError`/`ParseErrorKind` from `core::from_str`.

| Function | Signature | Behavior |
|----------|-----------|----------|
| `from_str_radix` | `Type::from_str_radix(src: *str, radix: u32) -> Result<Self, ParseError>` | Parses an optional `+`, a leading `-` only for signed types, and one or more digits valid in `radix`; accepts uppercase and lowercase ASCII digits |
| `from_ascii` | `Type::from_ascii(src: *[u8]) -> Result<Self, ParseError>` | Decimal byte-slice form; equivalent to `from_ascii_radix(src, 10)` |
| `from_ascii_radix` | `Type::from_ascii_radix(src: *[u8], radix: u32) -> Result<Self, ParseError>` | Radix byte-slice form |

Both radix functions panic with `radix must be in 2..=36` when `radix < 2` or
`radix > 36`; a constant call with an invalid radix is reported as `E4027`.
Empty input is `ParseErrorKind::Empty` at index `0`; the first invalid byte is
`InvalidDigit` at its byte index, and the first digit that would exceed the type
range is `Overflow` at that digit's byte index. Whitespace, underscores,
trailing bytes, a `-` for unsigned types, and bytes at or above `0x80` are
invalid. The decimal `FromStr` implementations remain the contract for
`str::parse`; the radix parsers accept the same sign, empty-input, and error
index rules.

#### Bits, carries, and bytes

| Method | Signature | Behavior |
|--------|-----------|----------|
| `count_ones` | `() -> u32` | Population count |
| `count_zeros` | `() -> u32` | `N - count_ones()` |
| `leading_zeros` | `() -> u32` | Zero bits before the highest set bit; `N` for zero |
| `trailing_zeros` | `() -> u32` | Zero bits after the lowest set bit; `N` for zero |
| `leading_ones` | `() -> u32` | One bits before the highest clear bit; `N` for all ones |
| `trailing_ones` | `() -> u32` | One bits after the lowest clear bit; `N` for all ones |
| `bit_width` | `() -> u32` | `0` for zero, otherwise `N - leading_zeros()` |
| `isolate_highest_one` | `() -> Self` | Highest set bit alone, or `0` for zero |
| `isolate_lowest_one` | `() -> Self` | Lowest set bit alone, or `0` for zero |
| `reverse_bits` | `() -> Self` | Reverses all `N` bits |
| `rotate_left` | `(amount: u32) -> Self` | Rotates left by `amount` modulo `N` |
| `rotate_right` | `(amount: u32) -> Self` | Rotates right by `amount` modulo `N` |
| `swap_bytes` | `() -> Self` | Reverses byte order; a no-op below 16 bits |
| `unbounded_shl` | `(rhs: u32) -> Self` | Shifts left; returns `0` when `rhs >= N` |
| `unbounded_shr` | `(rhs: u32) -> Self` | Shifts right; returns `0` for unsigned and the sign fill for signed when `rhs >= N` |
| `carrying_add` | `(rhs: Self, carry: bool) -> (Self, bool)` (unsigned only) | Low `N` bits and carry-out of `self + rhs + carry` |
| `borrowing_sub` | `(rhs: Self, borrow: bool) -> (Self, bool)` (unsigned only) | Low `N` bits and borrow-out of `self - rhs - borrow` |
| `carrying_mul` | `(rhs: Self, carry: Self) -> (Self, Self)` (unsigned only) | `(low, high)` of the exact `2N`-bit `self * rhs + carry` |
| `carrying_mul_add` | `(rhs: Self, carry: Self, add: Self) -> (Self, Self)` (unsigned only) | `(low, high)` of the exact `2N`-bit `self * rhs + carry + add` |
| `to_be` / `to_le` / `from_be` / `from_le` | `() -> Self` | Converts to or from big/little-endian byte order; identity on `u8` |
| `to_be_bytes` / `to_le_bytes` / `to_ne_bytes` | `() -> [u8; N / 8]` | Byte representation in the stated order; native order follows target endianness |
| `from_be_bytes` / `from_le_bytes` / `from_ne_bytes` | `(bytes: [u8; N / 8]) -> Self` | Rebuilds the integer from its byte representation |

The carry and borrow operations use the full width for every unsigned type,
including `u8`; `(low, high)` can be destructured or accessed by field.
`carrying_mul_add(rhs, carry, add)` computes `self * rhs + carry + add` without
losing the high bits. Byte arrays for `usize`/`isize` use the target pointer
width. Bit counts, shifts, and reversals operate on the two's-complement bit
pattern for signed types.

#### Signed-only and unsigned-family extras

| Owner | Method | Signature | Behavior |
|-------|--------|-----------|----------|
| `Int` | `abs` | `() -> Self` | Absolute value; `MIN.abs()` returns `MIN` (wrapping) |
| `Int` | `signum` | `() -> Self` | `-1`, `0`, or `1` according to the sign |
| `Uint` | `cast_signed` | `() -> SignedSame` | Reinterprets the `N` bits as the signed same-width type |
| `Uint` | `widening_mul` | `(rhs: Self) -> WidenedSame` | Exact `2N`-bit unsigned product; fixed widths up to 64 bits only (absent on `u128` and pointer-sized types) |

#### ASCII byte methods (`u8` only)

These methods exist only on fixed-width unsigned 8-bit values; `u16`, signed
integers, and `usize` do not receive them. They classify all 256 byte values and
leave non-ASCII bytes unchanged where a conversion applies.

| Method | Signature | Behavior |
|--------|-----------|----------|
| `is_ascii` | `() -> bool` | `0x00..=0x7F` |
| `is_ascii_uppercase` | `() -> bool` | `A..=Z` |
| `is_ascii_lowercase` | `() -> bool` | `a..=z` |
| `is_ascii_alphabetic` | `() -> bool` | `A..=Z` or `a..=z` |
| `is_ascii_alphanumeric` | `() -> bool` | ASCII letter or digit |
| `is_ascii_digit` | `() -> bool` | `0..=9` |
| `is_ascii_hexdigit` | `() -> bool` | `0..=9`, `A..=F`, or `a..=f` |
| `is_ascii_punctuation` | `() -> bool` | ASCII graphic characters excluding letters, digits, and space |
| `is_ascii_graphic` | `() -> bool` | `0x21..=0x7E` |
| `is_ascii_whitespace` | `() -> bool` | Tab, line feed, vertical tab (`0x0B`), form feed (`0x0C`), carriage return, and space |
| `is_ascii_control` | `() -> bool` | `0x00..=0x1F` or `0x7F` |
| `to_ascii_uppercase` | `() -> u8` | Uppercases ASCII letters; other bytes unchanged |
| `to_ascii_lowercase` | `() -> u8` | Lowercases ASCII letters; other bytes unchanged |
| `eq_ignore_ascii_case` | `(other: u8) -> bool` | Case-insensitive equality for ASCII letters; other bytes compare exactly |
| `make_ascii_uppercase` | `() -> ()` | Exclusive receiver; writes the uppercased byte in place, non-const |
| `make_ascii_lowercase` | `() -> ()` | Exclusive receiver; writes the lowercased byte in place, non-const |
| `as_ascii_unchecked` | `() -> char` | Unsafe; requires `self <= 0x7F` and returns the corresponding ASCII character |

`make_ascii_uppercase` and `make_ascii_lowercase` write through the exclusive
receiver and preserve every other byte. They are not available in constant
contexts because Seal constant signatures reject mutable receivers (`E4022`);
this differs from Rust, where those methods are constant. `is_ascii_whitespace`
includes vertical tab (`0x0B`), unlike Rust's stable ASCII whitespace
predicate.

#### Differences from Rust

- Methods take the receiver by value; only `make_ascii_uppercase` and
  `make_ascii_lowercase` take an exclusive receiver and mutate it in place.
- `pow`, `next_multiple_of`, `next_power_of_two`, and `div_ceil` wrap on
  overflow in both debug and release builds, following Seal's ordinary integer
  semantics. The `strict_*` methods always detect overflow; the `checked_*`
  wrappers documented above return `Option` and are available on every integer
  width through `core::numeric`.
- Mutating ASCII case conversion is unavailable in constant contexts.
- Violating an `unchecked_*` precondition is deterministic in constant
  evaluation and the VM (a diagnostic with the exact message above) and
  undefined behavior in optimized native code, as expected for unsafe code.

### Floating point

`Self` is `f32` or `f64`; predicates return `bool` and every other method returns
`Self` unless noted.

| Method | Signature | Behavior |
|--------|-----------|----------|
| `abs` | `() -> Self` | IEEE absolute value |
| `min` | `(other: Self) -> Self` | Smaller value, choosing the non-NaN operand |
| `max` | `(other: Self) -> Self` | Larger value, choosing the non-NaN operand |
| `clamp` | `(min: Self, max: Self) -> Self` | Panics unless `min <= max` |
| `is_nan` | `() -> bool` | True for either NaN |
| `is_finite` | `() -> bool` | True for non-NaN, non-infinite values |
| `is_infinite` | `() -> bool` | True for either infinity |
| `sqrt` | `() -> Self` | Square root, following IEEE rounding |
| `floor` | `() -> Self` | Rounds toward negative infinity |
| `ceil` | `() -> Self` | Rounds toward positive infinity |
| `round` | `() -> Self` | Nearest integer, halfway away from zero |
| `trunc` | `() -> Self` | Rounds toward zero |
| `fract` | `() -> Self` | `self - trunc(self)` |
| `powi` | `(exponent: i32) -> Self` | Raises to an integer power |
| `to_bits` | `() -> u32` or `u64` | Reinterprets the float as its unsigned IEEE bit pattern |
| `from_bits` | `f32::from_bits(bits: u32) -> f32`, `f64::from_bits(bits: u64) -> f64` | Reinterprets an unsigned IEEE bit pattern as a float |

NaN and infinity propagate according to IEEE semantics. `min` and `max` return
the non-NaN operand when exactly one is NaN and NaN when both are; `clamp` panics
when either bound is NaN because the required ordering is not provable.
`floor`, `ceil`, `round`, and `trunc` preserve NaN, infinity, and signed zero.
`to_bits` and `from_bits` are bit reinterpretations, not numeric conversions:
they preserve every bit, including NaN payloads, infinities, and signed zero.
The integer width follows the receiver type (`u32` for `f32`, `u64` for `f64`),
and `from_bits` is written with the width-choosing type qualifier.

### Boolean and character

| Owner | Method | Signature | Behavior |
|-------|--------|-----------|----------|
| `bool` | `not` | `() -> bool` | Logical negation |
| `bool` | `to_i32` | `() -> i32` | `false` becomes `0`, `true` becomes `1` |
| `bool` | `toggle` | `() -> ()` | Flips the receiver in place; requires an exclusive receiver |
| `char` | `is_ascii` | `() -> bool` | True for `U+0000..=U+007F` |
| `char` | `is_ascii_alphabetic` | `() -> bool` | True for `A..=Z` and `a..=z` |
| `char` | `is_ascii_digit` | `() -> bool` | True for `0..=9` |
| `char` | `is_ascii_hexdigit` | `() -> bool` | True for ASCII `0..=9`, `A..=F`, and `a..=f` |
| `char` | `is_ascii_octdigit` | `() -> bool` | True for ASCII `0..=7` |
| `char` | `is_ascii_alphanumeric` | `() -> bool` | True for ASCII letters and digits |
| `char` | `is_ascii_whitespace` | `() -> bool` | Space, horizontal tab, line feed, vertical tab, form feed, or carriage return |
| `char` | `is_ascii_control` | `() -> bool` | True for `U+0000..=U+001F` and `U+007F` |
| `char` | `is_whitespace` | `() -> bool` | True for the Unicode `White_Space` property |
| `char` | `is_control` | `() -> bool` | True for the `Cc` category: `U+0000..=U+001F` and `U+007F..=U+009F` |
| `char` | `to_digit` | `(radix: u32) -> Option<u32>` | Numeric value in `2..=36`; `Option::None` for invalid radix or non-digit |
| `char` | `from_digit` | `char::from_digit(value: u32, radix: u32) -> Option<char>` | Lowercase digit for `value < radix <= 36`; otherwise `Option::None` |
| `char` | `to_ascii_uppercase` | `() -> char` | Uppercases ASCII letters, leaves every other char unchanged |
| `char` | `to_ascii_lowercase` | `() -> char` | Lowercases ASCII letters, leaves every other char unchanged |
| `char` | `len_utf8` | `() -> usize` | UTF-8 encoding length, from 1 through 4 |
| `char` | `to_u32` | `() -> u32` | The Unicode scalar value |

`toggle` is the only scalar method with an observable effect. It writes through
its receiver, so the borrow checker sees an exclusive access to that place: no
shared loan may be live at the call. `to_digit` accepts only ASCII digits and
letters; `from_digit` is an associated function called as
`char::from_digit(value, radix)` and returns lowercase letters for values 10
through 35.

### Arrays and slices

| Method | Signature | Behavior |
|--------|-----------|----------|
| `len` | `() -> usize` | Number of elements; O(1) |
| `is_empty` | `() -> bool` | True when `len() == 0` |
| `swap` | `(first: usize, second: usize) -> ()` | Swaps two elements; panics if either index is out of range |
| `reverse` | `() -> ()` | Reverses the elements in place; accepts an empty sequence |
| `fill` | `(value: Element) -> ()` | Copies `value` into every element; requires `Element: Copy` |

Arrays use the array's compile-time length; slices read the runtime length from
the fat pointer. `len` and `is_empty` borrow the receiver shared, while `swap`,
`reverse`, and `fill` borrow it exclusively. For an array, the receiver may be a
`mut` binding or reach the array through a `*mut [T; N]`. For a slice, modifying
methods require `*mut [T]`; a `*[T]` is `E3029`. `fill` on a non-`Copy` element
is `E3030` even when the length is zero.

`swap` checks both indices before either write, so a panic never leaves one
element overwritten. `reverse` and `fill` are loops over the sequence and do no
allocation; an empty sequence performs no operation. Indexing, bounds checks,
and temporary storage follow the array and slice rules above, and the borrow
checker tracks the receiver's storage for the duration of the call.

## Unit, never, and internal types

`()` is the unit type: it is the result of a function with no `->` clause, the
empty tuple literal, and the type written `()` in a signature or annotation.
`!` is the never type, the type of expressions that do not return, such as
`return`, `break`, and `continue`; it has no source spelling in type position in
v0.1. Both are zero-sized, aligned to 1, `Copy`, and `Sized`.

Two more kinds exist only inside the compiler:

- **`Error`** is produced during recovery so that one mistake does not cascade
  into unrelated diagnostics. It is zero-sized and never reaches codegen.
- **`Infer`** is an unresolved inference variable. Queries such as `Copy` and
  `Sized` answer `false` for it, and a caller that might move the value must
  resolve it first. No `Infer` type survives type checking.

## Type properties

Types are interned: two types are the same if and only if their `TyId`s are
equal, so equality is one integer comparison. `*T` and `*mut T` are distinct
kinds and never unify. The compiler answers three structural queries:

| Query | Rule |
|-------|------|
| `Copy` | Scalars, `()`, `!`, every reference, including `*dyn Trait` and `*mut dyn Trait`, and both raw pointer kinds are copied bitwise. An array is `Copy` when its element is; a tuple when every element is. A struct, enum, or union is `Copy` only with an explicit `impl Copy` covering the declaration and every field (of every variant); without it, the aggregate is not `Copy`, even when all fields are. `str`, slices, `dyn Trait`, and a custom DST are never `Copy`. |
| `Sized` | Every type has a compile-time size except `str`, slices, `dyn Trait`, a custom DST with a trailing unsized field, opaque types, C function signatures, an unresolved `Infer`, and a `?Sized` parameter. A struct is sized when every field is and no legal unsized tail is declared; an enum when every field of every variant is; an array when its element is; a tuple when every element is. Every pointer is sized even when its pointee is not. |
| `needs_drop` | An aggregate with a declared destructor answers `true`; otherwise an array, tuple, struct, and enum derive the answer from their elements or fields. A slice derives from its element; `str` is `false`; a trait object is `true`, because its vtable points its drop slot at the concrete type's glue. A custom DST is `true` when its destructor, a prefix field, or its tail needs drop. |

`Copy` and a destructor are mutually exclusive (`E3068`), and there is no
user-defined copy hook. An opt-in implementation is validated once during HIR
lowering, recorded in `TyCtxt`, and the query derives the answer from the
registry plus every field and variant. It does not change layout or ABI.

## Equality

`==` and `!=` compare values, never addresses, and they read both operands
without moving them: `a == b` leaves `a` and `b` usable even when the type is
not `Copy`.

| Type | Comparison rule |
|------|-----------------|
| integers, `char`, `bool` | Bit equality of the same value, so `==` agrees with the ordering operators |
| `f32`, `f64` | IEEE 754: `-0.0 == 0.0` is true and `NaN == NaN` is false |
| `()` | Always equal |
| arrays, tuples | Element by element, in order |
| structs | Field by field, in declaration order |
| enums | Equal when both hold the same variant and that variant's fields are equal |
| `*str` | Length, then bytes |
| `*[T]` and `*mut [T]` | Length, then elements; `T` must itself be comparable |
| `*T`, `*mut T` | Rejected: only the address could differ, which is not value equality |
| `*dyn Trait` | Rejected: the concrete type is erased, so there is no structural comparison |
| `func(...)` | Rejected: there is no value equality for a function pointer |
| closures | Rejected: a closure type is not part of the comparable surface |

A struct, tuple, or array is comparable only when every field or element is. A
nested aggregate recurses with the same rules, so a struct holding a `*[i32]`
compares the slice contents while a struct holding a `*Point` has no equality.
Type parameters have none either: comparing an operand of type `T` reports
`E3041`, and comparing an aggregate that contains a `T` reports `E3002`. There
is no operator overloading — a type either follows the rules above or cannot be
compared.

Reading rather than moving is what makes the operand forms useful: `*left ==
*right` compares the pointees of two thin references, and `value == ORIGIN`
compares against a non-`Copy` static. Neither is a move, so neither reports
`E3018` or `E3058`. The same dereference or static read anywhere else is still a
move and is still rejected.

Constant evaluation implements exactly these rules, so an equality used in a
`const` or `static` initializer and the same comparison at runtime agree, NaN
and `-0.0` included.

## Layout

Layout is deterministic and defined by the language, not by the host C ABI:

1. Scalars use natural alignment: alignment equals size. `bool` is 1 byte,
   `char` is 4 bytes, and every integer and float has its width.
2. Every reference uses the target pointer width. `*str` is two words: data and
   length, both pointer-sized. `*dyn Trait` and `*mut dyn Trait` are two words:
   data and vtable, both pointer-sized. A pointer to a custom DST is two words:
   data and the tail's metadata. A pointer to a `?Sized` parameter has the
   layout of its concrete argument and none before instantiation.
3. Fields and tuple elements keep declaration order; there is no reordering,
   packing, or overlapping. Each field starts at the next multiple of its
   alignment.
4. A struct's alignment is the maximum of its fields' alignments, or 1 when it
   has no fields. Its size is the end of its last field rounded up to its own
   alignment, so trailing padding belongs to the value.
5. An enum starts with a tag: the smallest unsigned integer that addresses every
   variant (1 byte up to 256 variants, 2 bytes up to 65_536, 4 bytes above).
   The payload starts at the next multiple of the widest variant field alignment,
   is as large as the largest variant, and the whole value is padded to its
   maximum alignment. Variant field offsets are measured from the start of the
   enum, which is what code generation and debug information use.
6. A tuple is laid out exactly like a struct with positional fields: natural
alignment, no reordering, and trailing padding rounded to its alignment.
7. `()`, `!`, and `Error` are zero-sized with alignment 1. `str`, slices,
   `dyn Trait`, and custom DSTs have no layout of their own.
8. An array has the element's alignment and `length × size(element)` bytes. It
   adds no padding between elements beyond the element's own size, which already
   includes its trailing padding.
9. A Seal function pointer is one pointer-sized word with pointer alignment.
10. A closure is laid out exactly like a struct whose fields are its captures in
    first-mention order, with natural alignment and trailing padding. An empty
    environment is a zero-sized value with alignment 1.
11. A custom DST places its tail at `round_up(prefix_size, tail_align)` and
    rounds the complete size to `max(prefix_align, tail_align)`. The prefix
    fields keep their static offsets. A `dyn` tail takes its size and alignment
    from the concrete vtable, so its offset is a runtime value; a slice or
    `str` tail has a static alignment.

| Type | Size | Align | Offsets |
|------|-----:|------:|---------|
| `Point { x: i32, y: i32 }` | 8 | 4 | `x` at 0, `y` at 4 |
| `Mixed { flag: bool, value: i32, small: i8 }` | 12 | 4 | `flag` at 0, `value` at 4, `small` at 8 |
| `Segment { start: Point, end: Point }` | 16 | 4 | `start` at 0, `end` at 8 |
| `Empty {}` | 0 | 1 | none |
| `enum Number { Small { value: u8 }, Large { value: u64 } }` | 16 | 8 | tag at 0, payload at 8 |
| `(i32, bool)` | 8 | 4 | first at 0, second at 4 |
| `[i32; 4]` | 16 | 4 | elements at 0, 4, 8, 12 |
| `[u8; 0]` | 0 | 1 | none |
| `*i32` on a 64-bit target | 8 | 8 | none |
| `*str` on a 64-bit target | 16 | 8 | data at 0, length at 8 |
| `*dyn Shape` on a 64-bit target | 16 | 8 | data at 0, vtable at 8 |
| `SliceBox<[u32]>` with `head: u32` and tail `[u32; 3]` | 16 | 4 | head at 0, tail at 4 |
| `Frame<[u8]>` with `tag: u8` and an empty tail | 1 | 1 | tag at 0, tail at 1 |
| `func(i32) -> i32` on a 64-bit target | 8 | 8 | none |
| `\|x: i32\| x + 1` with no captures | 0 | 1 | none |
| `move \|\| token` holding `Token { value: i32 }` | 4 | 4 | capture at 0 |

Code generation materializes one stack slot per local, uses struct GEPs for
struct fields and tuple elements, indexes arrays with a bounds-checked byte
offset, and passes references as pointers — or as a `{ data, length }` pair for
`*str`, a `{ data, vtable }` pair for `*dyn Trait`, and the same pair for a
custom DST. A custom DST prefix field uses a static offset; a tail field uses
the metadata-derived dynamic offset. `()` and `!` are zero-sized structs in the
ABI.

## Loops

`while condition { ... }` repeats while the condition is `bool`. `for pattern
in source { ... }` evaluates `source` once and repeats for each element, with
`break` and `continue` acting on the innermost loop.

`while let pattern = scrutinee { ... }` reevaluates the scrutinee and retests
the pattern before every iteration. The pattern may be refutable, and it follows
the same rules as a match arm, including struct, variant, array, slice,
reference, range, binding, `@`, and `|` patterns. A successful match binds its
names only in the body; a failed match exits the loop. There is no `else`
branch. `continue` returns to the pattern test, so the scrutinee is evaluated
again, and `break` exits immediately. A non-moving pattern leaves a loop-carried
scrutinee usable; moving a loop-carried non-`Copy` path on an iteration is
rejected because the next iteration may test it again. A temporary scrutinee
drops its remaining unmoved data once per iteration on success or failure. An
irrefutable pattern repeats forever unless the body reaches `break` or another
diverging expression.

A `for` source is one of:

| Source | Element bound by the pattern |
|--------|------------------------------|
| `start..end`, `start..=end` | the integer counter |
| `[T; N]` | `T`; the array is moved unless it is `Copy`, in which case each item is copied and the source remains usable |
| `&[T; N]`, `&mut [T; N]` | `*T`, `*mut T` |
| `*[T]`, `*mut [T]` | `*T`, `*mut T` |
| `S: IntoIterator` | `S::Item`, after `S::iter` returns `S::IntoIter: Iterator<Item = S::Item>` |
| `S: Iterator` | `S::Item`, through the direct fallback |

The two bounds of a range must have the same integer type; an unsuffixed integer
literal on one side adopts the type of the other, so `0..len(values)` uses the
`usize` that `len` returns. Both bounds are evaluated once. The exclusive range
runs while `counter < end`, and the inclusive range while `counter <= end`;
the inclusive form exits before incrementing when the counter equals `end`, so
`0u8..=255u8` visits every value without overflowing.

For a built-in range or sequence the pattern must be irrefutable (`E3034`). A
custom protocol loop accepts a refutable pattern: an item that does not match is
skipped without binding, and the loop continues with the next `has_next` test.
The iterable is copied or moved once before the loop; a borrowed array or slice
is reborrowed element by element with the same shared or exclusive kind, so
writing through `*mut T` elements is allowed while the source is exclusively
borrowed. For an owned array of non-`Copy` elements, each element is acquired
once and the pattern moves only the fields it binds; the remaining fields and
unconsumed elements drop once. The existing behavior for `Copy` and reference
elements is preserved. A custom source uses `IntoIterator` first and the direct `Iterator`
fallback second; the cursor's `has_next` tests whether another item exists, and
`next` moves it into the pattern. An unsupported source is `E3035`; duplicate
implementations are `E2021`, remaining ambiguous candidates are
`E3050`/`E3052`, and an `IntoIter` that violates its declared `Iterator` bound is
`E3128`. A `continue` in the body goes to the increment step or the next
protocol test, never directly past a pending `next`, so it always makes
progress.

## Growth

Every new type kind must define its layout, its `Copy`/`Sized`/`Drop` answers,
and its interning key before it can appear in a signature. Slices reuse the
element stride and add a runtime length; enum variants reuse the field, query,
and layout rules per variant; generic instantiations apply the same rules per
concrete argument;trait objects reuse the reference layout and add a vtable address; function
pointers reuse the pointer layout; closures reuse the aggregate layout over
their capture fields; owning heap types will add field-derived destructors.
None of these requires changing the identity, layout, or ownership model above:
`TyId` equality, declaration-order layout, and the move/borrow rules stay the
same. An associated type is resolved to the chosen type before layout, so it
adds no representation; a generic associated type would append its own
arguments to the projection's payload without changing identity or layout.
