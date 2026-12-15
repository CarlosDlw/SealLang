# `core::hash`

Hashing turns a value into a number a container can bucket. The module splits
the job in two:

- `Hash` is the contract a type implements to feed its own bytes into a hasher.
- `Hasher` consumes those bytes and produces the number.

Keeping the two apart lets a map choose its algorithm without the key types
knowing. `Hash` and `Hasher` are not in the prelude; import them from
`std::hash` or `core::hash`.

```seal
use std::hash::{DefaultHasher, Hash, Hasher};

func digest<T: Hash>(value: *T) -> u64 {
  let mut hasher = DefaultHasher::new();
  value.hash(&mut hasher);
  hasher.finish()
}
```

## `Hash`

```seal
public trait Hash {
  func hash<H: Hasher>(self: *Self, state: *mut H);
}
```

The contract is one sentence: if `a.eq(b)` is true, then `a` and `b` must feed
the same bytes. A container trusts that rule to find the value it stored, so an
implementation that breaks it makes lookups fail silently.

The hosted `std` prelude exports `@derive(Hash)`. A struct hashes every field in
declaration order; an enum writes its variant index followed by the payload
fields. See [`derive.md`](derive.md) for the exact rules and the union refusal.

Hash a type field by field, in declaration order, and let each field type do its
own work:

```seal
impl Hash for Point {
  func hash<H: Hasher>(self: *Point, state: *mut H) {
    (*self).x.hash(state);
    (*self).y.hash(state);
  }
}
```

The method is generic over the hasher, so one implementation serves every
algorithm. A type that has a natural byte form calls `Hasher::write` instead.

## `Hasher`

A sink that turns bytes into a number. A hasher accumulates; `finish` reads the
result and leaves the state alone, so a caller may collect one more value after
it.

| Method | Writes |
|--------|--------|
| `write_u8`, `write_u16`, `write_u32`, `write_u64`, `write_u128`, `write_usize` | one unsigned value, little-endian |
| `write_i8`, `write_i16`, `write_i32`, `write_i64`, `write_i128`, `write_isize` | one signed value, by its bits |
| `write(bytes: *[u8])` | a run of bytes |
| `finish() -> u64` | returns the hash of everything written so far |

## `DefaultHasher`

SipHash-1-3 with a zero key, the algorithm Rust uses by default. It resists the
collision attacks a simple polynomial hash allows, where an attacker chooses
keys that all land in one bucket. The key is zero, so a run is reproducible; a
container that needs per-process keys supplies its own hasher.

```seal
let mut hasher = DefaultHasher::new();
hasher.write_u64(42u64);
let first = hasher.finish();
let second = hasher.finish();
assert(first == second);
```

The reference vectors below come from a SipHash-1-3 implementation with a zero
key. They pin the algorithm, so a change to the state or the rounds fails a
test instead of silently changing every stored hash.

| Value | Bytes fed | Hash |
|-------|-----------|------|
| `0u64` | eight zero bytes | `0xbd60acb658c79e45` |
| `1u64` | `01 00 00 00 00 00 00 00` | `0x1e9f734161d62dd9` |
| `42u64` | `2a 00 00 00 00 00 00 00` | `0x7b3e724b36ebdf51` |
| `true` | `01` | `0x44bc103b1f8540ed` |
| `'a'` | `61 00 00 00` | `0x63280ee96b7cc407` |
| `"hello"` | `hello` then `ff` | `0xe037876b880b8ed9` |
| `"abc"` | `abc` then `ff` | `0xef09e0f4895a251d` |
| `""` | `ff` | `0x30406ea523c53def` |

## `BuildHasher`

A factory that builds a fresh hasher for one operation. A container never
reuses a hasher across operations: it asks the factory for a clean one, writes
the key, and reads the result.

| Item | Meaning |
|------|---------|
| `type Hasher: Hasher` | the hasher the factory produces |
| `build_hasher(self) -> Self::Hasher` | a hasher with fresh state |

`DefaultBuildHasher` is the factory for `DefaultHasher`. It holds no state, so
it is `Copy` and every call returns the same fresh hasher.

```seal
func digest<B: BuildHasher>(factory: *B, value: u64) -> u64 {
  let mut hasher = factory.build_hasher();
  hasher.write_u64(value);
  hasher.finish()
}
```

The associated type carries its bound, so `hasher.write_u64(...)` resolves
inside a generic function. A container that needs per-process keys supplies its
own factory instead.

## Implementations

| Type | Bytes fed |
|------|-----------|
| `u8` … `u128`, `usize` | the value, little-endian |
| `i8` … `i128`, `isize` | the value, by its bits |
| `bool` | `00` for `false`, `01` for `true` |
| `char` | the code point as four bytes |
| `Ordering` | `00` for `Less`, `01` for `Equal`, `02` for `Greater` |
| `*str` | the UTF-8 bytes, then `ff` |
| `*[T]` where `T: Hash` | the length, then each element |

Text and a slice end with a terminator byte or a length word, so two different
sequences never feed the same bytes: `["ab", "c"]` and `["a", "bc"]` stay
different, and `"ab"` and `"a"` do not share a prefix state.

## Edge cases

- A hash is a hint, never an identity. Two different values may hash the same,
  so a container still compares the stored key with `Eq`.
- `finish` does not change the state. Calling it twice returns the same number,
  and writing after it continues the same stream.
- A type whose equality ignores a field must not hash that field. Hashing more
  than equality reads is safe for correctness but makes equal values hash
  differently, which breaks lookups.
- `DefaultHasher` is deterministic across runs. A program that exposes hashes to
  an untrusted party and needs per-process keys supplies its own `Hasher`.
