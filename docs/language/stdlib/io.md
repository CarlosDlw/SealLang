# io

`std::io` is the byte-stream layer on top of `core::io`. `core::io` defines the
stable error model, the formatting-compatible `Write` trait, `WriteError`, and
`FixedBuffer`. `std::io` re-exports those items and adds `Read`, `Seek`,
`SeekFrom`, `BufRead`, `BufReader`, standard output/error writers, and the
formatting macros that print to them.

The existing `Write`/`WriteError` contract is unchanged. New readers, seekers,
buffered readers, and all `std::fs` operations use `io::Error`.

## Error model

### `ErrorKind`

`ErrorKind` is an opaque, `Copy`, `Clone`, `PartialEq`, and `Eq` struct that
wraps a stable numeric code. It is not an enum, so new categories can be added
without breaking exhaustive matches in user code. `code()` returns the numeric
value and `message()` returns a short static description.

| Constant | Code | `message()` |
|----------|-----:|-------------|
| `NOT_FOUND` | 1 | `not found` |
| `PERMISSION_DENIED` | 2 | `permission denied` |
| `ALREADY_EXISTS` | 3 | `already exists` |
| `INVALID_INPUT` | 4 | `invalid input` |
| `INVALID_DATA` | 5 | `invalid data` |
| `INTERRUPTED` | 6 | `interrupted` |
| `UNEXPECTED_EOF` | 7 | `unexpected end of file` |
| `WOULD_BLOCK` | 8 | `would block` |
| `WRITE_ZERO` | 9 | `write made no progress` |
| `DIRECTORY_NOT_EMPTY` | 10 | `directory not empty` |
| `IS_DIRECTORY` | 11 | `is a directory` |
| `NOT_DIRECTORY` | 12 | `not a directory` |
| `CROSSES_DEVICES` | 13 | `crosses devices` |
| `READ_ONLY` | 14 | `read-only file system` |
| `STORAGE_FULL` | 15 | `storage full` |
| `FILE_TOO_LARGE` | 16 | `file too large` |
| `UNSUPPORTED` | 17 | `unsupported` |
| `OTHER` | 18 | `I/O error` |
| `OUT_OF_MEMORY` | 19 | `out of memory` |

`ErrorKind` implements `Format<Human>` (the message) and `Format<Developer>`
(`ErrorKind(<hex code>, "<message>")`). Both reject the zero, alternate, plus,
and space format flags; other format behavior is the default for text values.

### `Error`

`Error` is a `Copy` value with three fields: an `ErrorKind`, an optional raw
operating-system code, and a static message. It owns no allocation.

| Constructor / method | Meaning |
|----------------------|---------|
| `Error::from_kind(kind)` | Uses `kind.message()` and no raw code. |
| `Error::from_raw(kind, raw_os)` | Uses `kind.message()` and records the raw OS code. |
| `Error::new(kind, message)` | Uses a caller-supplied static message and no raw code. |
| `kind()` | Returns the stable `ErrorKind`. |
| `raw_os_error()` | Returns `Option<i32>` with the platform code when one exists. |
| `message()` | Returns the static description. |
| `write_error()` | Maps to `WriteError::Failed(raw)` when a raw code exists, or `WriteError::Failed(kind.code() as i32)`. |

`Error` formats as its message in `Format<Human>` and as `Error("<message>")`
in `Format<Developer>`. Typical library-created errors keep their kind when
they are converted to `WriteError`: a write failure is `Failed(raw_errno)` on
Unix, or `Failed(kind code)` for an error without a raw code. Code that needs
the category must keep the `Error` instead of discarding it into a
`WriteError`.

## `Write` and `FixedBuffer`

These items come from `core::io` and stay source-compatible:
`Write::write(self: *mut Self, bytes: *[u8]) -> Result<usize, WriteError>`
with default `write_all`, `write_text`, and `flush` methods, plus the blanket
writer implementation for `*mut W` when `W: Write + ?Sized`.

`FixedBuffer::new(storage)` wraps caller-owned `*mut [u8]` storage. It accepts
bytes without allocating, fails with `WriteError::Overflow` when a request does
not fit and leaves the accepted bytes unchanged, and exposes `len()`,
`is_empty()`, `as_bytes()`, `as_str()` (validates UTF-8 because direct `write`
can store arbitrary bytes), and `clear()`.

## Reading: `Read`

```seal
public trait Read {
  func read(self: *mut Self, buffer: *mut [u8]) -> Result<usize, Error>;
  func read_to_end(self: *mut Self, output: *mut Vec<u8>) -> Result<usize, Error>;
  func read_exact(self: *mut Self, buffer: *mut [u8]) -> Result<(), Error>;
  func read_to_string(self: *mut Self, output: *mut String) -> Result<usize, Error>;
}
```

`read` may fill fewer bytes than requested. `Result::Ok(0)` for a non-empty
request means end of file. Implementations report failures as `io::Error`.

Default methods:

- `read_to_end` reserves in chunks, appends bytes until EOF, and returns the
  number of appended bytes. `INTERRUPTED` reads are retried. Bytes read before a
  later error remain in `output`. Allocation failure returns `OUT_OF_MEMORY`. A
  reader returning more bytes than the buffer holds fails with `INVALID_DATA`
  and the message `reader returned more bytes than the buffer holds`.
- `read_exact` fills the whole buffer or returns `UNEXPECTED_EOF` with the
  message `failed to fill whole buffer`. `INTERRUPTED` is retried. Bytes already
  read stay in the buffer; an oversized count returns `INVALID_DATA`.
- `read_to_string` reads into a temporary byte vector, validates UTF-8, and
  appends to `output` only after validation succeeds. Invalid UTF-8 returns
  `INVALID_DATA` with the message `stream did not contain valid UTF-8` and
  leaves `output` unchanged. Allocation failure returns `OUT_OF_MEMORY`.

`Read` is implemented for `*mut R` where `R: Read + ?Sized`, forwarding
`read`, so `&mut reader` works wherever a `*mut R` is expected.

## Seeking: `Seek` and `SeekFrom`

`SeekFrom` is a `Copy` enum with `Start(u64)`, `End(i64)`, and `Current(i64)`.
`Seek` defines:

```seal
public trait Seek {
  func seek(self: *mut Self, position: SeekFrom) -> Result<u64, Error>;
  func rewind(self: *mut Self) -> Result<u64, Error>;
  func stream_position(self: *mut Self) -> Result<u64, Error>;
  func seek_relative(self: *mut Self, offset: i64) -> Result<u64, Error>;
}
```

The default methods call `seek` with `Start(0)`, `Current(0)`, and
`Current(offset)`. `Seek` is implemented for `*mut S` where `S: Seek + ?Sized`,
and for `BufReader<R>` where `R: Read + Seek`.

`SeekFrom::Start` accepts only positions up to `i64::MAX`; larger values fail
with `INVALID_INPUT` and `seek position exceeds the platform offset range`.

## Buffered reading: `BufRead` and `BufReader`

`BufRead: Read` describes a reader with an internal buffer:

| Method | Behavior |
|--------|----------|
| `fill_buf()` | Returns a borrowed `*[u8]` view of the unread buffered bytes, filling the buffer when empty. |
| `consume(amount)` | Marks `amount` buffered bytes as consumed. Panics with `BufRead::consume amount exceeds buffered data` when `amount` is larger than the unread bytes. |
| `read_until(byte, output)` | Appends bytes through the first occurrence of `byte`, inclusive, and returns the number appended. `INTERRUPTED` fills are retried. |
| `skip_until(byte)` | Advances through the first occurrence of `byte`, inclusive, and returns the number skipped. `INTERRUPTED` fills are retried. |
| `read_line(output)` | `read_until(10u8, ...)` followed by UTF-8 validation; invalid UTF-8 returns `INVALID_DATA` with `stream did not contain valid UTF-8` and leaves `output` unchanged. The trailing `\n` is included when present. |

`read_until` and `skip_until` stop at EOF if the delimiter is never seen.
Allocation failure in `read_until` returns `OUT_OF_MEMORY`; bytes already
appended remain in `output`. `read_line` reports `OUT_OF_MEMORY` from either
the temporary byte buffer or appending to `output`.

`BufReader<R: Read>` owns an inner reader and a `Vec<u8>` buffer:

| API | Behavior |
|-----|----------|
| `DEFAULT_BUFFER_CAPACITY` | `8192`. |
| `new(reader)` | Uses the default capacity; panics with `BufReader buffer allocation failed` when allocation fails. |
| `try_new(reader)` | Uses the default capacity; returns `OUT_OF_MEMORY` on allocation failure. |
| `with_capacity(capacity, reader)` | Allocates at least `capacity` bytes; a zero capacity is treated as one byte so progress is possible. Returns `OUT_OF_MEMORY` on allocation failure. |
| `into_inner()` | Returns the inner reader; unread buffered bytes are discarded. |
| `get_ref()` / `get_mut()` | Borrow the inner reader. |
| `buffer()` | Returns the unread buffered bytes without filling. |
| `capacity()` | Returns the actual buffer capacity. |

`BufReader` implements `Read`, `BufRead`, and (when `R: Seek`) `Seek`:

- `read` returns `Ok(0)` immediately for a zero-length request. When the buffer
  is empty and the request is at least as large as the buffer capacity, it
  reads directly from the inner reader without copying through the buffer.
  Otherwise it serves buffered bytes, refilling when needed. If the inner reader
  returns more bytes than the buffer holds, `read` returns `INVALID_DATA` with
  `reader returned more bytes than the buffer holds`.
- `fill_buf` fills the buffer when all buffered bytes are consumed and returns
  a view tied to the buffered reader.
- `Seek` for `BufReader` discards buffered bytes for `Start` and `End` and
  delegates to the inner reader with the same position. For `Current(0)`, it
  reports the underlying position minus the unread buffered bytes without
  seeking the inner reader; an inconsistent underlying position returns
  `INVALID_DATA` with `buffered reader position is inconsistent`. For other
  `Current` offsets, it subtracts the unread byte count from the requested
  offset, discarding the buffer only after the adjusted offset is representable;
  an out-of-range adjustment returns `INVALID_INPUT` with `seek adjustment
  exceeds the platform offset range`.

## Standard output and error

`Stdout` writes to file descriptor 1 and `Stderr` writes to file descriptor 2.
Both buffer up to `STDOUT_BUFFER` (256) bytes. A request of 256 bytes or more is
flushed first and written directly; smaller requests are buffered and flushed
when they would overflow the buffer. A failed flush poisons the writer so later
writes return the same failure instead of duplicating bytes. Neither writer
closes its descriptor.

`print`, `println`, `eprint`, and `eprintln` are formatting macros returning
`Outcome<Expr>`; `print_message`, `println_message`, `eprint_message`, and
`eprintln_message` write a prebuilt message and flush. They panic when
formatting fails or a write cannot complete, reporting the caller's source
location.

## Examples

```seal
use std::fs;
use std::io::Error;
use std::io::ErrorKind;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;
use std::string::String;
use std::vec::Vec;

func read_head(path: *Path) -> Result<Vec<u8>, Error> {
  let mut file = match fs::File::open(path) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  match file.seek(SeekFrom::Start(0u64)) {
    Result::Ok(_) => {}
    Result::Err(error) => { return Result::Err(error); }
  }
  let mut bytes: Vec<u8> = Vec::new();
  match file.read_to_end(&mut bytes) {
    Result::Ok(_) => Result::Ok(bytes),
    Result::Err(error) => Result::Err(error),
  }
}

func read_text(path: *Path) -> Result<String, Error> {
  fs::read_to_string(path)
}
```

## Tests

- [`examples/stdlib/tests/io_read.sl`](../../../examples/stdlib/tests/io_read.sl):
  `Read` defaults, partial reads, interrupts, EOF, oversized reads, invalid
  UTF-8, and pointer forwarding.
- [`examples/stdlib/tests/io_seek.sl`](../../../examples/stdlib/tests/io_seek.sl):
  `SeekFrom` origins, `BufReader` seek bookkeeping, and negative-position
  errors.
- [`examples/stdlib/tests/io_buf_read.sl`](../../../examples/stdlib/tests/io_buf_read.sl):
  `BufRead` defaults, buffering, capacity edge cases, direct large reads, and
  pointer forwarding.
- [`examples/stdlib/tests/io.sl`](../../../examples/stdlib/tests/io.sl) and
  [`examples/stdlib/tests/io_fmt.sl`](../../../examples/stdlib/tests/io_fmt.sl):
  existing writer and formatting contracts.
