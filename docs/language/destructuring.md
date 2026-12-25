# Destructuring and `let ... else`

A pattern does more than test a `match` arm. Seal lets a pattern bind values in
every ordinary binding position: `let`, `let ... else`, function, method,
trait-default and closure parameters, and `for`. All of them use the same
pattern engine, so the same structural forms work everywhere.

## Binding with `let`

A `let` accepts any irrefutable pattern. The pattern runs once, its bindings
become visible only after the initializer, and they stay in scope until the end
of the block. A type annotation applies to the whole pattern.

```seal
struct Point { x: i32, y: i32 }
enum Maybe { Some(i32), None }

func main() -> i32 {
  let pair = (20, 22);
  let (left, right) = pair;

  let point = Point { x: 1, y: 2 };
  let Point { x, y: other } = point;

  let Maybe::Some(value) = Maybe::Some(left + right) else {
    return 0;
  };
  value + x + other
}
```

The initializer is evaluated before any name is bound. `let (a, b) = a;` reads an
outer `a` on the right; the new `a` starts on the next statement. Shadowing is
allowed and the newest binding wins. A simple `let value = item;` keeps the
usual direct rules; a structural pattern uses the same move, copy, reference,
and drop rules as a match arm.

A binding is immutable unless it has `mut`. Pattern modifiers also work:
`let Point { x, ref y } = point;` binds `x` by value and `y` as a shared
reference `*i32`; `let (mut left, ref mut right) = pair;` makes only `left`
mutable and borrows `right` exclusively. A `ref` binding holds a `Copy` pointer
and does not move the matched field.

### Initializerless `let`

`let value: Point;` creates one storage location and keeps definite
initialization: `value` must be assigned before it is read. Without an
initializer, the pattern must be one plain name (`E3165`). Structural patterns
have no value to match yet, so they need `= value`.

## Refutable patterns and `let ... else`

A `let` without `else` must accept every value of its initializer type. A
refutable pattern, such as an enum variant, literal, or struct pattern with a
refutable field, is rejected with `E3161`.

`let ... else` handles the values the pattern does not match. The `else` block
must diverge: it ends with `return`, `break`, `continue`, `panic(...)`, or
another `never` expression (`E3164`).

```seal
enum Maybe { Some(i32), None }

func unwrap(maybe: Maybe) -> i32 {
  let Maybe::Some(value) = maybe else {
    panic("expected a value");
  };
  value
}
```

The `else` block cannot see the pattern bindings. It sees the outer scope and
may use a place initializer, because a failed match leaves a place intact:

```seal
func first_or_zero(maybe: Maybe, fallback: i32) -> i32 {
  let Maybe::Some(value) = maybe else {
    return fallback;
  };
  value
}
```

If the initializer is an owned temporary, the temporary drops before the `else`
block runs. On success, only the matched paths move, and the bindings own their
values. A loop body can use `return`, `break`, or `continue` in the failure
block, with the same loop-context rules as anywhere else.

## Parameters and closures

Function, method, and trait-default parameters accept structural patterns with
an optional type annotation. Each parameter still declares one ABI argument;
the pattern becomes ordinary local bindings in the body.

```seal
struct Point { x: i32, y: i32 }

func sum_pair((left, right): (i32, i32)) -> i32 {
  left + right
}

func sum_point(Point { x, y }: Point) -> i32 {
  x + y
}
```

A parameter pattern must be irrefutable (`E3162`). A declaration without a body,
such as a trait method signature or host operation, has nowhere to use the
bindings, so it accepts only one name or `_`; a structural pattern there is
`E1021`.

Closures accept the same parameter patterns:

```seal
func apply(function: func((i32, i32)) -> i32) -> i32 {
  function((20, 22))
}

func main() -> i32 {
  apply(|(left, right): (i32, i32)| left + right)
}
```

A closure parameter type comes from an annotation, the expected function
signature, or inference (`E3094` when it cannot be inferred). The closure
parameter list closes at the first top-level `|`, so an or-pattern there must be
parenthesized: `|(A | B)|` is accepted and `|A | B|` is `E1023`. A closure
parameter pattern must be irrefutable (`E3163`).

## Generic, alias, and `Self` patterns

Patterns are checked after type substitution:

```seal
struct Wrapper<T> { value: T }
type Pair = (i32, bool);

func take_pair(pair: Pair) -> i32 {
  let (number, _) = pair;
  number
}

func take_wrapper(Wrapper { value }: Wrapper<i32>) -> i32 {
  value
}

impl Wrapper<i32> {
  func read(Self { value }: Self) -> i32 {
    value
  }
}
```

Aliases resolve to their target type, `Self` resolves to the concrete type in an
impl, and generic aggregates are checked with their instantiated arguments. A
generic parameter that is not known to be a struct, enum, union, tuple, array,
slice, or reference cannot be structurally destructured; bind it as a whole or
match it where the type is concrete.

## Custom DSTs and unsupported types

A custom DST cannot be stored by value, but a reference can reach its fixed
prefix and its trailing unsized field. Prefix fields destructure normally.
The tail binds only through `ref` or `ref mut`, which keeps slice, string, or
vtable metadata in the reference.

```seal
struct SliceBox<T: ?Sized> { head: i32, tail: T }

func read_head(view: *SliceBox<[i32]>) -> i32 {
  let SliceBox { head, ref tail } = view;
  head
}
```

A by-value binding of an unsized tail is rejected by the ordinary sized-binding
rules. `str`, `dyn Trait`, function pointers, closures, opaque types, and raw
pointers have no structural pattern; using fields, variants, tuples, or elements
on one is rejected by the existing type diagnostics and never miscompiled. Raw
pointers do not dereference automatically; write an explicit unsafe dereference
before destructuring.

## Diagnostics

| Code | Meaning |
|------|---------|
| `E1021` | parameter pattern in a declaration without a body |
| `E1022` | `let ... else` without an initializer |
| `E1023` | unparenthesized or-pattern in a closure parameter |
| `E3161` | refutable pattern in a `let` binding |
| `E3162` | refutable pattern in a function parameter |
| `E3163` | refutable pattern in a closure parameter |
| `E3164` | `let ... else` block does not diverge |
| `E3165` | `let` without an initializer binds more than one name |

`E3034` keeps its existing meaning for a refutable `for` pattern over a built-in
range, array, or slice. Syntax and type errors in one binding do not cascade into
extra binding diagnostics.

## Editor support

The language server understands every binding position. It completes local
bindings only after the initializer or `else` block, completes pattern variants
and fields in `let`, parameter, and closure patterns, shows hover types,
mutability, and binding mode, renders structural parameter text in signature
help, and places type hints on each binding or once after a closure parameter
pattern. Hidden ABI parameters never appear as user-visible names. Completion,
hover, signature help, inlay hints, diagnostics, and semantic tokens also work
inside macro-generated binding positions.
