# process

`std::process` creates and controls child processes without invoking a shell.
The `Command` builder selects standard-stream modes at compile time, `Child`
owns the spawned handles, and `Drop` performs deterministic cleanup. Process
creation, waiting, signaling, stream I/O, and cleanup report `ProcessError`
values instead of panicking on recoverable failures.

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
| `.output_limit(limit: usize)` | Sets the per-stream capture byte limit used by capture operations. |
| `.spawn()` | Spawns the process and returns `Result<Child<In, Out, Err>, ProcessError>`. |
| `.status()` | Runs the process to completion and returns `Result<ExitStatus, ProcessError>`. All streams inherit the parent's streams; any configured stdio mode or file is ignored. |

Allocation failures in builder methods that copy text or grow an argument or
environment vector panic, as documented on those methods; `*_owned` variants
and `new_owned` avoid the copy. Validation failures and operating-system
failures are returned as typed `ProcessError` values.

### Standard-stream type states

The three marker types are `Inherit`, `Null`, `Piped`, and `Redirected`.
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
and normal drop.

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
| `Unsupported(ProcessStage)` | The operation is not available on this platform. `kind()` is `UNSUPPORTED`. |

`ProcessError::stage()`, `kind()`, `raw_os_error()`, and `io_error()` are the
stable accessors. `raw_os_error()` and `io_error()` are `None` for every
variant except `Os`. `ProcessError` implements `Format<Human>`,
`Format<Developer>`, and `core::error::Error`.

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
