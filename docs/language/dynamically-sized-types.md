# Dynamically sized types and unsized tails

A struct may end in one dynamically sized field. The prefix has a static layout
and the tail carries runtime metadata: a length, a vtable, or the metadata of a
nested tail. The resulting **custom DST** is never stored by value. It is named
as a pointee, reached through a reference or raw pointer, and laid out from the
prefix plus the value's metadata.

```seal
struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}

func first_byte(value: *SliceBox<[u8]>) -> u8 {
  let tail: *[u8] = &(*value).tail;
  tail[0]
}

func main() -> i32 {
  let sized = SliceBox { head: 7, tail: [115u8, 101u8, 97u8] };
  let view: *SliceBox<[u8]> = &sized;
  let tail: *[u8] = &(*view).tail;
  if (*view).head != 7 { return 1; }
  if tail.len() != 3 { return 2; }
  if first_byte(view) != 115 { return 3; }
  0
}
```

The declaration introduces no new syntax. `SliceBox<[u8; 3]>` is a sized struct
with an array field, and `SliceBox<[u8]>` is a custom DST. The pointer conversion
from `&SliceBox<[u8; 3]>` to `*SliceBox<[u8]>` keeps the data address and
replaces the array length with runtime metadata.

## 1. Legal declarations

A custom DST is a named `struct` with at least one field. Every field before the
last must be `Sized`, and the last field must be unsized:

```seal
struct Bytes<T: ?Sized> {
  header: u64,
  tail: T,
}

type ByteTail = Bytes<[u8]>;
type TextTail = Bytes<str>;
type ObjectTail = Bytes<dyn Shape>;

struct Nested<T: ?Sized> {
  prefix: u32,
  inner: Bytes<T>,
}
```

The tail may be:

- `str`;
- `[T]`, where `T` is `Sized`;
- `dyn Trait`;
- a type parameter declared `T: ?Sized`;
- an associated type declared `?Sized`, written `T::Item` or
  `<T as Trait>::Item`;
- another legal custom DST whose own tail recursively satisfies these rules.

The last field is the only unsized field. A zero-field struct cannot gain an
unsized field. A struct with only the tail is legal; its prefix has size zero
and alignment one.

A projection tail is legal when its declaration is `?Sized`. The declaration
alone does not make the instance unsized: the compiler resolves the projection
through the implementation that matches the substituted base, and the instance
uses that definition. One declaration can therefore describe a sized value for
one argument and a custom DST for another. Before substitution, a tail whose
projection still names a parameter is treated as possibly unsized, with
`Dependent` metadata, like a relaxed parameter.

These declarations are rejected before any body is checked:

| Declaration | Error |
|-------------|-------|
| An unsized field before the last, or a second unsized field | `E3010` |
| A trailing field whose projection is declared `Sized` | `E3010` |
| An enum variant field, union field, tuple element, or array element of custom DST type | `E3010` |
| A `const` or `static` of custom DST type | `E3057` / `E3056` |
| An `extern struct`, or an unsized field in a C-layout struct | `E3084` |
| An opaque `extern type`, a C function signature, `!`, `_`, or any other non-unsized tail | The ordinary unsized-tail or storage diagnostic (`E3010`/`E3084`) |
| `str` or another unsized type as a slice or array element | `E3010` |

A custom DST may implement a trait and may declare inherent methods:

```seal
impl<T: ?Sized> SliceBox<T> {
  func head_value(self: *Self) -> i32 {
    (*self).head
  }
}

impl<T: ?Sized> Drop for SliceBox<T> {
  func drop(self: *mut SliceBox<T>) {
    // Runs once before the prefix and tail are dropped.
  }
}
```

The receiver by value is still a storage boundary. `self: Self` is `E3010`;
`self: *Self` and `self: *mut Self` are legal. A custom DST cannot implement
`Copy` (`E3076`). A specialized `Drop` or `Copy` implementation such as
`impl Drop for SliceBox<[i32]>` does not cover the declaration and is rejected
by the ordinary `Drop`/`Copy` validation.

## 2. Pointer metadata

A pointer to a custom DST is fat. Its metadata is exactly the metadata of the
tail, recursively:

| Pointee | Metadata | Words on a 64-bit target |
|---------|----------|-------------------------:|
| A sized struct | none, thin | 1 |
| `str` | byte length | 2 |
| `[T]` | element count | 2 |
| `dyn Trait` | vtable address | 2 |
| `T: ?Sized` | dependent until substitution | unknown before substitution |
| `T::Item` with `type Item: ?Sized` | dependent until substitution | unknown before substitution |
| A custom DST with a `str` or slice tail | length, recursively | 2 |
| A custom DST with a `dyn` tail | vtable, recursively | 2 |

The pointer value never changes its data word when it is unsized. Only the
metadata word is appended. A pointer to a custom DST whose concrete tail is a
relaxed parameter has no fixed shape until monomorphization; an operation that
needs the concrete metadata before that point is `E3108`.

An `extern type` or a C function signature is unsized but thin. Neither can be
a custom DST tail, so a custom DST is never a thin pointee.

## 3. Layout

The prefix is laid out by the ordinary struct rules. The tail starts after the
prefix, rounded to the tail's alignment:

```text
prefix_size  = end of the last prefix field, before tail padding
prefix_align = maximum prefix field alignment, or 1
tail_align   = runtime alignment of the tail
tail_size    = runtime size of the tail
tail_offset  = round_up(prefix_size, tail_align)
align        = max(prefix_align, tail_align)
size         = round_up(tail_offset + tail_size, align)
```

The runtime size and alignment of a tail are:

| Tail | Size | Alignment |
|------|------|-----------|
| `str` | byte length | 1 |
| `[T]` | element count × `size_of::<T>()` | `align_of::<T>()` |
| `dyn Trait` | concrete size from the vtable | concrete alignment from the vtable |
| nested custom DST | the same formula recursively | the same formula recursively |

For a concrete `str` or slice tail the alignment is static, so the tail offset is
static. For a `dyn` tail the alignment comes from the concrete vtable, so the
tail offset is a runtime value. Code must never assume that the tail starts at
`prefix_size`; field access, value-layout queries, and drop glue use the same
formula.

```text
struct A { head: u8, tail: [u32] }
  prefix_size = 1, tail_align = 4, tail_offset = 4
  A<[u32; 3]>: size 16, align 4
  A<[u32; 0]>: size 4, align 4

struct B { head: u8, tail: dyn Trait }
  concrete tail u64: tail_align 8, tail_offset 8, size 16, align 8
  concrete tail u8:  tail_align 1, tail_offset 1, size 2, align 1
```

The second pair shows why the `dyn` tail offset cannot be a compile-time
constant. A zero-sized prefix contributes no bytes and alignment one. An empty
slice tail still contributes its element alignment, so `A<[u32; 0]>` has size 4,
not 1.

`size_of::<S<[T]>>()` and `align_of::<S<[T]>>()` remain rejected (`E3010`): a
type-level query has no metadata. `size_of_val` and `align_of_val` use the
formula above.

## 4. Unsizing

A sized value can become a custom DST only at a pointer boundary. The supported
conversions are:

- `S<[T; N]>` to `S<[T]>`;
- `S<Concrete>` to `S<dyn Trait>` when `Concrete` implements `Trait`;
- the same conversions on a reference-to-raw or raw-to-raw cast, with the
  existing mutability rules;
- a recursive conversion through a nested tail.

The source and target must be the same struct definition with the same prefix
fields after substitution. The last field is the only field that may differ.
The data address is preserved and the metadata word is appended. No value is
copied, allocated, or re-laid-out.

A sized owning wrapper is a second, explicit form of the same conversion. It
opts in with `impl CoerceUnsized<Target>` on two instantiations of one struct.
The wrapper still owns its pointer; the changed field is converted and every
sibling is copied into a fresh target value. The pointer's data address is
preserved and its length or vtable word is added. This is not a pointer cast and
it does not allocate, copy the pointee, or drop the source. The trait, the
implementation shape, nested wrappers, ownership, and constant rejection are in
[`unsizing.md`](unsizing.md).

```seal
let sized = SliceBox { head: 7, tail: [10, 20, 30] };
let view: *SliceBox<[i32]> = &sized;

let mut object_value = Square { side: 3 };
let object: *dyn Shape = &object_value;

let mut box_value = SliceBox { head: 1, tail: Square { side: 4 } };
let boxed: *mut SliceBox<dyn Shape> = &mut box_value;
```

A failed conversion reports one cause:

| Failure | Error |
|---------|-------|
| Different struct, different prefix, wrong element type, or an unrelated cast | `E3047` |
| Source is not sized, or the target is not an unsized tail | `E3047` |
| The concrete type does not implement the target trait | `E3046` |
| More than one trait implementation makes the proof ambiguous | `E3046` |

There is no safe array-to-`str` conversion. `[u8; N]` does not prove UTF-8, so
`S<[u8; N]>` does not implicitly become `S<str>`. A raw pointer cast from a
length-metadata pointee to a layout-compatible `str` tail is available in
`unsafe`; the caller must already know that the bytes are valid UTF-8. The raw
cast changes only the interpretation of the existing metadata word.

A conversion through a reference is an ordinary implicit coercion at the
expected type. A conversion on a raw pointer is an explicit `as` cast:

```seal
let raw: *raw SliceBox<[i32]> = &sized as *raw SliceBox<[i32]>;
let mut bytes = Bytes { header: 3, tail: [115u8, 101u8, 97u8] };
let length_bytes: *raw Bytes<[u8]> = &mut bytes as *raw Bytes<[u8]>;
let text: *raw Bytes<str> = length_bytes as *raw Bytes<str>;
```

## 5. Values, fields, and borrowing

A custom DST value is never constructed directly. Build a sized instance, then
borrow or cast it to a pointer. The following remain storage errors: a local, a
parameter, a return type, a `const`, a `static`, an enum payload, a union field,
a tuple element, and an array element.

A pointer to a custom DST is an ordinary `Copy` value. A dereference produces an
unsized place. A prefix field projection keeps the data address offset and
drops the metadata; it is a sized place:

```seal
func head(value: *SliceBox<[i32]>) -> i32 {
  (*value).head
}

func head_ref(value: *SliceBox<[i32]>) -> *i32 {
  &(*value).head
}
```

A tail projection keeps the parent metadata and applies the runtime tail
offset. Its result is an unsized place; borrow it to obtain a fat reference:

```seal
func tail(value: *SliceBox<[i32]>) -> *[i32] {
  &(*value).tail
}

func byte_count(value: *SliceBox<[u8]>) -> usize {
  let tail: *[u8] = &(*value).tail;
  tail.len()
}
```

`&*value` is the ordinary whole-pointee borrow and copies the pointer pair. A
borrow of an unsized place is legal only when the place comes from a
dereference or a field of such a place. A bare unsized value has no storage and
cannot be borrowed (`E3024`). Moving or copying the tail value is rejected;
reading a prefix field is allowed.

The raw pointer API follows the same rule. Field access through a raw pointer
still needs `unsafe`:

```seal
let raw: *raw SliceBox<[i32]> = view as *raw SliceBox<[i32]>;
let head = unsafe { (*raw).head };
let tail: *[i32] = unsafe { &(*raw).tail };
```

## 6. Size, alignment, and raw metadata

`size_of_val` and `align_of_val` accept a reference or raw pointer to a custom
DST and apply the layout formula. `size_of` and `align_of` reject it because
there is no single type-level answer.

```seal
let sized = SliceBox { head: 1, tail: [2u32, 3u32] };
let view: *SliceBox<[u32]> = &sized;

assert(size_of_val(view) == 12);
assert(align_of_val(view) == 4);
```

For a raw pointer, `len` is available only when the metadata kind is `Length`.
It reports the tail element count for a slice tail and the byte count for a
`str` tail, recursively through a nested custom DST:

```seal
let raw: *raw SliceBox<[u32]> = view as *raw SliceBox<[u32]>;
assert(raw.len() == 2);

let mut bytes = Bytes { header: 3, tail: [115u8, 101u8, 97u8] };
let length_bytes: *raw Bytes<[u8]> = &mut bytes as *raw Bytes<[u8]>;
let text: *raw Bytes<str> = length_bytes as *raw Bytes<str>;
assert(text.len() == 3);
```

`len` on a thin pointer or on a vtable-metadata pointer is `E3075`; it never
reads a vtable as a length. `data` returns the data word as a thin pointer with
the same mutability. A custom DST has no nameable element type, so the result is
`*raw ()` or `*raw mut ()`, matching the trait-object choice:

```seal
let data: *raw () = raw.data();
```

`data` discards metadata. Reconstructing a custom DST pointer from that address
alone is outside this surface; keep the original pointer or carry the length
separately.

`offset_of` accepts a custom DST container when the selected field is a sized
prefix field. The offset is static and does not depend on the tail:

```seal
let head = offset_of::<SliceBox<[u32]>>(head); // 0
```

Selecting the unsized tail is `E3122`, even when the tail is a slice whose
alignment is static. A runtime tail offset has no single value to return.

## 7. Drop order and `drop_in_place`

A custom DST has no automatic value drop site, because no unsized value is
owned. `core::ptr::drop_in_place<T: ?Sized>` is the explicit operation that runs
the glue through a pointer.

The order is:

1. the custom DST's declared destructor, if any, called with the fat pointer;
2. every sized prefix field in declaration order;
3. the tail:
   - `[T]`: elements in increasing index order, including zero elements;
   - `str`: no element drops, only the prefix and container;
   - `dyn Trait`: the concrete tail's vtable drop slot;
   - nested custom DST: its own unsized glue, with the same metadata.

```seal
use std::mem::forget;
use std::ptr::drop_in_place;

let mut sized = SliceBox { head: 1, tail: [10, 20] };
let pointer: *mut SliceBox<[i32]> = &mut sized;
unsafe {
  drop_in_place(pointer);
}
forget(sized);
```

The pointer must be non-null, aligned, initialized, and free of conflicting
aliases for the call. After it returns the storage is logically uninitialized;
do not read or drop it again unless it has been reinitialized. Forgetting the
owner with `mem::forget` is the usual way to avoid an automatic second drop.
`drop_in_place` on a dropless custom DST still evaluates its pointer exactly
once and then emits no drop call.

A tail `dyn` drop slot names the concrete tail type, not the enclosing custom
DST. The enclosing destructor is a separate, earlier step. A prefix field with a
destructor drops before the tail.

## 8. Restrictions and diagnostics

| Operation | Result |
|-----------|--------|
| Store a custom DST in a local, parameter, return, `const`, `static`, enum, union, tuple, or array | `E3010`, `E3057`, or `E3056` |
| Move or copy an unsized place | The move/unsized-place diagnostic; `drop` and `forget` report `E3018` |
| Borrow a bare unsized place | `E3024` |
| `impl Copy` for a custom DST | `E3076` |
| A by-value method receiver | `E3010` |
| `size_of` or `align_of` | `E3010` |
| `offset_of` selecting the tail | `E3122` |
| `len` on a thin or vtable-metadata pointer | `E3075` |
| A dependent metadata operation before substitution | `E3108` |
| An invalid structural unsize | `E3047` |
| A missing or ambiguous terminal trait implementation | `E3046` |
| An invalid owning wrapper shape | `E3135` |
| An owning path cycle or more than sixteen wrapper levels | `E3136` |
| Owning unsizing in a constant | `E3137` |
| A custom DST by value in a C signature | `E3084` |
| A custom DST pointer in a C signature | `E3084`: it is a fat pointer |
| A custom DST in constant evaluation | `E4027` with a clear message |

No rejected shape reaches layout, monomorphization, or code generation. The
compiler never guesses metadata, treats a vtable as a length, calls a sized
drop glue with a fat pointer, or treats a custom DST as a sized value.

## 9. Differences from Rust

| Seal | Rust |
|------|------|
| One trailing unsized field in a named `struct` | Same `struct` rule, including the unstable `unsized_locals` forms elsewhere |
| `str`, `[T]`, `dyn Trait`, `T: ?Sized`, and nested custom DSTs | Same tail set, with additional `Pointee`/`Unsize` machinery |
| Metadata and layout are internal queries; there is no public `Pointee` or `Unsize`, and `CoerceUnsized` is compiler-owned and excluded from package API snapshots | `Pointee`, `Unsize`, and `CoerceUnsized` are public (some unstable) |
| `Box<T: ?Sized>` supports `[T]`, `str`, and `dyn Trait` pointees through the compiler-owned `CoerceUnsized` marker | `Box` uses the same owning-unsizing model |
| `offset_of` accepts a sized prefix and rejects the tail with `E3122` | `offset_of!` has the same prefix/tail distinction |
| A safe array-to-`str` unsize does not exist | The standard library uses unsafe conversions for UTF-8 |
| A custom DST `data()` returns `*raw ()`/`*raw mut ()` | Pointer metadata and reconstruction use `ptr::metadata` and `from_raw_parts` |
| Owning wrappers opt in through a compiler-owned marker and are rebuilt field by field | `CoerceUnsized` is used by `Box`, `Rc`, and `Arc` with the same single-pointer rule |

The custom-DST syntax and pointer rules in this chapter are independent of the
standard library. `std::boxed::Box<T: ?Sized>` is the shipped owner for the
`[T]`, `str`, and `dyn Trait` tails; [`stdlib/boxed.md`](stdlib/boxed.md)
defines its constructors, drop contract, and raw ownership.

## 10. Complete examples

[`examples/069_dst_structs.sl`](../../examples/069_dst_structs.sl) covers slice
and `str` tails, prefix and tail field access, structural unsizing,
`size_of_val`, `align_of_val`, raw `len`/`data`, and `drop_in_place` with the
documented order. [`examples/070_dst_trait_tail.sl`](../../examples/070_dst_trait_tail.sl)
covers a `dyn` tail, its dynamic offset for two concrete alignments, and the
vtable drop path. [`examples/075_owning_unsizing.sl`](../../examples/075_owning_unsizing.sl)
covers owning wrappers that rebuild a slice, trait object, nested wrapper, custom
DST, and `Copy` pointer value. [`examples/076_box_dst.sl`](../../examples/076_box_dst.sl)
is the standard-library owner: slice, string, and trait-object boxes, custom
allocator accounting, drop order, and raw metadata round trips.

```console
$ sealc run examples/069_dst_structs.sl -O 0
$ echo $?
0
$ sealc run examples/070_dst_trait_tail.sl -O 0
$ echo $?
0
$ sealc run examples/075_owning_unsizing.sl -O 0
$ echo $?
42
$ sealc run examples/076_box_dst.sl -O 0
$ echo $?
42
```
