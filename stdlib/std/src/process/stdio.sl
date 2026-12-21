//! Standard-stream type states and child pipe endpoints.

module process;

use core::clone::Clone;
use core::io::Error;
use core::io::WriteError;
use core::io::Write;
use core::mem::replace;
use core::option::Option;
use core::result::Result;
use fs::File;
use io::Read;
use sys::STDIO_FILE;
use sys::STDIO_INHERIT;
use sys::STDIO_NULL;
use sys::STDIO_PIPE;

/// Marker: the child inherits the parent's stream.
public struct Inherit {}

impl Copy for Inherit {}

impl Clone for Inherit {
  func clone(self: *Inherit) -> Inherit {
    *self
  }
}

/// Marker: the child stream is connected to the platform null device.
public struct Null {}

impl Copy for Null {}

impl Clone for Null {
  func clone(self: *Null) -> Null {
    *self
  }
}

/// Marker: the parent owns a pipe endpoint for the stream.
public struct Piped {}

impl Copy for Piped {}

impl Clone for Piped {
  func clone(self: *Piped) -> Piped {
    *self
  }
}

/// Marker: the child stream is redirected to an owned `File`.
public struct Redirected {}

impl Copy for Redirected {}

impl Clone for Redirected {
  func clone(self: *Redirected) -> Redirected {
    *self
  }
}

impl<In, Out, Err> Command<In, Out, Err> {
  /// Inherits the parent's standard input for the child.
  public func stdin_inherit(self: Command<In, Out, Err>) -> Command<Inherit, Out, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.stdin_file, Option::None);
    drop(previous);
    core.stdin_mode = STDIO_INHERIT;
    Command { core: core }
  }

  /// Connects the child's standard input to the null device.
  public func stdin_null(self: Command<In, Out, Err>) -> Command<Null, Out, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.stdin_file, Option::None);
    drop(previous);
    core.stdin_mode = STDIO_NULL;
    Command { core: core }
  }

  /// Creates a pipe for the child's standard input.
  public func stdin_piped(self: Command<In, Out, Err>) -> Command<Piped, Out, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.stdin_file, Option::None);
    drop(previous);
    core.stdin_mode = STDIO_PIPE;
    Command { core: core }
  }

  /// Redirects the child's standard input to `file`.
  public func stdin_file(self: Command<In, Out, Err>, file: File) -> Command<Redirected, Out, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.stdin_file, Option::Some(file));
    drop(previous);
    core.stdin_mode = STDIO_FILE;
    Command { core: core }
  }

  /// Inherits the parent's standard output for the child.
  public func stdout_inherit(
    self: Command<In, Out, Err>,
  ) -> Command<In, Inherit, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.stdout_file, Option::None);
    drop(previous);
    core.stdout_mode = STDIO_INHERIT;
    Command { core: core }
  }

  /// Connects the child's standard output to the null device.
  public func stdout_null(self: Command<In, Out, Err>) -> Command<In, Null, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.stdout_file, Option::None);
    drop(previous);
    core.stdout_mode = STDIO_NULL;
    Command { core: core }
  }

  /// Creates a pipe for the child's standard output.
  public func stdout_piped(self: Command<In, Out, Err>) -> Command<In, Piped, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.stdout_file, Option::None);
    drop(previous);
    core.stdout_mode = STDIO_PIPE;
    Command { core: core }
  }

  /// Redirects the child's standard output to `file`.
  public func stdout_file(
    self: Command<In, Out, Err>,
    file: File,
  ) -> Command<In, Redirected, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.stdout_file, Option::Some(file));
    drop(previous);
    core.stdout_mode = STDIO_FILE;
    Command { core: core }
  }

  /// Inherits the parent's standard error for the child.
  public func stderr_inherit(
    self: Command<In, Out, Err>,
  ) -> Command<In, Out, Inherit> {
    let mut core = self.core;
    let previous = replace(&mut core.stderr_file, Option::None);
    drop(previous);
    core.stderr_mode = STDIO_INHERIT;
    Command { core: core }
  }

  /// Connects the child's standard error to the null device.
  public func stderr_null(self: Command<In, Out, Err>) -> Command<In, Out, Null> {
    let mut core = self.core;
    let previous = replace(&mut core.stderr_file, Option::None);
    drop(previous);
    core.stderr_mode = STDIO_NULL;
    Command { core: core }
  }

  /// Creates a pipe for the child's standard error.
  public func stderr_piped(self: Command<In, Out, Err>) -> Command<In, Out, Piped> {
    let mut core = self.core;
    let previous = replace(&mut core.stderr_file, Option::None);
    drop(previous);
    core.stderr_mode = STDIO_PIPE;
    Command { core: core }
  }

  /// Redirects the child's standard error to `file`.
  public func stderr_file(
    self: Command<In, Out, Err>,
    file: File,
  ) -> Command<In, Out, Redirected> {
    let mut core = self.core;
    let previous = replace(&mut core.stderr_file, Option::Some(file));
    drop(previous);
    core.stderr_mode = STDIO_FILE;
    Command { core: core }
  }
}

/// The writing end of a child's standard input pipe.
///
/// The endpoint owns one pipe handle and closes it when dropped.
public struct ChildStdin {
  file: File,
}

impl ChildStdin {
  internal func from_file(file: File) -> ChildStdin {
    ChildStdin { file: file }
  }
}

impl Write for ChildStdin {
  func write(self: *mut ChildStdin, bytes: *[u8]) -> Result<usize, WriteError> {
    match (*self).file.write_bytes(bytes) {
      Result::Ok(count) => Result::Ok(count),
      Result::Err(error) => Result::Err(error.write_error()),
    }
  }

  func flush(self: *mut ChildStdin) -> Result<(), WriteError> {
    Result::Ok(())
  }
}

/// The reading end of a child's standard output pipe.
///
/// The endpoint owns one pipe handle and closes it when dropped.
public struct ChildStdout {
  file: File,
}

impl ChildStdout {
  internal func from_file(file: File) -> ChildStdout {
    ChildStdout { file: file }
  }
}

impl Read for ChildStdout {
  func read(self: *mut ChildStdout, buffer: *mut [u8]) -> Result<usize, Error> {
    (*self).file.read_bytes(buffer)
  }
}

/// The reading end of a child's standard error pipe.
///
/// The endpoint owns one pipe handle and closes it when dropped.
public struct ChildStderr {
  file: File,
}

impl ChildStderr {
  internal func from_file(file: File) -> ChildStderr {
    ChildStderr { file: file }
  }
}

impl Read for ChildStderr {
  func read(self: *mut ChildStderr, buffer: *mut [u8]) -> Result<usize, Error> {
    (*self).file.read_bytes(buffer)
  }
}
