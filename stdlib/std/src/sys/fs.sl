module sys;

use core::io::Error;
use core::result::Result;

/// One directory-iteration result from the runtime.
internal enum DirStep {
  /// The next name fits in the caller buffer.
  Entry(usize, i32),
  /// The directory has no more entries.
  End,
  /// The buffer was too small; the value is the required byte count.
  NeedCapacity(usize),
}

/// The result of filling a caller-owned byte buffer.
internal enum BufferFill {
  /// The complete bytes were copied.
  Filled(usize),
  /// The buffer was too small; the value is the required byte count.
  NeedCapacity(usize),
}

/// Returns a zero-filled metadata block for a runtime call.
internal func empty_stat() -> FileStat {
  FileStat {
    size: 0,
    modified_seconds: 0,
    modified_nanos: 0,
    mode: 0,
    kind: TYPE_UNKNOWN,
    readonly: 0,
    has_modified: 0,
    reserved: 0,
  }
}

internal func open(path: *[u8], options: u32) -> Result<u64, Error> {
  let mut handle: u64 = 0;
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let handle_out = &mut handle as *raw mut u64;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_open(raw_path.data(), raw_path.len(), options, handle_out, error_out)
  };
  if status == 0 {
    Result::Ok(handle)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func close_file(handle: u64) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_fs_v1_close_file(handle, error_out) };
  result_unit(status, raw_error)
}

internal func dup(handle: u64) -> Result<u64, Error> {
  let mut duplicate: u64 = 0;
  let mut raw_error: i32 = 0;
  let duplicate_out = &mut duplicate as *raw mut u64;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_fs_v1_dup(handle, duplicate_out, error_out) };
  if status == 0 {
    Result::Ok(duplicate)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func read(handle: u64, buffer: *mut [u8]) -> Result<usize, Error> {
  let mut length: usize = 0;
  let mut raw_error: i32 = 0;
  let raw_buffer = buffer as *raw mut [u8];
  let length_out = &mut length as *raw mut usize;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_read(
      handle,
      raw_buffer.data(),
      raw_buffer.len(),
      length_out,
      error_out,
    )
  };
  if status == 0 {
    Result::Ok(length)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func write(handle: u64, bytes: *[u8]) -> Result<usize, Error> {
  let mut written: usize = 0;
  let mut raw_error: i32 = 0;
  let raw_bytes = bytes as *raw [u8];
  let written_out = &mut written as *raw mut usize;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_write(
      handle,
      raw_bytes.data(),
      raw_bytes.len(),
      written_out,
      error_out,
    )
  };
  if status == 0 {
    Result::Ok(written)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func seek(handle: u64, offset: i64, whence: i32) -> Result<u64, Error> {
  let mut position: u64 = 0;
  let mut raw_error: i32 = 0;
  let position_out = &mut position as *raw mut u64;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_fs_v1_seek(handle, offset, whence, position_out, error_out) };
  if status == 0 {
    Result::Ok(position)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func sync(handle: u64, data_only: bool) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let error_out = &mut raw_error as *raw mut i32;
  let flag = if data_only { 1 } else { 0 };
  let status = unsafe { seal_fs_v1_sync(handle, flag, error_out) };
  result_unit(status, raw_error)
}

internal func set_len(handle: u64, length: u64) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_fs_v1_set_len(handle, length, error_out) };
  result_unit(status, raw_error)
}

internal func file_stat(handle: u64) -> Result<FileStat, Error> {
  let mut stat = empty_stat();
  let mut raw_error: i32 = 0;
  let stat_out = &mut stat as *raw mut FileStat;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_fs_v1_file_stat(handle, stat_out, error_out) };
  if status == 0 {
    Result::Ok(stat)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func stat_path(path: *[u8], follow: bool) -> Result<FileStat, Error> {
  let mut stat = empty_stat();
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let stat_out = &mut stat as *raw mut FileStat;
  let error_out = &mut raw_error as *raw mut i32;
  let follow_flag = if follow { 1 } else { 0 };
  let status = unsafe {
    seal_fs_v1_stat(
      raw_path.data(),
      raw_path.len(),
      follow_flag,
      stat_out,
      error_out,
    )
  };
  if status == 0 {
    Result::Ok(stat)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func read_dir_open(path: *[u8]) -> Result<u64, Error> {
  let mut iterator: u64 = 0;
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let iterator_out = &mut iterator as *raw mut u64;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_read_dir_open(raw_path.data(), raw_path.len(), iterator_out, error_out)
  };
  if status == 0 {
    Result::Ok(iterator)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func read_dir_next(
  iterator: u64,
  buffer: *mut [u8],
) -> Result<DirStep, Error> {
  let mut length: usize = 0;
  let mut kind: i32 = TYPE_UNKNOWN;
  let mut raw_error: i32 = 0;
  let raw_buffer = buffer as *raw mut [u8];
  let length_out = &mut length as *raw mut usize;
  let kind_out = &mut kind as *raw mut i32;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_read_dir_next(
      iterator,
      raw_buffer.data(),
      raw_buffer.len(),
      length_out,
      kind_out,
      error_out,
    )
  };
  if status == 0 {
    Result::Ok(DirStep::Entry(length, kind))
  } else if status == -1 {
    Result::Ok(DirStep::NeedCapacity(length))
  } else if status == -2 {
    Result::Ok(DirStep::End)
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func read_dir_close(iterator: u64) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_fs_v1_read_dir_close(iterator, error_out) };
  result_unit(status, raw_error)
}

internal func mkdir(path: *[u8]) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_fs_v1_mkdir(raw_path.data(), raw_path.len(), error_out) };
  result_unit(status, raw_error)
}

internal func rmdir(path: *[u8]) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe { seal_fs_v1_rmdir(raw_path.data(), raw_path.len(), error_out) };
  result_unit(status, raw_error)
}

internal func remove_file(path: *[u8]) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_remove_file(raw_path.data(), raw_path.len(), error_out)
  };
  result_unit(status, raw_error)
}

internal func rename(old_path: *[u8], new_path: *[u8]) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let old_raw = old_path as *raw [u8];
  let new_raw = new_path as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_rename(
      old_raw.data(),
      old_raw.len(),
      new_raw.data(),
      new_raw.len(),
      error_out,
    )
  };
  result_unit(status, raw_error)
}

internal func copy(source: *[u8], destination: *[u8]) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let source_raw = source as *raw [u8];
  let destination_raw = destination as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_copy(
      source_raw.data(),
      source_raw.len(),
      destination_raw.data(),
      destination_raw.len(),
      error_out,
    )
  };
  result_unit(status, raw_error)
}

internal func hard_link(target: *[u8], link: *[u8]) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let target_raw = target as *raw [u8];
  let link_raw = link as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_hard_link(
      target_raw.data(),
      target_raw.len(),
      link_raw.data(),
      link_raw.len(),
      error_out,
    )
  };
  result_unit(status, raw_error)
}

internal func symlink(target: *[u8], link: *[u8]) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let target_raw = target as *raw [u8];
  let link_raw = link as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_symlink(
      target_raw.data(),
      target_raw.len(),
      link_raw.data(),
      link_raw.len(),
      error_out,
    )
  };
  result_unit(status, raw_error)
}

internal func read_link(path: *[u8], buffer: *mut [u8]) -> Result<BufferFill, Error> {
  let mut length: usize = 0;
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let raw_buffer = buffer as *raw mut [u8];
  let length_out = &mut length as *raw mut usize;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_read_link(
      raw_path.data(),
      raw_path.len(),
      raw_buffer.data(),
      raw_buffer.len(),
      length_out,
      error_out,
    )
  };
  if status == 0 {
    Result::Ok(BufferFill::Filled(length))
  } else if status == -1 {
    Result::Ok(BufferFill::NeedCapacity(length))
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func canonicalize(path: *[u8], buffer: *mut [u8]) -> Result<BufferFill, Error> {
  let mut length: usize = 0;
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let raw_buffer = buffer as *raw mut [u8];
  let length_out = &mut length as *raw mut usize;
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_canonicalize(
      raw_path.data(),
      raw_path.len(),
      raw_buffer.data(),
      raw_buffer.len(),
      length_out,
      error_out,
    )
  };
  if status == 0 {
    Result::Ok(BufferFill::Filled(length))
  } else if status == -1 {
    Result::Ok(BufferFill::NeedCapacity(length))
  } else {
    Result::Err(error_from_status(status, raw_error))
  }
}

internal func set_permissions(path: *[u8], readonly: bool) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let flag = if readonly { 1 } else { 0 };
  let status = unsafe {
    seal_fs_v1_set_permissions(raw_path.data(), raw_path.len(), flag, error_out)
  };
  result_unit(status, raw_error)
}

internal func chmod(path: *[u8], mode: u32) -> Result<(), Error> {
  let mut raw_error: i32 = 0;
  let raw_path = path as *raw [u8];
  let error_out = &mut raw_error as *raw mut i32;
  let status = unsafe {
    seal_fs_v1_chmod(raw_path.data(), raw_path.len(), mode, error_out)
  };
  result_unit(status, raw_error)
}
