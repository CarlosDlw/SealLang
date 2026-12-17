module str;

use option::Option;

// Two-Way search over UTF-8 bytes.
//
// The needle is split at a critical position into `u` and `v`. The search
// first matches `v` from left to right and then `u` from right to left, using
// the period of the chosen maximal or minimal suffix to skip candidates. The
// preprocessing is O(m) with constant space and the search is O(n + m) in the
// worst case.

// Returns one byte of a logical byte sequence. A reversed sequence reads the
// original bytes from the end, which lets the same Two-Way implementation find
// the last occurrence without allocating a reversed copy.
func search_byte(bytes: *[u8], index: usize, reverse: bool) -> u8 {
  if reverse {
    bytes[bytes.len() - 1 - index]
  } else {
    bytes[index]
  }
}

// Returns whether two logical byte ranges match.
func search_range_equal(
  left: *[u8],
  left_start: usize,
  right: *[u8],
  right_start: usize,
  count: usize,
  reverse: bool,
) -> bool {
  if left_start > left.len() || count > left.len() - left_start {
    return false;
  }
  if right_start > right.len() || count > right.len() - right_start {
    return false;
  }
  let mut index: usize = 0;
  while index < count {
    if search_byte(left, left_start + index, reverse)
      != search_byte(right, right_start + index, reverse)
    {
      return false;
    }
    index += 1;
  }
  true
}

// Returns the starting position and period of the minimal or maximal suffix.
func suffix(needle: *[u8], maximal: bool, reverse: bool) -> (usize, usize) {
  let mut position: usize = 0;
  let mut period: usize = 1;
  let mut candidate: usize = 1;
  let mut offset: usize = 0;

  while candidate + offset < needle.len() {
    let current = search_byte(needle, position + offset, reverse);
    let next = search_byte(needle, candidate + offset, reverse);
    let accept = if maximal { next > current } else { next < current };
    let skip = if maximal { next < current } else { next > current };

    if accept {
      position = candidate;
      period = 1;
      candidate += 1;
      offset = 0;
    } else if skip {
      candidate += offset + 1;
      offset = 0;
      period = candidate - position;
    } else if offset + 1 == period {
      candidate += period;
      offset = 0;
    } else {
      offset += 1;
    }
  }

  (position, period)
}

// Chooses the short-period or long-period search and its shift amount.
//
// The first element is true for the short-period case and false for the
// long-period case. The second element is the period or the long-period
// shift, respectively.
func two_way_shift(
  needle: *[u8],
  suffix_period: usize,
  cut: usize,
  reverse: bool,
) -> (bool, usize) {
  let length = needle.len();
  let right_length = length - cut;
  let large = if cut > right_length { cut } else { right_length };

  if cut * 2 >= length || cut > suffix_period || suffix_period > right_length {
    return (false, large);
  }

  // The short-period case requires `u` to be a suffix of `v[..period]`.
  if !search_range_equal(needle, suffix_period, needle, 0, cut, reverse) {
    return (false, large);
  }
  (true, suffix_period)
}

func find_two_way(haystack: *[u8], needle: *[u8], reverse: bool) -> Option<usize> {
  let minimal = suffix(needle, false, reverse);
  let maximal = suffix(needle, true, reverse);
  let minimal_position = minimal.0;
  let maximal_position = maximal.0;
  let suffix_period: usize;
  let cut: usize;

  if minimal_position > maximal_position {
    suffix_period = minimal.1;
    cut = minimal_position;
  } else {
    suffix_period = maximal.1;
    cut = maximal_position;
  }

  let shift = two_way_shift(needle, suffix_period, cut, reverse);
  if shift.0 {
    find_short_period(haystack, needle, cut, shift.1, reverse)
  } else {
    find_long_period(haystack, needle, cut, shift.1, reverse)
  }
}

// Searches with the exact period of the needle.
func find_short_period(
  haystack: *[u8],
  needle: *[u8],
  cut: usize,
  period: usize,
  reverse: bool,
) -> Option<usize> {
  let length = needle.len();
  let mut start: usize = 0;
  let mut shift: usize = 0;

  while start + length <= haystack.len() {
    let mut index = if cut > shift { cut } else { shift };
    while index < length
      && search_byte(needle, index, reverse)
        == search_byte(haystack, start + index, reverse)
    {
      index += 1;
    }

    if index < length {
      start += index - cut + 1;
      shift = 0;
    } else {
      index = cut;
      while index > shift
        && search_byte(needle, index, reverse)
          == search_byte(haystack, start + index, reverse)
      {
        index -= 1;
      }
      if index <= shift
        && search_byte(needle, shift, reverse)
          == search_byte(haystack, start + shift, reverse)
      {
        return Option::Some(start);
      }
      start += period;
      shift = length - period;
    }
  }

  Option::None
}

// Searches with the long-period lower bound.
func find_long_period(
  haystack: *[u8],
  needle: *[u8],
  cut: usize,
  shift: usize,
  reverse: bool,
) -> Option<usize> {
  let length = needle.len();
  let mut start: usize = 0;

  while start + length <= haystack.len() {
    let mut index = cut;
    while index < length
      && search_byte(needle, index, reverse)
        == search_byte(haystack, start + index, reverse)
    {
      index += 1;
    }

    if index < length {
      start += index - cut + 1;
    } else {
      let mut left = cut;
      let mut matched = true;
      while left > 0 {
        left -= 1;
        if search_byte(needle, left, reverse)
          != search_byte(haystack, start + left, reverse)
        {
          start += shift;
          matched = false;
          break;
        }
      }
      if matched {
        return Option::Some(start);
      }
    }
  }

  Option::None
}
