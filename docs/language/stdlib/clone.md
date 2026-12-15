# `core::clone`

Explicit duplication of a value.

```seal
use core::clone::Clone;

let value = 41i32;
let copy = value.clone();
assert(copy == 41);
```

`Copy` duplicates a value by bits, and only a type the compiler accepts as
copyable may use it. `Clone` is the explicit contract instead: a type states how
to produce an independent equal value, and a caller that clones decides to pay
for it. The two do not imply each other, so a type with owned storage can be
cloned while staying movable.

## Trait

```seal
public trait Clone {
  func clone(self: *Self) -> Self;
}
```

An implementation returns an independent value: changing one copy must not
change the other. A container clones its elements, so its element type must be
`Clone` too. `Clone` is in both preludes.

## Implementations

| Type | What the copy holds |
|------|---------------------|
| `bool`, `char`, `i8`..`i128`, `isize`, `u8`..`u128`, `usize`, `f32`, `f64` | the value itself |
| `*str` | the same view; the bytes stay alive as long as the original borrow |
| `()` | nothing |
| `Ordering` | the same variant |
| `Option<T: Clone>` | a cloned payload, or `None` |
| `Result<T: Clone, E: Clone>` | a cloned payload |
| tuples of one to five fields | each field cloned |
| `ManuallyDrop<T: Clone>` | the payload cloned, with no destructor scheduled |
| `Vec<T: Clone, A: Allocator + Clone>` | a new allocation with cloned elements |
| `String<A: Allocator + Clone>` | a new allocation with the same bytes |
| `Duration` | the same span of time |
| `Box<T: Clone, A: Allocator + Clone>` | a new allocation holding a cloned value |
| `HashMap<K: Clone, V: Clone, S: Clone, A: Allocator + Clone>` | new buckets and slots with cloned pairs |
| `Global`, `TestAllocator`, `DefaultBuildHasher`, `DefaultHasher` | the same policy or state |
| `DefaultHasher` | the same hashing state, so the copy continues from the same bytes |

## Cloning a container

```seal
let mut values = Vec::<i32>::new();
values.push(1);
let copy = values.clone();
values.push(2);
assert(copy.len() == 1);
assert(values.len() == 2);
```

A vector clone reserves exactly the current length, so the copy holds no spare
capacity. A string clone copies its bytes into a new block, so pushing to one
string never changes the other. A box clone allocates a new block from the same backend: two boxes may
never release one allocation. A map clone reserves room for its pairs, copies the
factory and the allocator, and inserts every pair through the ordinary path, so
its layout follows the same load factor as the original.

## Edge cases

- Cloning a `*str` does not copy the bytes. The copy is a second view of the same
  text.
- Cloning a `Box` or a `Vec` allocates. Allocation failure stops the run, like
  `Box::new`, `Vec::with_capacity`, and `push`.
- A type that owns no storage but shares it (a handle) must not implement
  `Clone` by copying the handle unless the shared state is meant to be shared.
- `TestAllocator` clones its counters and its policy. The copy reports its own
  attempts from the value it copied, and the two never share a count.
- A user type either derives `Clone` or states its own implementation. The
  derive clones each field it owns, in declaration order:

  ```seal
  @derive(Clone)
  struct Config {
    retries: u32,
    name: *str,
  }
  ```

  A manual implementation works the same way:

  ```seal
  impl Clone for Config {
    func clone(self: *Config) -> Config {
      Config { retries: (*self).retries.clone(), name: (*self).name.clone() }
    }
  }
  ```

  See [`derive.md`](derive.md) for the generic bounds, enum rules, and union
  refusal of the standard derive.
