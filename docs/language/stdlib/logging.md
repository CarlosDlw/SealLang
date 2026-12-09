# Logging

`std::log` records what a running program did. A call names a level, a target,
a message, and optional structured fields; a backend decides how the record is
written. `Terminal` writes one human-readable line per record and `Json` writes
one object per record, so the same call feeds a terminal and a log collector
without a second code path.

```seal
use std::log::set_logger;
use std::log::LevelFilter;
use std::log::set_max_level;
use std::log::Terminal;
use std::io::Stderr;

func main() -> i32 {
  let mut backend = Terminal::new(Stderr::new());
  set_logger(&mut backend).unwrap();
  set_max_level(LevelFilter::Info);
  info!("listening on {port}", port = 8080);
  0
}
```

```text
2026-12-09T12:34:30.740Z INFO app: listening on 8080 port=8080
```

## Levels

`Level` is the severity of one record and `LevelFilter` the threshold a gate
compares against. Both compare by rank, so `Error` is the most severe and `Trace`
the least:

| `Level` | Rank | `label()` | Meaning |
|---------|------|-----------|---------|
| `Error` | 1 | `ERROR` | a failure the program cannot continue past |
| `Warn` | 2 | `WARN` | something went wrong but the program continued |
| `Info` | 3 | `INFO` | a milestone a running program reports |
| `Debug` | 4 | `DEBUG` | a step-by-step record of what the program is doing |
| `Trace` | 5 | `TRACE` | fine-grained events, such as each item of a loop |

`LevelFilter` has one more variant, `Off`, at rank 0, which enables nothing. A
record passes a filter when `level.rank() <= filter.rank()`, which is what
`LevelFilter::allows` and `Filter::enabled` compute.

`Level` and `LevelFilter` also carry `name()` (`"error"`, `"info"`, …), the
lowercase spelling `Json` writes, and `Level::filter()` converts one to the
other. `LevelFilter::parse("debug")` reads a threshold from text and returns
`Option::None` for an unknown word.

## Targets

A target is a dotted path — `db`, `app::db::pool` — that says which part of the
program produced the record. Every macro stamps its caller's module path by
default, so `info!("started")` in `app::db` logs the target `app::db`. A
`target:` prefix overrides it:

```seal
error!(target: "db", "connection lost after {attempts} attempts", attempts = 3);
```

The target is the filter key and the terminal's `target:` column, so it is
stable enough to filter on and specific enough to find the component that wrote
the record. A target is matched by prefix on a segment boundary: the directive
`app::db` covers `app::db` and `app::db::pool` but not `app::dbx`, and the `db`
directive covers the target `db` alone.

## The logger slot

One backend is installed per program:

| Item | Contract |
|------|----------|
| `set_logger(&mut logger)` | installs the process-wide backend; a second call returns `SetLoggerError`, because replacing it would break the borrow every `emit` relies on |
| `with_logger(&mut logger, body)` | runs `body` with `logger` installed and restores the previous one, which is how a test logs to its own buffer |
| `set_max_level(filter)` | sets the global gate every `emit` consults |
| `max_level()` | returns the current gate |
| `enabled(level, target)` | reports whether the gate and the installed backend accept a record |
| `emit(level, target, location, message, fields)` | hands a record to the backend: nothing happens without a logger and when either gate shuts |

`set_max_level` is the cheap gate: a call whose level is above it evaluates no
argument, reads no clock, and allocates nothing.

`Logger` is the backend contract. `log` writes a record, `enabled` reports
whether the backend accepts it (the default accepts everything the global gate
let through), and `wants_time` reports whether a timestamp is rendered — the
clock is read only when it returns `true`, so a backend that never prints time
pays nothing for it. A failed write is stored, never panicked: a full pipe
cannot turn the error path into a crash.

`Record` is what reaches the backend: the `level`, the `target`, the
`location` (`file`, `line`, `column`), an optional `timestamp`, the `message`
view, and the `fields` slice. The location is the caller's, so a record names
the statement that logged even when a macro produced the call.

## Filters

`Filter` holds a default level plus up to 16 per-target directives. It is parsed
from the usual `RUST_LOG`-style text:

```seal
let filter = Filter::parse("warn,app::db=debug,app::db::pool=trace").unwrap();
let quiet = Filter::parse("").unwrap();   // nothing enabled
```

An entry is `level` or `target=level`, entries are comma-separated, and blank
entries are ignored. Without a bare level the default is `Off`, so
`app=debug` enables `app` and nothing else. The longest matching directive wins,
and a target matches only on a segment boundary: `level_for("app::db::pool")`
returns `Trace` and `level_for("app::dbx")` returns `Warn`.

A malformed filter is a `FilterError`, which carries the `kind` and the byte
`offset` of the offending entry:

| `FilterErrorKind` | Cause |
|-------------------|-------|
| `EmptyPrefix` | `=debug` — a directive with no target |
| `EmptyLevel` | `app=` — a directive with no level |
| `UnknownLevel` | a level word that is not one of the six names |
| `DuplicatePrefix` | the same target twice |
| `DuplicateLevel` | the same bare level twice |
| `TooManyDirectives` | more than 16 entries |

`LevelFilter::parse` is the single-word form used by `--log-level`-style flags.

## Backends

### `Terminal<W: Write>`

One line per record:

```text
TIMESTAMP LEVEL target: message key=value
```

`Terminal::new(sink)` renders the timestamp and `Terminal::new_without_timestamps`
leaves it out, which is what a test asserts against. The message is formatted
like `println!`; each field is appended as `key=value` in source order. Field
values escape `\n`, `\r`, `\t`, `\\`, and the remaining control bytes as `\xNN`
so a value can never break the line; the message itself is not escaped, because
a newline in a message is a deliberate multi-line record.

`last_error()` returns the last write failure and `into_sink()` gives the writer
back.

### `Json<W: Write>`

One object per record, one member per column:

```seal
use std::io::FixedBuffer;
use std::log::Json;
use std::log::with_logger;

func main() -> i32 {
  let mut storage: [u8; 256] = [0; 256];
  let mut backend = Json::new(FixedBuffer::new(&mut storage));
  with_logger(&mut backend, || {
    info!("loaded {rows} rows", rows = 12);
  });
  println!("{}", backend.into_sink().as_str().unwrap());
  0
}
```

```json
{"level":"info","target":"app","file":"src/main.sl","line":9,"column":5,"timestamp":"2026-12-09T12:34:30.740Z","message":"loaded 12 rows","rows":12}
```

`level` is lowercase, `timestamp` is present only when one was captured, and the
members after `message` are the fields, in source order. A field value keeps its
native JSON type when the argument exposes one: a number is a number, a boolean
is a boolean, and a finite float is a number, so `{rows}` arrives as `12` rather
than `"12"`. A non-finite float has no JSON number and is written as the string
it spells (`"inf"`, `"-inf"`, `"NaN"`), a `char` is a one-character string, and
a radix presentation stays a string (`{code:x}` gives `"2a"`).

### `Multi<L, R>`

`Multi::new(left, right)` fans one record out to both backends and
`into_parts()` returns them. Nesting reaches as many backends as needed without
a slice of trait objects:

```seal
let backend = Multi::new(terminal, Multi::new(json, file));
```

### `Filtered<L>`

`Filtered::new(logger, filter)` narrows one backend with its own filter, which
is how a single backend keeps one target quiet. The wrapper re-checks the filter
in `log`, so a caller that reaches it directly cannot bypass it.

## Macros

`error!`, `warn!`, `info!`, `debug!`, and `trace!` are in the std prelude. They
share the format literal and argument list of `println!`, so a message is spoken
the same way as printed text:

```seal
info!("user {user} loaded {count} rows", user = user, count = count);
```

A named argument is a field, named by the `{name}` hole that selected it, so the
name's bytes come from the literal instead of generated code. A positional
argument contributes message text only:

```seal
info!("loaded {count} rows", count);   // message only, no field
```

A named argument the literal never mentions is rejected (`UnusedNamed`), and so
is a positional argument no hole consumed, so a field is never written and then
lost.

The level gate runs before anything else is evaluated. `info!` in program whose
max level is `Warn` costs one comparison: no argument, no timestamp, no
allocation. The target is the exception, because it is the filter key:

```seal
debug!("cache {hits} hits for {key}", hits = hits, key = key);
```

With `set_max_level(LevelFilter::Warn)`, that call evaluates neither `hits` nor
`key`, and neither the clock nor the backend is touched. The default target is
the caller's module path, a compile-time constant; the explicit form is
`error!(target: "db", "…)`, and the prefix must come before the literal because
the target is evaluated before the gate.

Each macro expands to an ordinary call to `emit`, so a record built by hand and
one built by a macro are indistinguishable to a backend:

```seal
enabled(Level::Info, "app");   // what the macro checks first
emit(Level::Info, "app", location(), message, fields);
```

## Related

- [`time.md`](time.md) documents `Timestamp` and the ISO 8601 renderer the
  terminal and the JSON backend use for the timestamp.
- [`../macros.md`](../macros.md) documents the supermacro contract the logging
  macros are written against.
