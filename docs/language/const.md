# Constant evaluation and constant methods

Seal evaluates `const` initializers, `static` initializers, and `const func`
bodies while it compiles. The result is deterministic: the evaluator reads only
source, values it has already produced, and the target data model. This chapter
covers the function side of that contract, including `const func` methods in
inherent `impl` blocks.

## `const` values and `static` storage

A `const` is a value. Every read produces a fresh copy of the bytes that
constant evaluation computed, and `&CONST` materializes a program-lifetime
allocation. A `static` is one allocation for the whole program. Both require a
type and an initializer. A `const` is never `mut`; a `static` takes at most one
`mut`, and writable global storage is `static mut`.

```sl
struct Rect {
  width: i32,
  height: i32,
}

const UNIT: Rect = Rect { width: 3, height: 4 };
const AREA: i32 = UNIT.width * UNIT.height;
static EDGE: i32 = 18;
```

The complete runnable program is
[`examples/039_const_static.sl`](../../examples/039_const_static.sl).

## Const generic parameters

A declaration may take compile-time scalar parameters alongside type
parameters. The parameter is written `const N: usize`, and its argument is a
scalar literal, another const parameter in scope, or a braced constant
expression `{ ... }`. Const parameters work on structs, enums, unions, traits,
type aliases, functions, methods, impls, and trait implementations.

```sl
struct Buffer<const N: usize> {
  data: [u8; N],
}

func count<const N: usize>() -> usize {
  N
}

func main() -> i32 {
  let buffer: Buffer<3> = Buffer { data: [1, 2, 3] };
  count::<4>() as i32 + buffer.data[2] as i32
}
```

A const parameter type must be an integer type, `usize`, `bool`, or `char`
(`E3154`). A const argument must have the declared scalar type (`E3155`), and a
const parameter without a default must receive one (`E3156`). Type and const
parameters share one ordered list, so each argument fills its parameter's kind
(`E3157`) and a default forms a suffix of the whole list. A runtime body may
read `N` as a value of its declared type. A bare `const N: usize = 4;` item is
not itself a type-level argument; use it inside a braced expression.

## Constant expressions at type level

An array length or a const generic argument may be a braced constant expression
`{ ... }`. The expression is checked in a constant context with the enclosing
const parameters and any block-scope `const` declarations visible at that point
in scope: arithmetic, comparisons, logic, casts, field and index reads, paths,
associated constants, and calls to `const func` functions are accepted, while
operations rejected in any constant context keep their existing diagnostics.
Block-scope `let` bindings, parameters, and local `static` items remain outside
constant expressions. A braced expression must produce the expected scalar
type (`E3155`), and an array length must fit the `u32::MAX` limit (`E3158`).

The complete runnable example is
[`examples/085_const_exprs.sl`](../../examples/085_const_exprs.sl).

```sl
const BASE: usize = 4;
const func triple(x: usize) -> usize {
  x * 3
}
struct Buffer<const N: usize> {
  data: [u8; N],
}
func main() -> i32 {
  let values: [u8; { BASE + 3 }] = [1, 2, 3, 4, 5, 6, 7];
  let buffer: Buffer<{ triple(2) }> = Buffer { data: [1; 6] };
  values[0] as i32 + buffer.data[5] as i32
}
```

A closed expression is evaluated during type checking and normalized to its
value. An expression that mentions a const parameter or an open type parameter
stays symbolic and is compared structurally: `N + 1` and `1 + N` remain
distinct types until substitution makes them concrete, so a mismatch reports
`E3001` with both spellings and no algebraic rewriting is attempted. An
inferred const hole `_` takes its value from the expected type or a value that
types the argument; an unresolved hole is rejected. Evaluation uses the target
pointer width, reports a concrete failure once, and keeps cycles and limits as
the ordinary constant-evaluation diagnostics (`E4007`, `E4038`, `E4008` up to
`E4010`).

A layout query such as `size_of` must know a concrete size; a symbolic
expression in that position is `E3159`. An implementation header cannot depend
on a symbolic const expression (`E3160`); a closed expression there is evaluated
before the impl is recorded. A const parameter declared by an implementation
must occur in its self type or trait arguments (`E3159`). Constant slice and
array bounds are checked as ordinary indexing bounds, and `[value; count]`
accepts a symbolic count in a generic body.

The plain const-generic example is
[`examples/084_const_generics.sl`](../../examples/084_const_generics.sl).

## `const func`

A `const func` is a function whose body constant evaluation may execute. The
same declaration is also an ordinary function at run time.

```sl
const func doubled(value: i32) -> i32 {
  value * 2
}

const TWICE: i32 = doubled(6);

func main() -> i32 {
  doubled(21)
}
```

A constant context may call it from:

- a `const` initializer,
- a `static` initializer,
- another `const func` body.

A call from a runtime function is an ordinary call and has no constant
evaluation requirement.

`const` and `unsafe` combine in either order, at file scope and in inherent
impls: `const unsafe func` and `unsafe const func` declare the same function.
Calling an unsafe constant function still requires an `unsafe { ... }` block.

## Constant methods

`const func` is allowed in an inherent `impl` block. The function may have no
receiver (an associated function) or any receiver allowed by the const rules.

```sl
struct Temperature {
  celsius: i32,
}

impl Temperature {
  const func from_celsius(celsius: i32) -> Temperature {
    Temperature { celsius: celsius }
  }

  const func celsius(self: *Temperature) -> i32 {
    (*self).celsius
  }

  const func fahrenheit(self: *Temperature) -> i32 {
    self.celsius() * 9 / 5 + 32
  }
}

const BOILING: Temperature = Temperature::from_celsius(100);
const FREEZING: Temperature = Temperature::from_celsius(0);
const SPAN: i32 = BOILING.celsius() - FREEZING.celsius();
```

Every rule that applies to a free `const func` applies to a method:

- a constant context may call it only when the method is `const`;
- a `const func` method may call another `const func` method, including through
  its receiver;
- generic impls and bounded type parameters work as usual, and the call is
  instantiated for the concrete receiver;
- a `const` method can be called at run time, where it is an ordinary method.

The signature is part of the constant contract. A `const func` cannot mention
`*mut T` at all, so a `*mut self` receiver is rejected at the declaration with
`E3062`. A shared `*Self` receiver is accepted; a by-value receiver follows
the ordinary const-body rules. The body may not write through a raw pointer
(`E4031`) or reach mutable global storage (`E4020`) while it is evaluated.

The full program is
[`examples/059_const_methods.sl`](../../examples/059_const_methods.sl); it exits
`65`.

## Trait implementations

A trait declares a callable contract, and that contract has no `const`
component. A trait declaration therefore rejects the marker (`E1001`), and a
trait implementation cannot add it:

```sl
trait Value {
  func get(self: *Self) -> i32;
}

struct Point { x: i32 }

impl Value for Point {
  const func get(self: *Point) -> i32 {  // error[E1016]
    (*self).x
  }
}
```

The rejection keeps constant evaluation honest: a caller that reaches the
method through the trait sees only the trait's signature, so an implementation
must not advertise a compile-time guarantee the trait never offered. Remove
`const` from the implementation. If a compile-time constructor is useful,
declare it as an inherent `const func` on the type and call it through the
type's name.

A destructor is never constant. `drop` runs when a value leaves a scope, which
constant evaluation has no runtime scope to do, and it may touch mutable state.
A `const` destructor is `E3069`.

## Primitive numeric constants

The `core` package exposes `MIN`, `MAX`, and `BITS` as inherent associated
constants on every numeric primitive, plus the legacy `min_value()` and
`max_value()` `const func` aliases on the integer primitives:

```sl
const SMALLEST: i32 = i32::MIN;
const WIDEST: u32 = u64::BITS;
const BYTES: usize = u128::BITS as usize / 8;
const DOUBLE_MIN: i128 = i128::min_value();
```

Because a read is an ordinary constant expression, it works in `const` and
`static` initializers, array lengths, and const generic arguments. The
pointer-sized types follow the target: `isize::MIN`, `isize::MAX`, `usize::MAX`,
and their `BITS` come from the active 32-bit or 64-bit `@cfg` impl. Float
constants are the finite extremes (`f32::MIN = -f32::MAX`), and reading one
evaluates its exact IEEE bit pattern. `bool` and `char` have no numeric
constants; the surface is absent when the compiler runs with `--no-stdlib`.

Pure integer methods (wrapping, saturating, overflowing, strict, unchecked,
checked, bit, byte-order, carry/borrow, division, logarithm, square-root, and
pure ASCII methods) are available in constant contexts, including inside an
`unsafe` block for `unchecked_*` and `as_ascii_unchecked`. Violating an
`unchecked_*` or `as_ascii_unchecked` precondition during constant evaluation
is a compile-time `E4027` diagnostic with the method's documented precondition
message. The checked parsers `from_str_radix`, `from_ascii`, and
`from_ascii_radix` are `const func` and accept string literals and byte slices
in constants; an invalid radix panic is `E4027`. String views built by
`str::slice` and `str::as_bytes` are constant as well, while `str::parse` and
the in-place mutators `make_ascii_uppercase` and `make_ascii_lowercase` are
not and are rejected with `E4011` or `E4022` in a constant context.

## Associated constants

A trait may declare a constant that each implementation defines, next to the
methods it declares. The declaration, the inherited default, the read spellings,
and the per-instance value rules are covered in
[`associated-consts.md`](associated-consts.md). This chapter applies to their
values unchanged: an associated constant's initializer is a constant context
with the same rules, limits, and diagnostics as a module-scope `const`, and the
value is computed while the program is compiled.

```sl
trait Limit {
  const MAX: i64;
  const STEP: i64 = 1;
}

struct Counter {}

impl Limit for Counter {
  const MAX: i64 = 10 * 4;
}

func main() -> i32 {
  let max = Counter::MAX + Counter::STEP;
  if max == 41 { 0 } else { 1 }
}
```

## What constant evaluation can do

Inside a constant context:

- locals, blocks, `if`, `match`, loops, arrays, tuples, structs, enums, and
  unions evaluate normally;
- calls to `const func` free functions and methods are followed;
- immutable statics are readable;
- shared raw-pointer reads are allowed when the pointer names memory the
  evaluator owns;
- intrinsic methods on scalars, booleans, characters, arrays, and slices are
  available when they do not depend on host state.

The following are rejected:

| Operation | Code |
|-----------|------|
| Call a non-`const` function from a `const`/`static` initializer | `E4011` |
| Call a non-`const` function from a `const func` | `E4018` |
| Use a `*mut T` in a const signature or local | `E3062`, `E4019` |
| Access a mutable static | `E4020` (from a `const func`), `E4026` (read in an initializer), `E4015` (write in an initializer) |
| Use dynamic dispatch or a trait-bound call | `E4016`, `E4021` |
| Use a custom index or iteration protocol | `E4017` in an initializer, `E4021` from a `const func` |
| Call an intrinsic that is unavailable | `E4022` |
| Write through a raw pointer | `E4031` |
| Read an invalid or unknown address | `E4030`, `E4032` |
| Read an inactive union field | `E4037` |
| Let a reference to a const-frame allocation escape | `E4013` |

Run `sealc explain <CODE>` for the long form of each diagnostic.

## Limits and runtime behavior

Constant evaluation is bounded and deterministic. Recursion has a call-depth
limit and evaluation has a step budget; exceeding either is an error, not a
hang or a different result between builds. The evaluator never reads the clock,
the environment, or host layout.

A `const func` method is not a separate calling convention, a macro, or a
generated specialization. At run time it is the same function as a non-constant
method: method resolution, generic instantiation, code generation, ABI, and
drop behavior are identical. `const` is a promise that the body can also run
during compilation, not a marker that changes the runtime implementation.

## Diagnostics

| Code | Meaning |
|------|---------|
| `E1001` | `const` in a trait declaration, or `const` without `func` in an impl |
| `E1016` | `const func` declared in a trait implementation |
| `E3062` | `*mut T` in a `const func` signature |
| `E3069` | a destructor declared `const` |
| `E4011` | an initializer calls a non-`const` function |
| `E4018` | a `const func` calls a non-`const` function |
| `E4020` | a `const func` accesses a mutable static |
| `E4021` | a `const func` uses dynamic or trait-bound dispatch |
| `E4031` | a constant writes through a raw pointer |
