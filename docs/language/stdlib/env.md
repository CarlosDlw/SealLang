# Environment

`std::env` reports what the operating system gave the process when it started:
the arguments that follow the program path and the variables the process
inherited. It reads no configuration file and no shell state, so a value is
exactly the bytes the process received.

The module belongs to the hosted `std` package. A freestanding target has no
process environment and cannot select `std`.

```seal
use std::env;
use std::result::Result;

func main() -> i32 {
  let arguments = env::args();
  println!("{} argument(s)", arguments.len());
  match env::var("SEAL_DEMO") {
    Result::Ok(value) => println!("SEAL_DEMO={}", value.as_str()),
    Result::Err(_) => println!("SEAL_DEMO is not set"),
  }
  0
}
```

```text
$ SEAL_DEMO=seal ./demo first "second argument"
2 argument(s)
SEAL_DEMO=seal
```

## Surface

| Item | Result |
|------|--------|
| `args()` | `Vec<String>`: the arguments after the program path, in the order the caller wrote them |
| `args_bytes()` | `Vec<Vec<u8>>`: the same arguments as raw bytes |
| `var(name)` | `Result<String, VarError>`: one variable |
| `vars()` | `Vec<(String, String)>`: every variable as a name and a value |
| `set_var(name, value)` | `Result<(), VarWriteError>`: writes one variable in this process |
| `remove_var(name)` | `Result<(), VarWriteError>`: removes one variable from this process |

Two enums describe a failure:

```seal
public enum VarError {
  NotPresent,
  NotUnicode,
}

public enum VarWriteError {
  InvalidName,
  InvalidValue,
  NotPresent,
  Failed,
}
```

## Arguments

`args` returns what the caller typed after the program path. The program path
itself is not part of the result: a usage line needs the note that the caller
wrote, and a program that prints its arguments should not print the temporary
path a build produced.

Every argument keeps its own bytes and its own position: whitespace inside one
argument is content, not a separator, and an empty argument is an argument of
length zero.

Seal text is UTF-8, and an operating system may pass an argument that is not.
`args` stops the run with a clear message in that case, because there is no text
to return; `args_bytes` is the total form and returns the raw bytes for every
argument, including that one:

```seal
use std::env;

func main() -> i32 {
  let raw = env::args_bytes();
  let mut index = 0usize;
  while index < raw.len() {
    println!("{} bytes", raw[index].len());
    index += 1;
  }
  0
}
```

Use `args` for the normal case and `args_bytes` only when the bytes matter,
such as a path that must be passed back to the operating system unchanged.

## Variables

`var` reads one variable:

```seal
use std::env;
use std::env::VarError;
use std::result::Result;

func main() -> i32 {
  match env::var("HOME") {
    Result::Ok(value) => println!("{}", value.as_str()),
    Result::Err(VarError::NotPresent) => println!("HOME is not set"),
    Result::Err(VarError::NotUnicode) => println!("HOME is not text"),
  }
  0
}
```

An empty value is a value: `SEAL_DEMO= ./demo` sets `SEAL_DEMO` to the empty
string, so `var` returns `Result::Ok` with an empty string, not
`VarError::NotPresent`. `VarError::NotUnicode` means the operating system holds
bytes that are not valid UTF-8 for that name; Seal has no type for them, so the
read reports the mismatch instead of replacing bytes with a lookalike.

`vars` returns every variable in the order the operating system keeps them.
Each entry is a `(name, value)` tuple:

```seal
use std::env;

func main() -> i32 {
  let variables = env::vars();
  let mut index = 0usize;
  while index < variables.len() {
    println!("{}={}", variables[index].0.as_str(), variables[index].1.as_str());
    index += 1;
  }
  0
}
```

An entry whose name or value is not valid UTF-8 is not returned, because it has
no text form; read that variable with `var` to receive `VarError::NotUnicode`.
An entry without a name part, such as the per-drive current directories on
Windows, is not a variable and is not returned either.

## Writing

`set_var` and `remove_var` change the environment of the running process:

```seal
use std::env;
use std::env::VarWriteError;
use std::result::Result;

func main() -> i32 {
  match env::set_var("SEAL_MODE", "bench") {
    Result::Ok(_) => {}
    Result::Err(VarWriteError::InvalidName) => println!("bad name"),
    Result::Err(VarWriteError::InvalidValue) => println!("bad value"),
    Result::Err(_) => println!("the system refused the change"),
  }
  match env::remove_var("SEAL_MODE") {
    Result::Ok(_) => println!("removed"),
    Result::Err(VarWriteError::NotPresent) => println!("not set"),
    Result::Err(_) => println!("the system refused the change"),
  }
  0
}
```

| Call | Failure | Cause |
|------|---------|-------|
| `set_var` | `InvalidName` | The name is empty or contains `=` or a zero byte |
| `set_var` | `InvalidValue` | The value contains a zero byte |
| `remove_var` | `NotPresent` | No variable has that name |
| both | `Failed` | The operating system refused the change |

A name that contains `=` or a zero byte cannot be represented by any supported
operating system, and a value cannot contain a zero byte because the environment
stores values as zero-terminated text. Both are rejected before the system call,
so a malformed name never reaches the operating system.

The change is process-wide and never reaches the parent process. A child process
started after the change inherits it, because a child receives a copy of its
parent's environment.

An empty value sets an empty string on POSIX systems. Windows expresses an empty
value as removal in its system API, so `set_var(name, "")` removes the variable
there and a later `var` reports `VarError::NotPresent`. Writing an empty value on
Windows and then reading it back therefore reports the variable as absent, which
is the one place where the two platforms disagree.

## Reading and writing safely

The environment is global state. Seal has no threads, so a read never overlaps
another reader and a write never overlaps a read; a program that calls into C
must keep that promise while a read is in progress. `var` takes a snapshot: a
later change does not rewrite a value that a caller already holds.

## Implementation notes

The runtime owns no text. It keeps the argument vector that the process entry
received and exposes the environment table of the C library; every read copies
into memory this module allocates, and the returned `String` owns its text.

A read of a whole block is two calls: the first measures with a zero capacity,
the second copies into a buffer of exactly that size. The runtime therefore
never allocates and never keeps a pointer into its own storage.

On POSIX systems the argument bytes and the environment entries are used
exactly as the process received them. On Windows the runtime reads the wide
command line, so an argument keeps every character even when it is outside the
ANSI code page; environment names and values are converted between UTF-8 and
UTF-16 at the boundary, and an unpaired surrogate becomes U+FFFD, the only total
form of that conversion.
