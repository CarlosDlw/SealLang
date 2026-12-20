# `core::cmp`

Equality and ordering as contracts. `==` and `<` work on a concrete type
because the compiler reads the values directly. Generic code cannot do that:
`T == U` needs a bound that names the operation, and the compiler rejects it
with `E3041` until the bound exists. This module is that bound.

```seal
use std::cmp::Ord;

func largest<T: Ord>(values: *[T]) -> Option<*T> {
  // `values[i].cmp(...)` is available because `T: Ord`
}
```

`PartialEq`, `Eq`, `PartialOrd`, `Ord`, and `Ordering` are in both preludes, so
a program that selects `core` or `std` names them without an import. The hosted
`std` prelude also exports the standard derives `@derive(PartialEq, Eq,
PartialOrd, Ord)`; see [`derive.md`](derive.md) for their field, variant, and
supertrait rules.

## `Ordering`

The result of a comparison.

| Variant | Meaning |
|---------|---------|
| `Less` | the left value sorts before the right one |
| `Equal` | the two values are equal in the order |
| `Greater` | the left value sorts after the right one |

`Ordering` is `Copy`, so a value passes by copy and a match reads it without a
borrow.

| Method | Result |
|--------|--------|
| `is_lt()` | `true` for `Less` |
| `is_eq()` | `true` for `Equal` |
| `is_gt()` | `true` for `Greater` |
| `reverse()` | the ordering that sorts the other way |
| `then(other)` | this ordering unless it is `Equal`, and `other` otherwise |

`then` is how a two-key comparison states that the second key breaks a tie:

```seal
let order = left.first.cmp(&right.first).then(left.second.cmp(&right.second));
```

## The four traits

| Trait | Method | Promise |
|-------|--------|---------|
| `PartialEq` | `eq(self, other) -> bool` | whether two values are the same value |
| `Eq` | none | `eq` is reflexive, symmetric, and transitive |
| `PartialOrd: PartialEq` | `partial_cmp(self, other) -> Option<Ordering>` | the order of two values, or `None` when they are not comparable |
| `Ord: Eq + PartialOrd` | `cmp(self, other) -> Ordering` | a total order: every pair has an answer |

The compiler checks the supertrait obligation when it validates an
implementation: `impl Eq` without `PartialEq`, or `impl Ord` without `Eq` and
`PartialOrd`, is `E3153`.

`PartialEq` also provides `ne`, the negation of `eq`. `PartialOrd` provides
`lt`, `le`, `gt`, and `ge`, each derived from `partial_cmp` and each `false`
when the answer is `None`.

The split follows the values each contract can promise:

- A container that finds a stored value needs `Eq`, because it trusts that
  equality is an equivalence.
- A sorted container needs `Ord`, because a search needs a direction for every
  comparison.
- `f32` and `f64` implement only `PartialEq` and `PartialOrd`: `NaN` is
  comparable with nothing, not even itself, so it has no place in an order.

An implementation owns the operator. When `T` implements `PartialEq`, `a == b`
calls `a.eq(b)` and `a != b` calls `a.ne(b)`, or negates `eq` when the
implementation inherits `ne` from the trait. Both operands are passed by shared
reference, so a comparison never moves them.

Three kinds of type answer without a call, because the compiler compares them
itself:

- the scalars `bool`, `char`, the integers, the floats, and `()`: by value;
- `*str`: by its UTF-8 bytes;
- every type without an implementation: structurally, field by field through the
  layout. This is also the rule for arrays, tuples, and `*[T]`, which have no
  implementation of their own.

A type parameter participates only through its bound: `T: PartialEq` makes
`left == right` a call through the bound, and a parameter without the bound is
reported with `E3041`.

## `PartialEq` and the container contract

A container that finds a stored key needs equality to be an equivalence, which
is what `Eq` promises. Two values that compare equal must also hash the same, so
a key type implements `PartialEq`, `Eq`, and `Hash` together; a type whose
comparison is not an equivalence implements only `PartialEq`.

## Implementations

| Type | `PartialEq` | `Eq` | `PartialOrd` | `Ord` |
|------|-------------|------|--------------|-------|
| `i8` … `i128`, `isize` | yes | yes | yes | yes |
| `u8` … `u128`, `usize` | yes | yes | yes | yes |
| `bool` | yes | yes | yes | yes |
| `char` | yes | yes | yes | yes |
| `*str` | yes | yes | yes | yes |
| `String<A>` | yes | yes | yes | yes |
| `Vec<T, A>` (with `T: PartialEq` / `T: Eq`) | yes | yes | no | no |
| `f32`, `f64` | yes | no | yes | no |

- Integers order by value. `isize` and `usize` order by their value, not by
  their width.
- `bool` orders `false` before `true`.
- `char` orders by code point.
- `*str` orders lexicographically by UTF-8 byte. `"Z"` sorts before `"a"`
  because `90` is below `97`. This is the order a byte sort expects and the one
  a sorted map of text keys needs; it is not locale-aware collation.
- `f32` and `f64` return `Option::None` from `partial_cmp` when either side is
  `NaN`, and `eq` is `false` for `NaN` against anything, including itself.
- `String` compares and orders its UTF-8 bytes exactly as `*str` does, and
  `Vec<T, A>` compares its elements in order. Both are container key types, so
  both also implement `Hash`; see [`string.md`](string.md) and
  [`vec.md`](vec.md).

## Implementing a trait

```seal
struct Point {
  x: i32,
  y: i32,
}

impl PartialEq for Point {
  func eq(self: *Point, other: *Point) -> bool {
    (*self).x == (*other).x && (*self).y == (*other).y
  }
}

impl Eq for Point {}

impl PartialOrd for Point {
  func partial_cmp(self: *Point, other: *Point) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for Point {
  func cmp(self: *Point, other: *Point) -> Ordering {
    (*self).x.cmp(&(*other).x).then((*self).y.cmp(&(*other).y))
  }
}
```

`Eq` has no method, so its implementation is the empty body. `Ord` requires
`Eq` and `PartialOrd` on the same type; the compiler reports the missing one
when it is absent.

## Edge cases

- `partial_cmp` on a float with `NaN` returns `None`, and `lt`, `le`, `gt`, and
  `ge` return `false` for it. A caller that needs a total order over floats
  decides what `NaN` means for its own domain.
- `*str` compares bytes, so two strings that differ only in the bytes of a
  scalar compare by those bytes. Equal bytes mean equal text.
- An empty string sorts before every non-empty string.
- `Ordering::Equal.then(x)` is `x`; `Less.then(x)` and `Greater.then(x)` keep
  their side.
