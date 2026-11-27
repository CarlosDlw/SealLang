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

## Standard implementations

`Box<T, A>` implements both protocols:

```seal
impl<T, A: Allocator> Deref for Box<T, A> {
  type Target = T;
  func deref(self: *Box<T, A>) -> *T { self.as_ref() }
}

impl<T, A: Allocator> DerefMut for Box<T, A> {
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
inside a `const func` it is rejected with `E4021`. Built-in reference and raw
pointer dereferences keep their ordinary constant rules.

## Diagnostics

| Code | Meaning |
|------|---------|
| `E2066` | A source trait reuses the reserved `Deref` or `DerefMut` name |
| `E3012` | The operand has neither a pointer type nor a `Deref` implementation |
| `E3133` | Exclusive access needs `DerefMut`, but the type only implements `Deref` |
| `E3134` | Reading would move a non-`Copy` target out of a dereference |
| `E4017` | A constant context uses a custom dereference |
| `E4021` | A `const func` uses a custom dereference |

The target of an implementation must be well formed and satisfy its bounds.
Missing, duplicate, or disagreeing `Target` bindings use the ordinary
associated-type diagnostics (`E3124`–`E3131`).
