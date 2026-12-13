# Regions

A region names the loan a value carries. A shared reference `*T` promises that
the place it points to keeps its value while the reference lives. A region is
the name of that promise, and it lets a function say which loan its result
continues.

## Writing a region

A region is written after the `*` of a pointer type.

```seal
func first<'a>(view: *'a i32) -> *'a i32 {
  view
}

func write<'a>(view: *mut 'a i32, value: i32) {
  *view = value;
}
```

The region goes after `mut`, as the grammar of the pointer reads: `*mut 'a T`,
never `*'a mut T`.

A trait object names the owner of the data it reaches:

```seal
func read<'a>(object: *'a dyn Fetch<'a> + 'a) -> *'a i32 {
  object.get()
}
```

A trait that declares a region takes it as an argument, and an implementation
writes the same contract:

```seal
trait Fetch<'a> {
  func get(self: *'a Self) -> *'a i32;
}
```

A function-pointer type is universal over the regions it names. The binder
writes them, and every call chooses them:

```seal
func apply(callback: for<'a> func(*'a i32) -> *'a i32, value: *i32) -> i32 {
  let view = callback(value);
  *view
}
```

## The two names every scope accepts

`'static` is the set of loans into program-lifetime storage. A `static`, a
`const`, and a string literal have it.

`'_` asks the compiler to infer the region. Use it when the contract is clear
from the surrounding code.

## What the compiler checks

The result of a call continues only the loans the callee promises. A function
that returns `*'a T` where `'a` comes from its argument keeps the owner frozen
while the result lives:

```seal
func main() -> i32 {
  let mut data = 12;
  let view = read(&data);
  data = 1;       // E5001: `data` is borrowed
  *view
}
```

A result type that spells an unannotated reference (`-> *T`) names no region, so
the call site reads the callee's body: the result continues only the argument
that body returns, and a field the body does not fill carries nothing.

```seal
func second(x: *i32, y: *i32) -> *i32 {
  let _ = x;
  y
}

let p = second(&a, &b);   // `p` borrows `b`, not `a`
a = 5;                    // accepted: no loan of `a` reached `p`
```

A callee from another package has no body here, and its signature is the only
witness: every reference argument keeps its owner frozen. Write the region
there -- `-> *'a T` -- to narrow that promise.

A result type that carries a reference without spelling one is a different case.
The field's declaration owns the reference, and its elided region names nothing:

```seal
enum Error {
  Name(*str),
}

func report(bag: *Bag) -> Result<(), Error> {
  let _ = bag;
  Result::Ok(())
}

func build() -> Result<(), Error> {
  let bag = make();
  report(&bag)?;   // accepted: `report` returns no reference
  Result::Ok(())
}
```

Here the compiler reads the callee's body: only the parameters whose references
reach the returned value keep their loans. A callee that copies `bag`'s name into
its result does keep the loan, so returning that result from the frame is still
`E5004`. A callee from another package has no body here, and the call site then
keeps every reference argument.

The checks that report a region problem:

| Code | Meaning |
| --- | --- |
| `E3144` | The region is not declared. |
| `E3148` | A raw pointer cannot carry a region. |
| `E3151` | A function-pointer type captures a region from an enclosing scope. |
| `E3152` | A region argument list does not match the declaration. |
| `E5004` | A function returns a reference to a local, including one read out of an aggregate payload owned by the frame. |
| `E5022` | A trait method names a different region contract than its trait. |

## Erasure

A region is never part of type identity, and it never reaches code
generation. Two types that differ only by region are the same type: a trait
implementation, a dynamic call, and a monomorphic instance compare them by
shape, not by name.

An erased region writes nothing. A type that carries no contract keeps the
spelling it had before regions: `*T`, not `*'_ T`.
