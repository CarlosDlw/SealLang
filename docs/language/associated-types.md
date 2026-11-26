# Associated types

An associated type is a type that a trait declares and each implementation
chooses. It lets one trait describe many concrete types without adding a type
parameter for every one of them: `Container::Item` is `i32` for one
implementation and `Token` for another, and a generic body names it once.

The normative rules are G52–G56 in
[`../spec/grammar.md`](../spec/grammar.md#generics-and-bounds) and S79–S86 in
[`../spec/static-semantics.md`](../spec/static-semantics.md#associated-types).
Runtime behavior is D38 in
[`../spec/dynamic-semantics.md`](../spec/dynamic-semantics.md).

## 1. Declaring an associated type

A trait declares an associated type with `type Name;` inside its body. The
declaration may carry bounds, exactly like a generic parameter:

```seal
trait Container {
  type Item;
  func first(self: *Self) -> Self::Item;
}

trait SizedContainer {
  type Item: Copy;
  func first(self: *Self) -> Self::Item;
}

trait View {
  type Target: ?Sized;
  func target(self: *Self) -> *Self::Target;
}
```

- A declaration is `Sized` by default. `?Sized` relaxes it, and an explicit
  `Sized` or `Copy` bound makes it sized again.
- `Copy` and trait bounds are obligations on every implementation, not on the
  declaration. An implementation that chooses a type that does not satisfy them
  is `E3128`.
- An associated type has no visibility of its own. It is exactly as visible as
  its trait, so a `public trait` publishes its declarations and an internal
  trait keeps them inside the package.
- The declaration shares the trait's method namespace: `type Item;` next to
  `func Item(...)` is `E3124`.
- `cfg` and `deprecated(...)` work on the declaration. An inactive declaration
  does not exist and requires no definition; a deprecated one warns at each use
  and at the definition.
- There is no default type in this version (`type Item = Type;` in a trait is
  `E3123`) and no generic associated type (`type Item<T>;` is also `E3123`).

## 2. Defining it in an implementation

An implementation supplies exactly one definition per declared associated type.
There are two spellings, and either one may be used for each name.

### The body form

```seal
struct Numbers {
  value: i32,
}

impl Container for Numbers {
  type Item = i32;

  func first(self: *Numbers) -> i32 {
    (*self).value
  }
}
```

The definition is written in the implementation's generic scope with `Self` as
the implementation's self type. It may name another associated type of the same
implementation, and a cycle is `E3129`.

### The header form

The same contract can be written in the implementation header:

```seal
struct Numbers {
  value: i32,
}

impl Container<Item = i32> for Numbers {
  func first(self: *Numbers) -> i32 {
    (*self).value
  }
}
```

The header form is not a type argument: it is an equality constraint on the
associated type, and it is legal only on a trait path in an implementation
header, a bound, a `where` predicate, a supertrait, or a `dyn` type. Writing it
in a type path, an expression turbofish, or a `use` declaration is `E3127`.
Putting it in an implementation's self type (`impl Container for Pair<Item = i32>`)
is also `E3127`.

### Exactly one definition per name

For each declared associated type:

| Situation | Result |
|-----------|--------|
| Neither spelling supplies it | `E3126` |
| Both spellings supply it | `E3124` |
| The name is not declared by the trait | `E3125` |
| The name belongs to a supertrait | `E3125`; define it on the supertrait implementation |
| A definition repeats the declared bounds | `E3123` |
| The implementation has no trait | `E3123` |

The two spellings may be mixed in one implementation: it is legal to bind one
name in the header and define another in the body.

```seal
impl Container<Item = i32> for Numbers {
  // `Item` comes from the header; no body definition is needed.
  func first(self: *Numbers) -> i32 {
    (*self).value
  }
}
```

An implementation may omit a method that has a default body, but it may never
omit an associated type: the projection would have no meaning for that type.

## 3. Naming the chosen type

A projection names the type the implementation chooses. There are three
spellings.

### The qualified form

`<T as Trait>::Name` always works and is the recommended spelling when more than
one trait is involved:

```seal
func stored() -> i32 {
  let value: <Numbers as Container>::Item = 42;
  value
}
```

The base may be a concrete type or a type parameter. On a concrete base with a
matching implementation, the projection normalizes to the definition. On a
concrete base with no implementation, lowering reports `E3129` immediately,
because the projection could never have a definition.

### The shorthand for a type parameter

Inside a generic body, `T::Name` resolves through the visible bounds:

```seal
func read<T: Container>(value: *T) -> T::Item {
  value.first()
}
```

Resolution requires exactly one trait reference visible at that position — a
bound in the parameter environment or one of its supertraits — that declares the
name. Zero candidates and several candidates are both `E3129`; the help names
the qualified spelling, which is never ambiguous.

A shorthand does not work on a concrete type: `Numbers::Item` is `E3129`, and
the help names the qualified spelling `<Numbers as Trait>::Item`.

### `Self::Name`

Inside a trait declaration, its default bodies, and the members of an
implementation, `Self::Name` names the projection for the current self type:

```seal
trait Container {
  type Item;

  func first(self: *Self) -> Self::Item;

  func doubled(self: *Self) -> Self::Item {
    self.first()
  }
}

impl Container for Numbers {
  type Item = i32;

  func first(self: *Numbers) -> i32 {
    (*self).value
  }

  func doubled(self: *Numbers) -> Self::Item {
    (*self).first() * 3
  }
}
```

Every method declared by a trait carries an implicit `Self: Trait` assumption,
so a signature-only method can name `Self::Item` without an extra `where`
clause. The assumption is not a declared supertrait and does not affect
coherence.

## 4. Bindings in bounds and trait objects

A bound may fix the chosen type. This proves the projection for the generic body
and lets it use the concrete type:

```seal
func read_i32<T: Container<Item = i32>>(value: *T) -> i32 {
  value.first()
}
```

A goal `T: Container<Item = i32>` holds only for a bound or an implementation
whose definition agrees. A package cannot compile a call that passes a type
choosing another type.

A trait object must state every associated type of its principal trait, because
the vtable is built for a fully specified type:

```seal
func through_object(value: *dyn Container<Item = i32>) -> i32 {
  value.first()
}
```

- A missing binding is `E3130` at the `dyn` type.
- An unknown name is `E3125`.
- A binding whose definition disagrees with the concrete type coerced to the
  object is `E3131`.
- A supertrait's associated type is determined by the supertrait declaration
  (`trait Sub: Container<Item = i32>`) or by the object's own bindings. When
  neither determines it, the supertrait projection is `E3130`.

The binding is part of the object's type identity and its vtable key. Two
objects that differ only in an associated type are different types with
different method signatures, so they never share a vtable or a symbol.

## 5. Sizedness, `Copy`, drop, and layout

The declaration decides the properties of the projection before
monomorphization:

| Declaration | `Sized` | `Copy` | Needs drop | Pointer metadata |
|-------------|---------|--------|------------|------------------|
| `type Item;` | yes | only with an explicit `Copy` bound | unless `Copy` | thin |
| `type Item: Copy;` | yes | yes | no | thin |
| `type Item: ?Sized;` | no | only with `Copy` | unless `Copy` | dependent until substitution |

- A `?Sized` projection cannot be stored by value (`E3010`), but it can be a
  pointer pointee and a struct's unsized tail.
- A parameter-rooted projection is treated conservatively by the borrow checker:
  it may hide a loan, so a generic local of that type is moved at most once and
  is not proven alias-free. A projection whose declaration binds `Copy` is
  reused by value like any other `Copy` type.
- When the base and arguments are concrete and normalization resolves the
  projection, every property answers from the definition. The generic body
  itself never observes the concrete answer.

### A `?Sized` projection as a struct tail

A struct may use a projection declared `?Sized` as its trailing unsized field:

```seal
trait Container {
  type Item: ?Sized;
}

struct Three {}

impl Container for Three {
  type Item = [i32; 3];
}

struct Slice {}

impl Container for Slice {
  type Item = [i32];
}

struct Tail<T: Container> {
  head: i32,
  tail: T::Item,
}

func convert(value: *Tail<Three>) -> *Tail<Slice> {
  value
}
```

`Tail<Three>` is a sized value because the chosen `[i32; 3]` is sized;
`Tail<Slice>` is a custom DST because `[i32]` is unsized. The same struct
declaration covers both, and `size_of_val`/`align_of_val` read the metadata of
the instance exactly as they do for a written tail. Drop order is the ordinary
one: the implementation's destructor, then the prefix fields in declaration
order, then the tail.

A projection never changes the layout of an instance: the instance has the size,
alignment, offsets, ABI, and drop order the definition would have if written
directly.

## 6. Object safety

A projection rooted at `Self` is dispatchable: the object binds the type, so a
method may take or return `*Self::Item` and remain usable after `dyn`. A bare
`Self` in a non-receiver position still makes the trait non-dispatchable
(`E2065`), exactly as before.

A trait with an associated type whose bound depends on `Self` (for example
`type Item: Into<Self>`) is not dyn-compatible. The violation is reported once
per `dyn` use, like the other object-safety violations.

## 7. Diagnostics

| Code | Meaning | Typical fix |
|------|---------|-------------|
| `E3123` | invalid associated type declaration | remove `= Type`, the bounds on a definition, or the parameter list |
| `E3124` | associated type specified twice | keep one spelling, and do not reuse a method name |
| `E3125` | unknown associated type | name a declared associated type of the principal trait |
| `E3126` | missing associated type | add `type Name = Type;` or the header binding |
| `E3127` | binding is not allowed here | move it to a bound, impl header, or `dyn` type |
| `E3128` | definition does not satisfy its bounds | choose a type that satisfies them, or relax the declaration |
| `E3129` | cannot resolve the associated type | qualify the projection, implement the trait, or break the cycle |
| `E3130` | trait object must specify its associated types | add `Name = Type` to the `dyn` type |
| `E3131` | binding does not match the implementation | change the binding or the definition so they agree |

Run `sealc explain <CODE>` (or `seal explain`) for the full explanation.

## 8. Complete example

The following program uses a body definition, the `Self::` and `T::` projection
spellings, and a trait object. It exits `42`.

```seal
trait Container {
  type Item;
  func first(self: *Self) -> Self::Item;
}

struct Numbers {
  value: i32,
}

impl Container for Numbers {
  type Item = i32;

  func first(self: *Numbers) -> i32 {
    (*self).value
  }
}

func twice<T: Container>(value: *T) -> T::Item {
  value.first()
}

func through_object(value: *dyn Container<Item = i32>) -> i32 {
  value.first()
}

func main() -> i32 {
  let numbers = Numbers { value: 2 };
  let object: *dyn Container<Item = i32> = &numbers;
  twice(&numbers) * 20 + through_object(object)
}
```

The runnable version is
[`examples/073_associated_types.sl`](../../examples/073_associated_types.sl).

## 9. Differences from Rust

- The declaration has no visibility modifier; the trait's visibility applies.
- There is no associated-type default type and no generic associated type in
  this version (`E3123`); both forms are reserved.
- An implementation may write the equality binding in its header or the
  definition in its body, but not both for one name.
- Normalization is a closed-world query over the package's implementations and
  env bindings. It never guesses and never resolves an inference variable, so a
  parameter-rooted projection without a binding stays rigid.
- The conservative borrow answer for a parameter-rooted projection is part of
  the language contract until a measured case justifies refining it.
