# Derives

The standard library declares eight derive macros in `std::derive`:

| Derive | Generated trait | Methods |
|--------|-----------------|---------|
| `Clone` | `core::clone::Clone` | `clone` |
| `Copy` | `Copy` (compiler marker) | none |
| `Default` | `core::default::Default` | `default` |
| `PartialEq` | `core::cmp::PartialEq` | `eq` |
| `Eq` | `core::cmp::Eq` | none |
| `PartialOrd` | `core::cmp::PartialOrd` | `partial_cmp` |
| `Ord` | `core::cmp::Ord` | `cmp` |
| `Hash` | `core::hash::Hash` | `hash` |

The standard prelude exports the names in the macro namespace. With the hosted
prelude, a declaration requests them directly:

```seal
@derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)
struct Point {
  x: i32,
  y: i32,
}
```

The macro namespace is separate from the trait namespace, so `Clone` names both
the derive macro and the trait without a conflict. A package that selects only
`core` does not receive the derives, because the hosted `std` package owns the
macro implementations.

Each derive writes an ordinary implementation with the canonical trait path.
The generated implementation obeys the same contract as a hand-written one:
coherence, trait method signatures, `Copy` field validation, and supertrait
requirements are checked by the compiler.

## Generic declarations

Every type parameter receives the trait bound the generated implementation
needs:

```seal
@derive(Clone, PartialEq)
struct Pair<T> {
  left: T,
  right: T,
}
```

The example expands to an implementation bounded by `T: core::clone::Clone` and
`T: core::cmp::PartialEq`. A written `where` clause is preserved, and the
derived bound is added beside it. The implementation repeats the declaration's
generic parameters as written, including region parameters and const parameters.
Only type parameters receive a trait bound: a region is a contract rather than
a type argument, and a const argument is a value rather than a type, so neither
can implement a trait. A field whose type does not implement the trait is
reported at the generated call site by the compiler, as `E3027` for a missing
method or by the trait solver for a missing bound.

## Structs

A struct reads its fields in declaration order. `Clone` clones every field and
builds a new value from the results. `PartialEq` compares every field and joins
the results with `&&`. `PartialOrd` and `Ord` compare lexicographically: the
first field that differs decides the result, and an otherwise equal struct is
equal. `Hash` hashes every field in declaration order. `Default` constructs
every field with `core::default::default_of::<FieldType>()`.

An empty struct has no field operations: `Default` constructs it, `Clone` and
`Copy` return an equal value, `PartialEq` returns `true`, `PartialOrd` returns
`Some(Ordering::Equal)`, `Ord` returns `Ordering::Equal`, and `Hash` writes no
field.

## Enums

An enum matches its active variant and compares variant tags by declaration
index. `Clone` rebuilds the active variant from cloned payloads. `PartialEq`
returns `false` when the variants differ and compares the payloads of the shared
variant. `PartialOrd` and `Ord` order different variants by declaration index,
then order the payload of the shared variant lexicographically. `Hash` writes
the variant index followed by every payload field.

`Default` has no canonical variant, so exactly one unit variant must carry the
`@default` helper:

```seal
@derive(Default, PartialEq, Eq)
enum Mode {
  @default
  Automatic,
  Manual,
}
```

`Mode::default()` returns `Mode::Automatic`. The helper declaration belongs to
the `Default` derive; another derive ignores it. The derive refuses a missing
`@default`, a second `@default`, a `@default` on a variant with a payload, and a
`@default` on a field. The diagnostics name the attribute or the derive group.

## Copy and lifetimes

`Copy` is a compiler marker. The derive writes only the implementation header;
the compiler checks that every field is `Copy` and that the type has no
destructor. A type with region parameters derives `Copy` when its fields are
copyable, including fields that hold a shared reference:

```seal
@derive(Copy)
struct View<'a> {
  value: *'a i32,
}
```

The compiler records the generated implementation after macro expansion, so a
derived `Copy` value is reused without being moved, exactly like a hand-written
one.

## Supertraits and marker derives

`Eq` requires `PartialEq`, and `Ord` requires `Eq` and `PartialOrd`. The
compiler checks the supertrait obligation when it validates the implementation:
`@derive(Eq)` without a `PartialEq` implementation reports `E3153` at the
generated implementation. Derive the supertraits in the same group, or write
them by hand:

```seal
@derive(PartialEq, Eq, PartialOrd, Ord)
struct Key {
  id: u32,
}
```

## Unions

A union has one active field and no tag, so reading a field other than the
active one is undefined. The data-reading derives refuse a union with a
diagnostic:

| Derive | Union |
|--------|-------|
| `Clone` | refused |
| `PartialEq` | refused |
| `PartialOrd` | refused |
| `Ord` | refused |
| `Hash` | refused |
| `Default` | refused |
| `Copy` | accepted when every field is `Copy` |
| `Eq` | accepted when `PartialEq` is implemented by hand |

A union that needs one of the refused traits writes its own implementation.
`Copy` and `Eq` are markers, so the compiler validates their fields and
supertraits exactly as it does for a hand-written implementation.

## Interactions with manual implementations

A derive appends its implementation after the annotated declaration. If the
source also writes the same implementation, the compiler reports the duplicate
with `E2021` for concrete headers and `E2058` for overlapping generic headers;
the macro never hides a conflict. Remove the manual implementation or the
derive.

The generated method bodies use method calls such as `.clone()`, `.eq(&other)`,
`.partial_cmp(&other)`, `.cmp(&other)`, and `.hash(state)`. A field or generic
argument therefore reaches the implementation selected for its own type, and
the generated code stays valid under the call-site hygiene of the declaration.

## Related chapters

- [`clone.md`](clone.md) describes the `Clone` contract and the standard
  implementations.
- [`cmp.md`](cmp.md) describes `Ordering`, `PartialEq`, `Eq`, `PartialOrd`, and
  `Ord`.
- [`default.md`](default.md) describes `Default` and the standard
  implementations.
- [`hash.md`](hash.md) describes `Hash`, `Hasher`, and `DefaultHasher`.
- [`attributes.md`](../attributes.md#10-derive) describes the `@derive` syntax,
  derive groups, and helper attributes.
