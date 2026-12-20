//! An ordered map backed by a B-tree.
//!
//! The map keeps its pairs in an entry arena and its tree nodes in a second
//! arena. A node stores up to five key indices in sorted order and, when it is
//! not a leaf, one more child index than it has keys. Every node records its
//! parent, so an insertion or removal can rebalance from any leaf up to the
//! root without a separate path stack.
//!
//! A full node has five keys. The arrays reserve one extra slot so a split can
//! hold the promoted key and child before the node divides. Non-root nodes keep
//! at least two keys; a node that falls below that borrows from a neighbor or
//! merges with it. Entry and node indices are reused through free lists, so a
//! removal followed by an insertion reuses the freed storage.
//!
//! ```seal
//! use std::btreemap::BTreeMap;
//!
//! let mut ages = BTreeMap::<*str, u32>::new();
//! ages.insert("ada", 36u32);
//! ages.insert("grace", 45u32);
//! assert(ages.first_key().unwrap() == &"ada");
//! assert(*ages.get(&"ada").unwrap() == 36u32);
//! ```
//!
//! A key must implement `Ord`. Insertion, lookup, and removal compare keys by
//! that order, and iteration visits them in ascending order.

module btreemap;

use alloc::Allocator;
use alloc::Global;
use core::clone::Clone;
use core::cmp::Ord;
use core::cmp::Ordering;
use core::mem::replace;
use core::option::Option;
use vec::Vec;

/// The largest number of keys a node stores.
const MAX_KEYS: usize = 5;

/// The smallest number of keys a non-root node stores.
const MIN_KEYS: usize = 2;

/// The key slots one node holds, including the overflow slot used while
/// splitting a full node.
const KEY_SLOTS: usize = 6;

/// The child slots one node holds, including the overflow slot used while
/// splitting a full internal node.
const CHILD_SLOTS: usize = 7;

/// The sentinel for a missing node or key index.
const NO_INDEX: usize = usize::MAX;

/// One stored key and value.
struct Entry<K, V> {
  key: K,
  value: V,
}

/// One tree node with its parent link and fixed-size child and key arrays.
struct Node {
  parent: usize,
  leaf: bool,
  len: usize,
  keys: [usize; KEY_SLOTS],
  children: [usize; CHILD_SLOTS],
}

impl Copy for Node {}

/// Returns an empty node with every slot cleared.
func empty_node(leaf: bool, parent: usize) -> Node {
  Node {
    parent: parent,
    leaf: leaf,
    len: 0usize,
    keys: [NO_INDEX; KEY_SLOTS],
    children: [NO_INDEX; CHILD_SLOTS],
  }
}

/// An ordered map from key to value.
///
/// `A` is the allocator and defaults to the global heap, so `BTreeMap<K, V>`
/// names a map over `Global`.
public struct BTreeMap<K, V, A = Global> {
  root: usize,
  nodes: Vec<Node, A>,
  entries: Vec<Option<Entry<K, V>>, A>,
  free_nodes: Vec<usize, A>,
  free_entries: Vec<usize, A>,
  len: usize,
  allocator: A,
}

impl<K: Ord, V> BTreeMap<K, V, Global> {
  /// Creates an empty map on the global heap.
  public func new() -> BTreeMap<K, V, Global> {
    BTreeMap::new_in(Global {})
  }

  /// Creates an empty map with storage reserved for `capacity` pairs.
  public func with_capacity(capacity: usize) -> BTreeMap<K, V, Global> {
    BTreeMap::with_capacity_in(capacity, Global {})
  }
}

impl<K: Ord, V, A: Allocator + Clone> BTreeMap<K, V, A> {
  /// Creates an empty map through `allocator`.
  public func new_in(allocator: A) -> BTreeMap<K, V, A> {
    BTreeMap {
      root: NO_INDEX,
      nodes: Vec::<Node, A>::new_in(allocator.clone()),
      entries: Vec::<Option<Entry<K, V>>, A>::new_in(allocator.clone()),
      free_nodes: Vec::<usize, A>::new_in(allocator.clone()),
      free_entries: Vec::<usize, A>::new_in(allocator.clone()),
      len: 0usize,
      allocator: allocator,
    }
  }

  /// Creates an empty map with storage reserved for `capacity` pairs.
  ///
  /// The hint reserves the entry arena directly and reserves enough nodes for
  /// at least half-full leaves. It never changes the map's observable shape.
  public func with_capacity_in(capacity: usize, allocator: A) -> BTreeMap<K, V, A> {
    let mut nodes = Vec::<Node, A>::new_in(allocator.clone());
    if capacity > 0 {
      let node_count = capacity / MIN_KEYS + 1;
      nodes.reserve(node_count);
    }
    BTreeMap {
      root: NO_INDEX,
      nodes: nodes,
      entries: Vec::<Option<Entry<K, V>>, A>::with_capacity_in(capacity, allocator.clone()),
      free_nodes: Vec::<usize, A>::new_in(allocator.clone()),
      free_entries: Vec::<usize, A>::new_in(allocator.clone()),
      len: 0usize,
      allocator: allocator,
    }
  }

  /// Returns the number of stored pairs.
  public func len(self: *BTreeMap<K, V, A>) -> usize {
    (*self).len
  }

  /// Reports whether the map holds no pair.
  public func is_empty(self: *BTreeMap<K, V, A>) -> bool {
    (*self).len == 0
  }

  /// Removes every pair and keeps the arenas' allocations.
  public func clear(self: *mut BTreeMap<K, V, A>) {
    (*self).root = NO_INDEX;
    (*self).nodes.clear();
    (*self).entries.clear();
    (*self).free_nodes.clear();
    (*self).free_entries.clear();
    (*self).len = 0usize;
  }

  /// Copies one node out of the arena.
  func read_node(self: *BTreeMap<K, V, A>, index: usize) -> Node {
    match (*self).nodes.get(index) {
      Option::Some(node) => *node,
      Option::None => panic("BTreeMap node is missing"),
    }
  }

  /// Writes one node back into the arena.
  func write_node(self: *mut BTreeMap<K, V, A>, index: usize, node: Node) {
    match (*self).nodes.get_mut(index) {
      Option::Some(slot) => *slot = node,
      Option::None => panic("BTreeMap node is missing"),
    }
  }

  /// Returns the stored entry at `index`.
  func entry_at(self: *BTreeMap<K, V, A>, index: usize) -> *Entry<K, V> {
    match (*self).entries.get(index) {
      Option::Some(entry) => match entry {
        Option::Some(entry) => entry,
        Option::None => panic("BTreeMap entry is missing"),
      },
      Option::None => panic("BTreeMap entry is missing"),
    }
  }

  /// Returns a mutable view of the stored entry at `index`.
  func entry_mut_at(self: *mut BTreeMap<K, V, A>, index: usize) -> *mut Entry<K, V> {
    match (*self).entries.get_mut(index) {
      Option::Some(entry) => match entry {
        Option::Some(entry) => entry,
        Option::None => panic("BTreeMap entry is missing"),
      },
      Option::None => panic("BTreeMap entry is missing"),
    }
  }

  /// Replaces the value of one stored entry and returns the old value.
  func replace_entry_value(
    self: *mut BTreeMap<K, V, A>,
    index: usize,
    value: V,
  ) -> V {
    let entry = self.entry_mut_at(index);
    replace(&mut (*entry).value, value)
  }

  /// Moves one stored pair out of the entry arena.
  func take_entry(self: *mut BTreeMap<K, V, A>, index: usize) -> (K, V) {
    match (*self).entries.get_mut(index) {
      Option::Some(entry) => match replace(entry, Option::None) {
        Option::Some(value) => (value.key, value.value),
        Option::None => panic("BTreeMap entry is missing"),
      },
      Option::None => panic("BTreeMap entry is missing"),
    }
  }

  /// Stores a pair in a free entry slot or extends the entry arena.
  func allocate_entry(self: *mut BTreeMap<K, V, A>, key: K, value: V) -> usize {
    match (*self).free_entries.pop() {
      Option::Some(index) => {
        match (*self).entries.get_mut(index) {
          Option::Some(entry) => {
            *entry = Option::Some(Entry { key: key, value: value });
          }
          Option::None => panic("BTreeMap free entry is missing"),
        }
        index
      }
      Option::None => {
        (*self).entries.push(Option::Some(Entry { key: key, value: value }));
        (*self).entries.len() - 1
      }
    }
  }

  /// Marks an entry slot free after its pair was moved out.
  func free_entry(self: *mut BTreeMap<K, V, A>, index: usize) {
    (*self).free_entries.push(index);
  }

  /// Stores a node in a free node slot or extends the node arena.
  func allocate_node(
    self: *mut BTreeMap<K, V, A>,
    leaf: bool,
    parent: usize,
  ) -> usize {
    match (*self).free_nodes.pop() {
      Option::Some(index) => {
        self.write_node(index, empty_node(leaf, parent));
        index
      }
      Option::None => {
        (*self).nodes.push(empty_node(leaf, parent));
        (*self).nodes.len() - 1
      }
    }
  }

  /// Marks a node slot free after its keys and children were moved out.
  func free_node(self: *mut BTreeMap<K, V, A>, index: usize) {
    (*self).free_nodes.push(index);
  }

  /// Searches one node for `key` with binary search.
  ///
  /// The boolean reports whether the key is present; the index is either the
  /// matching key position or the child/insertion position.
  func search_node(self: *BTreeMap<K, V, A>, node: *Node, key: *K) -> (bool, usize) {
    let mut low = 0usize;
    let mut high = (*node).len;
    while low < high {
      let mid = low + (high - low) / 2;
      let entry = self.entry_at((*node).keys[mid]);
      match (*entry).key.cmp(key) {
        Ordering::Less => {
          low = mid + 1;
        }
        Ordering::Greater => {
          high = mid;
        }
        Ordering::Equal => {
          return (true, mid);
        }
      }
    }
    (false, low)
  }

  /// Returns the entry index for `key`, or `Option::None`.
  func find_entry(
    self: *BTreeMap<K, V, A>,
    key: *K,
  ) -> Option<usize> {
    let mut current = (*self).root;
    while current != NO_INDEX {
      let node = self.read_node(current);
      let search = self.search_node(&node, key);
      if search.0 {
        return Option::Some(node.keys[search.1]);
      }
      if node.leaf {
        return Option::None;
      }
      current = node.children[search.1];
    }
    Option::None
  }
}

/// Returns the index of a key in `node`'s children.
func child_position(node: *Node, child: usize) -> usize {
  let count = (*node).len + 1;
  let mut index = 0usize;
  while index < count {
    if (*node).children[index] == child {
      return index;
    }
    index += 1;
  }
  panic("BTreeMap child is missing")
}

/// Removes the key slot at `position` and clears the freed trailing slot.
func remove_key_at(node: *mut Node, position: usize) {
  let mut index = position;
  while index + 1 < (*node).len {
    (*node).keys[index] = (*node).keys[index + 1];
    index += 1;
  }
  (*node).keys[(*node).len - 1] = NO_INDEX;
  (*node).len = (*node).len - 1;
}
