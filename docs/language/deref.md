# Deref and DerefMut

`Deref` and `DerefMut` give a type one canonical dereference target. They are
compiler-provided protocols, available in every file without an import, exactly
like `Index` and `IndexMut`. The traits cannot be redeclared: a source trait
with either name is rejected with `E2066`.

## The traits

```seal
trait Deref {
  type Target: ?Sized;
  func deref(self: *Self) -> *Self::Target;
}

trait DerefMut: Deref {
  func deref_mut(self: *mut Self) -> *mut <Self as Deref>::Target;
}
```

`Target` is declared once by `Deref`. `DerefMut` inherits it, so one type cannot
have two different mutable targets. An implementation of `DerefMut` also
requires the corresponding `Deref` implementation.

`Target` may be unsized. This is what lets a checked reference implement the
protocol for `str` and slices:

```seal
impl<T: ?Sized> Deref for *T {
  type Target = T;
  func deref(self: **T) -> *T {
    *self
  }
}
```

## The `*` operator

`*value` reads the place a checked reference, raw pointer, or `Deref`
implementation points to.

- A checked reference `*T` yields a shared place of type `T`.
- A checked reference `*mut T` yields an exclusive place of type `T`.
- A raw pointer yields its pointee under the ordinary `unsafe` rules.
- Any other value type resolves `Deref` for a read, a shared borrow, or an
  exclusive borrow that only reads, and `DerefMut` for a write or an exclusive
  borrow.

The protocol call is made once, with the operand borrowed. The returned
reference is stored in a temporary and dereferenced to form the place:

```seal
let boxed = Box::new(41)?;
let value = *boxed;      // calls Deref::deref
*boxed = value + 1;      // calls DerefMut::deref_mut
```

Writing requires an exclusive path. The value type must implement `DerefMut`,
and the binding must be declared `mut`:

```seal
let mut boxed = Box::new(41)?;
*boxed = 42;             // ok
```

A read-only implementation rejects the write with `E3133`:

```text
error[E3133]: exclusive dereference needs `DerefMut`
```

A write through a mutable implementation still requires a writable binding; the
ordinary `E3017` mutation diagnostic names the binding.

## Ownership and loans

Dereferencing never moves the owner. The reference returned by `deref` carries
the loan of its receiver, so the owner cannot be moved, dropped, or exclusively
borrowed while the view is live.

Reading a non-`Copy` target by value would move it out of storage owned by
somebody else. That is rejected with `E3134`:

```seal
struct Payload { value: i32 }
struct Wrapper { value: Payload }

impl Deref for Wrapper {
  type Target = Payload;
  func deref(self: *Wrapper) -> *Payload { &(*self).value }
}

func take(wrapper: Wrapper) -> Payload {
  *wrapper                // E3134: cannot move out of a dereference
}
```

Borrow the target instead (`&*wrapper`), read its fields one by one when they are
`Copy`, or use the owner operation that consumes the container, such as
`Box::into_inner`.

## Method calls and autoderef

A method call searches the receiver's own type before following `Deref`. The
precedence for every layer is:

1. an inherent method;
2. a trait method or a visible bound method;
3. an intrinsic method of the built-in family;
4. only then one `Deref` step to the next target.

This means a method on the wrapper always wins over a same-named method on its
target, and a `Box` method such as `as_ref` wins over a same-named method on the
boxed value. The search repeats at each target until it finds a method or
reaches a type without `Deref`.

```seal
struct Content { value: i32 }
impl Content {
  func read(self: *Content) -> i32 { (*self).value }
}
struct Wrapper { content: Content }
impl Deref for Wrapper {
  type Target = Content;
  func deref(self: *Wrapper) -> *Content { &(*self).content }
}

func main() -> i32 {
  let wrapper = Wrapper { content: Content { value: 42 } };
  wrapper.read()          // calls Content::read through one Deref step
}
```

### Fully qualified method calls

When two traits declare the same method, or a call should name one trait
without relying on lookup, write the trait explicitly:

```seal
func left(value: *Counter) -> i32 {
  <Counter as Left>::value(value)
}
```

The first argument is the receiver. A qualified call uses exactly the written
trait and exactly the receiver type declared by that trait: there is no implicit
`Deref` step, no automatic `&` or `&mut`, and no fallback to another trait or to
an intrinsic. A mismatch between the argument and the declared receiver is a
type error. The same spelling works through a bound, as in
`<T as Left>::value(value)`.

A method taking `*Self` uses a shared step. A method taking `*mut Self` needs
`DerefMut` at every step and a writable base binding:

```seal
impl Content {
  func bump(self: *mut Content) { (*self).value += 1; }
}
impl DerefMut for Wrapper {
  func deref_mut(self: *mut Wrapper) -> *mut Content {
    &mut (*self).content
  }
}

func main() {
  let mut wrapper = Wrapper { content: Content { value: 1 } };
  wrapper.bump();         // DerefMut, then Content::bump
}
```

If the selected method needs an exclusive receiver and a step has no
`DerefMut`, the call is rejected with `E3133`. If the base binding is not
writable, the ordinary mutation diagnostic `E3029` names the receiver. A
by-value method on a non-`Copy` target would move the target out of the owner,
so it is rejected with `E3134`.

The chain is finite: a cycle or more than 16 steps is `E3132`. Trait methods,
bound methods, and trait-object methods use the same chain; a trait object is
reached at its target layer and dispatch selects the vtable slot there. The
whole chain is recorded once by type checking and lowered once, so no step runs
twice.

## Fields and tuple elements

`value.field` and `value.0` use the same chain. The lookup tries the base type
first; when it has no such member, checked-reference layers are peeled and each
`Deref::Target` is tried in order. Every protocol step becomes part of the
place, so assignment, initialization, union active-field analysis, and borrow
checking see the real path.

```seal
struct Content { value: i32 }
struct Wrapper { content: Content }
impl Deref for Wrapper {
  type Target = Content;
  func deref(self: *Wrapper) -> *Content { &(*self).content }
}

func main() -> i32 {
  let wrapper = Wrapper { content: Content { value: 42 } };
  wrapper.value           // Content::value through one Deref step
}
```

A field on the base type always wins: the search only follows `Deref` after the
base layer has no such field. `reference.field` and `reference.0` peel the
checked reference implicitly. Raw pointers are never peeled, so `(*pointer).x`
stays an explicit `unsafe` operation.

A write or exclusive borrow resolves `DerefMut` at every step and needs a
writable base binding:

```seal
let mut boxed = Box::new(Point { x: 1, y: 2 })?;
boxed.x = 3;              // DerefMut::deref_mut, then the field write
```

A step without `DerefMut` is `E3133`; a shared binding uses the ordinary
mutation diagnostic `E3017`. A plain checked-reference layer keeps its existing
rule: reading a field of a `*Self` receiver stays legal, including a field of a
generic type. Reading a non-`Copy` field through a custom `Deref` step would
move it out of the owner, so it is rejected with `E3134`:

```seal
struct Leaf { value: i32 }
struct Payload { leaf: Leaf }
struct Holder { payload: Payload }
impl Deref for Holder {
  type Target = Payload;
  func deref(self: *Holder) -> *Payload { &(*self).payload }
}

func take(holder: Holder) -> Leaf {
  holder.leaf             // E3134: cannot move out of a dereference
}
```

The chain obeys the same 16-step limit and cycle rule as method autoderef
(`E3132`). A member that no layer declares reports `E2007` naming the innermost
type, or `E3015` when the base cannot have fields at all.

## What does not autoderef

The chain is deliberately not applied everywhere:

- a raw pointer is never a layer; its field access stays `(*pointer).field`
  under `unsafe` (`E3015`);
- `match` patterns do not follow `Deref`; a reference pattern still peels a
  checked reference structurally, but a wrapper must be matched as its own type;
- `Index` and `IndexMut` do not follow the chain; indexing a wrapper without an
  `Index` implementation is `E3021`, and slice indexing on a checked reference
  keeps its existing behavior;
- an owned value is not implicitly converted; deref coercions apply only between
  checked references at an expected-type boundary.

## Deref coercions

A checked reference to a `Deref` implementor coerces to a reference to its
target when an expected type requires it. `*T` becomes `*U` when the chain from
`T` reaches `U`, and `*mut T` becomes `*mut U` through `DerefMut`:

```seal
struct Wrapper { value: i32 }
impl Deref for Wrapper {
  type Target = i32;
  func deref(self: *Wrapper) -> *i32 { &(*self).value }
}

func read(value: *i32) -> i32 { *value }

func main() -> i32 {
  let wrapper = Wrapper { value: 42 };
  let reference: *Wrapper = &wrapper;
  read(reference)          // calls Deref::deref, then read
}
```

The search uses the same chain as method calls and field access. Each protocol
step runs exactly once, in order: it borrows the current pointee, and its result
becomes the next reference. A plain checked-reference layer is peeled without a
call, so `**T` coerces to `*T`. The chain is bounded at 16 steps, and a cycle is
`E3132`.

The chain may end with the existing unsizing conversions. A reference to a
`Deref` target can become a trait object or a custom DST pointer:

```seal
trait Measured { func measure(self: *Self) -> i32; }
struct Measure { value: i32 }
impl Measured for Measure {
  func measure(self: *Self) -> i32 { (*self).value }
}

func read(value: *dyn Measured) -> i32 { value.measure() }

func main() -> i32 {
  let boxed = Box::new(Measure { value: 42 })?;
  let reference: *Box<Measure> = &boxed;
  read(reference)          // Deref::deref, then the trait-object unsize
}
```

Both references must have the same kind. A shared source never becomes `*mut`;
write `&*pointer` to reborrow an exclusive pointer as shared before coercing.
The conversion is reference-to-reference only, so an owned `Box<T>` never
becomes `*T` without an explicit borrow. A chain that ends on a different type
is the ordinary `E3001` mismatch.

Coercions apply wherever an expected type is checked: call arguments, return
values, `let` annotations, struct fields, and the tail of a block. In a constant
context, a coercion that needs a protocol step is rejected with `E4017`, or
`E4021` inside a `const func`.

## Standard implementations

`Box<T, A>` implements both protocols:

```seal
impl<T: ?Sized, A: Allocator> Deref for Box<T, A> {
  type Target = T;
  func deref(self: *Box<T, A>) -> *T { self.as_ref() }
}

impl<T: ?Sized, A: Allocator> DerefMut for Box<T, A> {
  func deref_mut(self: *mut Box<T, A>) -> *mut T { self.as_mut() }
}
```

`core::ptr` implements `Deref` for `*T` and `*mut T`, and `DerefMut` for
`*mut T`. The mutable reference implementation returns an `owned_view` tied to
the checked reference. A call to a canonical reference implementation borrows
the pointee, not the pointer slot: copying the pointer value stays allowed, but
reading or writing through any copy conflicts with the view until its last use,
and the view cannot escape the pointee's storage.

## Constants

A custom dereference is a protocol call, and constant evaluation does not run
user protocol bodies. Inside a constant initializer it is rejected with `E4017`;
inside a `const func` it is rejected with `E4021`. A method or field access that
needs an autoderef step is rejected by the same rules. Built-in reference and
raw pointer dereferences keep their ordinary constant rules.

## Diagnostics

| Code | Meaning |
|------|---------|
| `E2066` | A source trait reuses the reserved `Deref` or `DerefMut` name |
| `E3012` | The operand has neither a pointer type nor a `Deref` implementation |
| `E3132` | An autoderef chain cycles or exceeds 16 steps |
| `E3133` | Exclusive access needs `DerefMut`, but the type only implements `Deref` |
| `E3134` | Reading would move a non-`Copy` target out of a dereference |
| `E4017` | A constant context uses a custom dereference |
| `E4021` | A `const func` uses a custom dereference |

The target of an implementation must be well formed and satisfy its bounds.
Missing, duplicate, or disagreeing `Target` bindings use the ordinary
associated-type diagnostics (`E3124`–`E3131`).

## Complete example

[`examples/074_deref.sl`](../../examples/074_deref.sl) is the runnable tour: a
custom `Deref`/`DerefMut` wrapper, a read and a write through `*`, a method and a
field reached through autoderef, and a coercion at a call argument. It exits
`42` at both optimization levels.

The normative contract is in
[static semantics S87–S90](../spec/static-semantics.md#deref-protocols) and
[dynamic semantics D39](../spec/dynamic-semantics.md#deref-calls).
