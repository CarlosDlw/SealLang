//! Insertion and node splitting.

module btreemap;

use alloc::Allocator;
use core::clone::Clone;
use core::cmp::Ord;
use option::Option;

impl<K: Ord, V, A: Allocator + Clone> BTreeMap<K, V, A> {
  /// Stores `value` under `key` and returns the value it replaced.
  ///
  /// A present key keeps its tree position and only its value changes. A new
  /// key enters its leaf, and every full node on the way back to the root
  /// splits around its median key. The tree grows by one level only when the
  /// root itself splits.
  public func insert(self: *mut BTreeMap<K, V, A>, key: K, value: V) -> Option<V> {
    if (*self).root == NO_INDEX {
      let root = self.allocate_node(true, NO_INDEX);
      (*self).root = root;
    }
    let mut current = (*self).root;
    while true {
      let node = self.read_node(current);
      let search = self.search_node(&node, &key);
      let found = search.0;
      let position = search.1;
      if found {
        let entry = node.keys[position];
        return Option::Some(self.replace_entry_value(entry, value));
      }
      if node.leaf {
        let entry = self.allocate_entry(key, value);
        let mut leaf = node;
        let mut index = leaf.len;
        while index > position {
          leaf.keys[index] = leaf.keys[index - 1];
          index -= 1;
        }
        leaf.keys[position] = entry;
        leaf.len = leaf.len + 1;
        self.write_node(current, leaf);
        (*self).len = (*self).len + 1;
        self.rebalance_after_insert(current);
        return Option::None;
      }
      current = node.children[position];
    }
    return Option::None;
  }

  /// Splits full nodes upward until every node holds at most `MAX_KEYS` keys.
  func rebalance_after_insert(self: *mut BTreeMap<K, V, A>, node: usize) {
    let mut current = node;
    while true {
      let full = self.read_node(current);
      if full.len <= MAX_KEYS {
        return;
      }
      let parent = full.parent;
      let mid = full.len / 2;
      let promoted = full.keys[mid];
      let right_index = self.allocate_node(full.leaf, parent);
      let mut left = full;
      let mut right = Node {
        parent: parent,
        leaf: left.leaf,
        len: left.len - mid - 1,
        keys: [NO_INDEX; KEY_SLOTS],
        children: [NO_INDEX; CHILD_SLOTS],
      };

      let right_len = right.len;
      let mut key_index = 0usize;
      while key_index < right_len {
        right.keys[key_index] = left.keys[mid + 1 + key_index];
        key_index += 1;
      }
      if !left.leaf {
        let mut child_index = 0usize;
        while child_index <= right_len {
          let child = left.children[mid + 1 + child_index];
          right.children[child_index] = child;
          let mut child_node = self.read_node(child);
          child_node.parent = right_index;
          self.write_node(child, child_node);
          child_index += 1;
        }
      }

      left.len = mid;
      let mut clear_key = mid;
      while clear_key < KEY_SLOTS {
        left.keys[clear_key] = NO_INDEX;
        clear_key += 1;
      }
      if !left.leaf {
        let mut clear_child = mid + 1;
        while clear_child < CHILD_SLOTS {
          left.children[clear_child] = NO_INDEX;
          clear_child += 1;
        }
      }

      self.write_node(current, left);
      self.write_node(right_index, right);

      if parent == NO_INDEX {
        let new_root = self.allocate_node(false, NO_INDEX);
        let mut root = self.read_node(new_root);
        root.keys[0] = promoted;
        root.len = 1usize;
        root.children[0] = current;
        root.children[1] = right_index;
        self.write_node(new_root, root);
        left.parent = new_root;
        self.write_node(current, left);
        let mut right_child = right;
        right_child.parent = new_root;
        self.write_node(right_index, right_child);
        (*self).root = new_root;
        return;
      }

      let mut parent_node = self.read_node(parent);
      let position = child_position(&parent_node, current);
      let old_len = parent_node.len;
      let mut key_index = old_len;
      while key_index > position {
        parent_node.keys[key_index] = parent_node.keys[key_index - 1];
        key_index -= 1;
      }
      parent_node.keys[position] = promoted;

      let mut child_index = old_len + 1;
      while child_index > position + 1 {
        parent_node.children[child_index] = parent_node.children[child_index - 1];
        child_index -= 1;
      }
      parent_node.children[position + 1] = right_index;
      parent_node.len = old_len + 1;
      self.write_node(parent, parent_node);
      current = parent;
    }
  }
}
