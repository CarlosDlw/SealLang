// Coverage for `std::os` platform-specific file and metadata extensions.

use std::ffi::OsString;
use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::io::SeekFrom;
use std::os;
use std::path::Path;
use std::path::PathBuf;

func os_test_path(base: *Path, name: *str) -> PathBuf {
  match base.join_str(name) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the test path allocates"),
  }
}

func os_test_cleanup(path: *Path) {
  match fs::remove_dir_all(path) {
    Result::Ok(_) => {}
    Result::Err(_) => {}
  }
}

@cfg(target.os != "windows")
test func os_unix_raw_fd_roundtrip_chmod_and_mode() {
  let base = Path::new("seal-os-test");
  os_test_cleanup(&base);
  match fs::create_dir(&base) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let file_path = os_test_path(&base, "handle.txt");
  let file_view = file_path.as_path();
  match fs::write(&file_view, "raw".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test file is created"),
  }

  let metadata = match fs::metadata(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("metadata is available"),
  };
  let initial_mode = metadata.mode();
  assert((initial_mode & 0o170000u32) != 0u32);

  match os::chmod(&file_view, 0o600u32) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("chmod accepts a valid mode"),
  }
  let restricted = match fs::metadata(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("metadata is available after chmod"),
  };
  assert_eq!(restricted.mode() & 0o777u32, 0o600u32);
  assert(!restricted.permissions().readonly());

  match os::chmod(&file_view, 0o400u32) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("chmod accepts a read-only mode"),
  }
  let read_only = match fs::metadata(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("metadata is available after chmod"),
  };
  assert_eq!(read_only.mode() & 0o777u32, 0o400u32);
  assert(read_only.permissions().readonly());

  match os::chmod(&file_view, 0o600u32) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("chmod restores owner access"),
  }
  let missing = os_test_path(&base, "missing.txt");
  let missing_view = missing.as_path();
  match os::chmod(&missing_view, 0o600u32) {
    Result::Ok(_) => panic("chmod fails for a missing path"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }

  let bytes: [u8; 3] = [97u8, 0u8, 98u8];
  let os_bytes = match OsString::from_bytes(&bytes[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("NUL is valid in an OsString"),
  };
  let bad_buffer = PathBuf::from_os_string(os_bytes);
  let bad_view = bad_buffer.as_path();
  match os::chmod(&bad_view, 0o600u32) {
    Result::Ok(_) => panic("chmod rejects NUL paths"),
    Result::Err(error) => {
      assert!(error.kind() == ErrorKind::INVALID_INPUT);
      assert!(error.raw_os_error().is_none());
    }
  }

  let mut file = match OpenOptions::new()
    .read(true)
    .write(true)
    .open(&file_view)
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the raw descriptor test file opens"),
  };
  let borrowed = file.as_raw_fd();
  assert!(borrowed >= 0i32);
  let mut duplicate = match file.try_clone() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("try_clone duplicates the descriptor"),
  };
  let duplicate_fd = duplicate.as_raw_fd();
  assert!(duplicate_fd >= 0i32);
  assert!(duplicate_fd != borrowed);
  match duplicate.seek_to(SeekFrom::Start(0u64)) {
    Result::Ok(position) => assert_eq!(position, 0u64),
    Result::Err(_) => panic("the duplicate is seekable"),
  }
  drop(file);
  let mut duplicate_buffer: [u8; 3] = [0u8; 3];
  match duplicate.read_exact(&mut duplicate_buffer[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the duplicate survives the original handle"),
  }
  assert_eq!(&duplicate_buffer[..], "raw".as_bytes());
  drop(duplicate);

  let mut owned = match OpenOptions::new()
    .read(true)
    .write(true)
    .open(&file_view)
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the ownership test file opens"),
  };
  let owned_fd = owned.into_raw_fd();
  assert!(owned_fd >= 0i32);
  let mut reclaimed = unsafe { File::from_raw_fd(owned_fd) };
  let reclaimed_fd = reclaimed.as_raw_fd();
  assert_eq!(reclaimed_fd, owned_fd);
  match reclaimed.seek_to(SeekFrom::Start(0u64)) {
    Result::Ok(position) => assert_eq!(position, 0u64),
    Result::Err(_) => panic("the reclaimed handle is seekable"),
  }
  let mut reclaimed_buffer: [u8; 3] = [0u8; 3];
  match reclaimed.read_exact(&mut reclaimed_buffer[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the reclaimed handle is readable"),
  }
  assert_eq!(&reclaimed_buffer[..], "raw".as_bytes());
  drop(reclaimed);

  match fs::remove_file(&file_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("dropping the reclaimed handle releases the file"),
  }
  os_test_cleanup(&base);
}

@cfg(target.os == "windows")
test func os_windows_raw_handle_roundtrip() {
  let base = Path::new("seal-os-test-windows");
  os_test_cleanup(&base);
  match fs::create_dir(&base) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let file_path = os_test_path(&base, "handle.txt");
  let file_view = file_path.as_path();
  match fs::write(&file_view, "raw".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test file is created"),
  }
  let file = match File::open(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the raw handle test file opens"),
  };
  let borrowed = file.as_raw_handle();
  assert(!borrowed.is_null());
  let raw = file.into_raw_handle();
  assert(!raw.is_null());
  let reclaimed = unsafe { File::from_raw_handle(raw) };
  let reclaimed_handle = reclaimed.as_raw_handle();
  assert(!reclaimed_handle.is_null());
  drop(reclaimed);
  match fs::remove_file(&file_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("dropping the reclaimed handle releases the file"),
  }
  os_test_cleanup(&base);
}
