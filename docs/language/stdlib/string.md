# String

`std::string::String<A = Global>` is a growable, owned UTF-8 string backed by
`Vec<u8, A>`. It allocates through the backend `A`, keeps the byte sequence
valid UTF-8, and releases its block exactly once when dropped or consumed. The
default argument makes `String` mean `String<Global>`. `String` is exported by
the `std` prelude, so a hosted package can write it without an import; `core`
has no `String` because it has no allocator.

```seal
func main() -> i32 {
  let mut text = String::new();
  text.push_str("seal");
  text.push('🦀');

  if text.as_str() != "seal🦀" {
    return 1;
  }
  if text.trim() != "seal🦀" {
    return 2;
  }
  if text.len() != 8 {
    return 3;
  }
  0
}
```

A string owns its allocation and its bytes. Moving it moves the vector's
pointer, length, capacity, and allocator state; it does not copy the text.
`String` is not `Copy`, has no implicit clone, and is not a second representation
of `*str`: `*str` is a borrowed view, while `String` owns the buffer that the
view borrows.

## Representation and invariants

The private field is `bytes: Vec<u8, A>`. The vector's first `bytes.len()` bytes
are the string, and every one of them is valid UTF-8. The safe constructors and
methods preserve the invariant:

- `from_str`, `from_str_in`, `push`, `push_str`, `insert`, and `split_off`
  write only complete UTF-8 sequences;
- `truncate`, `remove`, and `split_off` reject indices inside a multibyte
  scalar;
- `from_utf8` validates the complete vector before adopting it;
- `from_utf8_unchecked` and `as_mut_vec` are `unsafe` because they can break the
  invariant.

A successful operation leaves the vector's initialized prefix valid UTF-8. A
failed fallible operation leaves the string unchanged and no new allocation
behind.

## Construction

The `Global` constructors are associated functions on `String`. The `_in`
constructors take an allocator and return `String<A>`.

| Constructor | Result |
|-------------|--------|
| `String::new()` | Empty global string; no allocation. |
| `String::with_capacity(capacity)` | Global string with space for at least `capacity` bytes; panics on failure. |
| `String::try_with_capacity(capacity)` | Fallible global equivalent; returns `TryReserveError`. |
| `String::from_str(text)` | Global string copying a `*str`; returns `Result<String, TryReserveError>`. |
| `String::new_in(allocator)` | Empty string through `A`; no allocation. |
| `String::with_capacity_in(capacity, allocator)` | String through `A`; panics on failure. |
| `String::try_with_capacity_in(capacity, allocator)` | Fallible form through `A`. |
| `String::from_str_in(text, allocator)` | Copies `text` through `A`; returns `Result<String<A>, TryReserveError>`. |
| `String::from_utf8(bytes)` | Adopts a `Vec<u8, A>` after validation; returns `Result<String<A>, FromUtf8Error<A>>`. |
| `String::from_utf8_unchecked(bytes)` | Unsafe adoption without validation. |

`String::default()` creates an empty global string and is equivalent to
`String::new()`.

`from_str` copies the source bytes. Use `from_utf8` when the caller already owns
a `Vec<u8, A>`: it validates in place and moves the vector into the string
without copying the text.

```seal
let text = match String::from_str("hello") {
  Result::Ok(text) => text,
  Result::Err(_) => {
    return 1;
  }
};
```

`from_utf8` returns the original vector in `FromUtf8Error`, so a caller can
repair malformed input without another copy:

```seal
let text = match String::from_utf8(bytes) {
  Result::Ok(text) => text,
  Result::Err(error) => {
    let offset = error.utf8_error().valid_up_to();
    let length = error.utf8_error().error_len();
    let recovered = error.into_bytes();
    // repair `recovered`, then try again
    return 1;
  }
};
```

## Views and Deref

| Method | Behavior |
|--------|----------|
| `as_str(self: *String<A>)` | Shared `*str` view with the string's loan. |
| `as_bytes(self: *String<A>)` | Shared `*[u8]` view of the raw bytes with the string's loan. |
| `as_mut_vec(self: *mut String<A>)` | Unsafe exclusive `*mut Vec<u8, A>` view. |
| `into_bytes(self: String<A>)` | Consumes the string and returns the `Vec<u8, A>`. |

`as_str` and `as_bytes` borrow the whole string. While either view is live, the
string cannot be moved, dropped, or mutated. `into_bytes` transfers the vector's
ownership; the returned vector still contains the valid UTF-8 that the string
held, and no byte is copied.

`unsafe as_mut_vec` exposes the backing vector for bulk edits that cannot be
expressed through the safe methods. The caller must leave valid UTF-8 in the
vector before the next safe use of the string. Mutating to invalid UTF-8 and
then calling `as_str`, `len`, `push`, or any other safe method is undefined
behavior.

`String<A>` implements `Deref<Target = str>`, so the read-only `str` methods are
available directly:

```seal
let text = match String::from_str(" one two ") {
  Result::Ok(text) => text,
  Result::Err(_) => {
    return 1;
  }
};

let trimmed = text.trim();
let found = text.find("two");
let words = text.split_whitespace();
```

`Deref` is limited to shared access. There is no `DerefMut` and no safe
`*mut str` view, so mutation always goes through the methods below, which
preserve UTF-8, or through the unsafe vector escape hatch.

## Capacity

| Method | Behavior |
|--------|----------|
| `len(self: *String<A>)` | Number of bytes. |
| `is_empty(self: *String<A>)` | `len() == 0`. |
| `capacity(self: *String<A>)` | Bytes the current block can hold without growing. |
| `reserve(additional)` | Ensures room for `additional` more bytes; panics on failure. |
| `reserve_exact(additional)` | Same, requesting exactly the required capacity. |
| `try_reserve(additional)` | Fallible form. |
| `try_reserve_exact(additional)` | Fallible exact form. |
| `shrink_to_fit()` | Shrinks the block to the current length; panics on failure. |
| `try_shrink_to_fit()` | Fallible form of `shrink_to_fit`. |

Capacity is measured in bytes, not scalars. `reserve` and `shrink_to_fit`
delegate to the vector and preserve the text. A failed fallible operation keeps
the old block and every byte.

## Mutation

| Method | Behavior |
|--------|----------|
| `push(character)` | Appends one `char`, panicking on growth failure. |
| `try_push(character)` | Fallible append; the string is unchanged on failure. |
| `push_str(text)` | Appends every byte of a `*str`; panics on growth failure. |
| `try_push_str(text)` | Fallible append; the string is unchanged on failure. |
| `pop()` | Removes and returns the last `char`, or `Option::None` when empty. |
| `insert(index, character)` | Inserts a scalar at byte `index`, shifting the tail right. |
| `try_insert(index, character)` | Fallible insert; the string is unchanged on failure. |
| `remove(index)` | Removes and returns the scalar starting at byte `index`. |
| `truncate(new_len)` | Shortens to `new_len` bytes; a larger length is a no-op. |
| `clear()` | Removes every byte and keeps the capacity. |

`push` encodes the scalar in one, two, three, or four UTF-8 bytes. `pop`
searches backward for the start byte of the final scalar, decodes it, and
truncates the vector. `insert` and `remove` use byte indices and require a
character boundary; they never split a scalar. `remove` shifts the remaining
bytes left and is O(n) per removed scalar.

```seal
let mut text = String::new();
text.push('a');
text.push('é');
text.push('€');
text.push('🦀');
assert(text.as_str() == "aé€🦀");

text.insert(1, 'b');
assert(text.as_str() == "abé€🦀");
let removed = text.remove(1);
assert(removed == 'b');

text.truncate(3);
assert(text.as_str() == "aé");
```

`try_push`, `try_push_str`, and `try_insert` reserve the complete growth before
writing, so an allocation failure leaves the old contents untouched. The
non-fallible forms panic with `String capacity overflow` or `String allocation
failed`.

## Splitting

| Method | Result |
|--------|--------|
| `split_off(at)` | Global string containing the bytes from `at`; panics on an invalid index or allocation failure. |
| `try_split_off(at)` | Fallible global split; `self` is unchanged on failure. |
| `try_split_off_in(at, allocator)` | Copies the tail into a string through `A`; `self` is unchanged on failure. |

`split_off` leaves the first `at` bytes in the receiver and copies the rest into
a new allocation. The receiver keeps its original block and is truncated to
`at`; the returned string owns the new block. A split at `0` moves the whole
text into the new string and leaves the receiver empty; a split at `len()` is
valid and returns an empty string.

The index must be a character boundary. Splitting inside a multibyte scalar
panics with `String split_off index is not a char boundary`; an index past the
length panics with `String split_off index is out of bounds`.

## UTF-8 validation

`core::str::from_utf8_checked` validates a byte slice and reports the first
invalid position:

```seal
match core::str::from_utf8_checked(bytes) {
  Result::Ok(view) => {
    // `view` borrows `bytes`
  }
  Result::Err(error) => {
    let valid_up_to = error.valid_up_to();
    let error_len = error.error_len();
  }
}
```

`Utf8Error` is a `Copy` value in `core::str`:

| Method | Result |
|--------|--------|
| `valid_up_to(self: Utf8Error)` | Byte index where the invalid sequence starts. |
| `error_len(self: Utf8Error)` | `Option<usize>`: the malformed prefix length, or `None` when the input ended before the sequence was complete. |

`from_utf8` is the `Option`-returning wrapper around `from_utf8_checked`:
`from_utf8_unchecked` skips validation but still returns a borrowing view.
Neither free function allocates. See [`str.md`](str.md) for the `str` surface
and [`../../types.md#string-methods`](../../types.md#string-methods) for the
byte-index rules.

`String::from_utf8` uses the same validator and returns
`FromUtf8Error<A>`. `FromUtf8Error` exposes:

| Method | Result |
|--------|--------|
| `as_bytes(self: *FromUtf8Error<A>)` | Shared view of the original bytes. |
| `utf8_error(self: *FromUtf8Error<A>)` | The `Utf8Error` value. |
| `into_bytes(self: FromUtf8Error<A>)` | The original `Vec<u8, A>`. |

The error owns the vector, so `into_bytes` is the no-copy recovery path. A
caller that only needs the position can borrow `as_bytes` or copy the
`Utf8Error`. `FromUtf8Error` implements `Format<Human>`, `Format<Developer>`,
and [`core::error::Error`](error.md).

With `core::convert::TryFrom` in scope, `String::try_from(*str)` copies text
and reports `TryReserveError`, while `String::try_from(Vec<u8, A>)` validates
the owned bytes and keeps the original vector in `FromUtf8Error<A>`. These
trait entry points delegate to `String::from_str` and `String::from_utf8`; they
do not replace the inherent constructors.

## Errors and panics

`String` uses `TryReserveError` from `std::vec` for allocation and layout
failures:

- `CapacityOverflow`: the byte count cannot form a valid `Layout`;
- `AllocationFailed`: the backend returned `AllocError`.

The fallible constructors and methods return the error and leave the receiver
unchanged. The convenience methods panic with a stable message:

| Message | Cause |
|---------|-------|
| `String capacity overflow` | A reservation's byte count cannot form a layout. |
| `String allocation failed` | The backend rejected an allocation or shrink. |
| `String insert index is out of bounds` | `insert` received `index > len()`. |
| `String insert index is not a char boundary` | `insert` would split a scalar. |
| `String remove index is out of bounds` | `remove` received `index >= len()`. |
| `String remove index is not a char boundary` | `remove` would start inside a scalar. |
| `String truncate index is not a char boundary` | `truncate` would split a scalar. |
| `String split_off index is out of bounds` | `split_off` received `at > len()`. |
| `String split_off index is not a char boundary` | `split_off` would split a scalar. |

Panics abort; Seal has no unwinding, so destructors run only when the program
explicitly drops values before panicking. `try_*` methods do not turn an invalid
index into an error: an index outside the string or inside a scalar still
panics, because the caller must choose a boundary.

Every public method that appears in the tables above carries `@track_caller`, so
the report names the line that called it rather than a line inside the library.

## Custom allocators

`String<A>` stores the allocator in its vector. `new_in`, `with_capacity_in`,
`try_with_capacity_in`, `from_str_in`, `from_utf8`, and `try_split_off_in`
accept `A` and return `String<A>`. `from_utf8` preserves the vector's allocator
when it succeeds, and `FromUtf8Error::into_bytes` preserves it when validation
fails. Dropping the string releases the block through `Allocator::deallocate`
with the layout that created it and then drops the allocator state once.

The `TestAllocator` can inject deterministic failures without changing the
string's state. The stdlib tests use it to prove that a refused `try_push_str`
or `from_str_in` leaves the receiver unchanged.

## Drop and ownership

`String` has no custom destructor. Dropping it drops its `Vec<u8, A>`, which
releases the byte block and drops the allocator state. `into_bytes` transfers
the vector to the caller, and `split_off` creates a second owner for the copied
tail. The vector's element type is `u8`, so there are no per-byte destructors.

## Comparison and hashing

`String` implements `PartialEq`, `Eq`, `Hash`, `PartialOrd`, and `Ord`, so it is
a key type for `HashMap`, `HashSet`, `BTreeMap`, and `BTreeSet`. Every
implementation reads the UTF-8 bytes and nothing else:

- `eq` compares the text, so two strings with the same bytes are equal however
  they were built and wherever they are stored.
- `cmp` orders the bytes lexicographically, exactly as `*str` does: bytes
  compare in unsigned order, and a prefix sorts before the longer text. It is
  not locale-aware collation.
- `hash` writes the bytes followed by `0xff`, exactly as `*str` does, so a
string and the view of the same text hash the same value.
- `==` and `!=` call the implementation, so `left == right` compares the text.
  Before this operator rule existed, `==` compared the representation — the
  pointer, length, capacity, and allocator — and two equal strings answered
  `false`. See [`cmp.md`](cmp.md).

```seal
let left = String::from_str("seal").unwrap();
let right = String::from_str("seal").unwrap();
assert(left == right);
let mut tags = HashSet::<String>::new();
assert(tags.insert(left));
assert(tags.contains(&right));
```

A temporary `String` cannot be used as a `*str` probe: `HashSet<String>` looks
up with `*String`. Allocate the probe once or compare through `as_str`.

## Current limits

- `String` has no `Display`, `Debug`, `Extend`, `FromIterator`, `From<&str>`,
  or `From<String>` implementations. Those protocols are not shipped yet.
- There is no `DerefMut` and no safe `*mut str` view. Mutation goes through the
  methods or the unsafe `as_mut_vec`.
- There is no `shrink_to`, `drain`, `retain`, `replace_range`, or
  character-indexed mutation. All indices are byte offsets.
- `split_off` copies the tail rather than moving the original allocation; the
  receiver keeps its block.
- `remove` is O(n) per removed scalar because it shifts the remaining bytes.
- `String` is not available in a `core` package and has no raw-parts
  constructor.

## Coverage

[`examples/stdlib/tests/string.sl`](../../../examples/stdlib/tests/string.sl)
covers construction, copying, UTF-8 validation and error positions, views,
capacity growth, scalar encoding and decoding, insertion and removal at
boundaries, truncation, splitting, `Deref` method lookup, `into_bytes`,
`as_mut_vec`, comparison and lexicographic ordering, hashing, custom allocator
accounting, and deterministic allocation failure. The stdlib prelude test also
proves that `String` is implicit in a hosted package.
