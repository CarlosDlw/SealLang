module str;

use option::Option;

/// A non-allocating iterator over Unicode scalar values.
public struct Chars {
  source: *str,
  offset: usize,
}

/// A non-allocating iterator over Unicode scalars and their byte offsets.
public struct CharIndices {
  source: *str,
  offset: usize,
}

impl str {
  /// Returns an iterator over the string's Unicode scalars.
  public func chars(self: *str) -> Chars {
    Chars { source: self, offset: 0 }
  }

  /// Returns an iterator over `(byte offset, Unicode scalar)` pairs.
  public func char_indices(self: *str) -> CharIndices {
    CharIndices { source: self, offset: 0 }
  }

  /// Returns the number of Unicode scalar values in the string.
  public func char_len(self: *str) -> usize {
    let mut offset: usize = 0;
    let mut count: usize = 0;
    let length = self.len();
    while offset < length {
      offset += self.char_at(offset).len_utf8();
      count += 1;
    }
    count
  }

  /// Returns the scalar starting at byte `offset`, or `Option::None` when the
  /// offset is out of bounds or does not lie on a scalar boundary.
  public func get_char(self: *str, offset: usize) -> Option<char> {
    if offset >= self.len() || !self.is_char_boundary(offset) {
      return Option::None;
    }
    Option::Some(self.char_at(offset))
  }
}

impl Iterator for Chars {
  type Item = char;

  func has_next(self: *Chars) -> bool {
    (*self).offset < (*self).source.len()
  }

  func next(self: *mut Chars) -> char {
    let source = (*self).source;
    let start = (*self).offset;
    let value = source.char_at(start);
    let end = start + value.len_utf8();
    (*self).offset = end;
    value
  }
}

impl Iterator for CharIndices {
  type Item = (usize, char);

  func has_next(self: *CharIndices) -> bool {
    (*self).offset < (*self).source.len()
  }

  func next(self: *mut CharIndices) -> (usize, char) {
    let source = (*self).source;
    let start = (*self).offset;
    let value = source.char_at(start);
    (*self).offset = start + value.len_utf8();
    (start, value)
  }
}

impl IntoIterator for *str {
  type Item = char;
  type IntoIter = Chars;

  func iter(self: *str) -> Chars {
    self.chars()
  }
}
