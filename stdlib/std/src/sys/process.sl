module sys;

// Private declarations and safe wrappers for the versioned process runtime
// ABI. The numeric contract lives in `crates/codegen/runtime/include/seal_rt.h`;
// the constants here and the mapping in `sys.sl` must stay in sync with it.
//
// Every call keeps caller storage alive for the whole call and converts a
// stable status plus raw operating-system error into the shared `io::Error`.
// Argument and environment blocks are encoded here, using explicit
// little-endian lengths and checked arithmetic; the runtime validates the
// same invariants independently.

use core::io::Error;
use core::io::ErrorKind;
use core::option::Option;
use core::result::Result;
use ffi::OsString;
use vec::Vec;

/// Result of a successful spawn; layout matches `SealProcSpawned`.
internal extern struct ProcessSpawned {
  internal process: u64,
  internal control: u64,
  internal stdin_handle: u64,
  internal stdout_handle: u64,
  internal stderr_handle: u64,
  internal pid: u32,
  internal reserved: u32,
}

/// Normalized wait result; layout matches `SealProcWait`.
internal extern struct ProcessWaitRaw {
  internal state: i32,
  internal has_exit_code: i32,
  internal has_signal: i32,
  internal core_dumped: i32,
  internal exit_code: u32,
  internal signal: u32,
  internal reserved0: u32,
  internal reserved1: u32,
}

/// Validated spawn request; layout matches `SealProcSpawnSpec`.
internal extern struct ProcessSpawnSpec {
  internal program: *raw u8,
  internal program_length: usize,
  internal arguments: *raw u8,
  internal arguments_length: usize,
  internal environment: *raw u8,
  internal environment_length: usize,
  internal cwd: *raw u8,
  internal cwd_length: usize,
  internal stdin_file: u64,
  internal stdout_file: u64,
  internal stderr_file: u64,
  internal argument_count: u32,
  internal environment_count: u32,
  internal env_inherit: u32,
  internal has_cwd: u32,
  internal stdin_mode: u32,
  internal stdout_mode: u32,
  internal stderr_mode: u32,
  internal flags: u32,
}

/// One ordered environment operation stored by `Command`.
internal struct EnvOp {
  internal kind: u32,
  internal name: OsString,
  internal value: OsString,
}

/// Standard-stream configuration codes shared with `seal_rt.h`.
internal const STDIO_INHERIT: u32 = 0;
internal const STDIO_NULL: u32 = 1;
internal const STDIO_PIPE: u32 = 2;
internal const STDIO_FILE: u32 = 3;

/// Environment operation codes shared with `seal_rt.h`.
internal const ENV_SET: u32 = 1;
internal const ENV_REMOVE: u32 = 2;

/// Absent pipe handle sentinel shared with `seal_rt.h`.
internal const NO_HANDLE: u64 = 18_446_744_073_709_551_615;

/// State value for an exited child in `ProcessWaitRaw`.
internal const WAIT_STATE_EXITED: i32 = 1;

/// Largest value that fits an encoded `u32` length or count.
const U32_LIMIT: usize = 4_294_967_295;

extern "c" {
  func seal_proc_v1_spawn(
    spec: *raw mut ProcessSpawnSpec,
    out: *raw mut ProcessSpawned,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_proc_v1_wait(
    process: u64,
    timeout_seconds: i64,
    timeout_nanos: i32,
    out_wait: *raw mut ProcessWaitRaw,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_proc_v1_terminate(
    process: u64,
    group: u64,
    target_tree: i32,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_proc_v1_kill(
    process: u64,
    group: u64,
    target_tree: i32,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_proc_v1_send_signal(
    process: u64,
    signal: i32,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_proc_v1_detach(
    process: u64,
    group: u64,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_proc_v1_release(
    process: u64,
    group: u64,
    detach: i32,
    raw_error: *raw mut i32,
  ) -> i32;
}

/// Returns an empty spawn result with the documented absent-handle sentinels.
func empty_spawned() -> ProcessSpawned {
  ProcessSpawned {
    process: 0,
    control: 0,
    stdin_handle: NO_HANDLE,
    stdout_handle: NO_HANDLE,
    stderr_handle: NO_HANDLE,
    pid: 0,
    reserved: 0,
  }
}

/// Returns a zeroed wait result.
func empty_wait() -> ProcessWaitRaw {
  ProcessWaitRaw {
    state: 0,
    has_exit_code: 0,
    has_signal: 0,
    core_dumped: 0,
    exit_code: 0,
    signal: 0,
    reserved0: 0,
    reserved1: 0,
  }
}

/// Encodes the argument slice as a NUL-separated block.
///
/// The block has one NUL terminator per argument, including empty arguments.
/// An empty slice yields an empty vector without allocating. Returns
/// `InvalidInput` when the count or block length cannot be represented by the
/// ABI, and `OutOfMemory` when the buffer cannot be allocated.
internal func encode_arguments(arguments: *[OsString]) -> Result<Vec<u8>, Error> {
  let count = arguments.len();
  if count > U32_LIMIT {
    return Result::Err(Error::new(
      ErrorKind::INVALID_INPUT,
      "too many process arguments",
    ));
  }
  let mut total = 0usize;
  let mut index = 0usize;
  while index < count {
    let entry = &arguments[index];
    let length = (*entry).as_bytes().len();
    if length >= usize::MAX - 1 {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "process argument block is too large",
      ));
    }
    let addend = length + 1;
    if total > usize::MAX - addend {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "process argument block is too large",
      ));
    }
    total += addend;
    index += 1;
  }
  let mut block = match Vec::<u8>::try_with_capacity(total) {
    Result::Ok(value) => value,
    Result::Err(_) => {
      return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
    }
  };
  index = 0;
  while index < count {
    let entry = &arguments[index];
    let bytes = (*entry).as_bytes();
    block.extend_from_slice(bytes);
    block.push(0u8);
    index += 1;
  }
  Result::Ok(block)
}

/// Appends one little-endian `u32` to `block`.
func append_u32_le(block: *mut Vec<u8>, value: u32) {
  block.push((value & 0xffu32) as u8);
  block.push(((value >> 8u32) & 0xffu32) as u8);
  block.push(((value >> 16u32) & 0xffu32) as u8);
  block.push(((value >> 24u32) & 0xffu32) as u8);
}

/// Encodes the ordered environment operations as the ABI block.
///
/// Each operation is a 12-byte little-endian header (kind, name length, value
/// length) followed by the exact name and value bytes. Returns `InvalidInput`
/// when a count or length cannot be represented, and `OutOfMemory` when the
/// buffer cannot be allocated.
internal func encode_environment(operations: *[EnvOp]) -> Result<Vec<u8>, Error> {
  let count = operations.len();
  if count > U32_LIMIT {
    return Result::Err(Error::new(
      ErrorKind::INVALID_INPUT,
      "too many process environment operations",
    ));
  }
  let mut total = 0usize;
  let mut index = 0usize;
  while index < count {
    let entry = &operations[index];
    let name_length = (*entry).name.as_bytes().len();
    let value_length = (*entry).value.as_bytes().len();
    if name_length > U32_LIMIT || value_length > U32_LIMIT {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "process environment entry is too large",
      ));
    }
    if total > usize::MAX - 12 {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "process environment block is too large",
      ));
    }
    total += 12;
    if total > usize::MAX - name_length {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "process environment block is too large",
      ));
    }
    total += name_length;
    if total > usize::MAX - value_length {
      return Result::Err(Error::new(
        ErrorKind::INVALID_INPUT,
        "process environment block is too large",
      ));
    }
    total += value_length;
    index += 1;
  }
  let mut block = match Vec::<u8>::try_with_capacity(total) {
    Result::Ok(value) => value,
    Result::Err(_) => {
      return Result::Err(Error::from_kind(ErrorKind::OUT_OF_MEMORY));
    }
  };
  index = 0;
  while index < count {
    let entry = &operations[index];
    let name = (*entry).name.as_bytes();
    let value = (*entry).value.as_bytes();
    append_u32_le(&mut block, (*entry).kind);
    append_u32_le(&mut block, name.len() as u32);
    append_u32_le(&mut block, value.len() as u32);
    block.extend_from_slice(name);
    block.extend_from_slice(value);
    index += 1;
  }
  Result::Ok(block)
}

/// Spawns a child through the runtime ABI.
internal func spawn(
  program: *[u8],
  argument_count: u32,
  arguments: *[u8],
  environment_count: u32,
  environment: *[u8],
  env_inherit: bool,
  cwd: *[u8],
  has_cwd: bool,
  stdin_mode: u32,
  stdin_file: u64,
  stdout_mode: u32,
  stdout_file: u64,
  stderr_mode: u32,
  stderr_file: u64,
) -> Result<ProcessSpawned, Error> {
  let raw_program = program as *raw [u8];
  let raw_arguments = arguments as *raw [u8];
  let raw_environment = environment as *raw [u8];
  let raw_cwd = cwd as *raw [u8];
  let mut spec = ProcessSpawnSpec {
    program: raw_program.data(),
    program_length: raw_program.len(),
    arguments: raw_arguments.data(),
    arguments_length: raw_arguments.len(),
    environment: raw_environment.data(),
    environment_length: raw_environment.len(),
    cwd: raw_cwd.data(),
    cwd_length: raw_cwd.len(),
    stdin_file: stdin_file,
    stdout_file: stdout_file,
    stderr_file: stderr_file,
    argument_count: argument_count,
    environment_count: environment_count,
    env_inherit: if env_inherit { 1u32 } else { 0u32 },
    has_cwd: if has_cwd { 1u32 } else { 0u32 },
    stdin_mode: stdin_mode,
    stdout_mode: stdout_mode,
    stderr_mode: stderr_mode,
    flags: 0u32,
  };
  let mut out = empty_spawned();
  let mut raw_error = 0i32;
  let spec_out = &mut spec as *raw mut ProcessSpawnSpec;
  let spawned_out = &mut out as *raw mut ProcessSpawned;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_proc_v1_spawn(spec_out, spawned_out, error_out) };
  if status == 0 {
    Result::Ok(out)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

/// Waits for `process` up to the supplied monotonic timeout.
///
/// Returns `Ok(None)` on timeout and `Ok(Some(result))` when the exit status
/// was observed and consumed. A negative timeout means no deadline and requires
/// zero nanoseconds.
internal func wait(
  process: u64,
  timeout_seconds: i64,
  timeout_nanos: i32,
) -> Result<Option<ProcessWaitRaw>, Error> {
  let mut out = empty_wait();
  let mut raw_error = 0i32;
  let out_wait = &mut out as *raw mut ProcessWaitRaw;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_proc_v1_wait(process, timeout_seconds, timeout_nanos, out_wait, error_out)
  };
  if status == 0 {
    Result::Ok(Option::Some(out))
  } else if status == 1 {
    Result::Ok(Option::None)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

/// Sends the terminate signal to the direct child or its group/job.
internal func terminate(
  process: u64,
  group: u64,
  target_tree: bool,
) -> Result<(), Error> {
  let mut raw_error = 0i32;
  let error_out = &mut raw_error as *raw mut i32;
  let target = if target_tree { 1i32 } else { 0i32 };
  let status = unsafe {
    seal_proc_v1_terminate(process, group, target, error_out)
  };
  result_unit(status, raw_error)
}

/// Sends the kill signal to the direct child or its group/job.
internal func kill(
  process: u64,
  group: u64,
  target_tree: bool,
) -> Result<(), Error> {
  let mut raw_error = 0i32;
  let error_out = &mut raw_error as *raw mut i32;
  let target = if target_tree { 1i32 } else { 0i32 };
  let status = unsafe { seal_proc_v1_kill(process, group, target, error_out) };
  result_unit(status, raw_error)
}

/// Sends one POSIX signal to the direct child.
internal func send_signal(process: u64, signal: i32) -> Result<(), Error> {
  let mut raw_error = 0i32;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_proc_v1_send_signal(process, signal, error_out) };
  result_unit(status, raw_error)
}

/// Clears the Windows job's kill-on-close policy without releasing handles.
internal func detach(process: u64, group: u64) -> Result<(), Error> {
  let mut raw_error = 0i32;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_proc_v1_detach(process, group, error_out) };
  result_unit(status, raw_error)
}

/// Releases the process and control handles.
internal func release(
  process: u64,
  group: u64,
  detach: bool,
) -> Result<(), Error> {
  let mut raw_error = 0i32;
  let error_out = &mut raw_error as *raw mut i32;
  let detach_flag = if detach { 1i32 } else { 0i32 };
  let status = unsafe {
    seal_proc_v1_release(process, group, detach_flag, error_out)
  };
  result_unit(status, raw_error)
}
