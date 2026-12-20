//! Lookups and extreme-entry access.

module btreemap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use option::Option;

impl<K: Ord, V, A: Allocator + Clone> BTreeMap<K, V, A> {
  /// Reports whether `key` is present.
  public func contains_key(self: *BTreeMap<K, V, A>, key: *K) -> bool {
    match self.find_entry(key) {
      Option::Some(_) => true,
      Option::None => false,
    }
  }

  /// Returns shared views of the stored key and value for `key`.
  public func get_key_value(
    self: *BTreeMap<K, V, A>,
    key: *K,
  ) -> Option<(*K, *V)> {
    match self.find_entry(key) {
      Option::Some(index) => {
        let entry = self.entry_at(index);
        Option::Some((&(*entry).key, &(*entry).value))
      }
      Option::None => Option::None,
    }
  }

  /// Returns a shared view of the value stored under `key`.
  public func get(self: *BTreeMap<K, V, A>, key: *K) -> Option<*V> {
    match self.find_entry(key) {
      Option::Some(index) => {
        let entry = self.entry_at(index);
        Option::Some(&(*entry).value)
      }
      Option::None => Option::None,
    }
  }

  /// Returns an exclusive view of the value stored under `key`.
  public func get_mut(
    self: *mut BTreeMap<K, V, A>,
    key: *K,
  ) -> Option<*mut V> {
    match self.find_entry(key) {
      Option::Some(index) => {
        let entry = self.entry_mut_at(index);
        Option::Some(&mut (*entry).value)
      }
      Option::None => Option::None,
    }
  }

  /// Returns the entry index of the smallest key, or `NO_INDEX` when empty.
  func first_entry_index(self: *BTreeMap<K, V, A>) -> usize {
    if (*self).root == NO_INDEX {
      return NO_INDEX;
    }
    let mut current = (*self).root;
    while true {
      let node = self.read_node(current);
      if node.leaf {
        if node.len == 0 {
          return NO_INDEX;
        }
        return node.keys[0];
      }
      current = node.children[0];
    }
    return NO_INDEX;
  }

  /// Returns the entry index of the largest key, or `NO_INDEX` when empty.
  func last_entry_index(self: *BTreeMap<K, V, A>) -> usize {
    if (*self).root == NO_INDEX {
      return NO_INDEX;
    }
    let mut current = (*self).root;
    while true {
      let node = self.read_node(current);
      if node.leaf {
        if node.len == 0 {
          return NO_INDEX;
        }
        return node.keys[node.len - 1];
      }
      current = node.children[node.len];
    }
    return NO_INDEX;
  }

  /// Returns shared views of the smallest stored pair.
  public func first_key_value(
    self: *BTreeMap<K, V, A>,
  ) -> Option<(*K, *V)> {
    let index = self.first_entry_index();
    if index == NO_INDEX {
      return Option::None;
    }
    let entry = self.entry_at(index);
    Option::Some((&(*entry).key, &(*entry).value))
  }

  /// Returns shared views of the largest stored pair.
  public func last_key_value(
    self: *BTreeMap<K, V, A>,
  ) -> Option<(*K, *V)> {
    let index = self.last_entry_index();
    if index == NO_INDEX {
      return Option::None;
    }
    let entry = self.entry_at(index);
    Option::Some((&(*entry).key, &(*entry).value))
  }

  /// Returns a shared view of the smallest stored key.
  public func first_key(self: *BTreeMap<K, V, A>) -> Option<*K> {
    match self.first_key_value() {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }

  /// Returns a shared view of the largest stored key.
  public func last_key(self: *BTreeMap<K, V, A>) -> Option<*K> {
    match self.last_key_value() {
      Option::Some(pair) => Option::Some(pair.0),
      Option::None => Option::None,
    }
  }

  /// Returns a shared view of the smallest stored value.
  public func first_value(self: *BTreeMap<K, V, A>) -> Option<*V> {
    match self.first_key_value() {
      Option::Some(pair) => Option::Some(pair.1),
      Option::None => Option::None,
    }
  }

  /// Returns a shared view of the largest stored value.
  public func last_value(self: *BTreeMap<K, V, A>) -> Option<*V> {
    match self.last_key_value() {
      Option::Some(pair) => Option::Some(pair.1),
      Option::None => Option::None,
    }
  }

  /// Returns an exclusive view of the smallest stored value.
  public func first_value_mut(
    self: *mut BTreeMap<K, V, A>,
  ) -> Option<*mut V> {
    let index = self.first_entry_index();
    if index == NO_INDEX {
      return Option::None;
    }
    let entry = self.entry_mut_at(index);
    Option::Some(&mut (*entry).value)
  }

  /// Returns an exclusive view of the largest stored value.
  public func last_value_mut(
    self: *mut BTreeMap<K, V, A>,
  ) -> Option<*mut V> {
    let index = self.last_entry_index();
    if index == NO_INDEX {
      return Option::None;
    }
    let entry = self.entry_mut_at(index);
    Option::Some(&mut (*entry).value)
  }
}
