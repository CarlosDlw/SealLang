# `std::btreeset`

An ordered set backed by a B-tree.

```seal
use std::btreeset::BTreeSet;

let mut tags = BTreeSet::<*str>::new();
assert(tags.insert("native"));
assert(!tags.insert("native"));
assert(tags.contains(&"native"));
assert(tags.first() == Option::Some(&"native"));
```

An element must implement `Ord`. Insertion, lookup, and removal compare
elements by that order, and iteration visits them in ascending order. The set
uses a [`BTreeMap`](btreemap.md) whose value is `()`, so every tree invariant is
stated once: sorted keys, node capacities, splits, merges, and the free lists
that reuse entry and node storage.

## Type

```seal
BTreeSet<T, A = Global>
```

`T` is the element type and `A` the allocator. `A` must be `Allocator + Clone`,
because the map arenas are built from it. The set keeps its own copy of the
allocator, so a temporary list such as the one used by
[`BTreeSet::retain`] uses the same backend as the tree.

## Construction

| Call | Result |
|------|--------|
| `BTreeSet::<T>::new()` | empty set on the global heap |
| `BTreeSet::<T>::with_capacity(n)` | empty set with storage reserved for `n` elements |
| `BTreeSet::<T, A>::new_in(allocator)` | empty set through `allocator` |
| `BTreeSet::<T, A>::with_capacity_in(n, allocator)` | capacity hint through `allocator` |
| `BTreeSet::<T, A>::default()` | the same as `new_in(A::default())` |
| `set.clone()` | an independent set with cloned elements |

## Capacity and clearing

| Method | Result |
|--------|--------|
| `len()` | number of stored elements |
| `is_empty()` | whether no element is stored |
| `clear()` | removes every element and keeps the arenas' allocations |

## Lookup and extremes

| Method | Result |
|--------|--------|
| `contains(&value)` | `bool` |
| `get(&value)` | `Option<*T>`, a shared view of the stored element |
| `first()` / `last()` | `Option<*T>`, the smallest or largest element |

`get` names the element inside the set, not the argument, so a caller reads the
value the set holds.

## Insertion, removal, and retention

| Method | Result |
|--------|--------|
| `insert(value)` | `bool`, whether the element was absent |
| `replace(value)` | `Option<T>`, the stored element it replaced |
| `remove(&value)` | `bool`, whether the element was present |
| `take(&value)` | `Option<T>`, the stored element it removed |
| `pop_first()` / `pop_last()` | `Option<T>`, the extreme element |
| `retain(keep)` | keeps the elements the predicate accepts |

`insert` on a present element leaves the set unchanged: the stored element
keeps its position and the argument is dropped. `replace` removes the stored
element first and inserts the new one, so the freed position is reused and the
tree neither grows nor allocates. `take` hands the stored element back, while
`remove` drops it.

`retain` gives the predicate a shared view of each element, removes every
rejected element, and inserts accepted elements back. The temporary list uses
the set's allocator and is released before the call returns.

## Iteration

| Method | Item | Order |
|--------|------|-------|
| `iter()` | `*T` | ascending order |
| `into_iter()` | `T` | ascending order, moving each element |

`iter()` returns `Iter<T>`, whose `clone()` produces an independent cursor and
whose `peek()` reads the next element without moving the cursor.

## Set relationships and operations

| Method | Result |
|--------|--------|
| `is_disjoint(&other)` | `bool`, whether the sets share no element |
| `is_subset(&other)` | `bool`, whether every element is in `other` |
| `is_superset(&other)` | `bool`, whether every element of `other` is here |
| `difference(&other)` | iterator over elements only this set holds |
| `intersection(&other)` | iterator over shared elements |
| `union(&other)` | iterator over all elements without repeats |
| `symmetric_difference(&other)` | iterator over elements exactly one set holds |
| `append(&mut other)` | moves every element from `other`, leaving it empty |
| `split_off(&value)` | returns a set with every element not less than `value` |

Every operation walks the two ascending sequences with a merge cursor and
yields elements in ascending order. `has_next` copies the cursor and scans the
copy, so it answers without consuming an element. `append` keeps the element
already stored in the receiver when both sets hold equal elements; the incoming
element is dropped. `split_off` keeps the elements below `value` in the
receiver and returns the rest with the same allocator.

## Coverage

[`examples/stdlib/tests/btreeset.sl`](../../../examples/stdlib/tests/btreeset.sl)
covers storage, lookup, replacement, removal, rebalancing under many removal
orders, extraction, retention, ordered iteration, set relationships, the four
ordered set operations, append and split, clone, drop accounting, and allocator
accounting.
