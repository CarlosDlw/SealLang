//! Removal, extraction, and node rebalancing.

module btreemap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use option::Option;

impl<K: Ord, V, A: Allocator + Clone> BTreeMap<K, V, A> {
  /// Removes `key` and returns the stored pair.
  ///
  /// When `key` lives in an internal node, the largest entry of its left
  /// subtree takes its place and leaves its leaf. The affected leaf then
  /// borrows from a neighbor or merges with it, and the repair climbs until a
  /// node has at least `MIN_KEYS` keys or becomes the root.
  public func remove_entry(
    self: *mut BTreeMap<K, V, A>,
    key: *K,
  ) -> Option<(K, V)> {
    let mut current = (*self).root;
    while current != NO_INDEX {
      let node = self.read_node(current);
      let search = self.search_node(&node, key);
      let found = search.0;
      let position = search.1;
      if !found {
        if node.leaf {
          return Option::None;
        }
        current = node.children[position];
      } else {
        let target = node.keys[position];
        if node.leaf {
          let mut leaf = node;
          remove_key_at(&mut leaf, position);
          self.write_node(current, leaf);
          let pair = self.take_entry(target);
          self.free_entry(target);
          (*self).len = (*self).len - 1;
          self.rebalance_after_remove(current);
          return Option::Some(pair);
        }
        let mut predecessor_node = node.children[position];
        while true {
          let predecessor = self.read_node(predecessor_node);
          if predecessor.leaf {
            let predecessor_position = predecessor.len - 1;
            let predecessor_entry = predecessor.keys[predecessor_position];
            let mut internal = node;
            internal.keys[position] = predecessor_entry;
            self.write_node(current, internal);
            let mut leaf = predecessor;
            remove_key_at(&mut leaf, predecessor_position);
            self.write_node(predecessor_node, leaf);
            let pair = self.take_entry(target);
            self.free_entry(target);
            (*self).len = (*self).len - 1;
            self.rebalance_after_remove(predecessor_node);
            return Option::Some(pair);
          }
          predecessor_node = predecessor.children[predecessor.len];
        }
      }
    }
    Option::None
  }

  /// Removes `key` and returns its value.
  public func remove(self: *mut BTreeMap<K, V, A>, key: *K) -> Option<V> {
    match self.remove_entry(key) {
      Option::Some(pair) => Option::Some(pair.1),
      Option::None => Option::None,
    }
  }

  /// Removes and returns the smallest pair.
  public func pop_first(self: *mut BTreeMap<K, V, A>) -> Option<(K, V)> {
    if (*self).root == NO_INDEX {
      return Option::None;
    }
    let mut current = (*self).root;
    while true {
      let node = self.read_node(current);
      if node.leaf {
        let entry = node.keys[0];
        let mut leaf = node;
        remove_key_at(&mut leaf, 0usize);
        self.write_node(current, leaf);
        let pair = self.take_entry(entry);
        self.free_entry(entry);
        (*self).len = (*self).len - 1;
        self.rebalance_after_remove(current);
        return Option::Some(pair);
      }
      current = node.children[0];
    }
    return Option::None;
  }

  /// Removes and returns the largest pair.
  public func pop_last(self: *mut BTreeMap<K, V, A>) -> Option<(K, V)> {
    if (*self).root == NO_INDEX {
      return Option::None;
    }
    let mut current = (*self).root;
    while true {
      let node = self.read_node(current);
      if node.leaf {
        let position = node.len - 1;
        let entry = node.keys[position];
        let mut leaf = node;
        remove_key_at(&mut leaf, position);
        self.write_node(current, leaf);
        let pair = self.take_entry(entry);
        self.free_entry(entry);
        (*self).len = (*self).len - 1;
        self.rebalance_after_remove(current);
        return Option::Some(pair);
      }
      current = node.children[node.len];
    }
    return Option::None;
  }

  /// Restores the minimum key count after one key left `node`.
  func rebalance_after_remove(self: *mut BTreeMap<K, V, A>, node: usize) {
    let mut current_index = node;
    while true {
      let current = self.read_node(current_index);
      let parent_index = current.parent;
      if parent_index == NO_INDEX {
        if current.leaf {
          if current.len == 0 {
            (*self).root = NO_INDEX;
            self.free_node(current_index);
          }
        } else if current.len == 0 {
          let child = current.children[0];
          let mut child_node = self.read_node(child);
          child_node.parent = NO_INDEX;
          self.write_node(child, child_node);
          (*self).root = child;
          self.free_node(current_index);
        }
        return;
      }
      if current.len >= MIN_KEYS {
        return;
      }

      let parent = self.read_node(parent_index);
      let position = child_position(&parent, current_index);

      if position > 0 {
        let left_index = parent.children[position - 1];
        let mut left = self.read_node(left_index);
        if left.len > MIN_KEYS {
          let old_left_len = left.len;
          let separator = parent.keys[position - 1];
          let moved_key = left.keys[old_left_len - 1];
          let mut parent_node = parent;
          let mut current_node = current;
          let mut index = current_node.len;
          while index > 0 {
            current_node.keys[index] = current_node.keys[index - 1];
            index -= 1;
          }
          current_node.keys[0] = separator;
          if !current_node.leaf {
            let moved_child = left.children[old_left_len];
            let old_child_count = current_node.len + 1;
            let mut child_index = old_child_count;
            while child_index > 0 {
              current_node.children[child_index] =
                current_node.children[child_index - 1];
              child_index -= 1;
            }
            current_node.children[0] = moved_child;
            let mut moved_node = self.read_node(moved_child);
            moved_node.parent = current_index;
            self.write_node(moved_child, moved_node);
            left.children[old_left_len] = NO_INDEX;
          }
          current_node.len = current_node.len + 1;
          left.keys[old_left_len - 1] = NO_INDEX;
          left.len = old_left_len - 1;
          parent_node.keys[position - 1] = moved_key;
          self.write_node(current_index, current_node);
          self.write_node(left_index, left);
          self.write_node(parent_index, parent_node);
          return;
        }
      }

      if position < parent.len {
        let right_index = parent.children[position + 1];
        let mut right = self.read_node(right_index);
        if right.len > MIN_KEYS {
          let old_right_len = right.len;
          let separator = parent.keys[position];
          let moved_key = right.keys[0];
          let mut parent_node = parent;
          let mut current_node = current;
          let old_current_len = current_node.len;
          current_node.keys[old_current_len] = separator;
          if !current_node.leaf {
            let moved_child = right.children[0];
            current_node.children[old_current_len + 1] = moved_child;
            let mut moved_node = self.read_node(moved_child);
            moved_node.parent = current_index;
            self.write_node(moved_child, moved_node);
            let mut child_index = 0usize;
            while child_index < old_right_len {
              right.children[child_index] = right.children[child_index + 1];
              child_index += 1;
            }
            right.children[old_right_len] = NO_INDEX;
          }
          current_node.len = old_current_len + 1;
          let mut key_index = 0usize;
          while key_index + 1 < old_right_len {
            right.keys[key_index] = right.keys[key_index + 1];
            key_index += 1;
          }
          right.keys[old_right_len - 1] = NO_INDEX;
          right.len = old_right_len - 1;
          parent_node.keys[position] = moved_key;
          self.write_node(current_index, current_node);
          self.write_node(right_index, right);
          self.write_node(parent_index, parent_node);
          return;
        }
      }

      if position > 0 {
        let left_index = parent.children[position - 1];
        let mut left = self.read_node(left_index);
        let mut current_node = current;
        let old_left_len = left.len;
        let old_current_len = current_node.len;
        let separator = parent.keys[position - 1];
        left.keys[old_left_len] = separator;
        let mut key_index = 0usize;
        while key_index < old_current_len {
          left.keys[old_left_len + 1 + key_index] = current_node.keys[key_index];
          key_index += 1;
        }
        if !left.leaf {
          let base = old_left_len + 1;
          let mut child_index = 0usize;
          while child_index <= old_current_len {
            let child = current_node.children[child_index];
            left.children[base + child_index] = child;
            let mut child_node = self.read_node(child);
            child_node.parent = left_index;
            self.write_node(child, child_node);
            child_index += 1;
          }
        }
        left.len = old_left_len + 1 + old_current_len;
        self.write_node(left_index, left);
        self.free_node(current_index);

        let mut parent_node = parent;
        let old_parent_len = parent_node.len;
        remove_key_at(&mut parent_node, position - 1);
        let mut child_index = position;
        while child_index < old_parent_len {
          parent_node.children[child_index] = parent_node.children[child_index + 1];
          child_index += 1;
        }
        parent_node.children[old_parent_len] = NO_INDEX;
        self.write_node(parent_index, parent_node);
        current_index = parent_index;
      } else {
        let right_index = parent.children[1];
        let mut right = self.read_node(right_index);
        let mut current_node = current;
        let old_current_len = current_node.len;
        let old_right_len = right.len;
        let separator = parent.keys[0];
        current_node.keys[old_current_len] = separator;
        let mut key_index = 0usize;
        while key_index < old_right_len {
          current_node.keys[old_current_len + 1 + key_index] = right.keys[key_index];
          key_index += 1;
        }
        if !current_node.leaf {
          let base = old_current_len + 1;
          let mut child_index = 0usize;
          while child_index <= old_right_len {
            let child = right.children[child_index];
            current_node.children[base + child_index] = child;
            let mut child_node = self.read_node(child);
            child_node.parent = current_index;
            self.write_node(child, child_node);
            child_index += 1;
          }
        }
        current_node.len = old_current_len + 1 + old_right_len;
        self.write_node(current_index, current_node);
        self.free_node(right_index);

        let mut parent_node = parent;
        let old_parent_len = parent_node.len;
        remove_key_at(&mut parent_node, 0usize);
        let mut child_index = 1usize;
        while child_index < old_parent_len {
          parent_node.children[child_index] = parent_node.children[child_index + 1];
          child_index += 1;
        }
        parent_node.children[old_parent_len] = NO_INDEX;
        self.write_node(parent_index, parent_node);
        current_index = parent_index;
      }
    }
  }
}
