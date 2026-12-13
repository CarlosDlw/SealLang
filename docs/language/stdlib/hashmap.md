# `std::hashmap`

A hash table from key to value.

```seal
use std::hashmap::HashMap;

let mut ages = HashMap::<*str, u32>::new();
ages.insert("ada", 36u32);
assert(*ages.get(&"ada").unwrap() == 36u32);
assert(ages.contains_key(&"ada"));
assert(ages.remove(&"ada").unwrap() == 36u32);
```

A key must implement `Eq` and `Hash`, and the two must agree: two equal keys
hash the same. A key that breaks that rule makes a lookup miss the value it
stored.

## Type

```seal
HashMap<K, V, S = DefaultBuildHasher, A = Global>
```

`S` is the hasher factory and `A` the allocator. Both have defaults, so
`HashMap<K, V>` names a map over SipHash-1-3 and the global heap. `A` must be
`Allocator + Clone`, because the map builds three vectors from it.

## Construction

| Call | Result |
|------|--------|
| `HashMap::<K, V>::new()` | empty, no bucket allocated |
| `HashMap::<K, V>::with_capacity(n)` | empty, buckets for `n` pairs |
| `HashMap::with_hasher_in(build, allocator)` | empty, explicit factory and heap |
| `HashMap::with_capacity_and_hasher_in(n, build, allocator)` | the two above together |
| `HashMap::<K, V>::default()` | the same as `new` |
| `map.into_iter()` | an owning iterator over the pairs |
| `map.clone()` | an independent table with cloned keys, values, and factory |

## Capacity

| Method | Result |
|--------|--------|
| `len()` | number of stored pairs |
| `is_empty()` | whether no pair is stored |
| `capacity()` | how many pairs fit before the buckets grow |
| `clear()` | removes every pair and keeps the allocation |

The load factor is three quarters. When an insertion would pass it, the bucket
vector doubles and every stored pair moves to its new chain. The slot vector and
its free holes do not change, so a pair keeps its address.

## Lookup

| Method | Result |
|--------|--------|
| `get(&key)` | `Option<*V>`, a shared view |
| `get_key_value(&key)` | `Option<(*K, *V)>`, shared views of the stored key and value |
| `get_mut(&key)` | `Option<*mut V>`, an exclusive view |
| `contains_key(&key)` | `bool` |
| `map[&key]` | `*V`; a missing key stops the run |
| `map[&key] = value` | writes through an exclusive view |

A lookup hashes the key once, walks one bucket chain, and compares the stored
hash before the key. Only a pair with an equal hash is compared with `eq`, so a
different hash costs one integer comparison.

## Insertion and removal

| Method | Result |
|--------|--------|
| `insert(key, value)` | `Option<V>`, the value it replaced |
| `remove(&key)` | `Option<V>`, the value it removed |
| `remove_entry(&key)` | `Option<(K, V)>`, the stored pair it removed |

`insert` on a present key keeps its slot, so its chain position does not move.
`insert` on a new key takes a free slot when one exists; the slot vector grows
only when the free list is empty.

`remove_entry` unlinks the pair, leaves its slot empty, and pushes the index
onto the free list. The slot vector does not shrink, so the address of every
other pair stays the same while the map is borrowed. `remove` drops the stored
key and returns only the value.

## Iteration

| Method | Item | Order |
|--------|------|-------|
| `iter()` | `(*K, *V)` | slot order |
| `iter_mut()` | `(*K, *mut V)` | slot order |
| `into_iter()` | `(K, V)` | slot order, moving each pair out |

The order is the slot order, which is insertion order until a removal frees a
slot and a later insertion reuses it. A map is unordered, so a caller sorts the
pairs when it needs a stable sequence. `Iter` is `Clone`: the copy keeps the
cursor position, so a caller can probe the remaining pairs without moving the
original.

```seal
let mut total = 0u32;
let mut iter = ages.iter();
while iter.has_next() {
  let pair = iter.next();
  total += *pair.1;
}
```

## Edge cases

- An empty map allocates no bucket. The first insertion allocates eight.
- `clear` keeps the bucket and slot allocations, so a refill does not allocate
  again until it passes the load factor.
- Removing a key that is absent returns `Option::None` and changes nothing.
- `remove` then `insert` with the same key reuses the freed slot instead of
  growing the slot vector.
- `Index` and `IndexMut` stop the run when the key is missing, because the
  expression must read as a value. A caller that expects a missing key calls
  `get`.
- `clone` allocates new buckets and slots and inserts every cloned pair
  through the ordinary path, so the copy follows the same load factor.
