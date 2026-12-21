//! Typed process errors and their presentations.

module process;

use core::clone::Clone;
use core::cmp::Eq;
use core::cmp::PartialEq;
use core::error::Error as CoreError;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::fmt::Sign;
use core::fmt::Spec;
use core::io::Error;
use core::io::ErrorKind;
use core::option::Option;
use core::result::Result;
use time::Duration;

/// The operation that failed while running a process.
public enum ProcessStage {
  /// Command validation or resource preparation before process creation.
  Setup,
  /// Process creation, program resolution, or exec.
  Spawn,
  /// Waiting for the child to exit.
  Wait,
  /// Sending a signal or terminating the process tree.
  Signal,
  /// Reading or writing a child pipe.
  Pipe,
  /// Capturing child output.
  Collect,
}

impl Copy for ProcessStage {}

impl Clone for ProcessStage {
  func clone(self: *ProcessStage) -> ProcessStage {
    *self
  }
}

func stage_code(stage: ProcessStage) -> u8 {
  match stage {
    ProcessStage::Setup => 0,
    ProcessStage::Spawn => 1,
    ProcessStage::Wait => 2,
    ProcessStage::Signal => 3,
    ProcessStage::Pipe => 4,
    ProcessStage::Collect => 5,
  }
}

func stage_name(stage: ProcessStage) -> *str {
  match stage {
    ProcessStage::Setup => "setup",
    ProcessStage::Spawn => "spawn",
    ProcessStage::Wait => "wait",
    ProcessStage::Signal => "signal",
    ProcessStage::Pipe => "pipe",
    ProcessStage::Collect => "collect",
  }
}

func stage_developer(stage: ProcessStage) -> *str {
  match stage {
    ProcessStage::Setup => "ProcessStage::Setup",
    ProcessStage::Spawn => "ProcessStage::Spawn",
    ProcessStage::Wait => "ProcessStage::Wait",
    ProcessStage::Signal => "ProcessStage::Signal",
    ProcessStage::Pipe => "ProcessStage::Pipe",
    ProcessStage::Collect => "ProcessStage::Collect",
  }
}

impl PartialEq for ProcessStage {
  func eq(self: *ProcessStage, other: *ProcessStage) -> bool {
    stage_code(*self) == stage_code(*other)
  }
}

impl Eq for ProcessStage {}

/// One standard stream of a child process.
public enum StreamKind {
  /// Standard input.
  Stdin,
  /// Standard output.
  Stdout,
  /// Standard error.
  Stderr,
}

impl Copy for StreamKind {}

impl Clone for StreamKind {
  func clone(self: *StreamKind) -> StreamKind {
    *self
  }
}

func stream_code(stream: StreamKind) -> u8 {
  match stream {
    StreamKind::Stdin => 0,
    StreamKind::Stdout => 1,
    StreamKind::Stderr => 2,
  }
}

func stream_name(stream: StreamKind) -> *str {
  match stream {
    StreamKind::Stdin => "stdin",
    StreamKind::Stdout => "stdout",
    StreamKind::Stderr => "stderr",
  }
}

func stream_developer(stream: StreamKind) -> *str {
  match stream {
    StreamKind::Stdin => "StreamKind::Stdin",
    StreamKind::Stdout => "StreamKind::Stdout",
    StreamKind::Stderr => "StreamKind::Stderr",
  }
}

impl PartialEq for StreamKind {
  func eq(self: *StreamKind, other: *StreamKind) -> bool {
    stream_code(*self) == stream_code(*other)
  }
}

impl Eq for StreamKind {}

/// One input field rejected before process creation.
public enum InputField {
  /// The program path or name.
  Program,
  /// One argument value.
  Argument,
  /// One environment variable name.
  EnvironmentName,
  /// One environment variable value.
  EnvironmentValue,
  /// The child working directory.
  WorkingDirectory,
}

impl Copy for InputField {}

impl Clone for InputField {
  func clone(self: *InputField) -> InputField {
    *self
  }
}

func input_field_code(field: InputField) -> u8 {
  match field {
    InputField::Program => 0,
    InputField::Argument => 1,
    InputField::EnvironmentName => 2,
    InputField::EnvironmentValue => 3,
    InputField::WorkingDirectory => 4,
  }
}

func input_field_name(field: InputField) -> *str {
  match field {
    InputField::Program => "program",
    InputField::Argument => "argument",
    InputField::EnvironmentName => "environment name",
    InputField::EnvironmentValue => "environment value",
    InputField::WorkingDirectory => "working directory",
  }
}

func input_field_developer(field: InputField) -> *str {
  match field {
    InputField::Program => "InputField::Program",
    InputField::Argument => "InputField::Argument",
    InputField::EnvironmentName => "InputField::EnvironmentName",
    InputField::EnvironmentValue => "InputField::EnvironmentValue",
    InputField::WorkingDirectory => "InputField::WorkingDirectory",
  }
}

impl PartialEq for InputField {
  func eq(self: *InputField, other: *InputField) -> bool {
    input_field_code(*self) == input_field_code(*other)
  }
}

impl Eq for InputField {}

/// Why a process input value was rejected.
public enum InputError {
  /// The program path or name is empty.
  EmptyProgram,
  /// An input contains a zero byte.
  NulByte(InputField),
  /// The input exceeds a platform size limit.
  TooLong,
}

impl Copy for InputError {}

impl Clone for InputError {
  func clone(self: *InputError) -> InputError {
    *self
  }
}

impl PartialEq for InputError {
  func eq(self: *InputError, other: *InputError) -> bool {
    match self {
      InputError::EmptyProgram => match other {
        InputError::EmptyProgram => true,
        _ => false,
      },
      InputError::NulByte(field) => match other {
        InputError::NulByte(other_field) => {
          input_field_code(field) == input_field_code(other_field)
        }
        _ => false,
      },
      InputError::TooLong => match other {
        InputError::TooLong => true,
        _ => false,
      },
    }
  }
}

impl Eq for InputError {}

/// Why a process operation failed.
public enum ProcessError {
  /// A program, argument, environment, or working-directory input is invalid.
  InvalidInput(InputError),
  /// An operating-system operation failed with the existing I/O error map.
  Os { stage: ProcessStage, error: Error },
  /// A captured stream exceeded its configured per-stream byte limit.
  OutputLimitExceeded { stream: StreamKind, limit: usize },
  /// A bounded capture exceeded its deadline.
  Timeout { timeout: Duration },
  /// A pipe stream was already taken from the child.
  StreamAlreadyTaken(StreamKind),
  /// The operation is not available on this platform.
  Unsupported(ProcessStage),
}

impl Copy for ProcessError {}

impl Clone for ProcessError {
  func clone(self: *ProcessError) -> ProcessError {
    *self
  }
}

impl ProcessError {
  /// Returns the operation stage associated with this error.
  public func stage(self: *ProcessError) -> ProcessStage {
    match *self {
      ProcessError::InvalidInput(_) => ProcessStage::Setup,
      ProcessError::Os { stage, error } => {
        let _ = error;
        stage
      }
      ProcessError::OutputLimitExceeded { stream, limit } => {
        let _ = stream;
        let _ = limit;
        ProcessStage::Collect
      }
      ProcessError::Timeout { timeout } => {
        let _ = timeout;
        ProcessStage::Collect
      }
      ProcessError::StreamAlreadyTaken(stream) => {
        let _ = stream;
        ProcessStage::Collect
      }
      ProcessError::Unsupported(stage) => stage,
    }
  }

  /// Returns the stable I/O error kind for this failure.
  public func kind(self: *ProcessError) -> ErrorKind {
    match *self {
      ProcessError::InvalidInput(_) => ErrorKind::INVALID_INPUT,
      ProcessError::Os { stage, error } => {
        let _ = stage;
        let wrapped = error;
        wrapped.kind()
      }
      ProcessError::OutputLimitExceeded { stream, limit } => {
        let _ = stream;
        let _ = limit;
        ErrorKind::OTHER
      }
      ProcessError::Timeout { timeout } => {
        let _ = timeout;
        ErrorKind::OTHER
      }
      ProcessError::StreamAlreadyTaken(stream) => {
        let _ = stream;
        ErrorKind::OTHER
      }
      ProcessError::Unsupported(stage) => {
        let _ = stage;
        ErrorKind::UNSUPPORTED
      }
    }
  }

  /// Returns the raw operating-system code when the failure came from one.
  public func raw_os_error(self: *ProcessError) -> Option<i32> {
    match *self {
      ProcessError::Os { stage, error } => {
        let _ = stage;
        let wrapped = error;
        wrapped.raw_os_error()
      }
      _ => Option::None,
    }
  }

  /// Returns the wrapped I/O error for an operating-system failure.
  public func io_error(self: *ProcessError) -> Option<Error> {
    match *self {
      ProcessError::Os { stage, error } => {
        let _ = stage;
        Option::Some(error)
      }
      _ => Option::None,
    }
  }
}

func error_supports(spec: Spec) -> bool {
  if spec.zero || spec.alternate {
    return false;
  }
  match spec.sign {
    Sign::Default => true,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

func write_input_human(input: InputError, f: *mut Formatter) -> Result<(), FmtError> {
  match input {
    InputError::EmptyProgram => f.text("program path is empty"),
    InputError::NulByte(field) => {
      f.text("zero byte in ")?;
      f.text(input_field_name(field))
    }
    InputError::TooLong => f.text("process input is too long"),
  }
}

func write_input_developer(input: InputError, f: *mut Formatter) -> Result<(), FmtError> {
  match input {
    InputError::EmptyProgram => f.text("InputError::EmptyProgram"),
    InputError::NulByte(field) => {
      f.text("InputError::NulByte(")?;
      f.text(input_field_developer(field))?;
      f.text(")")
    }
    InputError::TooLong => f.text("InputError::TooLong"),
  }
}

func write_timeout_human(timeout: Duration, f: *mut Formatter) -> Result<(), FmtError> {
  f.text("process timed out after ")?;
  let seconds = timeout.as_secs();
  let nanos = timeout.subsec_nanos();
  if seconds != 0 {
    f.unsigned(seconds as u128, 64)?;
    f.text("s")?;
    if nanos != 0 {
      f.text(" ")?;
      f.unsigned(nanos as u128, 32)?;
      f.text("ns")?;
    }
    Result::Ok(())
  } else {
    f.unsigned(nanos as u128, 32)?;
    f.text("ns")
  }
}

func write_timeout_developer(timeout: Duration, f: *mut Formatter) -> Result<(), FmtError> {
  f.text("Duration { seconds: ")?;
  f.unsigned(timeout.as_secs() as u128, 64)?;
  f.text(", nanos: ")?;
  f.unsigned(timeout.subsec_nanos() as u128, 32)?;
  f.text(" }")
}

impl Format<Human> for ProcessError {
  func fmt(self: *ProcessError, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      ProcessError::InvalidInput(input) => write_input_human(input, f),
      ProcessError::Os { stage, error } => {
        f.text(stage_name(stage))?;
        f.text(" failed: ")?;
        f.text(error.message())
      }
      ProcessError::OutputLimitExceeded { stream, limit } => {
        f.text(stream_name(stream))?;
        f.text(" exceeded the ")?;
        f.unsigned(limit as u128, 64)?;
        f.text(" byte output limit")
      }
      ProcessError::Timeout { timeout } => write_timeout_human(timeout, f),
      ProcessError::StreamAlreadyTaken(stream) => {
        f.text(stream_name(stream))?;
        f.text(" stream was already taken")
      }
      ProcessError::Unsupported(stage) => {
        f.text("process operation is not supported during ")?;
        f.text(stage_name(stage))
      }
    }
  }

  func supports(self: *ProcessError, spec: Spec) -> bool {
    error_supports(spec)
  }
}

impl Format<Developer> for ProcessError {
  func fmt(self: *ProcessError, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      ProcessError::InvalidInput(input) => {
        f.text("ProcessError::InvalidInput(")?;
        write_input_developer(input, f)?;
        f.text(")")
      }
      ProcessError::Os { stage, error } => {
        f.text("ProcessError::Os { stage: ")?;
        f.text(stage_developer(stage))?;
        f.text(", error: Error(")?;
        f.debug_text(error.message())?;
        f.text(") }")
      }
      ProcessError::OutputLimitExceeded { stream, limit } => {
        f.text("ProcessError::OutputLimitExceeded { stream: ")?;
        f.text(stream_developer(stream))?;
        f.text(", limit: ")?;
        f.unsigned(limit as u128, 64)?;
        f.text(" }")
      }
      ProcessError::Timeout { timeout } => {
        f.text("ProcessError::Timeout { timeout: ")?;
        write_timeout_developer(timeout, f)?;
        f.text(" }")
      }
      ProcessError::StreamAlreadyTaken(stream) => {
        f.text("ProcessError::StreamAlreadyTaken(")?;
        f.text(stream_developer(stream))?;
        f.text(")")
      }
      ProcessError::Unsupported(stage) => {
        f.text("ProcessError::Unsupported(")?;
        f.text(stage_developer(stage))?;
        f.text(")")
      }
    }
  }

  func supports(self: *ProcessError, spec: Spec) -> bool {
    error_supports(spec)
  }
}

impl<'a> CoreError<'a> for ProcessError {}
