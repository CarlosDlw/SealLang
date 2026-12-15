// Coverage for `std::fs` directories, metadata, links, copy, rename,
// canonicalization, and symlink-safe recursive removal.

use std::fs;
use std::fs::FileType;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;
use std::string::String;

func fs_tree_buf(value: *str) -> PathBuf {
  match PathBuf::from_str(value) {
    Result::Ok(path) => path,
    Result::Err(_) => panic("the test path allocates"),
  }
}

func fs_tree_join(base: *Path, name: *str) -> PathBuf {
  match base.join_str(name) {
    Result::Ok(path) => path,
    Result::Err(_) => panic("the test path allocates"),
  }
}

func fs_tree_cleanup(path: *Path) {
  match fs::remove_dir_all(path) {
    Result::Ok(_) => {}
    Result::Err(_) => {}
  }
}

test func fs_tree_create_directories_and_iterate_entries() {
  let base = fs_tree_buf("seal-fs-tree-basic");
  let base_view = base.as_path();
  fs_tree_cleanup(&base_view);
  let mut nested = fs_tree_join(&base_view, "a");
  match nested.push_str("b") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("nested path grows"),
  }
  match nested.push_str("c") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("nested path grows"),
  }
  let nested_view = nested.as_path();
  match fs::create_dir_all(&nested_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("create_dir_all builds missing parents"),
  }
  match fs::create_dir_all(&nested_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("create_dir_all accepts an existing directory"),
  }
  let nested_metadata = match fs::metadata(&nested_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the nested directory has metadata"),
  };
  assert(nested_metadata.is_dir());
  assert(nested_metadata.file_type() == FileType::Directory);

  let short = fs_tree_join(&base_view, "short.txt");
  let short_view = short.as_path();
  match fs::write(&short_view, "hi".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the short file is created"),
  }
  let long_name = "seal_long_directory_entry_name_that_exceeds_the_initial_thirty_two_byte_buffer";
  let long_file = fs_tree_join(&base_view, long_name);
  let long_view = long_file.as_path();
  match fs::write(&long_view, "long".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the long-named file is created"),
  }
  let empty = fs_tree_join(&base_view, "empty");
  let empty_view = empty.as_path();
  match fs::create_dir(&empty_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the empty directory is created"),
  }
  let nested_file = fs_tree_join(&nested_view, "nested.txt");
  let nested_file_view = nested_file.as_path();
  match fs::write(&nested_file_view, "deep".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the nested file is created"),
  }

  let short_metadata = match fs::metadata(&short_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the short file has metadata"),
  };
  assert(short_metadata.is_file());
  assert_eq!(short_metadata.len(), 2u64);
  match short_metadata.modified() {
    Option::Some(timestamp) => assert!(timestamp.unix_seconds() > 0u64),
    Option::None => panic("the host provides a modification time"),
  }

  let mut reader = match fs::read_dir(&base_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("read_dir opens the directory"),
  };
  let mut count = 0usize;
  let mut saw_short = false;
  let mut saw_long = false;
  let mut saw_a = false;
  let mut saw_empty = false;
  while true {
    let next = reader.next();
    let entry = match next {
      Option::Some(result) => {
        match result {
          Result::Ok(value) => value,
          Result::Err(_) => panic("directory iteration succeeds"),
        }
      }
      Option::None => { break; }
    };
    count += 1;
    let name = entry.file_name();
    let text = match name.to_str() {
      Result::Ok(value) => value,
      Result::Err(_) => panic("the test entry names are UTF-8"),
    };
    assert(!(text == "."));
    assert(!(text == ".."));
    if text == "short.txt" {
      saw_short = true;
      let kind = match entry.file_type() {
        Result::Ok(value) => value,
        Result::Err(_) => panic("entry file_type succeeds"),
      };
      assert(kind.is_file());
      let metadata = match entry.metadata() {
        Result::Ok(value) => value,
        Result::Err(_) => panic("entry metadata succeeds"),
      };
      assert_eq!(metadata.len(), 2u64);
    } else if text == long_name {
      saw_long = true;
      let metadata = match entry.metadata() {
        Result::Ok(value) => value,
        Result::Err(_) => panic("long entry metadata succeeds"),
      };
      assert_eq!(metadata.len(), 4u64);
    } else if text == "a" {
      saw_a = true;
      let kind = match entry.file_type() {
        Result::Ok(value) => value,
        Result::Err(_) => panic("entry file_type succeeds"),
      };
      assert(kind.is_dir());
    } else if text == "empty" {
      saw_empty = true;
    } else {
      panic("unexpected entry in the test directory");
    }
    let entry_path = match entry.path() {
      Result::Ok(value) => value,
      Result::Err(_) => panic("entry path allocates"),
    };
    let expected = fs_tree_join(&base_view, text);
    assert!(entry_path.as_path() == expected.as_path());
  }
  assert_eq!(count, 4usize);
  assert(saw_short);
  assert(saw_long);
  assert(saw_a);
  assert(saw_empty);
  reader.close();
  match reader.next() {
    Option::Some(_) => panic("a closed iterator yields nothing"),
    Option::None => {}
  }
  drop(reader);

  let mut again = match fs::read_dir(&base_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("read_dir reopens the directory"),
  };
  match again.next() {
    Option::Some(result) => match result {
      Result::Ok(entry) => drop(entry),
      Result::Err(_) => panic("the first entry is readable"),
    },
    Option::None => panic("the directory is not empty"),
  }
  again.close();
  match again.next() {
    Option::Some(_) => panic("closing early ends iteration"),
    Option::None => {}
  }

  let mut empty_reader = match fs::read_dir(&empty_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("read_dir opens the empty directory"),
  };
  match empty_reader.next() {
    Option::Some(_) => panic("an empty directory has no entries"),
    Option::None => {}
  }

  match fs::create_dir(&base_view) {
    Result::Ok(_) => panic("create_dir rejects an existing directory"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::ALREADY_EXISTS),
  }
  let missing_parent = fs_tree_buf("seal-fs-tree-no-parent");
  let missing_parent_view = missing_parent.as_path();
  fs_tree_cleanup(&missing_parent_view);
  let missing_child = fs_tree_join(&missing_parent_view, "child");
  let missing_child_view = missing_child.as_path();
  match fs::create_dir(&missing_child_view) {
    Result::Ok(_) => panic("create_dir does not create parents"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
  match fs::create_dir_all(&short_view) {
    Result::Ok(_) => panic("create_dir_all rejects a regular file"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::ALREADY_EXISTS),
  }
  match fs::remove_dir(&base_view) {
    Result::Ok(_) => panic("a non-empty directory cannot be removed"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::DIRECTORY_NOT_EMPTY),
  }
  match fs::remove_dir(&short_view) {
    Result::Ok(_) => panic("a file is not a directory"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_DIRECTORY),
  }
  match fs::remove_dir_all(&short_view) {
    Result::Ok(_) => panic("remove_dir_all rejects a file"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_DIRECTORY),
  }
  match fs::read_dir(&missing_parent_view) {
    Result::Ok(_) => panic("read_dir fails for a missing directory"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
  fs_tree_cleanup(&base_view);
  match fs::metadata(&base_view) {
    Result::Ok(_) => panic("the removed tree no longer exists"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
}

test func fs_tree_copy_hard_link_rename_and_canonicalize() {
  let base = fs_tree_buf("seal-fs-tree-links");
  let base_view = base.as_path();
  fs_tree_cleanup(&base_view);
  match fs::create_dir_all(&base_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let source = fs_tree_join(&base_view, "source.txt");
  let source_view = source.as_path();
  match fs::write(&source_view, "payload".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the source file is created"),
  }
  let copied = fs_tree_join(&base_view, "copied.txt");
  let copied_view = copied.as_path();
  let copied_bytes = match fs::copy(&source_view, &copied_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("copy succeeds"),
  };
  assert_eq!(copied_bytes, 7u64);
  let copied_contents = match fs::read(&copied_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the copy is readable"),
  };
  assert_eq!(copied_contents.as_slice(), "payload".as_bytes());

  match fs::copy(&source_view, &source_view) {
    Result::Ok(_) => panic("copying a file onto itself must fail"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_INPUT),
  }
  let missing = fs_tree_join(&base_view, "missing-source.txt");
  let missing_view = missing.as_path();
  match fs::copy(&missing_view, &copied_view) {
    Result::Ok(_) => panic("copy requires the source to exist"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }

  let hard = fs_tree_join(&base_view, "hard.txt");
  let hard_view = hard.as_path();
  match fs::hard_link(&source_view, &hard_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("hard_link succeeds on the same filesystem"),
  }
  match fs::write(&source_view, "updated".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("truncating through the original succeeds"),
  }
  let hard_contents = match fs::read(&hard_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the hard link is readable"),
  };
  assert_eq!(hard_contents.as_slice(), "updated".as_bytes());
  match fs::hard_link(&missing_view, &hard_view) {
    Result::Ok(_) => panic("hard_link requires the original to exist"),
    Result::Err(error) => {
      assert!(error.kind() == ErrorKind::NOT_FOUND || error.kind() == ErrorKind::ALREADY_EXISTS);
    }
  }

  let renamed = fs_tree_join(&base_view, "renamed.txt");
  let renamed_view = renamed.as_path();
  match fs::rename(&source_view, &renamed_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("rename moves the file"),
  }
  match fs::metadata(&source_view) {
    Result::Ok(_) => panic("the old name is gone after rename"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
  let renamed_contents = match fs::read(&renamed_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the renamed file is readable"),
  };
  assert_eq!(renamed_contents.as_slice(), "updated".as_bytes());
  match fs::rename(&missing_view, &renamed_view) {
    Result::Ok(_) => panic("rename requires the source to exist"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }

  let canonical = match fs::canonicalize(&renamed_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("canonicalize resolves an existing file"),
  };
  assert(canonical.as_path().is_absolute());
  match canonical.as_path().file_name() {
    Option::Some(name) => assert_eq!(name.as_bytes(), "renamed.txt".as_bytes()),
    Option::None => panic("the canonical path keeps the file name"),
  }
  match fs::canonicalize(&missing_view) {
    Result::Ok(_) => panic("canonicalize fails for a missing path"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }

  fs_tree_cleanup(&base_view);
}

@cfg(target.os != "windows")
test func fs_tree_symlink_links_and_long_paths() {
  let base = fs_tree_buf("seal-fs-tree-symlink-basic");
  let base_view = base.as_path();
  fs_tree_cleanup(&base_view);
  match fs::create_dir_all(&base_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the test directory is created"),
  }
  let target = fs_tree_join(&base_view, "target.txt");
  let target_view = target.as_path();
  match fs::write(&target_view, "linked".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the symlink target is created"),
  }
  let link = fs_tree_join(&base_view, "link");
  let link_view = link.as_path();
  let relative_target = Path::new("target.txt");
  match fs::symlink(&relative_target, &link_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("creating a relative symlink succeeds"),
  }
  let link_metadata = match fs::symlink_metadata(&link_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("symlink metadata is available"),
  };
  assert(link_metadata.is_symlink());
  assert(link_metadata.file_type() == FileType::Symlink);
  let followed = match fs::metadata(&link_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("metadata follows the symlink"),
  };
  assert(followed.is_file());
  assert_eq!(followed.len(), 6u64);
  let link_contents = match fs::read(&link_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("reading through the symlink succeeds"),
  };
  assert_eq!(link_contents.as_slice(), "linked".as_bytes());

  let recorded = match fs::read_link(&link_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("read_link reads the target"),
  };
  assert_eq!(recorded.as_os_str().as_bytes(), "target.txt".as_bytes());
  match fs::read_link(&target_view) {
    Result::Ok(_) => panic("read_link rejects a regular file"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::INVALID_INPUT),
  }

  let mut long_target = String::from_str("prefix_").unwrap();
  let mut segment = 0usize;
  while segment < 30 {
    long_target.push_str("abcdefghij/");
    segment += 1;
  }
  long_target.push_str("target.txt");
  let long_link = fs_tree_join(&base_view, "long_link");
  let long_link_view = long_link.as_path();
  let long_target_view = Path::new(long_target.as_str());
  match fs::symlink(&long_target_view, &long_link_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("creating a long-target symlink succeeds"),
  }
  let long_recorded = match fs::read_link(&long_link_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("read_link grows its buffer for long targets"),
  };
  assert_eq!(long_recorded.as_os_str().as_bytes(), long_target.as_bytes());

  let loop_a = fs_tree_join(&base_view, "loop_a");
  let loop_b = fs_tree_join(&base_view, "loop_b");
  let loop_a_view = loop_a.as_path();
  let loop_b_view = loop_b.as_path();
  let loop_b_target = Path::new("loop_b");
  match fs::symlink(&loop_b_target, &loop_a_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("creating the first loop link succeeds"),
  }
  let loop_a_target = Path::new("loop_a");
  match fs::symlink(&loop_a_target, &loop_b_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("creating the second loop link succeeds"),
  }
  match fs::canonicalize(&loop_a_view) {
    Result::Ok(_) => panic("a symlink loop has no canonical path"),
    Result::Err(error) => {
      assert!(error.kind() == ErrorKind::INVALID_INPUT);
      assert!(error.raw_os_error().is_some());
    }
  }

  let stale_deep = Path::new("seal-fs-tree-symlink-deep");
  fs_tree_cleanup(&stale_deep);
  let mut deep = fs_tree_buf("seal-fs-tree-symlink-deep");
  let mut level = 0usize;
  while level < 16 {
    match deep.push_str("segment_abcdefghij") {
      Result::Ok(_) => {}
      Result::Err(_) => panic("building the deep path succeeds"),
    }
    level += 1;
  }
  let deep_view = deep.as_path();
  match fs::create_dir_all(&deep_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the deep tree is created"),
  }
  let leaf = fs_tree_join(&deep_view, "leaf.txt");
  let leaf_view = leaf.as_path();
  match fs::write(&leaf_view, "leaf".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the deep leaf is created"),
  }
  let resolved = match fs::canonicalize(&deep_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("canonicalize grows its buffer for deep paths"),
  };
  assert(resolved.as_path().is_absolute());
  assert(resolved.len() > 256usize);
  let resolved_leaf = match fs::canonicalize(&leaf_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("canonicalize resolves the deep leaf"),
  };
  match resolved_leaf.as_path().file_name() {
    Option::Some(name) => assert_eq!(name.as_bytes(), "leaf.txt".as_bytes()),
    Option::None => panic("the canonical leaf keeps its name"),
  }
  fs_tree_cleanup(&deep_view);
  fs_tree_cleanup(&base_view);
}

@cfg(target.os != "windows")
test func fs_tree_remove_dir_all_does_not_follow_symlinks() {
  let base = fs_tree_buf("seal-fs-tree-safe");
  let outside = fs_tree_buf("seal-fs-tree-outside");
  let target = fs_tree_buf("seal-fs-tree-link-target");
  let link_root = fs_tree_buf("seal-fs-tree-link-root");
  let base_view = base.as_path();
  let outside_view = outside.as_path();
  let target_view = target.as_path();
  let link_root_view = link_root.as_path();
  fs_tree_cleanup(&base_view);
  fs_tree_cleanup(&outside_view);
  fs_tree_cleanup(&target_view);
  match fs::remove_file(&link_root_view) {
    Result::Ok(_) => {}
    Result::Err(_) => {}
  }

  match fs::create_dir_all(&base_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the removal tree is created"),
  }
  match fs::create_dir_all(&outside_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the outside directory is created"),
  }
  match fs::create_dir_all(&target_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the link target directory is created"),
  }
  let victim = fs_tree_join(&outside_view, "victim.txt");
  let victim_view = victim.as_path();
  match fs::write(&victim_view, "keep".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the outside file is created"),
  }
  let kept = fs_tree_join(&target_view, "kept.txt");
  let kept_view = kept.as_path();
  match fs::write(&kept_view, "stay".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the link target file is created"),
  }
  let tree = fs_tree_join(&base_view, "tree");
  let tree_view = tree.as_path();
  match fs::create_dir(&tree_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the nested tree directory is created"),
  }
  let inside = fs_tree_join(&tree_view, "inside.txt");
  let inside_view = inside.as_path();
  match fs::write(&inside_view, "inner".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the nested file is created"),
  }
  let escape = fs_tree_join(&tree_view, "escape");
  let escape_view = escape.as_path();
  let escape_target = Path::new("../../seal-fs-tree-outside");
  match fs::symlink(&escape_target, &escape_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the escape symlink is created"),
  }
  let victim_before = match fs::read(&victim_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the outside file is readable before removal"),
  };
  assert_eq!(victim_before.len(), 4usize);

  match fs::remove_dir_all(&base_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("remove_dir_all removes the tree"),
  }
  match fs::metadata(&base_view) {
    Result::Ok(_) => panic("the removed tree is gone"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
  let kept_contents = match fs::read(&victim_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the symlink target outside the tree survives"),
  };
  assert_eq!(kept_contents.as_slice(), "keep".as_bytes());

  let link_target = Path::new("seal-fs-tree-link-target");
  match fs::symlink(&link_target, &link_root_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the root symlink is created"),
  }
  match fs::remove_dir_all(&link_root_view) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("remove_dir_all removes a symlink target itself as a link"),
  }
  match fs::symlink_metadata(&link_root_view) {
    Result::Ok(_) => panic("the root symlink is gone"),
    Result::Err(error) => assert!(error.kind() == ErrorKind::NOT_FOUND),
  }
  let kept_target_contents = match fs::read(&kept_view) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the link target directory survives"),
  };
  assert_eq!(kept_target_contents.as_slice(), "stay".as_bytes());

  fs_tree_cleanup(&outside_view);
  fs_tree_cleanup(&target_view);
}
