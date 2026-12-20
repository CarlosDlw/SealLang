//! In-order iteration over the stored pairs.

module btreemap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use option::Option;

/// Returns the cursor of the smallest key, or `NO_INDEX` for an empty tree.
func first_cursor(nodes: *[Node], root: usize) -> (usize, usize) {
  if root == NO_INDEX {
    return (NO_INDEX, 0usize);
  }
  let mut current = root;
  while true {
    let node = nodes[current];
    if node.leaf {
      if node.len == 0 {
        return (NO_INDEX, 0usize);
      }
      return (current, 0usize);
    }
    current = node.children[0];
  }
  return (NO_INDEX, 0usize);
}

/// Returns the cursor after the yielded key at `(node_index, position)`.
func advance_cursor(
  nodes: *[Node],
  node_index: usize,
  position: usize,
) -> (usize, usize) {
  let node = nodes[node_index];
  if !node.leaf {
    let mut next = node.children[position + 1];
    while true {
      let child = nodes[next];
      if child.leaf {
        if child.len > 0 {
          return (next, 0usize);
        }
      }
      next = child.children[0];
    }
  }
  if position + 1 < node.len {
    return (node_index, position + 1);
  }
  let mut child_index = node_index;
  let mut parent_index = node.parent;
  while parent_index != NO_INDEX {
    let parent = nodes[parent_index];
    let child_position = child_position(&parent, child_index);
    if child_position < parent.len {
      return (parent_index, child_position);
    }
    child_index = parent_index;
    parent_index = parent.parent;
  }
  (NO_INDEX, 0usize)
}

/// Returns the entry at `index` through a shared entry slice.
func slice_entry<K, V>(
  entries: *[Option<Entry<K, V>>],
  index: usize,
) -> *Entry<K, V> {
  let entry = &entries[index];
  match entry {
    Option::Some(entry) => entry,
    Option::None => panic("BTreeMap entry is missing"),
  }
}

/// A non-allocating iterator over shared pair views in ascending key order.
public struct Iter<K, V> {
  nodes: *[Node],
  entries: *[Option<Entry<K, V>>],
  node: usize,
  index: usize,
}

/// A non-allocating iterator over exclusive value views in ascending key
/// order.
public struct IterMut<K, V> {
  nodes: *[Node],
  entries: *mut [Option<Entry<K, V>>],
  node: usize,
  index: usize,
}

/// An owning iterator over a map's pairs in ascending key order.
public struct IntoIter<K, V, A> {
  map: BTreeMap<K, V, A>,
}

/// A non-allocating iterator over shared keys in ascending order.
public struct Keys<K, V> {
  inner: Iter<K, V>,
}

/// A non-allocating iterator over shared values in ascending key order.
public struct Values<K, V> {
  inner: Iter<K, V>,
}

/// A non-allocating iterator over exclusive values in ascending key order.
public struct ValuesMut<K, V> {
  inner: IterMut<K, V>,
}

/// An owning iterator over a map's keys in ascending order.
public struct IntoKeys<K, V, A> {
  inner: IntoIter<K, V, A>,
}

/// An owning iterator over a map's values in ascending key order.
public struct IntoValues<K, V, A> {
  inner: IntoIter<K, V, A>,
}

impl<K: Ord, V, A: Allocator + Clone> BTreeMap<K, V, A> {
  /// Returns an iterator over shared key and value views in ascending key
  /// order.
  public func iter(self: *BTreeMap<K, V, A>) -> Iter<K, V> {
    let nodes = (*self).nodes.as_slice();
    let entries = (*self).entries.as_slice();
    let start = first_cursor(nodes, (*self).root);
    Iter {
      nodes: nodes,
      entries: entries,
      node: start.0,
      index: start.1,
    }
  }

  /// Returns an iterator over shared keys and exclusive value views in
  /// ascending key order.
  public func iter_mut(self: *mut BTreeMap<K, V, A>) -> IterMut<K, V> {
    let nodes = (*self).nodes.as_slice();
    let entries = (*self).entries.as_mut_slice();
    let start = first_cursor(nodes, (*self).root);
    IterMut {
      nodes: nodes,
      entries: entries,
      node: start.0,
      index: start.1,
    }
  }

  /// Returns an iterator over shared keys in ascending order.
  public func keys(self: *BTreeMap<K, V, A>) -> Keys<K, V> {
    Keys { inner: self.iter() }
  }

  /// Returns an iterator over shared values in ascending key order.
  public func values(self: *BTreeMap<K, V, A>) -> Values<K, V> {
    Values { inner: self.iter() }
  }

  /// Returns an iterator over exclusive values in ascending key order.
  public func values_mut(self: *mut BTreeMap<K, V, A>) -> ValuesMut<K, V> {
    ValuesMut { inner: self.iter_mut() }
  }

  /// Consumes the map and returns an iterator over its pairs in ascending key
  /// order.
  public func into_iter(self: BTreeMap<K, V, A>) -> IntoIter<K, V, A> {
    IntoIter { map: self }
  }

  /// Consumes the map and returns an iterator over its keys in ascending
  /// order.
  public func into_keys(self: BTreeMap<K, V, A>) -> IntoKeys<K, V, A> {
    IntoKeys { inner: IntoIter { map: self } }
  }

  /// Consumes the map and returns an iterator over its values in ascending key
  /// order.
  public func into_values(self: BTreeMap<K, V, A>) -> IntoValues<K, V, A> {
    IntoValues { inner: IntoIter { map: self } }
  }
}

impl<K, V> Clone for Iter<K, V> {
  func clone(self: *Iter<K, V>) -> Iter<K, V> {
    Iter {
      nodes: (*self).nodes,
      entries: (*self).entries,
      node: (*self).node,
      index: (*self).index,
    }
  }
}

impl<K, V> Clone for Keys<K, V> {
  func clone(self: *Keys<K, V>) -> Keys<K, V> {
    Keys { inner: (*self).inner.clone() }
  }
}

impl<K, V> Clone for Values<K, V> {
  func clone(self: *Values<K, V>) -> Values<K, V> {
    Values { inner: (*self).inner.clone() }
  }
}

impl<K, V> Iter<K, V> {
  /// Returns a shared view of the next key without moving the cursor.
  public func peek_key(self: *Iter<K, V>) -> Option<*K> {
    if (*self).node == NO_INDEX {
      return Option::None;
    }
    let node = (*self).nodes[(*self).node];
    let entry = slice_entry((*self).entries, node.keys[(*self).index]);
    Option::Some(&(*entry).key)
  }
}

impl<K, V> Iterator for Iter<K, V> {
  type Item = (*K, *V);

  func has_next(self: *Iter<K, V>) -> bool {
    (*self).node != NO_INDEX
  }

  func next(self: *mut Iter<K, V>) -> (*K, *V) {
    let current_node = (*self).node;
    if current_node == NO_INDEX {
      panic("BTreeMap iterator is exhausted");
    }
    let node = (*self).nodes[current_node];
    let entry_index = node.keys[(*self).index];
    let next = advance_cursor((*self).nodes, current_node, (*self).index);
    (*self).node = next.0;
    (*self).index = next.1;
    let entry = slice_entry((*self).entries, entry_index);
    (&(*entry).key, &(*entry).value)
  }
}

impl<K, V> Iterator for IterMut<K, V> {
  type Item = (*K, *mut V);

  func has_next(self: *IterMut<K, V>) -> bool {
    (*self).node != NO_INDEX
  }

  func next(self: *mut IterMut<K, V>) -> (*K, *mut V) {
    let current_node = (*self).node;
    if current_node == NO_INDEX {
      panic("BTreeMap iterator is exhausted");
    }
    let node = (*self).nodes[current_node];
    let entry_index = node.keys[(*self).index];
    let next = advance_cursor((*self).nodes, current_node, (*self).index);
    (*self).node = next.0;
    (*self).index = next.1;
    let entry = &mut (*self).entries[entry_index];
    match entry {
      Option::Some(entry) => (&(*entry).key, &mut (*entry).value),
      Option::None => panic("BTreeMap entry is missing"),
    }
  }
}

impl<K, V> Iterator for Keys<K, V> {
  type Item = *K;

  func has_next(self: *Keys<K, V>) -> bool {
    (*self).inner.has_next()
  }

  func next(self: *mut Keys<K, V>) -> *K {
    let pair = (*self).inner.next();
    pair.0
  }
}

impl<K, V> Iterator for Values<K, V> {
  type Item = *V;

  func has_next(self: *Values<K, V>) -> bool {
    (*self).inner.has_next()
  }

  func next(self: *mut Values<K, V>) -> *V {
    let pair = (*self).inner.next();
    pair.1
  }
}

impl<K, V> Iterator for ValuesMut<K, V> {
  type Item = *mut V;

  func has_next(self: *ValuesMut<K, V>) -> bool {
    (*self).inner.has_next()
  }

  func next(self: *mut ValuesMut<K, V>) -> *mut V {
    let pair = (*self).inner.next();
    pair.1
  }
}

impl<K: Ord, V, A: Allocator + Clone> Iterator for IntoIter<K, V, A> {
  type Item = (K, V);

  func has_next(self: *IntoIter<K, V, A>) -> bool {
    (*self).map.len > 0
  }

  func next(self: *mut IntoIter<K, V, A>) -> (K, V) {
    match (*self).map.pop_first() {
      Option::Some(pair) => pair,
      Option::None => panic("BTreeMap iterator is exhausted"),
    }
  }
}

impl<K: Ord, V, A: Allocator + Clone> Iterator for IntoKeys<K, V, A> {
  type Item = K;

  func has_next(self: *IntoKeys<K, V, A>) -> bool {
    (*self).inner.has_next()
  }

  func next(self: *mut IntoKeys<K, V, A>) -> K {
    let pair = (*self).inner.next();
    pair.0
  }
}

impl<K: Ord, V, A: Allocator + Clone> Iterator for IntoValues<K, V, A> {
  type Item = V;

  func has_next(self: *IntoValues<K, V, A>) -> bool {
    (*self).inner.has_next()
  }

  func next(self: *mut IntoValues<K, V, A>) -> V {
    let pair = (*self).inner.next();
    pair.1
  }
}
