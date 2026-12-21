//! Captured output, the multiplexed capture engine, limits, and timeouts.

module process;

use core::io::Error;
use core::io::ErrorKind;
use core::option::Option;
use core::result::Result;
use fs::File;
use sys::EVENT_EXITED;
use sys::EVENT_STDERR_READABLE;
use sys::EVENT_STDIN_WRITABLE;
use sys::EVENT_STDOUT_READABLE;
use sys::NO_HANDLE;
use sys::STDIO_NULL;
use sys::STDIO_PIPE;
use time::Duration;
use time::Instant;
use vec::Vec;

/// The bounded read chunk for one captured stream.
const CAPTURE_READ_CHUNK: usize = 16_384;

/// The bounded write chunk for one stdin feed step.
///
/// The chunk never exceeds the POSIX pipe atomic-write size, so a blocking
/// write issued after writable readiness completes without stalling the
/// multiplexed loop.
const CAPTURE_WRITE_CHUNK: usize = 4_096;

const CAPTURE_READ_DATA: i32 = 0;
const CAPTURE_READ_CLOSED: i32 = 1;
const CAPTURE_READ_WAIT: i32 = 2;

/// The captured result of a command: exit status, stdout, and stderr.
///
/// `stdout` and `stderr` hold the exact bytes read from the child's pipes. A
/// nonzero exit status is still a successful capture; inspect `status()`.
public struct Output {
  status: ExitStatus,
  stdout: Vec<u8>,
  stderr: Vec<u8>,
}

impl Output {
  /// Returns the child's cached exit status.
  public func status(self: *Output) -> ExitStatus {
    (*self).status
  }

  /// Returns the captured standard-output bytes.
  public func stdout(self: *Output) -> *[u8] {
    (*self).stdout.as_slice()
  }

  /// Returns the captured standard-error bytes.
  public func stderr(self: *Output) -> *[u8] {
    (*self).stderr.as_slice()
  }

  /// Moves the captured standard-output bytes out of the output.
  ///
  /// The standard-error buffer and status are dropped; inspect them before
  /// calling this method when both streams are needed.
  public func into_stdout(self: Output) -> Vec<u8> {
    self.stdout
  }

  /// Moves the captured standard-error bytes out of the output.
  ///
  /// The standard-output buffer and status are dropped; inspect them before
  /// calling this method when both streams are needed.
  public func into_stderr(self: Output) -> Vec<u8> {
    self.stderr
  }

  /// Moves the status and both captured streams out of the output.
  public func into_parts(self: Output) -> (ExitStatus, Vec<u8>, Vec<u8>) {
    (self.status, self.stdout, self.stderr)
  }
}

func capture_oom() -> ProcessError {
  ProcessError::Os {
    stage: ProcessStage::Collect,
    error: Error::from_kind(ErrorKind::OUT_OF_MEMORY),
  }
}

func capture_clock_error() -> ProcessError {
  ProcessError::Os {
    stage: ProcessStage::Collect,
    error: Error::new(ErrorKind::OTHER, "the monotonic clock is unavailable"),
  }
}

func pipe_invalid_data(message: *str) -> ProcessError {
  ProcessError::Os {
    stage: ProcessStage::Pipe,
    error: Error::new(ErrorKind::INVALID_DATA, message),
  }
}

func capture_empty_input() -> *[u8] {
  "".as_bytes()
}

func slot_handle(slot: *Option<File>) -> u64 {
  match slot.as_ref() {
    Option::Some(file) => (*file).raw_value(),
    Option::None => NO_HANDLE,
  }
}

func slice_from(bytes: *[u8], start: usize) -> *[u8] {
  let raw = bytes as *raw [u8];
  let length = raw.len();
  if start >= length {
    return unsafe { raw_view(raw.data().with_len(0)) };
  }
  unsafe { raw_view(raw.data().add(start).with_len(length - start)) }
}

func slice_prefix(bytes: *[u8], maximum: usize) -> *[u8] {
  let raw = bytes as *raw [u8];
  let length = raw.len();
  let take = if length < maximum { length } else { maximum };
  unsafe { raw_view(raw.data().with_len(take)) }
}

@cfg(target.os == "windows")
func capture_start_pump(core: *mut ChildCore, input: *[u8]) -> Result<u64, ProcessError> {
  match (*core).stdin_pipe.as_ref() {
    Option::Some(pipe) => {
      let handle = (*pipe).raw_value();
      match sys::input_start(handle, input) {
        Result::Ok(pump) => Result::Ok(pump),
        Result::Err(error) => Result::Err(ProcessError::Os {
          stage: ProcessStage::Pipe,
          error: error,
        }),
      }
    }
    Option::None => Result::Err(pipe_invalid_data("stdin pipe handle is missing")),
  }
}

@cfg(target.os != "windows")
func capture_start_pump(core: *mut ChildCore, input: *[u8]) -> Result<u64, ProcessError> {
  let _ = core;
  let _ = input;
  Result::Ok(0u64)
}

/// Advances a Windows input pump. When the pump completes, its handle is
/// released and stdin is closed so the child observes end of file.
@cfg(target.os == "windows")
func capture_service_pump(
  core: *mut ChildCore,
  pump: *mut u64,
  use_pump: *mut bool,
) -> Result<(), ProcessError> {
  if !(*use_pump) {
    return Result::Ok(());
  }
  let id = *pump;
  let state = match sys::input_poll(id) {
    Result::Ok(value) => value,
    Result::Err(error) => {
      match sys::input_finish(id, true) {
        Result::Ok(_) => {}
        Result::Err(_) => {}
      }
      *pump = 0;
      *use_pump = false;
      close_pipe_slot(&mut (*core).stdin_pipe);
      return Result::Err(ProcessError::Os {
        stage: ProcessStage::Pipe,
        error: error,
      });
    }
  };
  if state == sys::INPUT_STATE_RUNNING {
    return Result::Ok(());
  }
  let finished = sys::input_finish(id, false);
  *pump = 0;
  *use_pump = false;
  close_pipe_slot(&mut (*core).stdin_pipe);
  match finished {
    Result::Ok(_) => Result::Ok(()),
    Result::Err(error) => Result::Err(ProcessError::Os {
      stage: ProcessStage::Pipe,
      error: error,
    }),
  }
}

@cfg(target.os != "windows")
func capture_service_pump(
  core: *mut ChildCore,
  pump: *mut u64,
  use_pump: *mut bool,
) -> Result<(), ProcessError> {
  let _ = core;
  let _ = pump;
  let _ = use_pump;
  Result::Ok(())
}

/// Reads at most one bounded chunk from `slot` into `dest`.
func capture_read_stream(
  slot: *mut Option<File>,
  dest: *mut Vec<u8>,
  limit: usize,
  stream: StreamKind,
) -> Result<i32, ProcessError> {
  let mut buffer: [u8; CAPTURE_READ_CHUNK] = [0u8; CAPTURE_READ_CHUNK];
  while true {
    let outcome = match (*slot).as_mut() {
      Option::Some(file) => (*file).read_bytes(&mut buffer[..]),
      Option::None => { return Result::Ok(CAPTURE_READ_CLOSED); }
    };
    match outcome {
      Result::Ok(count) => {
        if count == 0 {
          close_pipe_slot(slot);
          return Result::Ok(CAPTURE_READ_CLOSED);
        }
        if count > CAPTURE_READ_CHUNK {
          return Result::Err(pipe_invalid_data(
            "pipe read returned more bytes than requested",
          ));
        }
        let length = (*dest).len();
        let room = if length > limit { 0usize } else { limit - length };
        if count > room {
          return Result::Err(ProcessError::OutputLimitExceeded {
            stream: stream,
            limit: limit,
          });
        }
        match (*dest).try_reserve(count) {
          Result::Ok(_) => {}
          Result::Err(_) => { return Result::Err(capture_oom()); }
        }
        let mut index = 0usize;
        while index < count {
          match (*dest).try_push(buffer[index]) {
            Result::Ok(_) => {}
            Result::Err(_) => { return Result::Err(capture_oom()); }
          }
          index += 1;
        }
        return Result::Ok(CAPTURE_READ_DATA);
      }
      Result::Err(error) => {
        let kind = error.kind();
        if kind == ErrorKind::INTERRUPTED {
          continue;
        }
        if kind == ErrorKind::UNEXPECTED_EOF {
          close_pipe_slot(slot);
          return Result::Ok(CAPTURE_READ_CLOSED);
        }
        if kind == ErrorKind::WOULD_BLOCK {
          return Result::Ok(CAPTURE_READ_WAIT);
        }
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Pipe,
          error: error,
        });
      }
    }
  }
  Result::Ok(CAPTURE_READ_CLOSED)
}

/// Writes at most one bounded chunk of `input` to the stdin pipe.
func capture_write_input(
  slot: *mut Option<File>,
  input: *[u8],
  offset: *mut usize,
  feeding: *mut bool,
) -> Result<(), ProcessError> {
  let start = *offset;
  let remaining = slice_from(input, start);
  if remaining.len() == 0 {
    close_pipe_slot(slot);
    *feeding = false;
    return Result::Ok(());
  }
  let chunk = slice_prefix(remaining, CAPTURE_WRITE_CHUNK);
  let outcome = match (*slot).as_ref() {
    Option::Some(file) => (*file).write_bytes(chunk),
    Option::None => {
      *feeding = false;
      return Result::Ok(());
    }
  };
  match outcome {
    Result::Ok(count) => {
      if count == 0 {
        close_pipe_slot(slot);
        *feeding = false;
        return Result::Ok(());
      }
      if count > chunk.len() {
        return Result::Err(pipe_invalid_data(
          "pipe write reported more bytes than requested",
        ));
      }
      *offset = start + count;
      if *offset >= input.len() {
        close_pipe_slot(slot);
        *feeding = false;
      }
      Result::Ok(())
    }
    Result::Err(error) => {
      let kind = error.kind();
      if kind == ErrorKind::INTERRUPTED || kind == ErrorKind::WOULD_BLOCK {
        return Result::Ok(());
      }
      if kind == ErrorKind::UNEXPECTED_EOF {
        close_pipe_slot(slot);
        *feeding = false;
        return Result::Ok(());
      }
      Result::Err(ProcessError::Os {
        stage: ProcessStage::Pipe,
        error: error,
      })
    }
  }
}

/// Drains bytes immediately buffered in the pipes after the direct child
/// exited. It never waits for EOF, so a descendant that keeps a pipe open
/// cannot hang the caller.
func capture_drain(
  core: *mut ChildCore,
  stdout_data: *mut Vec<u8>,
  stderr_data: *mut Vec<u8>,
) -> Result<(), ProcessError> {
  let limit = (*core).output_limit;
  while true {
    if (*core).stdout_pipe.is_none() && (*core).stderr_pipe.is_none() {
      return Result::Ok(());
    }
    let stdout_handle = slot_handle(&(*core).stdout_pipe);
    let stderr_handle = slot_handle(&(*core).stderr_pipe);
    let observed = match sys::ready(
      0u64,
      NO_HANDLE,
      stdout_handle,
      stderr_handle,
      false,
      0,
      0,
    ) {
      Result::Ok(value) => value,
      Result::Err(error) => {
        if error.kind() == ErrorKind::INTERRUPTED {
          continue;
        }
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Collect,
          error: error,
        });
      }
    };
    match observed {
      Option::None => { return Result::Ok(()); }
      Option::Some(events) => {
        let mut progressed = false;
        if (events & EVENT_STDOUT_READABLE) != 0 && (*core).stdout_pipe.is_some() {
          match capture_read_stream(
            &mut (*core).stdout_pipe,
            stdout_data,
            limit,
            StreamKind::Stdout,
          ) {
            Result::Ok(outcome) => {
              if outcome != CAPTURE_READ_WAIT {
                progressed = true;
              }
            }
            Result::Err(error) => { return Result::Err(error); }
          }
        }
        if (events & EVENT_STDERR_READABLE) != 0 && (*core).stderr_pipe.is_some() {
          match capture_read_stream(
            &mut (*core).stderr_pipe,
            stderr_data,
            limit,
            StreamKind::Stderr,
          ) {
            Result::Ok(outcome) => {
              if outcome != CAPTURE_READ_WAIT {
                progressed = true;
              }
            }
            Result::Err(error) => { return Result::Err(error); }
          }
        }
        if !progressed {
          return Result::Ok(());
        }
      }
    }
  }
  Result::Ok(())
}

func capture_status(core: *mut ChildCore) -> Result<ExitStatus, ProcessError> {
  match (*core).state.status {
    Option::Some(status) => Result::Ok(status),
    Option::None => Result::Err(ProcessError::Os {
      stage: ProcessStage::Collect,
      error: Error::new(ErrorKind::INVALID_DATA, "capture finished without a status"),
    }),
  }
}

func capture_remaining(
  timeout: Option<Duration>,
  start: Option<Instant>,
) -> Result<(Duration, bool), ProcessError> {
  match timeout {
    Option::Some(budget) => {
      let start_instant = match start {
        Option::Some(value) => value,
        Option::None => { return Result::Err(capture_clock_error()); }
      };
      let now_instant = match Instant::try_now() {
        Result::Ok(value) => value,
        Result::Err(_) => { return Result::Err(capture_clock_error()); }
      };
      let elapsed = match now_instant.checked_duration_since(start_instant) {
        Option::Some(value) => value,
        Option::None => Duration::zero(),
      };
      let remaining = budget.saturating_sub(elapsed);
      Result::Ok((remaining, remaining.is_zero()))
    }
    Option::None => Result::Ok((Duration::zero(), false)),
  }
}

func capture_body(
  core: *mut ChildCore,
  input: *[u8],
  feed_input: bool,
  pump: *mut u64,
  use_pump: *mut bool,
  timeout: Option<Duration>,
  stdout_data: *mut Vec<u8>,
  stderr_data: *mut Vec<u8>,
) -> Result<ExitStatus, ProcessError> {
  if (*core).state.status.is_some() {
    if !(*use_pump) {
      close_pipe_slot(&mut (*core).stdin_pipe);
    }
    match capture_drain(core, stdout_data, stderr_data) {
      Result::Ok(_) => {}
      Result::Err(error) => { return Result::Err(error); }
    }
    return capture_status(core);
  }
  let mut start: Option<Instant> = Option::None;
  match timeout {
    Option::Some(_) => {
      match Instant::try_now() {
        Result::Ok(value) => { start = Option::Some(value); }
        Result::Err(_) => { return Result::Err(capture_clock_error()); }
      }
    }
    Option::None => {}
  }
  let mut feeding = feed_input && !(*use_pump) && (*core).stdin_pipe.is_some();
  let limit = (*core).output_limit;
  let mut input_offset = 0usize;
  while true {
    match capture_service_pump(core, pump, use_pump) {
      Result::Ok(_) => {}
      Result::Err(error) => { return Result::Err(error); }
    }
    let mut wait_seconds: i64 = -1;
    let mut wait_nanos: i32 = 0;
    let mut expired = false;
    match timeout {
      Option::Some(_) => {
        let state = match capture_remaining(timeout, start) {
          Result::Ok(value) => value,
          Result::Err(error) => { return Result::Err(error); }
        };
        let remaining = state.0;
        expired = state.1;
        let parts = timeout_parts(remaining);
        wait_seconds = parts.0;
        wait_nanos = parts.1;
        if (*use_pump) && !expired &&
            (remaining.as_secs() > 0u64 || remaining.subsec_nanos() > 20_000_000u32) {
          wait_seconds = 0;
          wait_nanos = 20_000_000;
        }
      }
      Option::None => {
        if *use_pump {
          wait_seconds = 0;
          wait_nanos = 20_000_000;
        }
      }
    }
    let stdout_handle = slot_handle(&(*core).stdout_pipe);
    let stderr_handle = slot_handle(&(*core).stderr_pipe);
    let stdin_watch = feeding && (*core).stdin_pipe.is_some();
    let stdin_handle = if stdin_watch {
      slot_handle(&(*core).stdin_pipe)
    } else {
      NO_HANDLE
    };
    let observed = match sys::ready(
      (*core).state.process,
      stdin_handle,
      stdout_handle,
      stderr_handle,
      stdin_watch,
      wait_seconds,
      wait_nanos,
    ) {
      Result::Ok(value) => value,
      Result::Err(error) => {
        if error.kind() == ErrorKind::INTERRUPTED {
          continue;
        }
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Collect,
          error: error,
        });
      }
    };
    match observed {
      Option::None => {
        match timeout {
          Option::Some(budget) => {
            if *use_pump {
              let state = match capture_remaining(timeout, start) {
                Result::Ok(value) => value,
                Result::Err(error) => { return Result::Err(error); }
              };
              if !state.1 {
                continue;
              }
            }
            return Result::Err(ProcessError::Timeout { timeout: budget });
          }
          Option::None => {
            if *use_pump {
              continue;
            }
            return Result::Err(ProcessError::Os {
              stage: ProcessStage::Collect,
              error: Error::new(
                ErrorKind::INVALID_DATA,
                "unbounded capture reported a timeout",
              ),
            });
          }
        }
      }
      Option::Some(events) => {
        if (events & EVENT_EXITED) != 0 {
          match (*core).state.wait() {
            Result::Ok(_) => {}
            Result::Err(error) => { return Result::Err(error); }
          }
          if !(*use_pump) {
            close_pipe_slot(&mut (*core).stdin_pipe);
          }
          match capture_drain(core, stdout_data, stderr_data) {
            Result::Ok(_) => {}
            Result::Err(error) => { return Result::Err(error); }
          }
          return capture_status(core);
        }
        if (events & EVENT_STDOUT_READABLE) != 0 && (*core).stdout_pipe.is_some() {
          match capture_read_stream(
            &mut (*core).stdout_pipe,
            stdout_data,
            limit,
            StreamKind::Stdout,
          ) {
            Result::Ok(_) => {}
            Result::Err(error) => { return Result::Err(error); }
          }
        }
        if (events & EVENT_STDERR_READABLE) != 0 && (*core).stderr_pipe.is_some() {
          match capture_read_stream(
            &mut (*core).stderr_pipe,
            stderr_data,
            limit,
            StreamKind::Stderr,
          ) {
            Result::Ok(_) => {}
            Result::Err(error) => { return Result::Err(error); }
          }
        }
        if stdin_watch && (events & EVENT_STDIN_WRITABLE) != 0 {
          match capture_write_input(
            &mut (*core).stdin_pipe,
            input,
            &mut input_offset,
            &mut feeding,
          ) {
            Result::Ok(_) => {}
            Result::Err(error) => { return Result::Err(error); }
          }
        }
      }
    }
  }
  Result::Err(pipe_invalid_data("capture loop ended unexpectedly"))
}

/// Runs the multiplexed capture over one owned child core.
///
/// On every error path `core` is dropped after the pumps are stopped, which
/// closes all streams, kills the process tree, and reaps the direct child.
internal func capture(
  core_in: ChildCore,
  input: *[u8],
  feed_input: bool,
  timeout: Option<Duration>,
) -> Result<Output, ProcessError> {
  let mut core = core_in;
  let mut stdout_data: Vec<u8> = Vec::new();
  let mut stderr_data: Vec<u8> = Vec::new();
  let mut pump: u64 = 0;
  let mut use_pump = false;
  if feed_input {
    if input.len() == 0 {
      close_pipe_slot(&mut core.stdin_pipe);
    } else {
      match capture_start_pump(&mut core, input) {
        Result::Ok(id) => {
          pump = id;
          use_pump = id != 0;
        }
        Result::Err(error) => { return Result::Err(error); }
      }
    }
  }
  let outcome = capture_body(
    &mut core,
    input,
    feed_input,
    &mut pump,
    &mut use_pump,
    timeout,
    &mut stdout_data,
    &mut stderr_data,
  );
  let mut pump_error: Option<Error> = Option::None;
  if use_pump {
    // Stop and join the pump before the stdin handle is closed or the process
    // tree is killed by the core drop path.
    match sys::input_finish(pump, true) {
      Result::Ok(_) => {}
      Result::Err(error) => { pump_error = Option::Some(error); }
    }
    close_pipe_slot(&mut core.stdin_pipe);
  }
  match outcome {
    Result::Ok(status) => match pump_error {
      Option::Some(error) => Result::Err(ProcessError::Os {
        stage: ProcessStage::Pipe,
        error: error,
      }),
      Option::None => Result::Ok(Output {
        status: status,
        stdout: stdout_data,
        stderr: stderr_data,
      }),
    },
    Result::Err(error) => Result::Err(error),
  }
}

func run_capture(
  core: CommandCore,
  stdin_mode: u32,
  input: *[u8],
  feed_input: bool,
  timeout: Option<Duration>,
) -> Result<Output, ProcessError> {
  let limit = core.output_limit;
  let spawned = match spawn_raw(
    &core,
    stdin_mode,
    NO_HANDLE,
    STDIO_PIPE,
    NO_HANDLE,
    STDIO_PIPE,
    NO_HANDLE,
  ) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(error); }
  };
  let child_core = child_core_from_spawned(spawned, limit);
  capture(child_core, input, feed_input, timeout)
}

func wait_capture(
  core_in: ChildCore,
  timeout: Option<Duration>,
) -> Result<Output, ProcessError> {
  let mut core = core_in;
  if core.stdout_pipe.is_none() {
    return Result::Err(ProcessError::StreamAlreadyTaken(StreamKind::Stdout));
  }
  if core.stderr_pipe.is_none() {
    return Result::Err(ProcessError::StreamAlreadyTaken(StreamKind::Stderr));
  }
  close_pipe_slot(&mut core.stdin_pipe);
  capture(core, capture_empty_input(), false, timeout)
}

impl<In, Out, Err> Command<In, Out, Err> {
  /// Runs the command with null stdin and piped stdout/stderr and captures
  /// both output streams.
  ///
  /// Any configured stdio mode or redirected file is ignored. The command's
  /// `output_limit` applies per stream.
  public func output(self: Command<In, Out, Err>) -> Result<Output, ProcessError> {
    run_capture(
      self.core,
      STDIO_NULL,
      capture_empty_input(),
      false,
      Option::None,
    )
  }

  /// Runs the command with piped stdin, stdout, and stderr, writes `input` to
  /// stdin, closes stdin, and captures both outputs.
  public func output_with_input(
    self: Command<In, Out, Err>,
    input: *[u8],
  ) -> Result<Output, ProcessError> {
    run_capture(self.core, STDIO_PIPE, input, true, Option::None)
  }

  /// Runs the command like `output` with a capture deadline.
  ///
  /// When the deadline expires the process tree is killed and the direct child
  /// is reaped before `ProcessError::Timeout` is returned.
  public func output_timeout(
    self: Command<In, Out, Err>,
    timeout: Duration,
  ) -> Result<Output, ProcessError> {
    run_capture(
      self.core,
      STDIO_NULL,
      capture_empty_input(),
      false,
      Option::Some(timeout),
    )
  }

  /// Runs the command like `output_with_input` with a capture deadline.
  public func output_with_input_timeout(
    self: Command<In, Out, Err>,
    input: *[u8],
    timeout: Duration,
  ) -> Result<Output, ProcessError> {
    run_capture(self.core, STDIO_PIPE, input, true, Option::Some(timeout))
  }
}

impl<In> Child<In, Piped, Piped> {
  /// Consumes the child, captures its piped stdout and stderr, and returns
  /// the output together with its exit status.
  ///
  /// A stdout or stderr stream that was already taken returns
  /// `ProcessError::StreamAlreadyTaken` after cleaning up the child. A stdin
  /// still owned by the child is closed so the child sees end of file.
  public func wait_with_output(
    self: Child<In, Piped, Piped>,
  ) -> Result<Output, ProcessError> {
    wait_capture(self.core, Option::None)
  }

  /// Consumes the child and captures its output with a deadline.
  public func wait_with_output_timeout(
    self: Child<In, Piped, Piped>,
    timeout: Duration,
  ) -> Result<Output, ProcessError> {
    wait_capture(self.core, Option::Some(timeout))
  }
}
