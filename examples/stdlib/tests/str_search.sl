func find_is(value: Option<usize>, expected: usize) -> bool {
  match value {
    Option::Some(index) => index == expected,
    Option::None => false,
  }
}

func find_is_none(value: Option<usize>) -> bool {
  match value {
    Option::Some(_) => false,
    Option::None => true,
  }
}

func same_find(left: Option<usize>, right: Option<usize>) -> bool {
  match left {
    Option::Some(left_index) => match right {
      Option::Some(right_index) => left_index == right_index,
      Option::None => false,
    },
    Option::None => match right {
      Option::Some(_) => false,
      Option::None => true,
    },
  }
}

func option_text_is(value: Option<*str>, expected: *str) -> bool {
  match value {
    Option::Some(actual) => actual == expected,
    Option::None => false,
  }
}

func option_text_is_none(value: Option<*str>) -> bool {
  match value {
    Option::Some(_) => false,
    Option::None => true,
  }
}

func naive_find(text: *str, needle: *str) -> Option<usize> {
  let haystack = text.as_bytes();
  let pattern = needle.as_bytes();
  let haystack_len = haystack.len();
  let pattern_len = pattern.len();

  if pattern_len == 0 {
    return Option::Some(0);
  }
  if pattern_len > haystack_len {
    return Option::None;
  }

  let mut start: usize = 0;
  while start + pattern_len <= haystack_len {
    let mut index: usize = 0;
    let mut matched = true;
    while index < pattern_len {
      if haystack[start + index] != pattern[index] {
        matched = false;
        break;
      }
      index += 1;
    }
    if matched {
      return Option::Some(start);
    }
    start += 1;
  }
  Option::None
}

func naive_rfind(text: *str, needle: *str) -> Option<usize> {
  let haystack = text.as_bytes();
  let pattern = needle.as_bytes();
  let haystack_len = haystack.len();
  let pattern_len = pattern.len();

  if pattern_len == 0 {
    return Option::Some(haystack_len);
  }
  if pattern_len > haystack_len {
    return Option::None;
  }

  let mut cursor = haystack_len - pattern_len + 1;
  while cursor > 0 {
    cursor -= 1;
    let mut index: usize = 0;
    let mut matched = true;
    while index < pattern_len {
      if haystack[cursor + index] != pattern[index] {
        matched = false;
        break;
      }
      index += 1;
    }
    if matched {
      return Option::Some(cursor);
    }
  }
  Option::None
}

test func starts_with_handles_empty_prefix_and_equal_strings() {
  let text: *str = "a🦀é";
  let empty: *str = "";

  assert(text.starts_with(""));
  assert(text.starts_with("a"));
  assert(text.starts_with("a🦀"));
  assert(text.starts_with(text));
  assert(empty.starts_with(""));
  assert(!text.starts_with("🦀"));
  assert(!text.starts_with("é"));
  assert(!text.starts_with("a🦀éx"));
  assert(!empty.starts_with("a"));
}

test func ends_with_handles_empty_suffix_and_equal_strings() {
  let text: *str = "a🦀é";
  let empty: *str = "";

  assert(text.ends_with(""));
  assert(text.ends_with("é"));
  assert(text.ends_with("🦀é"));
  assert(text.ends_with(text));
  assert(empty.ends_with(""));
  assert(!text.ends_with("🦀"));
  assert(!text.ends_with("a"));
  assert(!text.ends_with("xa🦀é"));
  assert(!empty.ends_with("a"));
}

test func contains_handles_every_needle_position() {
  let text: *str = "a🦀é";

  assert(text.contains(""));
  assert(text.contains("a"));
  assert(text.contains("🦀"));
  assert(text.contains("é"));
  assert(text.contains("a🦀é"));
  assert(text.contains("🦀é"));
  assert(!text.contains("z"));
  assert(!"".contains("a"));
}

test func find_returns_byte_indices() {
  let text: *str = "a🦀é";

  assert(find_is(text.find(""), 0));
  assert(find_is(text.find("a"), 0));
  assert(find_is(text.find("🦀"), 1));
  assert(find_is(text.find("é"), 5));
  assert(find_is(text.find("🦀é"), 1));
  assert(find_is_none(text.find("z")));
  assert(find_is_none("".find("a")));
}

test func find_returns_the_first_overlapping_candidate() {
  assert(find_is("aaaa".find("aa"), 0));
  assert(find_is("abababa".find("aba"), 0));
  assert(find_is("baabaa".find("aabaa"), 1));
  assert(find_is("abcabcabc".find("cab"), 2));
  assert(find_is("aab".find("ab"), 1));
  assert(find_is("aaab".find("aab"), 1));
  assert(find_is("abba".find("bba"), 1));
}

test func strip_prefix_and_suffix_return_the_remaining_view() {
  let text: *str = "a🦀é";
  let empty: *str = "";

  assert(option_text_is(text.strip_prefix(""), text));
  assert(option_text_is(text.strip_prefix("a"), "🦀é"));
  assert(option_text_is(text.strip_prefix("a🦀"), "é"));
  assert(option_text_is(text.strip_prefix(text), ""));
  assert(option_text_is_none(text.strip_prefix("🦀")));
  assert(option_text_is_none(text.strip_prefix("a🦀éx")));
  assert(option_text_is(empty.strip_prefix(""), empty));
  assert(option_text_is_none(empty.strip_prefix("a")));

  assert(option_text_is(text.strip_suffix(""), text));
  assert(option_text_is(text.strip_suffix("é"), "a🦀"));
  assert(option_text_is(text.strip_suffix("🦀é"), "a"));
  assert(option_text_is(text.strip_suffix(text), ""));
  assert(option_text_is_none(text.strip_suffix("🦀")));
  assert(option_text_is_none(text.strip_suffix("xa🦀é")));
  assert(option_text_is(empty.strip_suffix(""), empty));
  assert(option_text_is_none(empty.strip_suffix("a")));
}

test func byte_search_returns_first_and_last_byte_offsets() {
  let text: *str = "a🦀é";
  let empty: *str = "";

  assert(find_is(text.find_byte(97u8), 0));
  assert(find_is(text.find_byte(0xf0u8), 1));
  assert(find_is(text.find_byte(0x9fu8), 2));
  assert(find_is(text.find_byte(0xc3u8), 5));
  assert(find_is(text.find_byte(0xa9u8), 6));
  assert(find_is_none(text.find_byte(0u8)));
  assert(find_is_none(empty.find_byte(97u8)));

  assert(find_is("banana".find_byte(97u8), 1));
  assert(find_is("banana".rfind_byte(97u8), 5));
  assert(find_is("banana".rfind_byte(98u8), 0));
  assert(find_is("banana".rfind_byte(110u8), 4));
  assert(find_is_none("banana".rfind_byte(122u8)));
  assert(find_is(text.rfind_byte(0xf0u8), 1));
  assert(find_is(text.rfind_byte(0x9fu8), 2));
  assert(find_is(text.rfind_byte(0xa9u8), 6));
  assert(find_is_none(text.rfind_byte(0u8)));
  assert(find_is_none(empty.rfind_byte(97u8)));
}

test func rfind_returns_the_last_byte_index_or_none() {
  let text: *str = "a🦀é";

  assert(find_is(text.rfind(""), 7));
  assert(find_is("".rfind(""), 0));
  assert(find_is_none("".rfind("a")));
  assert(find_is(text.rfind("a"), 0));
  assert(find_is(text.rfind("🦀"), 1));
  assert(find_is(text.rfind("é"), 5));
  assert(find_is(text.rfind("🦀é"), 1));
  assert(find_is_none(text.rfind("z")));
  assert(find_is_none(text.rfind("a🦀éx")));
  assert(find_is("banana".rfind("ana"), 3));
  assert(find_is("aaaa".rfind("aa"), 2));
  assert(find_is("abababa".rfind("aba"), 4));
  assert(find_is("abcabcabc".rfind("cab"), 5));
}

test func rfind_matches_the_naive_reference_on_a_corpus() {
  let haystacks: [*str; 12] = [
    "",
    "a",
    "aa",
    "aab",
    "aaab",
    "aaaaa",
    "abababab",
    "abba",
    "banana",
    "a🦀éa🦀é",
    "aaaaaaaaab",
    "abcabcabc",
  ];
  let patterns: [*str; 16] = [
    "",
    "a",
    "aa",
    "aaa",
    "ab",
    "aab",
    "aba",
    "ba",
    "bba",
    "abc",
    "🦀",
    "é",
    "a🦀",
    "zz",
    "aaaaab",
    "abab",
  ];

  for haystack in &haystacks {
    for needle in &patterns {
      let text: *str = *haystack;
      let pattern: *str = *needle;
      assert(same_find(text.rfind(pattern), naive_rfind(text, pattern)));
    }
  }
}

test func two_way_matches_the_naive_reference_on_a_corpus() {
  let haystacks: [*str; 12] = [
    "",
    "a",
    "aa",
    "aab",
    "aaab",
    "aaaaa",
    "abababab",
    "abba",
    "banana",
    "a🦀éa🦀é",
    "aaaaaaaaab",
    "abcabcabc",
  ];
  let patterns: [*str; 16] = [
    "",
    "a",
    "aa",
    "aaa",
    "ab",
    "aab",
    "aba",
    "ba",
    "bba",
    "abc",
    "🦀",
    "é",
    "a🦀",
    "zz",
    "aaaaab",
    "abab",
  ];

  for haystack in &haystacks {
    for needle in &patterns {
      let text: *str = *haystack;
      let pattern: *str = *needle;
      assert(same_find(text.find(pattern), naive_find(text, pattern)));
    }
  }
}
