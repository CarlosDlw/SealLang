// Coverage for `std::path`: lexical components, root and parent rules,
// joins and mutation, prefix operations, formatting, and non-UTF-8 paths.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::ComponentKind;
use std::path::Path;
use std::path::PathBuf;
use std::string::String;
use std::vec::TryReserveError;

func expect_path(result: Result<PathBuf, TryReserveError>) -> PathBuf {
  match result {
    Result::Ok(value) => value,
    Result::Err(_) => panic("path allocation succeeds"),
  }
}

test func path_empty_and_rooted_paths_are_lexically_distinct() {
  let empty = Path::new("");
  assert(empty.is_empty());
  assert_eq!(empty.len(), 0usize);
  assert(!empty.is_absolute());
  assert(!empty.has_root());
  let mut none_components = empty.components();
  assert(!none_components.has_next());
  match empty.parent() {
    Option::Some(_) => panic("the empty path has no parent"),
    Option::None => {}
  }
  match empty.file_name() {
    Option::Some(_) => panic("the empty path has no file name"),
    Option::None => {}
  }
  match empty.file_stem() {
    Option::Some(_) => panic("the empty path has no stem"),
    Option::None => {}
  }
  match empty.extension() {
    Option::Some(_) => panic("the empty path has no extension"),
    Option::None => {}
  }
  match empty.to_str() {
    Option::Some(text) => assert_eq!(text, ""),
    Option::None => panic("the empty path is valid UTF-8"),
  }

  let root = Path::new("/");
  assert(root.is_absolute());
  assert(root.has_root());
  assert_eq!(root.len(), 1usize);
  let mut root_components = root.components();
  assert(root_components.has_next());
  let root_kind = root_components.next().kind();
  assert(root_kind == ComponentKind::RootDir);
  assert(!root_components.has_next());
  match root.parent() {
    Option::Some(_) => panic("the root has no parent"),
    Option::None => {}
  }
  match root.file_name() {
    Option::Some(_) => panic("the root has no file name"),
    Option::None => {}
  }
  let normalized_root = Path::new("///");
  assert!(root == normalized_root);
}

test func relative_paths_expose_components_and_file_parts() {
  let path = Path::new("foo/bar.txt");
  assert(!path.is_absolute());
  assert(!path.has_root());
  assert_eq!(path.len(), 11usize);
  match path.file_name() {
    Option::Some(name) => assert_eq!(name.as_bytes(), "bar.txt".as_bytes()),
    Option::None => panic("the final component is a file name"),
  }
  match path.file_stem() {
    Option::Some(stem) => assert_eq!(stem.as_bytes(), "bar".as_bytes()),
    Option::None => panic("bar.txt has a stem"),
  }
  match path.extension() {
    Option::Some(extension) => assert_eq!(extension.as_bytes(), "txt".as_bytes()),
    Option::None => panic("bar.txt has an extension"),
  }
  let parent = match path.parent() {
    Option::Some(value) => value,
    Option::None => panic("a nested relative path has a parent"),
  };
  assert_eq!(parent.to_str().unwrap(), "foo");

  let mut iterator = path.components();
  let first = iterator.next();
  assert!(first.is_normal());
  assert_eq!(first.as_str().unwrap(), "foo");
  let second = iterator.next();
  assert!(second.is_normal());
  assert_eq!(second.as_str().unwrap(), "bar.txt");
  assert!(!iterator.has_next());

  let many_dots = Path::new("archive.tar.gz");
  match many_dots.file_stem() {
    Option::Some(stem) => assert_eq!(stem.as_bytes(), "archive.tar".as_bytes()),
    Option::None => panic("the last dot splits the stem"),
  }
  match many_dots.extension() {
    Option::Some(extension) => assert_eq!(extension.as_bytes(), "gz".as_bytes()),
    Option::None => panic("the last dot splits the extension"),
  }

  let hidden = Path::new(".profile");
  match hidden.file_stem() {
    Option::Some(stem) => assert_eq!(stem.as_bytes(), ".profile".as_bytes()),
    Option::None => panic("a leading dot is not an extension"),
  }
  match hidden.extension() {
    Option::Some(_) => panic("a leading dot leaves no extension"),
    Option::None => {}
  }

  let trailing_dot = Path::new("name.");
  match trailing_dot.file_stem() {
    Option::Some(stem) => assert_eq!(stem.as_bytes(), "name".as_bytes()),
    Option::None => panic("a trailing dot leaves a stem"),
  }
  match trailing_dot.extension() {
    Option::Some(extension) => assert_eq!(extension.len(), 0usize),
    Option::None => panic("a trailing dot gives an empty extension"),
  }

  let single = Path::new("only");
  let empty_parent = match single.parent() {
    Option::Some(value) => value,
    Option::None => panic("a single component has the empty parent"),
  };
  assert(empty_parent.is_empty());
}

test func path_dot_and_parent_components_follow_the_documented_rules() {
  let relative_dots = Path::new("./a/./b/../c");
  let mut iterator = relative_dots.components();
  let cur = iterator.next();
  assert(cur.is_cur_dir());
  let a = iterator.next();
  assert(a.is_normal());
  assert_eq!(a.as_str().unwrap(), "a");
  let b = iterator.next();
  assert(b.is_normal());
  assert_eq!(b.as_str().unwrap(), "b");
  let parent = iterator.next();
  assert(parent.is_parent_dir());
  assert_eq!(parent.as_str().unwrap(), "..");
  let c = iterator.next();
  assert(c.is_normal());
  assert_eq!(c.as_str().unwrap(), "c");
  assert!(!iterator.has_next());

  let repeated = Path::new("a//b/./c/");
  assert!(repeated == Path::new("a/b/c"));
  assert_eq!(repeated.to_str().unwrap(), "a//b/./c/");
  let parent = match repeated.parent() {
    Option::Some(value) => value,
    Option::None => panic("the trailing separator is ignored for parent"),
  };
  assert_eq!(parent.to_str().unwrap(), "a//b");
  let file_name = match repeated.file_name() {
    Option::Some(value) => value,
    Option::None => panic("the trailing separator is ignored for the name"),
  };
  assert_eq!(file_name.as_bytes(), "c".as_bytes());

  let rooted_dots = Path::new("/./x");
  let mut rooted_components = rooted_dots.components();
  assert(rooted_components.next().is_root_dir());
  let normal = rooted_components.next();
  assert(normal.is_normal());
  assert_eq!(normal.as_str().unwrap(), "x");
  assert!(!rooted_components.has_next());
}

test func path_join_and_prefix_checks_are_component_wise() {
  let base = Path::new("/base");
  let child = expect_path(base.join_str("child"));
  assert_eq!(child.as_path().to_str().unwrap(), "/base/child");
  let with_separator = Path::new("/base/");
  let child_after_separator = expect_path(with_separator.join_str("child"));
  assert_eq!(child_after_separator.as_path().to_str().unwrap(), "/base/child");
  let absolute_child = expect_path(base.join_str("/other"));
  assert_eq!(absolute_child.as_path().to_str().unwrap(), "/other");
  let empty_child = expect_path(base.join_str(""));
  assert_eq!(empty_child.as_path().to_str().unwrap(), "/base");
  let empty_base = Path::new("");
  let only_child = expect_path(empty_base.join_str("x"));
  assert_eq!(only_child.as_path().to_str().unwrap(), "x");

  let nested = Path::new("/foo/bar/baz");
  let foo = Path::new("/foo");
  let fo = Path::new("/fo");
  let empty_path = Path::new("");
  let foobar = Path::new("/foobar");
  let bar_baz = Path::new("bar/baz");
  let bar = Path::new("bar");
  let baz_qux = Path::new("baz/qux");
  let same_path = Path::new("/foo/bar/baz");
  let descendant = Path::new("/foo/bar/baz/qux");
  assert!(nested.starts_with(&foo));
  assert!(nested.starts_with(&empty_path));
  assert!(!nested.starts_with(&fo));
  assert!(!foobar.starts_with(&foo));
  assert!(nested.ends_with(&bar_baz));
  assert!(nested.ends_with(&empty_path));
  assert!(!foobar.ends_with(&bar));
  assert!(!nested.ends_with(&baz_qux));
  assert!(nested.is_ancestor_of(&same_path));
  assert!(nested.is_ancestor_of(&descendant));
  assert!(!nested.is_ancestor_of(&foo));

  let tail = match nested.strip_prefix(&foo) {
    Option::Some(value) => value,
    Option::None => panic("/foo is a prefix"),
  };
  assert_eq!(tail.to_str().unwrap(), "bar/baz");
  let empty_tail = match nested.strip_prefix(&nested) {
    Option::Some(value) => value,
    Option::None => panic("a path is its own prefix"),
  };
  assert(empty_tail.is_empty());
  match nested.strip_prefix(&bar) {
    Option::Some(_) => panic("/bar is not a prefix"),
    Option::None => {}
  }
}

test func path_buffers_push_pop_clear_and_clone() {
  let mut buffer = PathBuf::new();
  assert(buffer.is_empty());
  match buffer.push_str("a") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("push_str allocates"),
  }
  match buffer.push_str("b") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("push_str allocates"),
  }
  assert_eq!(buffer.as_path().to_str().unwrap(), "a/b");
  let buffer_path = buffer.as_path();
  let copy = expect_path(PathBuf::from_path(&buffer_path));
  assert_eq!(copy.as_path().to_str().unwrap(), "a/b");
  assert!(copy.as_path() == buffer_path);

  assert(buffer.pop());
  assert_eq!(buffer.as_path().to_str().unwrap(), "a");
  assert(buffer.pop());
  assert(buffer.is_empty());
  assert(!buffer.pop());

  match buffer.push_str("/root") {
    Result::Ok(_) => {}
    Result::Err(_) => panic("push_str allocates"),
  }
  assert_eq!(buffer.as_path().to_str().unwrap(), "/root");
  let os = buffer.as_os_str();
  assert_eq!(os.as_bytes(), "/root".as_bytes());
  let owned = buffer.into_os_string();
  assert_eq!(owned.as_bytes(), "/root".as_bytes());
  let mut rebuilt = PathBuf::from_os_string(owned);
  assert_eq!(rebuilt.len(), 5usize);
  rebuilt.clear();
  assert(rebuilt.is_empty());
}

test func path_and_path_buffer_format_as_lossy_text() {
  let path = Path::new("alpha/beta");
  let human = format!("{}", path);
  assert_eq!(human.as_str(), "alpha/beta");
  let developer = format!("{:?}", path);
  assert_eq!(developer.as_str(), "\"alpha/beta\"");

  let buffer = expect_path(path.join_str("gamma"));
  let buffer_human = format!("{}", buffer);
  assert_eq!(buffer_human.as_str(), "alpha/beta/gamma");
  let buffer_developer = format!("{:?}", buffer);
  assert_eq!(buffer_developer.as_str(), "\"alpha/beta/gamma\"");
}

@cfg(target.os != "windows")
test func unix_paths_round_trip_non_utf8_os_strings() {
  let bytes: [u8; 3] = [102u8, 0xffu8, 111u8];
  let os = match OsString::from_bytes(&bytes[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("Unix accepts non-UTF-8 bytes"),
  };
  let mut buffer = PathBuf::from_os_string(os);
  let path = buffer.as_path();
  match path.to_str() {
    Option::Some(_) => panic("the path is not valid UTF-8"),
    Option::None => {}
  }
  let lossy = match path.to_string_lossy() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("lossy conversion allocates"),
  };
  let expected = String::from_str("f\u{FFFD}o").unwrap();
  assert_eq!(lossy.as_str(), expected.as_str());
  let name = match path.file_name() {
    Option::Some(value) => value,
    Option::None => panic("the non-UTF-8 path has a name"),
  };
  assert_eq!(name.as_bytes(), &bytes[..]);
  let copied = expect_path(PathBuf::from_path(&path));
  assert_eq!(copied.as_os_str().as_bytes(), &bytes[..]);

  let child_view = OsStr::from_str("child");
  let joined = expect_path(Path::new("parent").join_os(&child_view));
  assert_eq!(joined.as_path().to_str().unwrap(), "parent/child");
  let joined_os = expect_path(path.join_os(&child_view));
  assert_eq!(joined_os.len(), 9usize);
  let joined_name = match joined_os.as_path().file_name() {
    Option::Some(value) => value,
    Option::None => panic("joined path has a name"),
  };
  assert_eq!(joined_name.as_bytes(), "child".as_bytes());

  assert(buffer.pop());
  assert(buffer.is_empty());
}

test func path_try_from_trait_paths_round_trip() {
  let from_text = match PathBuf::try_from("dir/file") {
    Result::Ok(value) => value,
    Result::Err(_) => panic("path allocation succeeds"),
  };
  assert_eq!(from_text.as_path().to_str().unwrap(), "dir/file");

  let borrowed = Path::new("a/b");
  let copied = expect_path(PathBuf::try_from(&borrowed));
  assert_eq!(copied.as_path().to_str().unwrap(), "a/b");

  let text = match String::try_from(from_text) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the path is valid UTF-8"),
  };
  assert_eq!(text.as_str(), "dir/file");
}

@cfg(target.os != "windows")
test func path_string_try_from_recovers_non_utf8_bytes() {
  let bytes: [u8; 3] = [102u8, 0xffu8, 111u8];
  let os = match OsString::from_bytes(&bytes[..]) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("Unix accepts non-UTF-8 bytes"),
  };
  let path = PathBuf::from_os_string(os);
  let failure = match String::try_from(path) {
    Result::Ok(_) => panic("the path is not valid UTF-8"),
    Result::Err(error) => error,
  };
  assert_eq!(failure.utf8_error().valid_up_to(), 1usize);
  let recovered = failure.into_os_string();
  assert_eq!(recovered.as_bytes(), &bytes[..]);
}
