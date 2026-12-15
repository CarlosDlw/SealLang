module sys;

// Private declarations for the versioned filesystem runtime ABI.
//
// Every call writes into caller storage and reports a stable status separately
// from the raw operating-system code. The numeric contract lives in
// `crates/codegen/runtime/include/seal_rt.h`; the constants in `sys.sl` and
// the mapping in `sys/fs.sl` must stay in sync with it.
extern "c" {
  func seal_fs_v1_open(
    path: *raw u8,
    path_length: usize,
    options: u32,
    handle: *raw mut u64,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_close_file(handle: u64, raw_error: *raw mut i32) -> i32;

  func seal_fs_v1_dup(
    handle: u64,
    duplicate: *raw mut u64,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_read(
    handle: u64,
    buffer: *raw mut u8,
    capacity: usize,
    out_length: *raw mut usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_write(
    handle: u64,
    buffer: *raw u8,
    length: usize,
    written: *raw mut usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_seek(
    handle: u64,
    offset: i64,
    whence: i32,
    position: *raw mut u64,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_sync(
    handle: u64,
    data_only: i32,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_set_len(
    handle: u64,
    length: u64,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_file_stat(
    handle: u64,
    stat: *raw mut FileStat,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_stat(
    path: *raw u8,
    path_length: usize,
    follow: i32,
    stat: *raw mut FileStat,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_read_dir_open(
    path: *raw u8,
    path_length: usize,
    iterator: *raw mut u64,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_read_dir_next(
    iterator: u64,
    buffer: *raw mut u8,
    capacity: usize,
    out_length: *raw mut usize,
    kind: *raw mut i32,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_read_dir_close(iterator: u64, raw_error: *raw mut i32) -> i32;

  func seal_fs_v1_mkdir(
    path: *raw u8,
    path_length: usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_rmdir(
    path: *raw u8,
    path_length: usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_remove_file(
    path: *raw u8,
    path_length: usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_rename(
    old_path: *raw u8,
    old_length: usize,
    new_path: *raw u8,
    new_length: usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_copy(
    source: *raw u8,
    source_length: usize,
    destination: *raw u8,
    destination_length: usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_hard_link(
    target: *raw u8,
    target_length: usize,
    link: *raw u8,
    link_length: usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_symlink(
    target: *raw u8,
    target_length: usize,
    link: *raw u8,
    link_length: usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_read_link(
    path: *raw u8,
    path_length: usize,
    buffer: *raw mut u8,
    capacity: usize,
    out_length: *raw mut usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_canonicalize(
    path: *raw u8,
    path_length: usize,
    buffer: *raw mut u8,
    capacity: usize,
    out_length: *raw mut usize,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_set_permissions(
    path: *raw u8,
    path_length: usize,
    readonly: i32,
    raw_error: *raw mut i32,
  ) -> i32;

  func seal_fs_v1_chmod(
    path: *raw u8,
    path_length: usize,
    mode: u32,
    raw_error: *raw mut i32,
  ) -> i32;
}
