//! Child process guard, detached ownership, waits, signals, and cleanup.

module process;

use core::io::Error;
use core::io::ErrorKind;
use core::mem::forget;
use core::mem::replace;
use core::option::Option;
use core::result::Result;
use fs::File;
use sys::NO_HANDLE;
use sys::WAIT_STATE_EXITED;
use time::Duration;

/// The shared process handle state used by `Child` and `DetachedChild`.
internal struct ProcessState {
  process: u64,
  control: u64,
  pid: u32,
  status: Option<ExitStatus>,
}

/// The owning state of a live child process.
internal struct ChildCore {
  state: ProcessState,
  stdin_pipe: Option<File>,
  stdout_pipe: Option<File>,
  stderr_pipe: Option<File>,
  output_limit: usize,
}

/// An owning handle to a spawned child process.
///
/// `Child` closes its remaining parent pipe endpoints and terminates and reaps
/// a live child when dropped. Use [`detach`](Child::detach) to leave an
/// explicit detached process running.
public struct Child<In, Out, Err> {
  core: ChildCore,
}

/// A detached child whose handle is released without killing or waiting.
///
/// On POSIX the process remains a child of the current process, so dropping a
/// `DetachedChild` without waiting leaves a zombie until the current process
/// exits.
public struct DetachedChild {
  state: ProcessState,
}

func tree_group(process: u64, control: u64) -> u64 {
  if control != 0 {
    control
  } else {
    process
  }
}

func decode_wait(raw: sys::ProcessWaitRaw) -> Result<ExitStatus, ProcessError> {
  if raw.state != WAIT_STATE_EXITED {
    return Result::Err(ProcessError::Os {
      stage: ProcessStage::Wait,
      error: Error::new(ErrorKind::INVALID_DATA, "process wait returned no state"),
    });
  }
  Result::Ok(ExitStatus::from_parts(
    raw.has_exit_code != 0,
    raw.exit_code,
    raw.has_signal != 0,
    raw.signal,
    raw.core_dumped != 0,
  ))
}

func timeout_parts(timeout: Duration) -> (i64, i32) {
  let seconds = timeout.as_secs();
  let clamped: i64 = if seconds > 9_223_372_036_854_775_807u64 {
    9_223_372_036_854_775_807i64
  } else {
    seconds as i64
  };
  (clamped, timeout.subsec_nanos() as i32)
}

impl ProcessState {
  func id(self: *ProcessState) -> ProcessId {
    ProcessId::from_raw((*self).pid)
  }

  func try_wait(
    self: *mut ProcessState,
  ) -> Result<Option<ExitStatus>, ProcessError> {
    match (*self).status {
      Option::Some(status) => { return Result::Ok(Option::Some(status)); }
      Option::None => {}
    }
    let waited = match sys::wait((*self).process, 0, 0) {
      Result::Ok(value) => value,
      Result::Err(error) => {
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Wait,
          error: error,
        });
      }
    };
    match waited {
      Option::Some(raw) => match decode_wait(raw) {
        Result::Ok(status) => {
          (*self).status = Option::Some(status);
          Result::Ok(Option::Some(status))
        }
        Result::Err(error) => Result::Err(error),
      },
      Option::None => Result::Ok(Option::None),
    }
  }

  func wait(self: *mut ProcessState) -> Result<ExitStatus, ProcessError> {
    match (*self).status {
      Option::Some(status) => { return Result::Ok(status); }
      Option::None => {}
    }
    let waited = match sys::wait((*self).process, -1, 0) {
      Result::Ok(value) => value,
      Result::Err(error) => {
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Wait,
          error: error,
        });
      }
    };
    match waited {
      Option::Some(raw) => match decode_wait(raw) {
        Result::Ok(status) => {
          (*self).status = Option::Some(status);
          Result::Ok(status)
        }
        Result::Err(error) => Result::Err(error),
      },
      Option::None => Result::Err(ProcessError::Os {
        stage: ProcessStage::Wait,
        error: Error::new(
          ErrorKind::INVALID_DATA,
          "unbounded process wait reported a timeout",
        ),
      }),
    }
  }

  func wait_timeout(
    self: *mut ProcessState,
    timeout: Duration,
  ) -> Result<WaitOutcome, ProcessError> {
    match (*self).status {
      Option::Some(status) => {
        return Result::Ok(WaitOutcome::Exited(status));
      }
      Option::None => {}
    }
    let parts = timeout_parts(timeout);
    let waited = match sys::wait((*self).process, parts.0, parts.1) {
      Result::Ok(value) => value,
      Result::Err(error) => {
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Wait,
          error: error,
        });
      }
    };
    match waited {
      Option::Some(raw) => match decode_wait(raw) {
        Result::Ok(status) => {
          (*self).status = Option::Some(status);
          Result::Ok(WaitOutcome::Exited(status))
        }
        Result::Err(error) => Result::Err(error),
      },
      Option::None => Result::Ok(WaitOutcome::TimedOut),
    }
  }

  func terminate(self: *mut ProcessState) -> Result<(), ProcessError> {
    if (*self).status.is_some() {
      return Result::Ok(());
    }
    match sys::terminate((*self).process, (*self).control, false) {
      Result::Ok(_) => Result::Ok(()),
      Result::Err(error) => Result::Err(ProcessError::Os {
        stage: ProcessStage::Signal,
        error: error,
      }),
    }
  }

  func kill(self: *mut ProcessState) -> Result<(), ProcessError> {
    if (*self).status.is_some() {
      return Result::Ok(());
    }
    match sys::kill((*self).process, (*self).control, false) {
      Result::Ok(_) => Result::Ok(()),
      Result::Err(error) => Result::Err(ProcessError::Os {
        stage: ProcessStage::Signal,
        error: error,
      }),
    }
  }

  func kill_tree(self: *mut ProcessState) -> Result<(), ProcessError> {
    let group = tree_group((*self).process, (*self).control);
    match sys::kill((*self).process, group, true) {
      Result::Ok(_) => Result::Ok(()),
      Result::Err(error) => Result::Err(ProcessError::Os {
        stage: ProcessStage::Signal,
        error: error,
      }),
    }
  }

  func send_signal(self: *mut ProcessState, signal: Signal) -> Result<(), ProcessError> {
    if (*self).status.is_some() {
      return Result::Ok(());
    }
    match sys::send_signal((*self).process, signal.as_raw()) {
      Result::Ok(_) => Result::Ok(()),
      Result::Err(error) => {
        if error.kind() == ErrorKind::UNSUPPORTED {
          Result::Err(ProcessError::Unsupported(ProcessStage::Signal))
        } else {
          Result::Err(ProcessError::Os {
            stage: ProcessStage::Signal,
            error: error,
          })
        }
      }
    }
  }
}

func pipe_file(handle: u64) -> Option<File> {
  if handle == NO_HANDLE {
    Option::None
  } else {
    Option::Some(File::from_raw_value(handle))
  }
}

func close_pipe_slot(slot: *mut Option<File>) {
  let previous = replace(slot, Option::None);
  drop(previous);
}

func child_core_from_spawned(
  spawned: sys::ProcessSpawned,
  output_limit: usize,
) -> ChildCore {
  ChildCore {
    state: ProcessState {
      process: spawned.process,
      control: spawned.control,
      pid: spawned.pid,
      status: Option::None,
    },
    stdin_pipe: pipe_file(spawned.stdin_handle),
    stdout_pipe: pipe_file(spawned.stdout_handle),
    stderr_pipe: pipe_file(spawned.stderr_handle),
    output_limit: output_limit,
  }
}

impl<In, Out, Err> Child<In, Out, Err> {
  internal func from_spawned(
    spawned: sys::ProcessSpawned,
    output_limit: usize,
  ) -> Child<In, Out, Err> {
    Child { core: child_core_from_spawned(spawned, output_limit) }
  }

  /// Returns the child's process identifier.
  public func id(self: *Child<In, Out, Err>) -> ProcessId {
    (*self).core.state.id()
  }

  /// Observes whether the child exited without blocking.
  public func try_wait(
    self: *mut Child<In, Out, Err>,
  ) -> Result<Option<ExitStatus>, ProcessError> {
    (*self).core.state.try_wait()
  }

  /// Waits for the child to exit and returns its cached status.
  public func wait(
    self: *mut Child<In, Out, Err>,
  ) -> Result<ExitStatus, ProcessError> {
    (*self).core.state.wait()
  }

  /// Waits up to `timeout` for the child to exit without killing it.
  public func wait_timeout(
    self: *mut Child<In, Out, Err>,
    timeout: Duration,
  ) -> Result<WaitOutcome, ProcessError> {
    (*self).core.state.wait_timeout(timeout)
  }

  /// Sends the terminate signal to the direct child.
  public func terminate(
    self: *mut Child<In, Out, Err>,
  ) -> Result<(), ProcessError> {
    (*self).core.state.terminate()
  }

  /// Sends the kill signal to the direct child.
  public func kill(self: *mut Child<In, Out, Err>) -> Result<(), ProcessError> {
    (*self).core.state.kill()
  }

  /// Kills the child's process group or Windows job.
  public func kill_tree(
    self: *mut Child<In, Out, Err>,
  ) -> Result<(), ProcessError> {
    (*self).core.state.kill_tree()
  }

  /// Sends one signal to the direct child on POSIX.
  public func send_signal(
    self: *mut Child<In, Out, Err>,
    signal: Signal,
  ) -> Result<(), ProcessError> {
    (*self).core.state.send_signal(signal)
  }

  /// Consumes the child and transfers its handles to a detached handle.
  ///
  /// Any parent pipe endpoints still owned by the child are closed first.
  /// On Windows the job's kill-on-close policy is cleared before the handles
  /// are transferred. On failure the child is cleaned up by its normal drop
  /// path and no handle is transferred.
  public func detach(
    self: Child<In, Out, Err>,
  ) -> Result<DetachedChild, ProcessError> {
    let mut core = self.core;
    close_pipe_slot(&mut core.stdin_pipe);
    close_pipe_slot(&mut core.stdout_pipe);
    close_pipe_slot(&mut core.stderr_pipe);
    match sys::detach(core.state.process, core.state.control) {
      Result::Ok(_) => {}
      Result::Err(error) => {
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Signal,
          error: error,
        });
      }
    }
    // Pipes are closed and every remaining field is `Copy`; copying the
    // process state transfers ownership to the detached handle, so forgetting
    // the empty child core suppresses the kill-on-drop path and releases no
    // handle twice.
    let state = ProcessState {
      process: core.state.process,
      control: core.state.control,
      pid: core.state.pid,
      status: core.state.status,
    };
    forget(core);
    Result::Ok(DetachedChild { state: state })
  }
}

impl<PipedOut, PipedErr> Child<Piped, PipedOut, PipedErr> {
  /// Takes the parent write end of the stdin pipe.
  ///
  /// The first call returns `Some`; later calls return `None`.
  public func take_stdin(self: *mut Child<Piped, PipedOut, PipedErr>) -> Option<ChildStdin> {
    match replace(&mut (*self).core.stdin_pipe, Option::None) {
      Option::Some(file) => Option::Some(ChildStdin::from_file(file)),
      Option::None => Option::None,
    }
  }
}

impl<PipedIn, PipedErr> Child<PipedIn, Piped, PipedErr> {
  /// Takes the parent read end of the stdout pipe.
  ///
  /// The first call returns `Some`; later calls return `None`.
  public func take_stdout(self: *mut Child<PipedIn, Piped, PipedErr>) -> Option<ChildStdout> {
    match replace(&mut (*self).core.stdout_pipe, Option::None) {
      Option::Some(file) => Option::Some(ChildStdout::from_file(file)),
      Option::None => Option::None,
    }
  }
}

impl<PipedIn, PipedOut> Child<PipedIn, PipedOut, Piped> {
  /// Takes the parent read end of the stderr pipe.
  ///
  /// The first call returns `Some`; later calls return `None`.
  public func take_stderr(self: *mut Child<PipedIn, PipedOut, Piped>) -> Option<ChildStderr> {
    match replace(&mut (*self).core.stderr_pipe, Option::None) {
      Option::Some(file) => Option::Some(ChildStderr::from_file(file)),
      Option::None => Option::None,
    }
  }
}

impl DetachedChild {
  /// Returns the child's process identifier.
  public func id(self: *DetachedChild) -> ProcessId {
    (*self).state.id()
  }

  /// Observes whether the child exited without blocking.
  public func try_wait(
    self: *mut DetachedChild,
  ) -> Result<Option<ExitStatus>, ProcessError> {
    (*self).state.try_wait()
  }

  /// Waits for the child to exit and returns its cached status.
  public func wait(self: *mut DetachedChild) -> Result<ExitStatus, ProcessError> {
    (*self).state.wait()
  }

  /// Waits up to `timeout` for the child to exit without killing it.
  public func wait_timeout(
    self: *mut DetachedChild,
    timeout: Duration,
  ) -> Result<WaitOutcome, ProcessError> {
    (*self).state.wait_timeout(timeout)
  }

  /// Sends the terminate signal to the direct child.
  public func terminate(self: *mut DetachedChild) -> Result<(), ProcessError> {
    (*self).state.terminate()
  }

  /// Sends the kill signal to the direct child.
  public func kill(self: *mut DetachedChild) -> Result<(), ProcessError> {
    (*self).state.kill()
  }

  /// Kills the child's process group or Windows job.
  public func kill_tree(self: *mut DetachedChild) -> Result<(), ProcessError> {
    (*self).state.kill_tree()
  }

  /// Sends one signal to the direct child on POSIX.
  public func send_signal(
    self: *mut DetachedChild,
    signal: Signal,
  ) -> Result<(), ProcessError> {
    (*self).state.send_signal(signal)
  }
}

impl Drop for ChildCore {
  func drop(self: *mut ChildCore) {
    close_pipe_slot(&mut (*self).stdin_pipe);
    close_pipe_slot(&mut (*self).stdout_pipe);
    close_pipe_slot(&mut (*self).stderr_pipe);
    if (*self).state.status.is_none() {
      let process = (*self).state.process;
      let control = (*self).state.control;
      let group = tree_group(process, control);
      match sys::kill(process, group, true) {
        Result::Ok(_) => {}
        Result::Err(_) => {}
      }
      match sys::wait(process, -1, 0) {
        Result::Ok(_) => {}
        Result::Err(_) => {}
      }
    }
    let process = (*self).state.process;
    let control = (*self).state.control;
    match sys::release(process, control, false) {
      Result::Ok(_) => {}
      Result::Err(_) => {}
    }
  }
}

impl Drop for DetachedChild {
  func drop(self: *mut DetachedChild) {
    let process = (*self).state.process;
    let control = (*self).state.control;
    match sys::release(process, control, false) {
      Result::Ok(_) => {}
      Result::Err(_) => {}
    }
  }
}
