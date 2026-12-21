# process

`std::process` creates and controls child processes without invoking a shell.
The `Command` builder selects standard-stream modes at compile time, `Child`
owns the spawned handles, and `Drop` performs deterministic cleanup. Capture
operations multiplex stdin, stdout, stderr, and process exit in one readiness
loop, enforce per-stream output limits, support monotonic deadlines, and clean
up the process tree on every failure. Process creation, waiting, signaling,
stream I/O, capture, and cleanup report `ProcessError` values instead of
panicking on recoverable failures.

The module is available on hosted targets through the `std` package. It is not
part of `core` because it depends on the operating system runtime.

## Command builder

`Command<In = Inherit, Out = Inherit, Err = Inherit>` stores the program,
arguments, environment operations, child working directory, stdio
configuration, and capture output limit. Builder methods consume `self` and
return the updated builder or the new stdio type-state specialization.
`Command::new` returns `Command<Inherit, Inherit, Inherit>`.

| Method | Behavior |
|--------|----------|
| `Command::new(program: *str)` | Copies UTF-8 program text into the command. |
| `Command::new_os(program: *OsStr)` | Copies the native OS program string. |
| `Command::new_path(program: *Path)` | Copies the path as the program. |
| `Command::new_owned(program: OsString)` | Takes ownership of the program string. |
| `.arg(value: *str)` / `.arg_os(*OsStr)` / `.arg_owned(OsString)` | Appends one exact argument; no shell quoting or splitting is performed. |
| `.env(name, value)` / `.env_os(*OsStr, *OsStr)` / `.env_owned(OsString, OsString)` | Appends one environment set operation. |
| `.env_remove(name)` / `.env_remove_os(*OsStr)` | Appends one environment removal operation. |
| `.env_clear()` | Disables inherited variables and clears earlier operations; later `env`/`env_os` calls add entries to the empty child environment. |
| `.current_dir(path: *Path)` / `.current_dir_str(*str)` / `.clear_current_dir()` | Sets or removes the child working directory. Parent cwd is never changed. |
| `.stdin_inherit()` / `.stdin_null()` / `.stdin_piped()` / `.stdin_file(File)` | Selects the stdin type-state. |
| `.stdout_inherit()` / `.stdout_null()` / `.stdout_piped()` / `.stdout_file(File)` | Selects the stdout type-state. |
| `.stderr_inherit()` / `.stderr_null()` / `.stderr_piped()` / `.stderr_file(File)` | Selects the stderr type-state. |
| `.output_limit(limit: usize)` | Sets the per-stream capture byte limit used by capture operations. The default is `DEFAULT_OUTPUT_LIMIT` (16 MiB). |
| `.spawn()` | Spawns the process and returns `Result<Child<In, Out, Err>, ProcessError>`. |
| `.status()` | Runs the process to completion and returns `Result<ExitStatus, ProcessError>`. All streams inherit the parent's streams; any configured stdio mode or file is ignored. |
| `.output()` | Captures stdout and stderr with null stdin. Configured stdio modes or files are ignored. |
| `.output_with_input(input: *[u8])` | Captures stdout and stderr with piped stdin, writes `input`, and closes stdin. |
| `.output_timeout(timeout: Duration)` | `output()` with a capture deadline. |
| `.output_with_input_timeout(input: *[u8], timeout: Duration)` | `output_with_input()` with a capture deadline. |

Allocation failures in builder methods that copy text or grow an argument or
environment vector panic, as documented on those methods; `*_owned` variants
and `new_owned` avoid the copy. Validation failures and operating-system
failures are returned as typed `ProcessError` values.

### Standard-stream type states

The four marker types are `Inherit`, `Null`, `Piped`, and `Redirected`.
The selected modes appear in `Command<In, Out, Err>` and in the `Child` it
spawns. Only the matching specialization exposes a pipe endpoint:

- `Child<Piped, Out, Err>::take_stdin() -> Option<ChildStdin>`
- `Child<In, Piped, Err>::take_stdout() -> Option<ChildStdout>`
- `Child<In, Out, Piped>::take_stderr() -> Option<ChildStderr>`

The first take returns `Some`; later calls return `None`. Calling a take method
for a non-piped stream is rejected during type checking (for example,
`E3027: no method named take_stdin is available for Child<Inherit, Inherit, Inherit>`).

`ChildStdin` implements `core::io::Write`; `flush` is a no-op because a pipe
has no flush operation. `ChildStdout` and `ChildStderr` implement
`std::io::Read`. Each endpoint owns its pipe handle and closes it on drop.

### Input validation

Before process creation the command rejects invalid values as
`ProcessError::InvalidInput`:

- an empty program is `InputError::EmptyProgram`;
- a zero byte in any program, argument, environment name, environment value,
  or working directory is `InputError::NulByte(InputField)` naming that field;
- a platform size limit overflow, such as a Windows command line longer than
  32767 UTF-16 code units, is `InputError::TooLong`.

Environment names containing `=` are rejected by the runtime and reported as
`ProcessError::Os { stage: ProcessStage::Setup, error }` with
`ErrorKind::INVALID_INPUT`; `InputError` has no separate variant for that case.

Arguments, environment operations, and paths are passed through exactly as
stored, without shell expansion or shell quoting. Environment mutations and
the working directory apply only to the child.

### Program resolution, environment, and working directory

A program containing a path separator is attempted directly. A bare program
name is searched in the child's effective `PATH` and, on Windows, with
`PATHEXT`:

- On POSIX, `PATH` comes from the child's environment (after `env_clear`,
  `env`, and `env_remove` operations), is split on `:`, and an empty entry
  denotes the current directory. Candidates that exist but fail with
  permission denied are remembered; `NOT_FOUND` is reported only when no
  candidate succeeds. An unset `PATH` uses the platform default path from
  `confstr(_CS_PATH)` or `/bin:/usr/bin`.
- On Windows, `PATH` and `PATHEXT` come from the child's effective environment;
  names match case-insensitively, and the default extension list is
  `.COM;.EXE;.BAT;.CMD` when `PATHEXT` is unset. Hidden drive-current
  directory entries are preserved when inheriting the environment.
- An environment set or remove operation is applied in call order and the last
  operation for a name wins. `env_clear` removes inherited entries; later sets
  still apply. POSIX names and values are byte-exact; Windows names are
  compared case-insensitively.
- The working directory applies only to the child and fails before the program
  starts when it cannot be entered.

## Capturing output

`Output` owns the child's cached exit status and the exact bytes read from
stdout and stderr. A nonzero exit status is still a successful capture; inspect
`status()` instead of treating it as an error.

| Method | Behavior |
|--------|----------|
| `Output::status() -> ExitStatus` | Returns the cached exit status. |
| `Output::stdout() -> *[u8]` | Returns the captured stdout bytes. |
| `Output::stderr() -> *[u8]` | Returns the captured stderr bytes. |
| `Output::into_stdout() -> Vec<u8>` | Moves the stdout buffer out; stderr and status are dropped. |
| `Output::into_stderr() -> Vec<u8>` | Moves the stderr buffer out; stdout and status are dropped. |
| `Output::into_parts() -> (ExitStatus, Vec<u8>, Vec<u8>)` | Moves the status, stdout buffer, and stderr buffer out together. |

Capture operations are:

| Method | Input | Outputs | Deadline |
|--------|-------|---------|----------|
| `Command::output()` | null stdin | piped stdout/stderr | none |
| `Command::output_with_input(input)` | piped stdin fed `input` | piped stdout/stderr | none |
| `Command::output_timeout(timeout)` | null stdin | piped stdout/stderr | `timeout` |
| `Command::output_with_input_timeout(input, timeout)` | piped stdin fed `input` | piped stdout/stderr | `timeout` |
| `Child<In, Piped, Piped>::wait_with_output()` | child stdin closed | existing piped stdout/stderr | none |
| `Child<In, Piped, Piped>::wait_with_output_timeout(timeout)` | child stdin closed | existing piped stdout/stderr | `timeout` |

`Command::output*` ignores every configured stdio mode or redirected file: it
selects null or piped stdin, piped stdout, and piped stderr itself. The
command's `output_limit` applies per stream.

`output_with_input*` writes the whole input and closes the child's stdin so the
child sees end of file. If the child closes stdin or exits first, a broken-pipe
write stops input feeding and is not an error; the result still contains the
child's exit status and captured output. Any other pipe error cleans up and
returns a `ProcessError`.

The capture engine polls readiness for stdin writes, stdout reads, stderr
reads, and process exit together, so large input and both large outputs cannot
deadlock each other. Reads are bounded to 16 KiB chunks and stdin writes to
4 KiB chunks. On Windows, synchronous pipe writes can block while the child
blocks writing its outputs, so the runtime uses a cancellable input pump thread
for stdin and joins it on every success, error, limit, or timeout path. POSIX
uses writable readiness and `poll` in the capture loop.

When the direct child exits, capture drains bytes already buffered in the
pipes and closes the pipes instead of waiting for EOF. A descendant that
inherited stdout or stderr and keeps the pipes open therefore cannot hang the
caller, and output written by that descendant after the direct child exits is
not part of the captured result.

`wait_with_output*` consumes the child. If stdout or stderr was already taken,
it returns `ProcessError::StreamAlreadyTaken(StreamKind)` after cleaning up
and reaping the child. A stdin pipe still owned by the child is closed before
capture starts; if the caller took `ChildStdin` and still holds it, the caller
must drop it so the child observes end of file.

### Output limits and allocation failure

The default per-stream limit is `DEFAULT_OUTPUT_LIMIT` (16,777,216 bytes).
`Command::output_limit(limit)` overrides it per stream:

- output of exactly `limit` bytes succeeds;
- the next byte returns `ProcessError::OutputLimitExceeded { stream, limit }`
  with the stream that exceeded the limit;
- `limit == 0` rejects any output byte;
- `usize::MAX` disables the cap.

The limit is enforced separately for stdout and stderr. Capture buffers grow
fallibly: an allocation failure kills and reaps the child, closes the pipes,
and returns `ProcessError::Os { stage: ProcessStage::Collect, error }` whose
error kind is `ErrorKind::OUT_OF_MEMORY`, never a panic.

### Timeouts

`Duration` deadlines use the monotonic clock. A zero timeout expires
immediately when the child is still running. When the deadline expires before
the child exits, capture calls `kill_tree()` and waits for the direct child,
then returns `ProcessError::Timeout { timeout }`. Cleanup is always attempted
even if the operating system refuses a signal or wait; resources are released
and `Timeout` is still returned. Waits and readiness polls retry interrupted
system calls (`EINTR`) with the remaining deadline.

A child that exits before the deadline returns its captured `Output` with
`Exited(status)` semantics; a timeout does not consume or kill the child in
`Child::wait_timeout`, but capture consumes the child and owns its cleanup.

## Child, waits, and signals

`Child<In, Out, Err>` is the owning handle returned by `spawn`.

| Method | Behavior |
|--------|----------|
| `id()` | Returns the child `ProcessId`. |
| `try_wait()` | Reports `Option::None` while running or `Option::Some(status)` after exit, without blocking. |
| `wait()` | Blocks until exit and returns the cached `ExitStatus`; repeated calls return the same value. |
| `wait_timeout(timeout: Duration)` | Returns `WaitOutcome::Exited(status)` or `WaitOutcome::TimedOut`; a timeout does not kill or consume the child. |
| `terminate()` | Requests termination of the direct child (SIGTERM on POSIX). |
| `kill()` | Forcibly terminates the direct child (SIGKILL on POSIX, `TerminateProcess` on Windows). |
| `kill_tree()` | Terminates the child's POSIX process group or Windows job, including descendants. |
| `send_signal(signal: Signal)` | Sends one POSIX signal to the direct child; on Windows it returns `ProcessError::Unsupported(ProcessStage::Signal)`. |
| `detach()` | Consumes the child and returns `Result<DetachedChild, ProcessError>`. |

The child starts in its own POSIX process group or Windows job. `terminate`,
`kill`, and `send_signal` are no-ops after the exit status is cached;
`kill_tree` still targets the group or job so a direct child that already
exited does not prevent cleanup of remaining descendants.

`DetachedChild` exposes `id`, `try_wait`, `wait`, `wait_timeout`, `terminate`,
`kill`, `kill_tree`, and `send_signal`, but no pipe accessors.

### Drop and detach semantics

`Child` has no user-written destructor; its private core implements `Drop`.
Dropping a `Child`:

1. closes every parent pipe endpoint still owned by the child;
2. if no exit status is cached, terminates the process tree and waits for the
   direct child so no zombie is left;
3. releases runtime handles.

`ChildCore`'s drop never panics; cleanup errors are ignored during unwinding
and normal drop. A failed capture follows the same cleanup path before it
returns its `ProcessError`, so no live child, unclosed pipe, or zombie remains
after a limit, timeout, I/O, or allocation failure.

`detach()` closes the pipe endpoints first, asks the runtime to clear the
Windows job kill-on-close policy (a no-op on POSIX), and transfers the process
state to `DetachedChild`. On success the original child cleanup is suppressed
and the process continues running. On failure the child is cleaned up by the
normal drop path and no handle is transferred.

Dropping a `DetachedChild` releases handles without killing or waiting. On
POSIX the detached process remains a child of the current process, so dropping
a running `DetachedChild` without waiting leaves a zombie until the process is
waited or the current process exits. On Windows the job handle is released
without killing the process.

### Platform differences

- On POSIX, a hosted program ignores `SIGPIPE` at startup so a write to a
  closed child pipe returns `EPIPE` (mapped to `UNEXPECTED_EOF`) instead of
  terminating the parent. Spawned children restore the default `SIGPIPE`
  disposition before `exec`, and other signal dispositions are inherited from
  the parent.
- On POSIX, `terminate` and `send_signal` use signals and `kill_tree` targets
  the child's process group. Wait state distinguishes exit codes and signal
  termination; `core_dumped()` reports the core-dump flag.
- On Windows, every child is created suspended, assigned to a fresh Job Object,
  and then resumed; `kill_tree` terminates the job. `send_signal` returns
  `ProcessError::Unsupported(ProcessStage::Signal)`, `ExitStatus::signal()` is
  always `None`, and `core_dumped()` is always `false`. Process IDs are numeric
  identifiers without POSIX process-group semantics.
- Windows pipe writes for capture use the runtime input pump thread described
  above; POSIX capture uses `poll` writable readiness.

## Status and signal types

- `ProcessId` is `Copy`, `PartialEq`, `Eq`, and formats as its numeric value in
  `Human` and as `ProcessId(n)` in `Developer`.
  `ProcessId::value()` returns the `u32` identifier.
- `ExitCode` wraps a `u32` exit code, is `Copy`, ordered, and provides
  `ExitCode::SUCCESS` (`0`) and `value()`.
- `ExitStatus` stores the cached `Option<ExitCode>`, `Option<Signal>`, and
  core-dumped flag. It provides `success()`, `code()`, `signal()`, and
  `core_dumped()`, and never reads OS wait state again. `Human` formats as
  `exit code 7` or `terminated by SIGTERM (15)`; `Developer` formats as
  `ExitStatus { code: Some(ExitCode(7)), signal: None, core_dumped: false }`.
- `Signal` wraps the POSIX signal number and provides `TERM`, `KILL`, `INT`,
  `HUP`, `QUIT`, `ALRM`, `PIPE`, `USR1`, `USR2`, `CHLD`, `CONT`, `STOP`, and
  `TSTP`. The numeric values of `USR1`, `USR2`, `CHLD`, `CONT`, `STOP`, and
  `TSTP` follow the platform tables (Linux versus Darwin/FreeBSD); `name()`
  returns the conventional name or `"UNKNOWN"`. On Windows the type exists for
  signature stability, but `send_signal` returns `Unsupported` and
  `ExitStatus::signal()` is always `None`.
- `WaitOutcome` is `Copy` and has `Exited(ExitStatus)` and `TimedOut`.

## Errors

`ProcessStage` names where a failure happened: `Setup`, `Spawn`, `Wait`,
`Signal`, `Pipe`, or `Collect`. `StreamKind` names `Stdin`, `Stdout`, or
`Stderr`. `InputField` names `Program`, `Argument`, `EnvironmentName`,
`EnvironmentValue`, or `WorkingDirectory`.

`ProcessError` is `Copy` and has these variants:

| Variant | Meaning |
|---------|---------|
| `InvalidInput(InputError)` | Validation rejected a program, argument, environment, or working-directory input. `stage()` is `Setup`; `kind()` is `INVALID_INPUT`. |
| `Os { stage: ProcessStage, error: Error }` | An operating-system operation failed. `kind()`, `raw_os_error()`, and `io_error()` expose the wrapped [`io::Error`](io.md). |
| `OutputLimitExceeded { stream, limit }` | A captured stream exceeded its per-stream byte limit. `stage()` is `Collect`; `kind()` is `OTHER`. |
| `Timeout { timeout }` | A bounded capture exceeded its deadline. `stage()` is `Collect`; `kind()` is `OTHER`. |
| `StreamAlreadyTaken(StreamKind)` | A pipe stream was already taken from the child. `stage()` is `Collect`; `kind()` is `OTHER`. |
| `Unsupported(ProcessStage)` | The operation is not available on this platform. `stage()` is the supplied stage; `kind()` is `UNSUPPORTED`. |

`ProcessError::stage()`, `kind()`, `raw_os_error()`, and `io_error()` are the
stable accessors. `raw_os_error()` and `io_error()` are `None` for every
variant except `Os`. `ProcessError` implements `Format<Human>`,
`Format<Developer>`, and `core::error::Error`.

Capture reports errors at the stage of the failing step: spawn and input
validation use `Setup`/`Spawn`, pipe reads and writes use `Pipe`, readiness and
limit/timeout/allocation failures use `Collect`, and a wait failure during
capture carries `Wait` when it is an operating-system wait error.

## Examples

Run a command and inspect its exit status:

```seal
match Command::new("/bin/sh").arg("-c").arg("exit 7").status() {
  Result::Ok(status) => {
    if status.success() {
      0
    } else {
      match status.code() {
        Option::Some(code) => code.value() as i32,
        Option::None => 1,
      }
    }
  }
  Result::Err(_) => 1,
}
```

Capture both output streams and feed stdin in one call:

```seal
match Command::new("/bin/sh")
  .arg("-c")
  .arg("cat; printf done >&2")
  .output_with_input("hello\n".as_bytes())
{
  Result::Ok(output) => {
    let stdout = output.stdout();
    let stderr = output.stderr();
    let _ = stdout;
    let _ = stderr;
    output.status().success()
  }
  Result::Err(_) => false,
}
```

Capture with a per-stream limit and a deadline:

```seal
match Command::new("/bin/sh")
  .arg("-c")
  .arg("printf 12345")
  .output_limit(5usize)
  .output_timeout(Duration::from_secs(1))
{
  Result::Ok(output) => output.stdout().len() == 5usize,
  Result::Err(_) => false,
}
```

Consume a piped child and move the captured buffers out:

```seal
match Command::new("/bin/sh")
  .arg("-c")
  .arg("printf out; printf err >&2")
  .stdin_null()
  .stdout_piped()
  .stderr_piped()
  .spawn()
{
  Result::Ok(child) => match child.wait_with_output() {
    Result::Ok(output) => {
      let parts = output.into_parts();
      let status = parts.0;
      let stdout = parts.1;
      let stderr = parts.2;
      let _ = status;
      let _ = stdout;
      let _ = stderr;
      true
    }
    Result::Err(_) => false,
  },
  Result::Err(_) => false,
}
```

Spawn a child with all three pipes, feed stdin, and read both outputs:

```seal
match Command::new("/bin/sh")
  .arg("-c")
  .arg("read line; printf 'out:%s\\n' \"$line\"; printf 'err:%s\\n' \"$line\" >&2")
  .stdin_piped()
  .stdout_piped()
  .stderr_piped()
  .spawn()
{
  Result::Ok(mut child) => {
    let mut stdin = match child.take_stdin() {
      Option::Some(value) => value,
      Option::None => panic("missing stdin pipe"),
    };
    let mut stdout = match child.take_stdout() {
      Option::Some(value) => value,
      Option::None => panic("missing stdout pipe"),
    };
    let mut stderr = match child.take_stderr() {
      Option::Some(value) => value,
      Option::None => panic("missing stderr pipe"),
    };
    let _ = stdin.write_all("hello\n".as_bytes());
    drop(stdin);
    let mut out: Vec<u8> = Vec::new();
    let mut err: Vec<u8> = Vec::new();
    let _ = stdout.read_to_end(&mut out);
    let _ = stderr.read_to_end(&mut err);
    let _ = child.wait();
  }
  Result::Err(_) => {}
}
```

The module does not install signal handlers, manage terminals or jobs, use
pseudo-terminals, or provide uid/gid/priority controls. Those remain outside
its ownership contract.
