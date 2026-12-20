# Strings

`core::str` owns the borrowed `str` surface. It exposes inherent methods for
substrings, UTF-8 scalar decoding, iteration, search, splitting, trimming, and
ASCII case comparison; `std::str` is a re-export of the same module, so both
paths name the same functions.

```seal
func main() -> i32 {
  let text: *str = "a🦀é";
  let crab = text.get(1, 5);
  let separator = text.find("🦀");
  let words = " one\ttwo ".trim().split_whitespace();
  0
}
```

All indices are byte offsets, and every returned view borrows its source. The
core operations are:

- `len`, `is_empty`, `is_char_boundary`, and `char_at` for scalar boundaries;
- `slice` (panics on an invalid range) and `get` (returns
  `Option<*str>` instead);
- `split_at`, `as_bytes`, `bytes`, `chars`, `char_indices`, `char_len`, and
  `get_char`;
- `starts_with`, `ends_with`, `contains`, `find`, `rfind`, `find_byte`,
  `rfind_byte`, `strip_prefix`, and `strip_suffix`; `find` and `rfind` use
  Two-Way with a worst-case `O(n + m)` bound;
- `split`, `split_once`, `lines`, `line_indices`, and `split_whitespace`;
- `trim`, `trim_start`, and `trim_end` over Unicode whitespace;
- `eq_ignore_ascii_case`;
- `parse::<T>()` for every type that implements
  [`FromStr`](from_str.md).

The parser takes the text as written: it does not trim, and it accepts no
separator, so `" 42"` and `"1_000"` are errors. Write `text.trim().parse::<T>()`
to accept surrounding whitespace.

Iteration returns small non-allocating cursor types, each a `public struct`
with private fields that implements `Iterator` for its item type:

| Type | Item | Construction |
|------|------|--------------|
| `Bytes` | `u8` | `bytes()` |
| `Chars` | `char` | `chars()`; also the `*str` `IntoIterator` item, so `for ch in text` yields `char` |
| `CharIndices` | `(usize, char)` | `char_indices()` |
| `Split` | `*str` | `split(separator)` |
| `Lines` | `*str` | `lines()` |
| `LineIndices` | `(usize, *str)` | `line_indices()` |
| `SplitWhitespace` | `*str` | `split_whitespace()` |

Every cursor borrows the source string and keeps its loan for as long as it is
used. No cursor allocates, and advancing one reads only bytes inside the
string: the byte cursor is O(1), and the scalar cursors decode the next UTF-8
scalar at the current boundary. Every cursor inherits the `Iterator` defaults:
`all`, `any`, `count`, `fold`, `for_each`, and, when the core `Option` type is
available, `find`, `find_map`, `position`, `last`, `nth`, and `reduce`. For
example, `text.bytes().find(|byte: *u8| *byte == 98)` stops at the first
matching byte while `text.chars().count()` consumes the remaining scalars.

`from_utf8_checked(*[u8]) -> Result<*str, Utf8Error>` validates external bytes
in place and reports the first invalid position through `valid_up_to` and
`error_len`; `Utf8Error` formats as `invalid UTF-8 at byte N` for people and as
`Utf8Error { valid_up_to: N, error_len: Some(M) }` or `... None }` for
diagnostics, and it implements `Error`; `from_utf8(*[u8]) -> Option<*str>` is the `Option`-returning
wrapper, and `from_utf8_unchecked` is an `unsafe func` for bytes the caller
already validated. None of these constructors allocates. The full byte-index,
panic-message, empty-pattern, and line-ending rules live in
[`../../types.md#string-methods`](../../types.md#string-methods). The raw-pointer
`as_str` reinterpretation and its distinction from the safe constructor are in
[`../raw-pointers.md`](../raw-pointers.md#raw-string-pointers). The owned,
growable counterpart is [`string.md`](string.md).
