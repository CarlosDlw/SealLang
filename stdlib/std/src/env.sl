//! The process environment and its arguments.
//!
//! `std::env` reports what the operating system gave the process when it
//! started: the arguments that follow the program path and the variables the
//! process inherited. Nothing here reads a configuration file or a shell: the
//! values are exactly the bytes the process received.
//!
//! Text is UTF-8 in Seal, and an operating system is free to store bytes that
//! are not. Every read therefore states what it does with such a value instead
//! of hiding it: `var` reports `VarError::NotUnicode`, `vars` leaves the entry
//! out, and `args` stops the run while `args_bytes` returns the raw bytes.
//!
//! The environment is process-wide state. `set_var` and `remove_var` change it
//! for every later read in this process, and no change reaches the parent.
//! Seal has no threads, so a read never overlaps another reader; a program that
//! calls into C must keep that promise while a read is in progress.
//!
//! The runtime keeps the argument block for the whole process and never
//! allocates: each read copies into memory this module owns.
module env;

use core::option::Option;
use core::result::Result;
use core::str::from_utf8;
use string::String;
use vec::Vec;

/// Why an environment variable could not be read.
public enum VarError {
  /// No variable has the requested name.
  NotPresent,
  /// The value is not valid UTF-8, so it has no text form.
  NotUnicode,
}

/// Why a change to the process environment failed.
public enum VarWriteError {
  /// The name is empty or contains `=` or a zero byte.
  InvalidName,
  /// The value contains a zero byte.
  InvalidValue,
  /// No variable has the requested name; returned by `remove_var`.
  NotPresent,
  /// The operating system refused the change.
  Failed,
}

/// Returns the program arguments, in the order the caller wrote them.
///
/// The program path at the start of the process argument vector is not part of
/// the result: `args` returns what the caller typed after it. Every returned
/// string owns its text, so it stays usable after the call.
///
/// # Panics
///
/// Seal text is UTF-8, so an argument that is not valid UTF-8 stops the run:
/// there is no text to return. Read [`args_bytes`](args_bytes) when the raw
/// bytes matter.
public func args() -> Vec<String> {
  let mut arguments: Vec<String> = Vec::new();
  let block = argument_block();
  let bytes = block.as_slice();
  let length = bytes.len();
  let mut start = 0usize;
  let mut index = 0usize;
  while start < length {
    let end = zero_at(bytes, start);
    if index != 0 {
      match from_utf8(&bytes[start..end]) {
        Option::Some(text) => arguments.push(text_string(text)),
        Option::None => panic("an argument is not UTF-8; use std::env::args_bytes"),
      }
    }
    index += 1;
    start = end + 1;
  }
  arguments
}

/// Returns the program arguments as raw bytes, in the same order as
/// [`args`](args).
///
/// This is the total form: it returns every argument, including one that is not
/// valid UTF-8. The program path is not part of the result.
public func args_bytes() -> Vec<Vec<u8>> {
  let mut arguments: Vec<Vec<u8>> = Vec::new();
  let block = argument_block();
  let bytes = block.as_slice();
  let length = bytes.len();
  let mut start = 0usize;
  let mut index = 0usize;
  while start < length {
    let end = zero_at(bytes, start);
    if index != 0 {
      match Vec::from_slice(&bytes[start..end]) {
        Result::Ok(argument) => arguments.push(argument),
        Result::Err(_) => panic("the program arguments cannot be allocated"),
      }
    }
    index += 1;
    start = end + 1;
  }
  arguments
}

/// Returns the value of environment variable `name`.
///
/// The value is a snapshot: changing the environment later does not rewrite the
/// returned string. An empty value is a value, so a variable that is set to
/// nothing returns `Result::Ok` with an empty string, not `VarError::NotPresent`.
public func var(name: *str) -> Result<String, VarError> {
  let raw_name = (name as *raw str).data();
  let name_length = name.len();
  let mut length = 0usize;
  let mut probe: Vec<u8> = Vec::new();
  let length_out = &mut length as *raw mut usize;
  let status = unsafe { seal_env_get(raw_name, name_length, probe.as_mut_ptr(), 0, length_out) };
  if status == 1 {
    return Result::Err(VarError::NotPresent);
  }
  if status != 0 && status != 2 {
    panic("the process environment cannot be read");
  }
  if status == 0 {
    // Only an empty value fits a zero-capacity buffer, so there is no text to
    // validate.
    return Result::Ok(String::new());
  }
  let mut buffer: Vec<u8> = Vec::with_capacity(length);
  let mut attempt = 0usize;
  while attempt < 8 {
    let capacity = buffer.capacity();
    let pointer = buffer.as_mut_ptr();
    let length_out = &mut length as *raw mut usize;
    let written =
      unsafe { seal_env_get(raw_name, name_length, pointer, capacity, length_out) };
    match written {
      0 => {
        return value_text(&buffer, length);
      }
      1 => {
        return Result::Err(VarError::NotPresent);
      }
      2 => {
        // Another writer grew the value between the two calls. The environment
        // of a Seal program has no writer, so this only happens through C, and
        // the retry is bounded to keep a broken caller from spinning.
        buffer = Vec::with_capacity(length);
        attempt += 1;
      }
      _ => panic("the process environment cannot be read"),
    }
  }
  panic("an environment value kept growing while it was read")
}

/// Returns every environment variable as a name and a value, in the order the
/// operating system keeps them.
///
/// An entry whose name or value is not valid UTF-8 is not returned, because it
/// has no text form; read that variable with [`var`](var) to receive
/// `VarError::NotUnicode`. An entry without a name part, such as the per-drive
/// current directories on Windows, is not a variable and is not returned.
public func vars() -> Vec<(String, String)> {
  let mut variables: Vec<(String, String)> = Vec::new();
  let block = environment_block();
  let bytes = block.as_slice();
  let length = bytes.len();
  let mut start = 0usize;
  while start < length {
    let end = zero_at(bytes, start);
    if end > start {
      match from_utf8(&bytes[start..end]) {
        Option::Some(text) => match assignment(text) {
          Option::Some(variable) => variables.push(variable),
          Option::None => {}
        },
        Option::None => {}
      }
    }
    start = end + 1;
  }
  variables
}

/// Sets environment variable `name` to `value` in the current process.
///
/// The change is visible to every later read in this process and never reaches
/// the parent process. The value is copied, so the caller keeps its buffer.
///
/// A name that is empty or contains `=` or a zero byte is rejected with
/// `VarWriteError::InvalidName`, and a value that contains a zero byte is
/// rejected with `VarWriteError::InvalidValue`: the operating system cannot
/// represent either one.
///
/// An empty value sets an empty string on POSIX systems. Windows expresses an
/// empty value as removal in its system API, so `set_var(name, "")` removes the
/// variable there and a later `var` reports `VarError::NotPresent`.
public func set_var(name: *str, value: *str) -> Result<(), VarWriteError> {
  let raw_name = (name as *raw str).data();
  let raw_value = (value as *raw str).data();
  let name_length = name.len();
  let value_length = value.len();
  let status = unsafe { seal_env_set(raw_name, name_length, raw_value, value_length) };
  match status {
    0 => Result::Ok(()),
    1 => Result::Err(VarWriteError::InvalidName),
    2 => Result::Err(VarWriteError::InvalidValue),
    3 => Result::Err(VarWriteError::Failed),
    _ => panic("the environment runtime returned an unknown status"),
  }
}

/// Removes environment variable `name` from the current process.
///
/// Returns `VarWriteError::NotPresent` when no variable has that name, so a
/// caller can tell a removal from a name that was already absent.
public func remove_var(name: *str) -> Result<(), VarWriteError> {
  let raw_name = (name as *raw str).data();
  let name_length = name.len();
  let status = unsafe { seal_env_remove(raw_name, name_length) };
  match status {
    0 => Result::Ok(()),
    1 => Result::Err(VarWriteError::NotPresent),
    2 => Result::Err(VarWriteError::InvalidName),
    3 => Result::Err(VarWriteError::Failed),
    _ => panic("the environment runtime returned an unknown status"),
  }
}

/// Reads the process argument block through the runtime.
///
/// The first call measures the block with a zero capacity; the second copies
/// it. The block holds the program path and then every argument, each
/// terminated by a zero byte, and it is kept for the whole process, so the
/// second call sees the same bytes as the first.
func argument_block() -> Vec<u8> {
  let mut length = 0usize;
  let mut probe: Vec<u8> = Vec::new();
  let length_out = &mut length as *raw mut usize;
  let status = unsafe { seal_args_block(probe.as_mut_ptr(), 0, length_out) };
  if status == 0 {
    return probe;
  }
  if status != 1 {
    panic("the process arguments cannot be read");
  }
  let mut buffer: Vec<u8> =
    filled_block(length, "the process arguments cannot be allocated");
  let capacity = buffer.capacity();
  let pointer = buffer.as_mut_ptr();
  let length_out = &mut length as *raw mut usize;
  let written = unsafe { seal_args_block(pointer, capacity, length_out) };
  if written != 0 || length > buffer.len() {
    panic("the process arguments changed while they were read");
  }
  buffer
}

/// Reads the environment block through the runtime.
///
/// The block holds one `name=value` entry per variable, each terminated by a
/// zero byte. The measurement and the copy are two calls, so the block is not a
/// single atomic snapshot of a concurrently changing environment; a Seal
/// program has no other writer.
func environment_block() -> Vec<u8> {
  let mut length = 0usize;
  let mut probe: Vec<u8> = Vec::new();
  let length_out = &mut length as *raw mut usize;
  let status = unsafe { seal_env_block(probe.as_mut_ptr(), 0, length_out) };
  if status == 0 {
    return probe;
  }
  if status != 1 {
    panic("the process environment cannot be read");
  }
  let mut buffer: Vec<u8> =
    filled_block(length, "the process environment cannot be allocated");
  let capacity = buffer.capacity();
  let pointer = buffer.as_mut_ptr();
  let length_out = &mut length as *raw mut usize;
  let written = unsafe { seal_env_block(pointer, capacity, length_out) };
  if written != 0 || length > buffer.len() {
    panic("the process environment changed while it was read");
  }
  buffer
}

/// Returns a zero-filled block of `length` bytes for a runtime copy.
///
/// The block starts with the final length, so every byte the runtime might
/// leave untouched is still initialized; the runtime then overwrites the whole
/// block it reports. The allocation failure is a broken process, not a value
/// the caller can recover from.
func filled_block(length: usize, message: *str) -> Vec<u8> {
  match Vec::from_elem(0u8, length) {
    Result::Ok(value) => value,
    Result::Err(_) => panic(message),
  }
}

/// Returns the offset of the next zero byte at or after `start`, or the block
/// length when there is none.
func zero_at(bytes: *[u8], start: usize) -> usize {
  let length = bytes.len();
  let mut index = start;
  while index < length {
    if bytes[index] == 0u8 {
      return index;
    }
    index += 1;
  }
  length
}

/// Copies `length` bytes of `buffer` into a string after validating UTF-8.
///
/// The runtime initialized exactly `length` bytes of `buffer` and reported the
/// count, so the view below covers initialized memory only.
func value_text(buffer: *Vec<u8>, length: usize) -> Result<String, VarError> {
  let pointer = buffer.as_ptr();
  let bytes: *[u8] = unsafe { raw_view(pointer.with_len(length)) };
  match from_utf8(bytes) {
    Option::Some(text) => Result::Ok(text_string(text)),
    Option::None => Result::Err(VarError::NotUnicode),
  }
}

/// Splits one `name=value` entry into its text parts.
///
/// The first `=` separates the parts, so a value may contain more of them. An
/// entry with an empty name is not a variable.
func assignment(text: *str) -> Option<(String, String)> {
  match text.split_once("=") {
    Option::Some(parts) => {
      if parts.0.is_empty() {
        Option::None
      } else {
        Option::Some((text_string(parts.0), text_string(parts.1)))
      }
    }
    Option::None => Option::None,
  }
}

/// Copies process text into an owned string.
///
/// The text comes from the operating system, so only the allocation can fail;
/// that is a broken process, not a recoverable condition, and every caller
/// reads the text right after validating it.
func text_string(text: *str) -> String {
  match String::from_str(text) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the process text cannot be allocated"),
  }
}
