//! Process identifiers, exit statuses, signals, and wait outcomes.

module process;

use core::clone::Clone;
use core::cmp::Eq;
use core::cmp::Ord;
use core::cmp::Ordering;
use core::cmp::PartialEq;
use core::cmp::PartialOrd;
use core::fmt::Developer;
use core::fmt::Error as FmtError;
use core::fmt::Format;
use core::fmt::Formatter;
use core::fmt::Human;
use core::fmt::Sign;
use core::fmt::Spec;
use core::option::Option;
use core::result::Result;

func status_supports(spec: Spec) -> bool {
  if spec.zero || spec.alternate {
    return false;
  }
  match spec.sign {
    Sign::Default => true,
    Sign::Plus => false,
    Sign::Space => false,
  }
}

/// The operating-system process identifier of a child.
///
/// The value is `Copy` and equality compares the numeric identifier.
public struct ProcessId {
  raw: u32,
}

impl Copy for ProcessId {}

impl Clone for ProcessId {
  func clone(self: *ProcessId) -> ProcessId {
    *self
  }
}

impl PartialEq for ProcessId {
  func eq(self: *ProcessId, other: *ProcessId) -> bool {
    (*self).raw == (*other).raw
  }
}

impl Eq for ProcessId {}

impl ProcessId {
  internal func from_raw(raw: u32) -> ProcessId {
    ProcessId { raw: raw }
  }

  /// Returns the numeric process identifier.
  public func value(self: *ProcessId) -> u32 {
    (*self).raw
  }
}

impl Format<Human> for ProcessId {
  func fmt(self: *ProcessId, f: *mut Formatter) -> Result<(), FmtError> {
    f.unsigned((*self).raw as u128, 32)
  }

  func supports(self: *ProcessId, spec: Spec) -> bool {
    status_supports(spec)
  }
}

impl Format<Developer> for ProcessId {
  func fmt(self: *ProcessId, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("ProcessId(")?;
    f.unsigned((*self).raw as u128, 32)?;
    f.text(")")
  }

  func supports(self: *ProcessId, spec: Spec) -> bool {
    status_supports(spec)
  }
}

/// The exit code reported by a normally terminated child.
public struct ExitCode {
  raw: u32,
}

impl Copy for ExitCode {}

impl Clone for ExitCode {
  func clone(self: *ExitCode) -> ExitCode {
    *self
  }
}

impl PartialEq for ExitCode {
  func eq(self: *ExitCode, other: *ExitCode) -> bool {
    (*self).raw == (*other).raw
  }
}

impl Eq for ExitCode {}

impl PartialOrd for ExitCode {
  func partial_cmp(self: *ExitCode, other: *ExitCode) -> Option<Ordering> {
    Option::Some(self.cmp(other))
  }
}

impl Ord for ExitCode {
  func cmp(self: *ExitCode, other: *ExitCode) -> Ordering {
    if (*self).raw < (*other).raw {
      Ordering::Less
    } else if (*self).raw > (*other).raw {
      Ordering::Greater
    } else {
      Ordering::Equal
    }
  }
}

impl ExitCode {
  /// The conventional successful exit code, zero.
  const SUCCESS: ExitCode = ExitCode { raw: 0 };

  internal func from_raw(raw: u32) -> ExitCode {
    ExitCode { raw: raw }
  }

  /// Returns the numeric exit code.
  public func value(self: *ExitCode) -> u32 {
    (*self).raw
  }
}

impl Format<Human> for ExitCode {
  func fmt(self: *ExitCode, f: *mut Formatter) -> Result<(), FmtError> {
    f.unsigned((*self).raw as u128, 32)
  }

  func supports(self: *ExitCode, spec: Spec) -> bool {
    status_supports(spec)
  }
}

impl Format<Developer> for ExitCode {
  func fmt(self: *ExitCode, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("ExitCode(")?;
    f.unsigned((*self).raw as u128, 32)?;
    f.text(")")
  }

  func supports(self: *ExitCode, spec: Spec) -> bool {
    status_supports(spec)
  }
}

/// A POSIX signal number.
///
/// On Windows the type exists for signature stability, but `send_signal`
/// reports `Unsupported` and `ExitStatus::signal` is always `None`.
public struct Signal {
  raw: i32,
}

impl Copy for Signal {}

impl Clone for Signal {
  func clone(self: *Signal) -> Signal {
    *self
  }
}

impl PartialEq for Signal {
  func eq(self: *Signal, other: *Signal) -> bool {
    (*self).raw == (*other).raw
  }
}

impl Eq for Signal {}

impl Signal {
  /// Termination request (`SIGTERM`).
  const TERM: Signal = Signal { raw: 15 };
  /// Forced termination (`SIGKILL`).
  const KILL: Signal = Signal { raw: 9 };
  /// Interrupt (`SIGINT`).
  const INT: Signal = Signal { raw: 2 };
  /// Terminal hangup (`SIGHUP`).
  const HUP: Signal = Signal { raw: 1 };
  /// Quit (`SIGQUIT`).
  const QUIT: Signal = Signal { raw: 3 };
  /// Alarm timer (`SIGALRM`).
  const ALRM: Signal = Signal { raw: 14 };
  /// Broken pipe (`SIGPIPE`).
  const PIPE: Signal = Signal { raw: 13 };

  internal func from_raw(raw: i32) -> Signal {
    Signal { raw: raw }
  }

  /// Returns the POSIX signal number.
  public func as_raw(self: *Signal) -> i32 {
    (*self).raw
  }

  /// Returns the conventional name, or `"UNKNOWN"` for an unnamed number.
  public func name(self: *Signal) -> *str {
    signal_name_raw((*self).raw)
  }
}

@cfg(target.os == "darwin" || target.os == "freebsd")
func signal_name_raw(raw: i32) -> *str {
  match raw {
    1 => "SIGHUP",
    2 => "SIGINT",
    3 => "SIGQUIT",
    9 => "SIGKILL",
    13 => "SIGPIPE",
    14 => "SIGALRM",
    15 => "SIGTERM",
    17 => "SIGSTOP",
    18 => "SIGTSTP",
    19 => "SIGCONT",
    20 => "SIGCHLD",
    30 => "SIGUSR1",
    31 => "SIGUSR2",
    _ => "UNKNOWN",
  }
}

@cfg(target.os != "darwin" && target.os != "freebsd")
func signal_name_raw(raw: i32) -> *str {
  match raw {
    1 => "SIGHUP",
    2 => "SIGINT",
    3 => "SIGQUIT",
    9 => "SIGKILL",
    10 => "SIGUSR1",
    12 => "SIGUSR2",
    13 => "SIGPIPE",
    14 => "SIGALRM",
    15 => "SIGTERM",
    17 => "SIGCHLD",
    18 => "SIGCONT",
    19 => "SIGSTOP",
    20 => "SIGTSTP",
    _ => "UNKNOWN",
  }
}

@cfg(target.os == "darwin" || target.os == "freebsd")
impl Signal {
  /// User-defined signal 1 (`SIGUSR1`).
  const USR1: Signal = Signal { raw: 30 };
  /// User-defined signal 2 (`SIGUSR2`).
  const USR2: Signal = Signal { raw: 31 };
  /// Child status change (`SIGCHLD`).
  const CHLD: Signal = Signal { raw: 20 };
  /// Continue (`SIGCONT`).
  const CONT: Signal = Signal { raw: 19 };
  /// Stop (`SIGSTOP`).
  const STOP: Signal = Signal { raw: 17 };
  /// Terminal stop (`SIGTSTP`).
  const TSTP: Signal = Signal { raw: 18 };
}

@cfg(target.os != "darwin" && target.os != "freebsd")
impl Signal {
  /// User-defined signal 1 (`SIGUSR1`).
  const USR1: Signal = Signal { raw: 10 };
  /// User-defined signal 2 (`SIGUSR2`).
  const USR2: Signal = Signal { raw: 12 };
  /// Child status change (`SIGCHLD`).
  const CHLD: Signal = Signal { raw: 17 };
  /// Continue (`SIGCONT`).
  const CONT: Signal = Signal { raw: 18 };
  /// Stop (`SIGSTOP`).
  const STOP: Signal = Signal { raw: 19 };
  /// Terminal stop (`SIGTSTP`).
  const TSTP: Signal = Signal { raw: 20 };
}

impl Format<Human> for Signal {
  func fmt(self: *Signal, f: *mut Formatter) -> Result<(), FmtError> {
    let name = self.name();
    if name == "UNKNOWN" {
      f.text("signal ")?;
      f.integer((*self).raw as i128, 32)
    } else {
      f.text(name)
    }
  }

  func supports(self: *Signal, spec: Spec) -> bool {
    status_supports(spec)
  }
}

impl Format<Developer> for Signal {
  func fmt(self: *Signal, f: *mut Formatter) -> Result<(), FmtError> {
    f.text("Signal(")?;
    f.integer((*self).raw as i128, 32)?;
    f.text(")")
  }

  func supports(self: *Signal, spec: Spec) -> bool {
    status_supports(spec)
  }
}

/// The normalized status of a child that exited.
///
/// The value stores the cached result observed from the operating system and
/// never reads wait state again.
public struct ExitStatus {
  code: Option<ExitCode>,
  signal: Option<Signal>,
  core_dumped: bool,
}

impl Copy for ExitStatus {}

impl Clone for ExitStatus {
  func clone(self: *ExitStatus) -> ExitStatus {
    *self
  }
}

impl PartialEq for ExitStatus {
  func eq(self: *ExitStatus, other: *ExitStatus) -> bool {
    if (*self).core_dumped != (*other).core_dumped {
      return false;
    }
    let code_equal = match (*self).code {
      Option::Some(left) => match (*other).code {
        Option::Some(right) => left == right,
        Option::None => false,
      },
      Option::None => match (*other).code {
        Option::Some(_) => false,
        Option::None => true,
      },
    };
    if !code_equal {
      return false;
    }
    match (*self).signal {
      Option::Some(left) => match (*other).signal {
        Option::Some(right) => left == right,
        Option::None => false,
      },
      Option::None => match (*other).signal {
        Option::Some(_) => false,
        Option::None => true,
      },
    }
  }
}

impl Eq for ExitStatus {}

impl ExitStatus {
  internal func from_parts(
    has_exit_code: bool,
    exit_code: u32,
    has_signal: bool,
    signal: u32,
    core_dumped: bool,
  ) -> ExitStatus {
    ExitStatus {
      code: if has_exit_code {
        Option::Some(ExitCode::from_raw(exit_code))
      } else {
        Option::None
      },
      signal: if has_signal {
        Option::Some(Signal::from_raw(signal as i32))
      } else {
        Option::None
      },
      core_dumped: core_dumped,
    }
  }

  /// Reports whether the child exited normally with code zero.
  public func success(self: *ExitStatus) -> bool {
    match (*self).signal {
      Option::Some(_) => false,
      Option::None => match (*self).code {
        Option::Some(code) => code.value() == ExitCode::SUCCESS.value(),
        Option::None => false,
      },
    }
  }

  /// Returns the exit code for a normal exit.
  public func code(self: *ExitStatus) -> Option<ExitCode> {
    (*self).code
  }

  /// Returns the termination signal on POSIX, or `None` on normal exit.
  public func signal(self: *ExitStatus) -> Option<Signal> {
    (*self).signal
  }

  /// Reports whether the platform observed a core dump.
  public func core_dumped(self: *ExitStatus) -> bool {
    (*self).core_dumped
  }
}

func write_exit_status_human(status: ExitStatus, f: *mut Formatter) -> Result<(), FmtError> {
  match status.code {
    Option::Some(code) => {
      f.text("exit code ")?;
      f.unsigned(code.value() as u128, 32)?;
    }
    Option::None => {}
  }
  match status.signal {
    Option::Some(signal) => {
      if status.code.is_some() {
        f.text(", ")?;
      }
      f.text("terminated by ")?;
      f.text(signal.name())?;
      f.text(" (")?;
      f.integer(signal.as_raw() as i128, 32)?;
      f.text(")")?;
    }
    Option::None => {}
  }
  if status.code.is_none() && status.signal.is_none() {
    f.text("unknown exit status")?;
  }
  if status.core_dumped {
    f.text(" (core dumped)")?;
  }
  Result::Ok(())
}

func write_exit_status_developer(status: ExitStatus, f: *mut Formatter) -> Result<(), FmtError> {
  f.text("ExitStatus { code: ")?;
  match status.code {
    Option::Some(code) => {
      f.text("Some(ExitCode(")?;
      f.unsigned(code.value() as u128, 32)?;
      f.text("))")?;
    }
    Option::None => f.text("None")?,
  }
  f.text(", signal: ")?;
  match status.signal {
    Option::Some(signal) => {
      f.text("Some(Signal(")?;
      f.integer(signal.as_raw() as i128, 32)?;
      f.text("))")?;
    }
    Option::None => f.text("None")?,
  }
  f.text(", core_dumped: ")?;
  f.boolean(status.core_dumped)?;
  f.text(" }")
}

impl Format<Human> for ExitStatus {
  func fmt(self: *ExitStatus, f: *mut Formatter) -> Result<(), FmtError> {
    write_exit_status_human(*self, f)
  }

  func supports(self: *ExitStatus, spec: Spec) -> bool {
    status_supports(spec)
  }
}

impl Format<Developer> for ExitStatus {
  func fmt(self: *ExitStatus, f: *mut Formatter) -> Result<(), FmtError> {
    write_exit_status_developer(*self, f)
  }

  func supports(self: *ExitStatus, spec: Spec) -> bool {
    status_supports(spec)
  }
}

/// The result of a bounded wait.
public enum WaitOutcome {
  /// The child exited and its status is cached.
  Exited(ExitStatus),
  /// The deadline expired while the child was still running.
  TimedOut,
}

impl Copy for WaitOutcome {}

impl Clone for WaitOutcome {
  func clone(self: *WaitOutcome) -> WaitOutcome {
    *self
  }
}

impl PartialEq for WaitOutcome {
  func eq(self: *WaitOutcome, other: *WaitOutcome) -> bool {
    match self {
      WaitOutcome::Exited(status) => match other {
        WaitOutcome::Exited(other_status) => status == other_status,
        WaitOutcome::TimedOut => false,
      },
      WaitOutcome::TimedOut => match other {
        WaitOutcome::Exited(_) => false,
        WaitOutcome::TimedOut => true,
      },
    }
  }
}

impl Eq for WaitOutcome {}

impl Format<Human> for WaitOutcome {
  func fmt(self: *WaitOutcome, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      WaitOutcome::Exited(status) => {
        f.text("exited (")?;
        write_exit_status_human(status, f)?;
        f.text(")")
      }
      WaitOutcome::TimedOut => f.text("timed out"),
    }
  }

  func supports(self: *WaitOutcome, spec: Spec) -> bool {
    status_supports(spec)
  }
}

impl Format<Developer> for WaitOutcome {
  func fmt(self: *WaitOutcome, f: *mut Formatter) -> Result<(), FmtError> {
    match self {
      WaitOutcome::Exited(status) => {
        f.text("WaitOutcome::Exited(")?;
        write_exit_status_developer(status, f)?;
        f.text(")")
      }
      WaitOutcome::TimedOut => f.text("WaitOutcome::TimedOut"),
    }
  }

  func supports(self: *WaitOutcome, spec: Spec) -> bool {
    status_supports(spec)
  }
}
