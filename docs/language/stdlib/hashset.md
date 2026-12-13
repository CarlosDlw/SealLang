# `std::hashset`

A hash table of unique elements.

```seal
use std::hashset::HashSet;

let mut tags = HashSet::<*str>::new();
assert(tags.insert("native"));
assert(!tags.insert("native"));
assert(tags.contains(&"native"));
assert(tags.remove(&"native"));
```

An element must implement `Eq` and `Hash`, and the two must agree: two equal
elements hash the same. An element that breaks that rule makes a lookup miss the
element it stored. The scalars and `*str` implement both contracts; a user type
opts in by implementing them beside each other, as any other table key does.

The set stores its elements in a [`HashMap`](hashmap.md) whose value is `()`, so
every invariant of the table is stated once: the bucket chains, the slot vector,
the free list, and the three-quarter load factor. A membership test is one map
lookup, and an insertion is a map insertion that reports whether the element was
already present.

## Type

```seal
HashSet<T, S = DefaultBuildHasher, A = Global>
```

`S` is the hasher factory and `A` the allocator. Both have defaults, so
`HashSet<T>` names a set over SipHash-1-3 and the global heap. `A` must be
`Allocator + Clone`, because the table builds three vectors from it.

The set keeps its own copy of the allocator, so an operation that needs
temporary storage uses the same backend as the table.

## Construction

| Call | Result |
|------|--------|
| `HashSet::<T>::new()` | empty, no bucket allocated |
| `HashSet::<T>::with_capacity(n)` | empty, buckets for `n` elements |
| `HashSet::with_hasher_in(build, allocator)` | empty, explicit factory and heap |
| `HashSet::with_capacity_and_hasher_in(n, build, allocator)` | the two above together |
| `HashSet::<T>::default()` | the same as `new` |
| `set.clone()` | an independent set with cloned elements and factory |

## Capacity

| Method | Result |
|--------|--------|
| `len()` | number of stored elements |
| `is_empty()` | whether no element is stored |
| `capacity()` | how many elements fit before the buckets grow |
| `clear()` | removes every element and keeps the allocation |

## Lookup

| Method | Result |
|--------|--------|
| `contains(&value)` | `bool` |
| `get(&value)` | `Option<*T>`, a shared view of the stored element |

`get` names the element inside the set, not the argument, so a caller reads the
value the set holds even when the lookup value was built separately.

## Insertion and removal

| Method | Result |
|--------|--------|
| `insert(value)` | `bool`, whether the element was absent |
| `replace(value)` | `Option<T>`, the stored element it replaced |
| `remove(&value)` | `bool`, whether the element was present |
| `take(&value)` | `Option<T>`, the stored element it removed |
| `retain(keep)` | keeps the elements the predicate accepts |

`insert` on a present element leaves the set unchanged: the stored element keeps
its slot and the argument is dropped. `replace` removes the stored element first
and inserts the new one, so the freed slot is reused and the table neither grows
nor allocates. `take` hands the stored element back, while `remove` drops it.

`retain` gives the predicate a shared view of the current element. It records
the address of every rejected element first, because the table cannot change
while the walk borrows it, and then removes them in one pass. The temporary list
comes from the set's allocator and is released before the call returns, so a
retain that rejects nothing allocates nothing.

```seal
let mut numbers = HashSet::<i32>::new();
numbers.insert(1);
numbers.insert(2);
numbers.retain(|value: *i32| *value % 2 == 0);
assert(numbers.len() == 1);
```

## Iteration

| Method | Item | Order |
|--------|------|-------|
| `iter()` | `*T` | slot order |
| `into_iter()` | `T` | slot order, moving each element out |

The order is the slot order, which is insertion order until a removal frees a
slot and a later insertion reuses it. A set is unordered, so a caller sorts the
elements when it needs a stable sequence.

```seal
let mut total = 0i32;
let mut iter = numbers.iter();
while iter.has_next() {
  total += *iter.next();
}
```

## Set operations

| Method | Result |
|--------|--------|
| `is_subset(&other)` | every element of this set is in `other` |
| `is_superset(&other)` | every element of `other` is in this set |
| `is_disjoint(&other)` | the two sets share no element |
| `difference(&other)` | elements of this set that `other` omits |
| `intersection(&other)` | elements both sets hold |
| `union(&other)` | elements of both sets, without repeats |
| `symmetric_difference(&other)` | elements that exactly one set holds |

The four operations return iterators over shared element views. `has_next`
copies the cursor and scans the copy, so it answers without consuming an
element, and `next` walks the real cursor to the same element. A loop that calls
both walks every gap between two results twice, which keeps the whole walk
linear. `union` and `symmetric_difference` visit the elements of the set the
iterator came from first, and then the ones only `other` holds.

```seal
let mut left = HashSet::<i32>::new();
left.insert(1);
left.insert(2);
let mut right = HashSet::<i32>::new();
right.insert(2);
right.insert(3);

let mut shared = left.intersection(&right);
assert(*shared.next() == 2);
assert(!shared.has_next());
```

## Edge cases

- An empty set allocates no bucket. The first insertion allocates eight.
- `clear` keeps the bucket and slot allocations, so a refill does not allocate
  again until it passes the load factor.
- A removal keeps a slot address stable for every other element and adds the
  freed index to the free list, so the next insertion reuses the hole.
- Removing an absent element returns `false` and changes nothing.
- `retain` stops the run when its temporary list cannot be allocated.
- `clone` allocates its own buckets and slots and inserts every cloned element
  through the ordinary path, so the copy follows the same load factor.
