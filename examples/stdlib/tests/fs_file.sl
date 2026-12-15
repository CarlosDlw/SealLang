// Coverage for `std::fs` file handles, open options, reading, writing,
// seeking, metadata, permissions, cloning, and error mapping.

use std::ffi::OsString;
use std::fs;
use std::fs::FileType;
use std::fs::OpenOptions;
use std::io::Error;
use std::io::ErrorKind;
use std::io::SeekFrom;
use std::path::Path;
use std::path::PathBuf;

func fs_file_path(base: *Path, name: *str) -> PathBuf {
  match base.join_str(name) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("path allocation succeeds"),
  }
}

func fs_file_cleanup(path: *Path) {
  match fs::remove_dir_all(path) {
    Result::Ok(_) => {}
    Result::Err(_) => {}
  }
}

func fs_file_cleanup_file(path: *Path) {
  match fs::remove_file(path) {
    Result::Ok(_) => {}
    Result::Err(_) => {}
  }
}

func fs_file_expect_invalid_input<T>(result: Result<T, Error>) {
  match result {
    Result::Ok(_) => panic("the operation must reject the path or options"),
    Result::Err(error) => {
      assert!(error.kind() == ErrorKind::INVALID_INPUT);
      assert!(error.raw_os_error().is_none());
    }
  }
}

test func fs_file_rejects_nul_paths_and_bad_open_options() {
  let bytes: [u8; 3] = [97u8, 0u8, 98u8];
  let os = match OsString::from_bytes(&bytes[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("NUL is valid in an OsString"),
  };
  let bad = PathBuf::from_os_string(os);
  let bad_path = bad.as_path();

  fs_file_expect_invalid_input(fs::File::open(&bad_path));
  fs_file_expect_invalid_input(fs::File::create(&bad_path));
  fs_file_expect_invalid_input(fs::metadata(&bad_path));
  fs_file_expect_invalid_input(fs::symlink_metadata(&bad_path));
  fs_file_expect_invalid_input(fs::read(&bad_path));
  fs_file_expect_invalid_input(fs::read_to_string(&bad_path));
  fs_file_expect_invalid_input(fs::write(&bad_path, "x".as_bytes()));
  fs_file_expect_invalid_input(fs::create_dir(&bad_path));
  fs_file_expect_invalid_input(fs::create_dir_all(&bad_path));
  fs_file_expect_invalid_input(fs::remove_file(&bad_path));
  fs_file_expect_invalid_input(fs::remove_dir(&bad_path));
  fs_file_expect_invalid_input(fs::remove_dir_all(&bad_path));
  fs_file_expect_invalid_input(fs::read_dir(&bad_path));

  let missing = Path::new("seal-fs-file-no-such-path");
  fs_file_expect_invalid_input(
    OpenOptions::new().open(&missing),
  );
  fs_file_expect_invalid_input(
    OpenOptions::new().read(true).create(true).open(&missing),
  );
  fs_file_expect_invalid_input(
    OpenOptions::new().read(true).truncate(true).open(&missing),
  );
  fs_file_expect_invalid_input(
    OpenOptions::new().read(true).create_new(true).open(&missing),
  );
}

test func fs_file_create_read_write_seek_sync_and_truncate() {
  let base_name = Path::new("seal-fs-file-basic");
  fs_file_cleanup(&base_name);
  match fs::create_dir(&base_name) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let file_path = fs_file_path(&base_name, "sample.txt");
  let file_view = file_path.as_path();

  let mut file = match OpenOptions::new()
    .read(true)
    .write(true)
    .create(true)
    .truncate(true)
    .open(&file_view)
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("create opens a new file"),
  };
  match file.write_all_bytes("hello world".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("writing the full payload succeeds"),
  }
  match file.sync_all() {
    Result::Ok(_) => {}
    Result::Err(_) => panic("sync_all succeeds"),
  }
  match file.sync_data() {
    Result::Ok(_) => {}
    Result::Err(_) => panic("sync_data succeeds"),
  }
  let metadata = match file.metadata() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("file metadata is available"),
  };
  assert_eq!(metadata.len(), 11u64);
  assert(metadata.is_file());
  assert(!metadata.is_dir());
  assert(!metadata.is_empty());
  assert(metadata.file_type() == FileType::File);

  match file.seek_to(SeekFrom::Start(6u64)) {
    Result::Ok(position) => assert_eq!(position, 6u64),
    Result::Err(_) => panic("seeking from the start succeeds"),
  }
  let mut tail: [u8; 5] = [0u8; 5];
  match file.read_exact(&mut tail[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("reading five bytes succeeds"),
  }
  assert_eq!(&tail[..], "world".as_bytes());
  match file.seek_to(SeekFrom::End(0i64)) {
    Result::Ok(position) => assert_eq!(position, 11u64),
    Result::Err(_) => panic("seeking to the end reports the size"),
  }
  match file.seek_to(SeekFrom::Current(-5i64)) {
    Result::Ok(position) => assert_eq!(position, 6u64),
    Result::Err(_) => panic("relative seeking subtracts offsets"),
  }
  match file.set_len(5u64) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("truncation succeeds"),
  }
  match file.seek_to(SeekFrom::Start(5u64)) {
    Result::Ok(position) => assert_eq!(position, 5u64),
    Result::Err(_) => panic("seeking to the new end succeeds"),
  }
  match file.write_bytes("!".as_bytes()) {
    Result::Ok(count) => assert_eq!(count, 1usize),
    Result::Err(_) => panic("writing after truncation succeeds"),
  }
  drop(file);

  let contents = match fs::read(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("fs::read reads the file"),
  };
  assert_eq!(contents.as_slice(), "hello!".as_bytes());
  let text = match fs::read_to_string(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the file is valid UTF-8"),
  };
  assert_eq!(text.as_str(), "hello!");

  match fs::write(&file_view, "abc".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("fs::write replaces the contents"),
  }
  let rewritten = match fs::read(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("fs::read reads rewritten bytes"),
  };
  assert_eq!(rewritten.as_slice(), "abc".as_bytes());

  match fs::File::create(&file_view) {
    Result::Ok(handle) => drop(handle),
    Result::Err(_) => panic("File::create truncates"),
  }
  let empty = match fs::read(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the truncated file is readable"),
  };
  assert_eq!(empty.len(), 0usize);

  fs_file_cleanup(&base_name);
}

test func fs_file_open_options_and_error_kinds() {
  let base_name = Path::new("seal-fs-file-options");
  fs_file_cleanup(&base_name);
  match fs::create_dir(&base_name) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let file_path = fs_file_path(&base_name, "options.bin");
  let file_view = file_path.as_path();

  let mut created = match OpenOptions::new()
    .read(true)
    .write(true)
    .create_new(true)
    .open(&file_view)
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("create_new creates a missing file"),
  };
  match created.write_all_bytes("one".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the new file is writable"),
  }
  match created.seek_to(SeekFrom::Start(0u64)) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the new file is seekable"),
  }
  let mut buffer: [u8; 3] = [0u8; 3];
  match created.read_exact(&mut buffer[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the new file is readable"),
  }
  assert_eq!(&buffer[..], "one".as_bytes());
  drop(created);

  match OpenOptions::new().write(true).create_new(true).open(&file_view) {
    Result::Ok(_) => panic("create_new refuses an existing file"),
    Result::Err(error) => {
      assert!(error.kind() == ErrorKind::ALREADY_EXISTS);
      assert!(error.raw_os_error().is_some());
    }
  }

  let mut appending = match OpenOptions::new()
    .write(true)
    .append(true)
    .create(true)
    .open(&file_view)
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("append opens an existing file"),
  };
  match appending.write_all_bytes(" two".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("append writes at the end"),
  }
  drop(appending);
  let appended = match fs::read(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the appended file is readable"),
  };
  assert_eq!(appended.as_slice(), "one two".as_bytes());

  let truncating = match OpenOptions::new()
    .read(true)
    .write(true)
    .truncate(true)
    .open(&file_view)
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("truncate opens an existing file"),
  };
  drop(truncating);
  let truncated = match fs::read(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the truncated file is readable"),
  };
  assert_eq!(truncated.len(), 0usize);

  let missing = fs_file_path(&base_name, "missing.txt");
  let missing_view = missing.as_path();
  match fs::File::open(&missing_view) {
    Result::Ok(_) => panic("opening a missing file must fail"),
    Result::Err(error) => {
      assert!(error.kind() == ErrorKind::NOT_FOUND);
      assert!(error.raw_os_error().is_some());
      assert_eq!(error.message(), "not found");
    }
  }
  match fs::File::create(&base_name) {
    Result::Ok(_) => panic("a directory cannot be opened as a file"),
    Result::Err(error) => {
      assert!(error.kind() == ErrorKind::IS_DIRECTORY || error.kind() == ErrorKind::PERMISSION_DENIED);
      assert!(error.raw_os_error().is_some());
    }
  }

  let read_only = match OpenOptions::new().read(true).open(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("a read-only handle opens"),
  };
  match read_only.metadata() {
    Result::Ok(metadata) => assert_eq!(metadata.len(), 0u64),
    Result::Err(_) => panic("read-only handles expose metadata"),
  }
  drop(read_only);

  fs_file_cleanup(&base_name);
}

test func fs_file_try_clone_and_legacy_writer_compatibility() {
  let base_name = Path::new("seal-fs-file-clone");
  fs_file_cleanup(&base_name);
  match fs::create_dir(&base_name) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let file_path = fs_file_path(&base_name, "clone.txt");
  let file_view = file_path.as_path();

  let mut original = match OpenOptions::new()
    .read(true)
    .write(true)
    .create(true)
    .truncate(true)
    .open(&file_view)
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the original handle opens"),
  };
  let mut duplicate = match original.try_clone() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("dup succeeds on an open file"),
  };
  drop(original);
  match duplicate.write_all_bytes("cloned".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the duplicate stays usable after the original drops"),
  }
  let legacy = match duplicate.write_all("!".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("Write::write_all accepts bytes"),
  };
  drop(duplicate);

  let contents = match fs::read(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the clone test file is readable"),
  };
  assert_eq!(contents.as_slice(), "cloned!".as_bytes());
  fs_file_cleanup_file(&file_view);
  fs_file_cleanup(&base_name);
}

test func fs_file_read_to_string_rejects_invalid_utf8() {
  let base_name = Path::new("seal-fs-file-utf8");
  fs_file_cleanup(&base_name);
  match fs::create_dir(&base_name) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let file_path = fs_file_path(&base_name, "raw.bin");
  let file_view = file_path.as_path();
  let bytes: [u8; 2] = [0xffu8, 0xfeu8];
  match fs::write(&file_view, &bytes[..]) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("raw bytes are written"),
  }
  let raw = match fs::read(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("raw bytes are read"),
  };
  assert_eq!(raw.as_slice(), &bytes[..]);
  match fs::read_to_string(&file_view) {
    Result::Ok(_) => panic("invalid UTF-8 must be rejected"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_DATA),
  }
  fs_file_cleanup(&base_name);
}

test func fs_file_permissions_and_missing_file_errors() {
  let base_name = Path::new("seal-fs-file-permissions");
  fs_file_cleanup(&base_name);
  match fs::create_dir(&base_name) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let file_path = fs_file_path(&base_name, "permissions.txt");
  let file_view = file_path.as_path();
  match fs::write(&file_view, "data".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the permissions file is created"),
  }
  let metadata = match fs::metadata(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("metadata succeeds"),
  };
  assert(!metadata.permissions().readonly());
  let mut permissions = metadata.permissions();
  permissions.set_readonly(true);
  assert(permissions.readonly());
  match fs::set_permissions(&file_view, permissions) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("changing permissions succeeds"),
  }
  let read_only = match fs::metadata(&file_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("metadata succeeds after changing permissions"),
  };
  assert(read_only.permissions().readonly());
  let mut writable = read_only.permissions();
  writable.set_readonly(false);
  match fs::set_permissions(&file_view, writable) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("restoring permissions succeeds"),
  }

  let missing = fs_file_path(&base_name, "absent.txt");
  let missing_view = missing.as_path();
  match fs::metadata(&missing_view) {
    Result::Ok(_) => panic("metadata must fail for a missing file"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
  match fs::read_to_string(&missing_view) {
    Result::Ok(_) => panic("read_to_string must fail for a missing file"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
  match fs::remove_file(&missing_view) {
    Result::Ok(_) => panic("remove_file must fail for a missing file"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
  fs_file_cleanup(&base_name);
}
