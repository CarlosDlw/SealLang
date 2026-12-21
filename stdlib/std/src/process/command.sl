//! The `Command` builder and its private core state.

module process;

use core::io::Error;
use core::io::ErrorKind;
use core::mem::replace;
use core::option::Option;
use core::result::Result;
use ffi::OsStr;
use ffi::OsString;
use fs::File;
use path::Path;
use sys::ENV_REMOVE;
use sys::ENV_SET;
use sys::EnvOp;
use sys::NO_HANDLE;
use sys::STDIO_INHERIT;
use vec::Vec;

/// The default per-stream byte limit for capture.
public const DEFAULT_OUTPUT_LIMIT: usize = 16_777_216;

/// The private builder state shared by every stdio type state.
internal struct CommandCore {
  program: OsString,
  arguments: Vec<OsString>,
  environment: Vec<EnvOp>,
  env_inherit: bool,
  cwd: Option<OsString>,
  stdin_mode: u32,
  stdin_file: Option<File>,
  stdout_mode: u32,
  stdout_file: Option<File>,
  stderr_mode: u32,
  stderr_file: Option<File>,
  output_limit: usize,
}

/// A process command builder with stdio type states.
///
/// `Command<In, Out, Err>` starts as `Command<Inherit, Inherit, Inherit>` and
/// each stream setter consumes the builder and returns the specialization for
/// the selected mode. The builder never invokes a shell and never mutates the
/// parent process environment or working directory.
public struct Command<In = Inherit, Out = Inherit, Err = Inherit> {
  core: CommandCore,
}

impl CommandCore {
  func new(program: OsString) -> CommandCore {
    CommandCore {
      program: program,
      arguments: Vec::new(),
      environment: Vec::new(),
      env_inherit: true,
      cwd: Option::None,
      stdin_mode: STDIO_INHERIT,
      stdin_file: Option::None,
      stdout_mode: STDIO_INHERIT,
      stdout_file: Option::None,
      stderr_mode: STDIO_INHERIT,
      stderr_file: Option::None,
      output_limit: DEFAULT_OUTPUT_LIMIT,
    }
  }
}

@track_caller
func copy_text(value: *str) -> OsString {
  match OsString::from_str(value) {
    Result::Ok(os) => os,
    Result::Err(_) => panic("Command text allocation failed"),
  }
}

@track_caller
func copy_os(value: *OsStr) -> OsString {
  match OsString::from_os_str(value) {
    Result::Ok(os) => os,
    Result::Err(_) => panic("Command OS string allocation failed"),
  }
}

@track_caller
func copy_path(value: *Path) -> OsString {
  let os = value.as_os_str();
  copy_os(&os)
}

impl Command<Inherit, Inherit, Inherit> {
  /// Creates a command that runs the UTF-8 program text.
  ///
  /// # Panics
  ///
  /// Panics when the program text cannot be copied into an `OsString`.
  @track_caller
  public func new(program: *str) -> Command<Inherit, Inherit, Inherit> {
    Command { core: CommandCore::new(copy_text(program)) }
  }

  /// Creates a command from a borrowed OS program string.
  ///
  /// # Panics
  ///
  /// Panics when the program bytes cannot be copied.
  @track_caller
  public func new_os(program: *OsStr) -> Command<Inherit, Inherit, Inherit> {
    Command { core: CommandCore::new(copy_os(program)) }
  }

  /// Creates a command from a borrowed path.
  ///
  /// # Panics
  ///
  /// Panics when the path bytes cannot be copied.
  @track_caller
  public func new_path(program: *Path) -> Command<Inherit, Inherit, Inherit> {
    Command { core: CommandCore::new(copy_path(program)) }
  }

  /// Creates a command taking ownership of the program `OsString`.
  public func new_owned(program: OsString) -> Command<Inherit, Inherit, Inherit> {
    Command { core: CommandCore::new(program) }
  }
}

impl<In, Out, Err> Command<In, Out, Err> {
  /// Appends one UTF-8 argument exactly as written.
  ///
  /// # Panics
  ///
  /// Panics when the argument cannot be copied or appended.
  @track_caller
  public func arg(self: Command<In, Out, Err>, value: *str) -> Command<In, Out, Err> {
    let mut core = self.core;
    let argument = copy_text(value);
    core.arguments.push(argument);
    Command { core: core }
  }

  /// Appends one borrowed OS argument exactly as stored.
  ///
  /// # Panics
  ///
  /// Panics when the argument cannot be copied or appended.
  @track_caller
  public func arg_os(
    self: Command<In, Out, Err>,
    value: *OsStr,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    let argument = copy_os(value);
    core.arguments.push(argument);
    Command { core: core }
  }

  /// Appends an owned OS argument without copying its bytes.
  ///
  /// # Panics
  ///
  /// Panics when the argument vector cannot grow.
  @track_caller
  public func arg_owned(
    self: Command<In, Out, Err>,
    value: OsString,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    core.arguments.push(value);
    Command { core: core }
  }

  /// Appends one environment set operation.
  ///
  /// # Panics
  ///
  /// Panics when the name or value cannot be copied or appended.
  @track_caller
  public func env(
    self: Command<In, Out, Err>,
    name: *str,
    value: *str,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    let operation = EnvOp {
      kind: ENV_SET,
      name: copy_text(name),
      value: copy_text(value),
    };
    core.environment.push(operation);
    Command { core: core }
  }

  /// Appends one environment set operation using borrowed OS strings.
  ///
  /// # Panics
  ///
  /// Panics when the name or value cannot be copied or appended.
  @track_caller
  public func env_os(
    self: Command<In, Out, Err>,
    name: *OsStr,
    value: *OsStr,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    let operation = EnvOp {
      kind: ENV_SET,
      name: copy_os(name),
      value: copy_os(value),
    };
    core.environment.push(operation);
    Command { core: core }
  }

  /// Appends one environment set operation taking ownership of both strings.
  ///
  /// # Panics
  ///
  /// Panics when the environment vector cannot grow.
  @track_caller
  public func env_owned(
    self: Command<In, Out, Err>,
    name: OsString,
    value: OsString,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    let operation = EnvOp { kind: ENV_SET, name: name, value: value };
    core.environment.push(operation);
    Command { core: core }
  }

  /// Appends one environment removal operation.
  ///
  /// # Panics
  ///
  /// Panics when the name cannot be copied or appended.
  @track_caller
  public func env_remove(
    self: Command<In, Out, Err>,
    name: *str,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    let operation = EnvOp {
      kind: ENV_REMOVE,
      name: copy_text(name),
      value: OsString::new(),
    };
    core.environment.push(operation);
    Command { core: core }
  }

  /// Appends one environment removal operation using a borrowed OS name.
  ///
  /// # Panics
  ///
  /// Panics when the name cannot be copied or appended.
  @track_caller
  public func env_remove_os(
    self: Command<In, Out, Err>,
    name: *OsStr,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    let operation = EnvOp {
      kind: ENV_REMOVE,
      name: copy_os(name),
      value: OsString::new(),
    };
    core.environment.push(operation);
    Command { core: core }
  }

  /// Clears every inherited variable and earlier operation.
  ///
  /// A later `env` or `env_os` adds an entry to the resulting empty
  /// environment.
  public func env_clear(self: Command<In, Out, Err>) -> Command<In, Out, Err> {
    let mut core = self.core;
    core.env_inherit = false;
    core.environment.clear();
    Command { core: core }
  }

  /// Sets the child working directory from a path.
  ///
  /// # Panics
  ///
  /// Panics when the path bytes cannot be copied.
  @track_caller
  public func current_dir(
    self: Command<In, Out, Err>,
    path: *Path,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    let copied = copy_path(path);
    let previous = replace(&mut core.cwd, Option::Some(copied));
    drop(previous);
    Command { core: core }
  }

  /// Sets the child working directory from UTF-8 text.
  ///
  /// # Panics
  ///
  /// Panics when the text cannot be copied.
  @track_caller
  public func current_dir_str(
    self: Command<In, Out, Err>,
    value: *str,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    let copied = copy_text(value);
    let previous = replace(&mut core.cwd, Option::Some(copied));
    drop(previous);
    Command { core: core }
  }

  /// Removes any configured child working directory.
  public func clear_current_dir(self: Command<In, Out, Err>) -> Command<In, Out, Err> {
    let mut core = self.core;
    let previous = replace(&mut core.cwd, Option::None);
    drop(previous);
    Command { core: core }
  }

  /// Sets the per-stream byte limit used by capture operations.
  public func output_limit(
    self: Command<In, Out, Err>,
    limit: usize,
  ) -> Command<In, Out, Err> {
    let mut core = self.core;
    core.output_limit = limit;
    Command { core: core }
  }

  /// Spawns the child and returns its ownership guard.
  ///
  /// The returned child keeps the selected stdio type states, so only pipe
  /// streams can be taken from it. Input validation and allocation failure
  /// are reported as `ProcessError` values, never as panics.
  public func spawn(
    self: Command<In, Out, Err>,
  ) -> Result<Child<In, Out, Err>, ProcessError> {
    let core = self.core;
    let stdin_handle = file_handle(&core.stdin_file);
    let stdout_handle = file_handle(&core.stdout_file);
    let stderr_handle = file_handle(&core.stderr_file);
    let output_limit = core.output_limit;
    let spawned = match spawn_raw(
      &core,
      core.stdin_mode,
      stdin_handle,
      core.stdout_mode,
      stdout_handle,
      core.stderr_mode,
      stderr_handle,
    ) {
      Result::Ok(value) => value,
      Result::Err(error) => { return Result::Err(error); }
    };
    Result::Ok(Child::<In, Out, Err>::from_spawned(spawned, output_limit))
  }

  /// Runs the command to completion and returns its exit status.
  ///
  /// All three streams inherit the parent's streams; any configured stdio
  /// mode or redirected file is ignored for this operation.
  public func status(
    self: Command<In, Out, Err>,
  ) -> Result<ExitStatus, ProcessError> {
    let core = self.core;
    let output_limit = core.output_limit;
    let spawned = match spawn_raw(
      &core,
      STDIO_INHERIT,
      NO_HANDLE,
      STDIO_INHERIT,
      NO_HANDLE,
      STDIO_INHERIT,
      NO_HANDLE,
    ) {
      Result::Ok(value) => value,
      Result::Err(error) => { return Result::Err(error); }
    };
    let mut child = Child::<Inherit, Inherit, Inherit>::from_spawned(
      spawned,
      output_limit,
    );
    let result = child.wait();
    drop(child);
    result
  }
}

/// Returns the raw handle for an optional redirected file.
func file_handle(file: *Option<File>) -> u64 {
  match file.as_ref() {
    Option::Some(value) => (*value).raw_value(),
    Option::None => NO_HANDLE,
  }
}

/// Validates command inputs that have dedicated typed errors.
func validate_command(core: *CommandCore) -> Result<(), ProcessError> {
  let program = (*core).program.as_bytes();
  if program.len() == 0 {
    return Result::Err(ProcessError::InvalidInput(InputError::EmptyProgram));
  }
  if sys::contains_nul(program) {
    return Result::Err(ProcessError::InvalidInput(
      InputError::NulByte(InputField::Program),
    ));
  }
  let argument_count = (*core).arguments.len();
  let mut index = 0usize;
  while index < argument_count {
    let argument = match (*core).arguments.get(index) {
      Option::Some(value) => value,
      Option::None => {
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Setup,
          error: Error::new(ErrorKind::INVALID_DATA, "argument index out of range"),
        });
      }
    };
    if sys::contains_nul((*argument).as_bytes()) {
      return Result::Err(ProcessError::InvalidInput(
        InputError::NulByte(InputField::Argument),
      ));
    }
    index += 1;
  }
  let environment_count = (*core).environment.len();
  index = 0;
  while index < environment_count {
    let operation = match (*core).environment.get(index) {
      Option::Some(value) => value,
      Option::None => {
        return Result::Err(ProcessError::Os {
          stage: ProcessStage::Setup,
          error: Error::new(
            ErrorKind::INVALID_DATA,
            "environment index out of range",
          ),
        });
      }
    };
    if sys::contains_nul((*operation).name.as_bytes()) {
      return Result::Err(ProcessError::InvalidInput(
        InputError::NulByte(InputField::EnvironmentName),
      ));
    }
    if sys::contains_nul((*operation).value.as_bytes()) {
      return Result::Err(ProcessError::InvalidInput(
        InputError::NulByte(InputField::EnvironmentValue),
      ));
    }
    index += 1;
  }
  match (*core).cwd.as_ref() {
    Option::Some(cwd) => {
      if sys::contains_nul((*cwd).as_bytes()) {
        return Result::Err(ProcessError::InvalidInput(
          InputError::NulByte(InputField::WorkingDirectory),
        ));
      }
    }
    Option::None => {}
  }
  Result::Ok(())
}

/// Maps an argument or environment encoding failure.
func map_setup_error(error: Error) -> ProcessError {
  if error.kind() == ErrorKind::INVALID_INPUT {
    ProcessError::InvalidInput(InputError::TooLong)
  } else {
    ProcessError::Os { stage: ProcessStage::Setup, error: error }
  }
}

@cfg(target.os == "windows")
func is_windows_too_long(error: *Error) -> bool {
  if !(error.kind() == ErrorKind::INVALID_INPUT) {
    return false;
  }
  match error.raw_os_error() {
    Option::Some(code) => code == 206,
    Option::None => false,
  }
}

@cfg(target.os != "windows")
func is_windows_too_long(error: *Error) -> bool {
  let _ = error;
  false
}

/// Maps a runtime spawn failure to the typed error model.
func map_spawn_error(error: Error) -> ProcessError {
  if is_windows_too_long(&error) {
    ProcessError::InvalidInput(InputError::TooLong)
  } else {
    ProcessError::Os { stage: ProcessStage::Spawn, error: error }
  }
}

/// Validates, encodes, and spawns one process.
func spawn_raw(
  core: *CommandCore,
  stdin_mode: u32,
  stdin_handle: u64,
  stdout_mode: u32,
  stdout_handle: u64,
  stderr_mode: u32,
  stderr_handle: u64,
) -> Result<sys::ProcessSpawned, ProcessError> {
  match validate_command(core) {
    Result::Ok(_) => {}
    Result::Err(error) => { return Result::Err(error); }
  }
  let arguments_block = match sys::encode_arguments((*core).arguments.as_slice()) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(map_setup_error(error)); }
  };
  let environment_block = match sys::encode_environment((*core).environment.as_slice()) {
    Result::Ok(value) => value,
    Result::Err(error) => { return Result::Err(map_setup_error(error)); }
  };
  let program = (*core).program.as_bytes();
  let mut cwd = "".as_bytes();
  let mut has_cwd = false;
  match (*core).cwd.as_ref() {
    Option::Some(value) => {
      cwd = (*value).as_bytes();
      has_cwd = true;
    }
    Option::None => {}
  }
  let argument_count = (*core).arguments.len() as u32;
  let environment_count = (*core).environment.len() as u32;
  match sys::spawn(
    program,
    argument_count,
    arguments_block.as_slice(),
    environment_count,
    environment_block.as_slice(),
    (*core).env_inherit,
    cwd,
    has_cwd,
    stdin_mode,
    stdin_handle,
    stdout_mode,
    stdout_handle,
    stderr_mode,
    stderr_handle,
  ) {
    Result::Ok(spawned) => Result::Ok(spawned),
    Result::Err(error) => Result::Err(map_spawn_error(error)),
  }
}
