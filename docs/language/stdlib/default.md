# Default values

`core::default` declares the `Default` trait:

```seal
public trait Default {
  func default() -> Self;
}
```

`std::default` is a re-export of the same module, and both preludes export the
trait name. `core::default::Default` and `std::default::Default` therefore name
the same canonical declaration:

```seal
core::default::Default
std::default::Default
core::prelude::Default
std::prelude::Default
```

With the default prelude, user code can write `T: Default` without an import:

```seal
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

func main() -> i32 {
  let config: Config = make();
  let number: i32 = make();
  if config.retries != 3 || !config.enabled || number != 0 {
    return 1;
  }
  0
}
```

A struct derives the value by implementing `Default` for every field, and an
enum selects one unit variant with `@default`:

```seal
@derive(Default)
struct Config {
  retries: u32,
  enabled: bool,
}

@derive(Default)
enum Mode {
  @default
  Automatic,
  Manual,
}
```

See [`derive.md`](derive.md) for the `@default` helper rules and the generic
bounds.

The supported call forms are `Type::default()` on a concrete type and
`T::default()` inside a generic function with `T: Default`. The trait name is
not a type in an expression, so `Default::default()` is not accepted; name the
concrete type or the bounded parameter instead. `Default` has an associated
function without a receiver, so it is not object-safe.

## Implementations

| Type | `default()` |
|------|-------------|
| `()` | `()` |
| `bool` | `false` |
| `char` | `'\0'` |
| `i8`, `i16`, `i32`, `i64`, `i128`, `isize` | `0` |
| `u8`, `u16`, `u32`, `u64`, `u128`, `usize` | `0` |
| `f32`, `f64` | `0.0` |
| `*str` | `""` |
| `*raw T`, `*raw mut T` (sized `T`) | null |
| `Option<T>` | `Option::None` |
| `MaybeUninit<T>` | `MaybeUninit::uninit()` |
| `ManuallyDrop<T>` where `T: Default` | `ManuallyDrop::new(T::default())` |
| `(A,)` through 12-element tuples, all elements `Default` | the tuple of defaults |

`Option<T>` and `MaybeUninit<T>` do not require `T: Default`: absence and
uninitialized storage are valid defaults regardless of the payload. In
particular, `Option<NoDefault>` defaults to `Option::None`, and
`MaybeUninit<NoDefault>` defaults to an uninitialized slot without constructing
a `NoDefault`.

`ManuallyDrop<T>` requires the payload default because it stores a real `T`.
The wrapper suppresses the destructor, but constructing it still needs a value.

## Arrays and tuples

Tuple implementations cover arities one through twelve. The empty tuple is the
unit implementation.

Generic array implementations are not declared yet. Const generics make a
blanket `impl<T, const N: usize> Default for [T; N]` expressible, but the
standard library still needs an element-construction contract for symbolic
lengths before it can define that implementation. Fixed-size subsets are
deliberately not added because an arity cutoff would make the standard library
depend on an arbitrary limit. A concrete type can still implement `Default`
manually for a fixed array length, and `mem::take` on such a type works through
that implementation.

## Relationship to memory utilities

`Default` is the library dependency behind `mem::take`: `take(dest)` is
`replace(dest, T::default())`. `Default` itself is ordinary trait code and adds
no HIR node, compiler intrinsic, or runtime operation.

## Diagnostics

- A missing implementation is `E2018`: the type has no associated function
  `default`, or a generic parameter's bounds do not prove `T: Default`.
- Calling `Default::default()` is `E2027`: a trait is not a type. Use
  `Type::default()` or `T::default()` with a bound.
- A type that defines `default` in an inherent impl is not an implementation
  of the trait; add `impl Default for Type` when the trait bound is required.
