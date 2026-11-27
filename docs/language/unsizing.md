# Owning unsizing

Owning unsizing converts a sized wrapper that owns one pointer into another
instantiation of the same wrapper whose pointer carries length or vtable
metadata. It is the mechanism behind an owning pointer such as `Box<T>` becoming
`Box<[T]>` or `Box<dyn Trait>`, but this chapter uses test-local wrappers and
does not add a standard-library `Box` API.

The conversion is explicit. A struct opts in by implementing the compiler-owned
`CoerceUnsized<Target>` marker, and the compiler still proves a structural plan
from the wrapper's changed field to the pointer terminal. The implementation
alone is never accepted as proof.

```seal
struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}
```

With those implementations, an `Owner<[i32; 3]>` can become an `Owner<[i32]>`,
and the target keeps the same pointer value plus its new length word.

## 1. The marker trait

`CoerceUnsized<Target>` is installed by the compiler in every file:

```seal
trait CoerceUnsized<Target> {}
```

The declaration is fixed. It has the implicit `Self`, one declared `Target`
parameter, and no methods, associated types, or supertraits. A source trait with
that name is `E2066`; an implementation with a missing or extra `Target`
argument is `E2052`. The trait is usable in bounds, impls, and generic code like
any other trait.

An implementation is an ordinary trait implementation with an empty body. It
records the opt-in and is checked for the shape in the next section. It does not
run code, allocate, or change the wrapper's layout or destructor.

## 2. The accepted implementation shape

An implementation is accepted only when every condition holds:

1. `Self` and `Target` are two instantiations of the **same struct definition**.
2. Both instantiations are `Sized`.
3. After substituting the type arguments, exactly one field differs.
4. Every sibling field has exactly the same type on both sides.
5. The changed field is either:
   - a pair of pointers of one family and mutability:
     `*T` with `*T`, `*mut T` with `*mut T`, `*raw T` with `*raw T`, or
     `*raw mut T` with `*raw mut T`; or
   - a pair of nested wrappers that has its own accepted `CoerceUnsized`
     implementation.

A changed field that breaks any condition is `E3135` at the implementation.
This includes a different struct definition, two changed fields, a changed
non-pointer field, a nested wrapper without its own implementation, and a
pointer-family or mutability change.

The rule is deliberately narrow:

| Form | Owning unsizing |
|------|-----------------|
| Named `struct` with one changed pointer field | allowed with an implementation |
| Named `struct` with nested accepted wrappers | allowed with an implementation at each level |
| Enum, union, tuple, or array | no |
| Struct with a trailing unsized field (custom DST wrapper) | no |
| Different struct definitions | no |
| Two or more changed fields | no |
| Shared pointer on one side, exclusive or raw on the other | no |

The last field being a pointer is not enough. Keeping the same definition and
the same siblings is what makes ownership deterministic: the compiler can
convert exactly one field and copy every other field once.

## 3. The structural plan

The trait authorization and the structural plan are separate proofs. After the
implementation is accepted, each use builds a plan from the source wrapper to
the target wrapper:

- Follow the one changed field at each wrapper level.
- Require an accepted `CoerceUnsized` implementation for every nested wrapper.
- End at a pointer pair with the same family and mutability.
- Accept only one of these pointer terminals:
  - an array becomes a slice of the same element type;
  - a concrete pointee becomes a trait object whose trait arguments and
    associated-type bindings the concrete type satisfies.

A generic or associated-type pointee is normalized before the plan is built.
The plan may traverse at most sixteen changed wrapper fields; a seventeenth is
`E3136`. A repeated wrapper-instantiation pair on the path is also `E3136`,
because it would recurse forever.

There is no plan for a reverse conversion, a thinning conversion, an enum,
union, tuple, array, or an arbitrary pair of generic instantiations:

| Source to target | Result |
|------------------|--------|
| `Owner<[i32; 3]>` to `Owner<[i32]>` | allowed with the implementations |
| `Owner<Circle>` to `Owner<dyn Shape>` | allowed when `Circle: Shape` |
| `Owner<Ptr<Circle>>` to `Owner<Ptr<dyn Shape>>` | allowed when both levels opt in |
| `Owner<[i32]>` to `Owner<[i32; 3]>` | no |
| `Owner<dyn Shape>` to `Owner<Circle>` | no |
| `Owner<[i32; 3]>` to `Other<[i32]>` | no |
| `Owner<[i32; 3]>` to `Owner<str>` | no |

The plan is recomputed after monomorphization, so a generic wrapper in a
function body uses the concrete instance's pointer shape and metadata terminal.
No unresolved parameter may reach layout or code generation.

## 4. Coercion sites and ownership

Owning unsizing uses the ordinary expected-type boundaries: a `let`
annotation, a call argument, a return value, a struct or variant field value,
and the tail of a block. There is no cast syntax and no explicit conversion
method.

```seal
func as_slice(value: Owner<[i32; 3]>) -> Owner<[i32]> {
  value
}
```

The source is evaluated once.

- A non-`Copy` source is **moved** into the converted wrapper. It cannot be used
  again, and the conversion does not drop it.
- A `Copy` source is **copied**. The source remains usable, and both copies
  carry the same pointer value and metadata.

Every unchanged field is copied into the target aggregate, including
zero-sized fields. A changed pointer's data address is preserved; only its
metadata word is added. There is no allocation, no pointee copy, no wrapper
bitcast, and no user code during the conversion. The target owns the pointer
value, so its ordinary destructor runs once under the normal scope, move, and
drop rules. The source is never dropped separately.

If the wrapper also owns allocation state, that state is one of the copied
siblings. The conversion transfers the state to the target but does not
deallocate. Deallocation is the wrapper's later destructor behavior, which is
outside this conversion.

## 5. Thin-to-fat rebuilding

The pointer family and mutability never change:

| Source field | Target field | Metadata |
|--------------|--------------|----------|
| `*T` | `*[T]` | length |
| `*mut T` | `*mut [T]` | length |
| `*raw T` | `*raw [T]` | length |
| `*raw mut T` | `*raw mut [T]` | length |
| `*T` | `*dyn Trait` | vtable |
| `*mut T` | `*mut dyn Trait` | vtable |
| `*raw T` | `*raw dyn Trait` | vtable |
| `*raw mut T` | `*raw mut dyn Trait` | vtable |
| pointer to a sized custom-DST instantiation | pointer to its unsized instantiation | recursive tail metadata |

At an array-to-slice terminal, the length comes from the source array type. At
a concrete-to-trait-object terminal, the vtable key comes from the concrete
pointee, the fully substituted trait reference, and its associated-type
bindings. A custom-DST terminal reuses the existing recursive metadata rules.
The code generator builds only the target aggregate; it does not copy the
pointee or reinterpret the source wrapper.

## 6. Constants

Owning unsizing is not available in a constant initializer or in a `const func`:

```seal
// Given a sized wrapper value named `sized_owner`:
const BAD: Owner<[i32]> = sized_owner;
// error[E3137]: owning unsizing is not allowed in a constant context
```

The type checker reports `E3137` with the action to construct the wrapper at run
time. Constant evaluation also has a defensive `E3137` invariant: a
`Rvalue::CoerceUnsized` that reaches the evaluator is an error, never a partial
constant. Building runtime metadata and selecting a vtable are not constant
operations in this surface.

## 7. Diagnostics

| Code | Meaning |
|------|---------|
| `E2052` | The `CoerceUnsized` implementation has the wrong number of `Target` arguments |
| `E2066` | A source declaration tries to replace the compiler-owned trait |
| `E3001` | The source and target are not a wrapper pair with a proven marker implementation |
| `E3046` | The trait proof is ambiguous or recursive |
| `E3047` | The structural plan is missing, incompatible, or the terminal is illegal |
| `E3135` | The implementation changes the wrong definition, field count, sibling, or pointer kind |
| `E3136` | The changed-field path has a cycle or exceeds sixteen levels |
| `E3137` | Owning unsizing appears in a constant initializer or `const func` |

## 8. Public API and documentation policy

`CoerceUnsized` is a compiler-owned language trait, not an item of the package
that uses it. `--emit=api` never lists the trait declaration as a public item.
A public implementation on a public wrapper is visible in that wrapper's
`implementations` entry, because it is part of the wrapper's public behavior.
Removing it removes a public conversion even though no new item disappears.

## 9. Complete example

This program is self-contained. It converts an owning wrapper from an array to
a slice, checks the copied sibling and the pointer metadata, and verifies that
the source is not dropped separately.

```seal
static mut DROPS: i32 = 0;

struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}

impl<T: ?Sized> Drop for Owner<T> {
  func drop(self: *mut Owner<T>) {
    unsafe { DROPS = DROPS + 1; }
  }
}

func main() -> i32 {
  let mut values: [i32; 3] = [10, 20, 30];
  unsafe { DROPS = 0; }

  {
    let sized = Owner {
      pointer: Ptr { raw: &mut values as *raw mut [i32; 3] },
      state: 7,
    };
    let converted: Owner<[i32]> = sized;

    if converted.state != 7 { return 1; }
    if unsafe { converted.pointer.raw.len() } != 3 { return 2; }
    if unsafe { (*converted.pointer.raw)[2] } != 30 { return 3; }
  };

  if unsafe { DROPS } != 1 { return 4; }
  0
}
```

The complete tour, including a trait-object terminal, a nested custom DST, and
a `Copy` wrapper, is
[`examples/075_owning_unsizing.sl`](../../examples/075_owning_unsizing.sl).

## 10. Limits and differences from Rust

- Seal has no public `Unsize` or `Pointee` trait. The structural plan is the
  only proof surface.
- `CoerceUnsized` is compiler-owned and has no methods; it cannot be redeclared
  or extended by source.
- The conversion is limited to two instantiations of one named struct and one
  changed field. It is not a general `as`, `Deref`, or user-defined conversion.
- `Box<T>` remains the sized owning pointer in this surface. `Box<[T]>`,
  `Box<str>`, and `Box<dyn Trait>` belong to the separate standard-library
  allocation work, which can opt in with the same mechanism.
- The conversion is rejected in constants. Dynamic dispatch and runtime
  metadata remain runtime operations.

See [`dynamically-sized-types.md`](dynamically-sized-types.md) for custom DST
layout and pointer metadata, and
[`../spec/static-semantics.md#owning-unsizing`](../spec/static-semantics.md#owning-unsizing)
and [`../spec/dynamic-semantics.md#owning-unsizing`](../spec/dynamic-semantics.md#owning-unsizing)
for the normative rules.
