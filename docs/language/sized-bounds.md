# `Sized` and `?Sized` bounds

Every type parameter is `Sized` by default: a function may store it in a local,
accept it by value, and return it. The `?Sized` bound relaxes that requirement
for one parameter, which lets the parameter stand for `str`, a slice, a trait
object, a custom DST, an opaque C type, or a C function signature. The parameter
then appears only behind a reference or raw pointer.

```seal
func first<T>(value: T) -> T {
  value
}

func view<T: ?Sized>(value: *T) -> *T {
  value
}

func main() -> i32 {
  let number = first(7);
  let pointer = view(&number);
  if *pointer != 7 {
    return 1;
  }
  0
}
```

`Sized` is a compiler-owned structural bound, not a trait. It has no methods,
no type arguments, and no declaration. Writing `impl Sized` or `trait Sized` is
rejected, while a struct, enum, or alias named `Sized` remains a legal type name.

## 1. Writing the bound

`Sized` and `?Sized` are accepted in the inline bound list and in a `where`
predicate:

```seal
func inline<T: ?Sized>(pointer: *T) -> *T {
  pointer
}

func via_where<T>(pointer: *T) -> *T where T: ?Sized {
  pointer
}
```

Rules:

- `?Sized` relaxes the implicit requirement. `Sized` restores it.
- The stronger requirement wins. `T: ?Sized + Sized` and `T: Sized + ?Sized`
  are both accepted and leave `T` sized, so storing `T` by value is legal.
- `Copy` implies `Sized`. `T: ?Sized + Copy` still accepts only sized arguments.
- `?Sized` may appear once. Writing it twice, inline or across an inline bound
  and a `where` predicate, is `E2098`:

  ```seal
  func twice<T: ?Sized + ?Sized>(pointer: *T) -> *T { pointer }
  // error[E2098]: the `?Sized` relaxation is written more than once
  ```

- The `?` may only introduce `Sized`. `?`, `?Copy`, and `?Trait` are `E2099`.
- `Sized` takes no arguments. `Sized<i32>` is `E2099`.
- Relaxation is legal only on a generic type parameter. A trait supertrait, a
  concrete type in a `where` predicate, or a `Self` bound is `E2099`:

  ```seal
  trait Marker: ?Sized {}
  // error[E2099]: `?Sized` is only allowed on a generic type parameter
  ```

- A parameter without an explicit bound is still sized. Adding `?Sized` to one
  parameter never changes the default of another.

## 2. What the relaxation changes

A `?Sized` parameter admits values that have no size of their own. The body may
not store such a value directly, but a pointer to it is an ordinary sized value:

```seal
func store<T: ?Sized>(value: *T) -> *T {
  // `T` is not sized, but `*T` is.
  value
}
```

The following uses of a relaxed parameter are rejected with `E3010`:

| Use | Example |
|-----|---------|
| Local binding | `let value = unsafe { *pointer };` |
| Parameter | `func take<T: ?Sized>(value: T) {}` |
| Return type | `func take<T: ?Sized>() -> T {}` |
| Struct field before the last | `struct Boxed<T: ?Sized> { value: T, count: usize }` |
| Enum payload | `enum Maybe<T: ?Sized> { Some(T), None }` |
| Array element | `let values: [T; 4];` |
| Slice element | `let values: *[T];` |
| Tuple element | `let pair: (T, i32);` |
| Size or alignment query | `size_of::<T>()`, `align_of::<T>()` |
| Generic argument position | `take_value::<T>()` where the target stores `T` |

The diagnostic names the site:

```seal
func take<T: ?Sized>(value: T) {}
// error[E3010]: parameter cannot have the unsized type `T`
```

A struct may use the relaxed parameter as its **last** field; the declaration is
then a custom DST and the struct itself is unsized. The field must be trailing
and there must be exactly one unsized field:

```seal
struct Boxed<T: ?Sized> {
  value: T,
}

struct Prefixed<T: ?Sized> {
  count: usize,
  value: T,
}
```

The full declaration, layout, and drop rules are in
[`dynamically-sized-types.md`](dynamically-sized-types.md). The enum, tuple,
array, local, parameter, return, `const`, and `static` restrictions above still
apply to the resulting custom DST; only the trailing struct field is relaxed.

An unsized value may still be named as a type argument where only its pointer
shape is needed: `*T` instantiated with `str`, `[u8]`, `dyn Trait`, or a legal
custom DST is sized. An opaque `extern type` can also be named as an argument;
see [section 6](#6-opaque-types-and-c-boundaries).

An associated type declared `?Sized` behaves like a relaxed parameter: the
declaration fixes the property, the definition fixes the pointer shape per
instance, and a projection that still names a parameter has no fixed metadata
until monomorphization. `type Item: ?Sized;` may be a pointer pointee and a
struct's trailing unsized field; `type Item;` is thin and sized. A `?Sized`
projection cannot be stored by value (`E3010`). See
[`associated-types.md`](associated-types.md#5-sizedness-copy-drop-and-layout).

## 3. The shape is chosen per instance

A pointer to a relaxed parameter has no fixed layout before the concrete
argument is known. The compiler records one of these metadata kinds:

| Concrete pointee | Pointer shape | Size on a 64-bit target |
|------------------|---------------|------------------------:|
| `i32`, a struct, a tuple, an array | thin | 1 word |
| `str` | `{ data, length }` | 2 words |
| `[T]` | `{ data, length }` | 2 words |
| `dyn Trait` | `{ data, vtable }` | 2 words |
| a legal custom DST | same as its tail, recursively | 2 words |
| `extern type` | thin | 1 word |
| C function signature | thin | 1 word |
| a relaxed parameter | no shape until substitution | not a layout |
| a parameter-rooted `?Sized` projection | no shape until substitution | not a layout |

This answer is independent of sizedness: an opaque type and a C signature are
unsized yet produce one-word pointers. `Sized` is not the test for a two-word
pointer; the metadata kind is.

The generic body never guesses. `size_of::<*T>()` and `align_of::<*T>()` are
accepted and become constants of the concrete instance:

```seal
trait Shape {
  func area(self: *Self) -> i32;
}

func pointer_words<T: ?Sized>() -> usize {
  size_of::<*T>()
}

func main() -> i32 {
  let word = size_of::<usize>();
  if pointer_words::<i32>() != word { return 1; }
  if pointer_words::<str>() != 2 * word { return 2; }
  if pointer_words::<[u8]>() != 2 * word { return 3; }
  if pointer_words::<dyn Shape>() != 2 * word { return 4; }
  0
}
```

The concrete specialization carries no dictionary, type tag, or extra runtime
metadata word. A two-word pointer is the same `{ data, metadata }` pair a
concrete `*str` or `*dyn Trait` has.

## 4. Strings, slices, trait objects, and custom DSTs

The same generic body accepts every unsized pointee. Operations that only copy
the pointer work uniformly; operations that need the length or vtable must run
on a concrete type:```seal
func identity<T: ?Sized>(pointer: *T) -> *T {
  pointer
}

func first_byte(pointer: *raw u8) -> u8 {
  unsafe { pointer.read() }
}

func main() -> i32 {
  let text: *str = "seal";
  if identity(text).len() != 4 { return 1; }

  let values = [10, 20, 30];
  let numbers: *[i32] = &values[..];
  if identity(numbers).len() != 3 { return 2; }

  let bytes = [1u8, 2, 3];
  let slice: *[u8] = &bytes[..];
  let raw = identity(slice) as *raw [u8];
  if raw.len() != 3 || first_byte(raw.data()) != 1 { return 3; }

  0
}
```

A reference to an array (`*[u8; 3]`) has a fixed length in its type, while
`&bytes[..]` produces the slice reference `*[u8]` whose length is metadata.

A trait bound combines with the relaxation. A concrete instance dispatches
statically; a trait object dispatches through its vtable:

```seal
trait Shape {
  func area(self: *Self) -> i32;
}

struct Square {
  side: i32,
}

impl Shape for Square {
  func area(self: *Square) -> i32 {
    (*self).side * (*self).side
  }
}

func area_of<T: ?Sized + Shape>(pointer: *T) -> i32 {
  pointer.area()
}

func main() -> i32 {
  let square = Square { side: 3 };
  if area_of(&square) != 9 { return 1; }

  let object: *dyn Shape = &square;
  if area_of(object) != 9 { return 2; }
  0
}
```

A method that takes `self: Self` consumes a value, so a pointer receiver does
not satisfy it (`E3031`). Relax the parameter only for methods that take `*Self`
or `*mut Self`, which is the form a vtable can call. Object safety is unchanged:
the trait still declares the same receiver forms it did before the relaxation.

## 5. Pointer-holding aggregates

A struct, enum, or union that stores the pointer, not the pointee, is sized in
every instance:

```seal
struct Handle<T: ?Sized> {
  pointer: *raw T,
}

enum Either<T: ?Sized> {
  One(*T),
  Two(*mut T),
}

func size_of_handle<T: ?Sized>() -> usize {
  size_of::<Handle<T>>()
}

func main() -> i32 {
  let word = size_of::<usize>();
  if size_of_handle::<i32>() != word { return 1; }
  if size_of_handle::<str>() != 2 * word { return 2; }

  let held: Handle<str> = Handle { pointer: "seal" as *raw str };
  if held.pointer.len() != 4 { return 3; }
  0
}
```

A field of type `T` is rejected at the declaration (`E3010`), even when another
variant or field stores a pointer. The aggregate rules do not depend on the
concrete instantiation:

```seal
struct Boxed<T: ?Sized> {
  value: T,
}
// error[E3010]: a field cannot have the unsized type `T`
```

## 6. Opaque types and C boundaries

An `extern type` and a C function signature have no Seal layout. They are
unsized, so a safe reference to them is illegal, but a raw pointer to either is
one word. Naming an opaque type as a generic argument is what makes a raw handle
generic over C storage:

```seal
extern type Handle;

struct Holder<T: ?Sized> {
  pointer: *raw T,
}

func main() -> i32 {
  let holder: Holder<Handle>;
  0
}
```

A safe reference produced by an instance is rejected after substitution with
`E3108`:

```seal
extern type Handle;

func touch<T: ?Sized>() -> i32 {
  let value: *T;
  0
}

func main() -> i32 {
  touch::<Handle>()
}
// error[E3108]: the safe reference `*Handle` points at a type with no layout
```

The same applies to a C function signature used as a pointee. Keep the pointer
raw in that position. A dependent raw pointer cannot pass through a variadic
call, because its width is not known before substitution:

```seal
extern "c" {
  func log(format: *raw u8, ...);
}

func forward<T: ?Sized>(pointer: *raw T) {
  unsafe { log(c"%p", pointer); }
}
// error[E3088]: `*raw T` cannot be passed through `...`
```

Use a concrete pointer, or constrain the parameter with `T: Sized`, at the C
boundary.

## 7. Operations available in a generic body

The distinction is whether the operation inspects the pointee's metadata or its
size. These operations are always legal:

| Operation | Example |
|-----------|---------|
| Copy, pass, or return the pointer | `func id<T: ?Sized>(p: *T) -> *T { p }` |
| Compare pointer addresses | `p == q` |
| `is_null`, `addr`, `expose_addr`, `with_addr` | `pointer.addr()` |
| Cast a reference to a raw pointer with the same pointee | `p as *raw T` |
| Cast a raw pointer to another with the same pointee | `p as *raw mut T` |
| Query the pointer's size or alignment | `size_of::<*T>()` |
| Store the pointer in an aggregate | `Handle { pointer: p }` |
| Pass the pointer to a bound call | `area_of(p)` |
| Restore a reference with `raw_view` | `unsafe { raw_view(p) }` |

The `raw_view` result is dependent on the instance. A sized argument copies one
word, while `str`, a slice, a trait object, and a custom DST copy the two-word
representation already stored in the source pointer. Monomorphization validates
the source, loan place, and result; an opaque or C-signature instance is
`E3108`.

These operations are rejected before monomorphization, because they need the
concrete metadata kind:

| Operation | Outcome |
|-----------|---------|
| Integer to raw pointer, or raw pointer to integer | `E3108` |
| Raw cast that changes the pointee | `E3074` |
| Thin/fat change or shared-to-mutable cast | `E3074` |
| `len`, `data`, `as_str` | `E3108` |
| `add`, `sub`, `offset`, `byte_add`, `byte_offset`, `offset_from` | `E3108` |
| `read`, `write`, `copy`, `copy_nonoverlapping` | `E3108` |
| Dereference and load the pointee | `E3010` at the storage site |
| `&*p` or `&mut *p` on an unsized pointee | `E3024` |
| Pass through a variadic call | `E3088` |

The metadata rejection happens before the `unsafe` gate. A call that cannot run
reports why it cannot run, not a missing `unsafe` block:

```seal
func advance<T: ?Sized>(pointer: *raw T) -> *raw T {
  unsafe { pointer.add(1) }
}
// error[E3108]: `add` needs the pointee's concrete metadata, but `T` is a
// relaxed type parameter
```

Concrete pointees keep their existing contracts. `add` on `*raw [i32]` is
`E3075` until `data()` discards the length; `write` on `*raw i32` is `E3075`
because the pointer is not mutable; `len` on `*raw i32` is `E3075` because a
thin pointer has no length. A concrete custom DST pointer accepts `len` only
when its tail metadata is `Length`, and accepts `data` for every legal tail;
`data` returns a thin `*raw ()`/`*raw mut ()`. The dependent `T: ?Sized` case
still reports `E3108` until substitution.

## 8. Casts in detail

A cast between pointers is allowed when both sides keep the same metadata kind
or when a reference becomes a raw pointer of the same pointee.

| From | To | Result |
|------|----|--------|
| `*T` | `*raw T` | allowed, metadata preserved |
| `*mut T` | `*raw mut T` or `*raw T` | allowed |
| `*T` | `*raw mut T` | `E3074`; shared storage cannot become writable |
| `*raw T` | `*raw mut T` | allowed; a raw pointer may change mutability |
| `*raw T` | `*raw T` | allowed |
| `*raw [u8]` | `*raw [i32]` | allowed; both carry a length |
| `*raw str` | `*raw str` | allowed |
| `*raw dyn Trait` | `*raw dyn Trait` | allowed only for the same trait and arguments |
| `*raw S<[u8]>` | `*raw S<str>` | allowed; both tails carry a length, and the caller must preserve UTF-8 |
| `*raw S<[T; N]>` | `*raw S<[T]>` | allowed as a structural unsize; the data address is unchanged |
| `*raw S<Concrete>` | `*raw S<dyn Trait>` | allowed when `Concrete` implements `Trait` and the prefix agrees |
| `*raw T` | `*raw i32` | `E3074`; the pointee changed and `T` is dependent |
| `*raw i32` | `*raw u8` | allowed; both are thin |
| `*raw [i32]` | `*raw str` | `E3074`; length metadata alone does not prove the bytes are UTF-8 |
| `*raw T` | `usize` | `E3108`; the pointer may be fat |
| `usize` | `*raw T` | `E3108`; the pointer may be fat |
| `usize` | `*raw i32` | allowed; a thin pointer is one word |
| `*T` | `usize` | `E3048`; only raw pointers convert to integers |

`align_of::<*T>()` follows the same per-instance rule as `size_of`.

## 9. Diagnostics

| Code | Meaning in this feature |
|------|-------------------------|
| `E2098` | `?Sized` is written more than once |
| `E2099` | `?Sized` or `Sized` is malformed or in a position other than a generic type parameter |
| `E3010` | A value of the relaxed parameter is stored by value, or `T` is used where a sized type is required |
| `E3024` | An unsized place cannot be borrowed; borrow a slice range instead |
| `E3046` | A terminal `dyn` tail has no unique trait implementation |
| `E3047` | A structural unsize has no legal plan, including a mismatched prefix or source |
| `E3074` | A pointer cast changes metadata in a way the language does not allow |
| `E3075` | A raw intrinsic's concrete contract is unmet: mutable receiver, sized pointee, length metadata, or byte-slice pointee |
| `E3088` | A dependent pointer is passed through `...` |
| `E3108` | The operation needs the pointee's concrete metadata, but the pointee is a relaxed parameter or has no layout |
| `E3122` | `offset_of` selected the unsized tail of a custom DST |

Every failure has one primary diagnostic. Later stages see the error type and do
not add a storage, borrow, or code generation error on top.

## 10. Writing an honest generic function

- Relax a parameter only when the body treats the pointee as opaque storage.
- Keep the pointer operations that need metadata at a concrete call site, or
  behind a `T: Sized` bound.
- Use `data()` once to turn a fat raw pointer into a thin one, then keep the
  length separately.
- Prefer `*raw T` for C handles; a safe `*T` that resolves to opaque storage is
  rejected.
- Let `size_of::<*T>()` and the aggregate layout follow the concrete instance;
  do not hard-code one or two words.
- A trait bound plus `?Sized` is the way to call through a pointer receiver
  without giving up object safety.

## 11. Complete example

[`examples/055_sized_bound.sl`](../../examples/055_sized_bound.sl) combines the
pieces: pointer sizes for `i32`, `str`, `[i32]`, and `dyn Area`; a generic
aggregate with one-word and two-word instances; identity through `*str` and
`*[i32]`; static and vtable dispatch; an exclusive `*mut dyn Area` call; and a
concrete read through a raw pointer stored in the aggregate. It allocates
nothing and exits with status `42` at `-O0` and `-O2`.

[`examples/069_dst_structs.sl`](../../examples/069_dst_structs.sl) and
[`examples/070_dst_trait_tail.sl`](../../examples/070_dst_trait_tail.sl) extend
the same surface with custom DST tails, layout, and drop; their guide is
[`dynamically-sized-types.md`](dynamically-sized-types.md).

```console
$ sealc run examples/055_sized_bound.sl -O 0
$ echo $?
42
$ sealc run examples/055_sized_bound.sl -O 2
$ echo $?
42
```

## 12. Comparison with Rust

| Seal | Rust |
|------|------|
| `T` is `Sized` by default; `?Sized` relaxes it | Same default and spelling |
| `Sized` and `Copy` are compiler-owned structural bounds | Marker traits with compiler support |
| A pointer to `T: ?Sized` is thin or fat per instance | Same `*const T`/`*mut T` shape |
| No public `Pointee`, `DynMetadata`, `metadata`, `size_of_val`, or `from_raw_parts` | Public pointer-metadata APIs |
| `str`, slices, and trait objects are the only two-word pointees | Same set, plus custom DSTs |
| Opaque C types and C signatures are thin pointers | `extern type` is unstable; opaque C types usually use `c_void` |

Seal supports custom DSTs as pointer pointees, but not unsized locals, unsized
returns, or `Box<T: ?Sized>`. Those forms are tracked separately and do not
change the meaning of the bound described here.

## 13. Quick reference

```text
T                 sized by default
T: Sized          explicit requirement; wins over ?Sized
T: ?Sized         relaxed requirement; pointer-only use
T: ?Sized + Copy  still sized, because Copy implies Sized
T: ?Sized + Trait pointer receiver and vtable dispatch
```

| Query | Result |
|-------|--------|
| `is_sized(T)` for `T: ?Sized` | `false` |
| `is_sized(*T)` | `true` |
| `size_of::<T>()` | `E3010` |
| `size_of::<*T>()` | accepted; one or two words per instance |
| `size_of::<Handle<T>>()` | accepted; the aggregate is sized when it stores pointers |
| safe `*T` with `T = Handle` (opaque) | `E3108` after substitution |
| `*raw T` with `T = Handle` | accepted; thin pointer |
| `size_of::<S<[T]>>()` | `E3010`; use `size_of_val` |
| `offset_of::<S<[T]>>(tail)` | `E3122`; prefix fields are accepted |
