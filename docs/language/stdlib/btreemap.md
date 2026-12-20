# `std::btreemap`

An ordered map backed by a B-tree.

```seal
use std::btreemap::BTreeMap;

let mut ages = BTreeMap::<*str, u32>::new();
assert(ages.insert("ada", 36u32).is_none());
assert(ages.insert("grace", 45u32).is_none());
assert(ages.first_key() == Option::Some(&"ada"));
assert(*ages.get(&"ada").unwrap() == 36u32);
```

A key must implement `Ord`. Insertion, lookup, and removal compare keys by that
order, and iteration visits them in ascending order.

## Type

```seal
BTreeMap<K, V, A = Global>
```

`K` is the key type, `V` the value type, and `A` the allocator. `A` must be
`Allocator + Clone`, because every tree arena is built from it. The map keeps
its own copy of the allocator, so a temporary list such as the one used by
[`BTreeMap::retain`] uses the same backend as the tree.

The map keeps pairs in an entry arena and tree nodes in a second arena. A node
stores up to five key indices in sorted order and, when it is not a leaf, one
more child index than it has keys. Every node records its parent, so insertion
and removal rebalance from any leaf up to the root without a path stack. A full
node splits around its median; a non-root node that falls below two keys
borrows from a neighbor or merges with it. Entry and node indices are reused
through free lists.

## Construction

| Call | Result |
|------|--------|
| `BTreeMap::<K, V>::new()` | empty map on the global heap |
| `BTreeMap::<K, V>::with_capacity(n)` | empty map with storage reserved for `n` pairs |
| `BTreeMap::<K, V, A>::new_in(allocator)` | empty map through `allocator` |
| `BTreeMap::<K, V, A>::with_capacity_in(n, allocator)` | capacity hint through `allocator` |
| `BTreeMap::<K, V, A>::default()` | the same as `new_in(A::default())` |
| `map.clone()` | an independent map with cloned keys and values |

The capacity hint reserves the entry arena directly and enough nodes for at
least half-full leaves. It never changes the map's observable shape.

## Capacity and clearing

| Method | Result |
|--------|--------|
| `len()` | number of stored pairs |
| `is_empty()` | whether no pair is stored |
| `clear()` | removes every pair and keeps the arenas' allocations |

## Lookup and extremes

| Method | Result |
|--------|--------|
| `contains_key(&key)` | `bool` |
| `get(&key)` | `Option<*V>`, a shared view of the value |
| `get_mut(&key)` | `Option<*mut V>`, an exclusive view of the value |
| `get_key_value(&key)` | `Option<(*K, *V)>`, shared views of both |
| `first_key()` / `last_key()` | `Option<*K>` |
| `first_value()` / `last_value()` | `Option<*V>` |
| `first_value_mut()` / `last_value_mut()` | `Option<*mut V>` |
| `first_key_value()` / `last_key_value()` | `Option<(*K, *V)>` |
| `map[&key]` | `V`; a missing key panics |
| `map[&key] = value` | writes the stored value; a missing key panics |

`get` names the value inside the map, not a copy.

## Insertion, removal, and retention

| Method | Result |
|--------|--------|
| `insert(key, value)` | `Option<V>`, the value it replaced |
| `remove_entry(&key)` | `Option<(K, V)>`, the stored pair |
| `remove(&key)` | `Option<V>`, the removed value |
| `pop_first()` / `pop_last()` | `Option<(K, V)>`, the extreme pair |
| `retain(keep)` | keeps the pairs the predicate accepts |
| `append(&mut other)` | moves every pair from `other`, leaving it empty |
| `split_off(&key)` | returns a map with every key not less than `key` |

`insert` on a present key keeps the stored key and replaces only its value.
`remove` rebalances from the affected leaf to the root. `append` inserts pairs
in ascending order, so a key already present takes the value from `other`.
`split_off` keeps the keys below `key` in the receiver and returns the rest with
the same allocator.

`retain` gives the predicate shared views of each key and value, removes every
rejected pair, and inserts accepted pairs back. The temporary list uses the
map's allocator and is released before the call returns; a refused allocation
panics.

## Iteration

| Method | Item | Order |
|--------|------|-------|
| `iter()` | `(*K, *V)` | ascending key order |
| `iter_mut()` | `(*K, *mut V)` | ascending key order |
| `keys()` | `*K` | ascending key order |
| `values()` | `*V` | ascending key order |
| `values_mut()` | `*mut V` | ascending key order |
| `into_iter()` | `(K, V)` | ascending key order, moving pairs |
| `into_keys()` | `K` | ascending key order, moving keys |
| `into_values()` | `V` | ascending key order, moving values |

`iter()` returns `Iter<K, V>`, whose `clone()` produces an independent cursor
and whose `peek_key()` reads the next key without moving the cursor. The owning
iterators and `iter_mut` move or update each pair as the cursor reaches it.

## Coverage

[`examples/stdlib/tests/btreemap.sl`](../../../examples/stdlib/tests/btreemap.sl)
covers storage, lookup, replacement, indexed access, extreme views, ordered
iteration, mutable and owning iterations, rebalancing under many removal
orders, retention, append and split, clone, drop accounting, and allocator
accounting.
