//! Lexical path components and the platform-aware scanner behind them.

module path;

use core::cmp::Eq;
use core::cmp::PartialEq;
use core::option::Option;
use core::str::from_utf8;
use ffi::OsStr;
use ffi::os_str_from_valid_bytes;
use sys::has_root;
use sys::is_separator;
use sys::prefix_len;
use sys::root_len;

/// The category of one lexical path component.
public enum ComponentKind {
  /// A Windows drive, UNC, verbatim, or device prefix.
  Prefix,
  /// The root separator.
  RootDir,
  /// A leading `.` component of a relative path.
  CurDir,
  /// A `..` component.
  ParentDir,
  /// An ordinary name.
  Normal,
}

impl Copy for ComponentKind {}

impl PartialEq for ComponentKind {
  func eq(self: *ComponentKind, other: *ComponentKind) -> bool {
    match *self {
      ComponentKind::Prefix => match *other {
        ComponentKind::Prefix => true,
        _ => false,
      },
      ComponentKind::RootDir => match *other {
        ComponentKind::RootDir => true,
        _ => false,
      },
      ComponentKind::CurDir => match *other {
        ComponentKind::CurDir => true,
        _ => false,
      },
      ComponentKind::ParentDir => match *other {
        ComponentKind::ParentDir => true,
        _ => false,
      },
      ComponentKind::Normal => match *other {
        ComponentKind::Normal => true,
        _ => false,
      },
    }
  }
}

impl Eq for ComponentKind {}

/// One lexical component of a path.
///
/// The view borrows the path bytes. Root components can carry one separator
/// byte, or no bytes for an implicit Windows UNC share root.
public struct Component {
  bytes: *[u8],
  kind: ComponentKind,
  start: usize,
  end: usize,
}

impl Copy for Component {}

impl Component {
  /// Returns the component bytes as an OS string view.
  public func as_os_str(self: *Component) -> OsStr {
    os_str_from_valid_bytes((*self).bytes)
  }

  /// Returns the component bytes as text when they are valid UTF-8.
  public func as_str(self: *Component) -> Option<*str> {
    from_utf8((*self).bytes)
  }

  /// Returns the component category.
  public func kind(self: *Component) -> ComponentKind {
    (*self).kind
  }

  /// Reports whether this is a prefix component.
  public func is_prefix(self: *Component) -> bool {
    (*self).kind == ComponentKind::Prefix
  }

  /// Reports whether this is a root component.
  public func is_root_dir(self: *Component) -> bool {
    (*self).kind == ComponentKind::RootDir
  }

  /// Reports whether this is a leading current-directory component.
  public func is_cur_dir(self: *Component) -> bool {
    (*self).kind == ComponentKind::CurDir
  }

  /// Reports whether this is a parent-directory component.
  public func is_parent_dir(self: *Component) -> bool {
    (*self).kind == ComponentKind::ParentDir
  }

  /// Reports whether this is an ordinary name component.
  public func is_normal(self: *Component) -> bool {
    (*self).kind == ComponentKind::Normal
  }
}

/// A non-allocating iterator over a path's lexical components.
///
/// Separators are normalized, trailing separators are ignored, and `.`
/// components are skipped except for a leading `.` of a relative path. A `..`
/// component is kept.
public struct Components {
  path: *[u8],
  prefix_len: usize,
  root_start: usize,
  root_len: usize,
  has_root: bool,
  index: usize,
  phase: u8,
  started: bool,
}

impl Copy for Components {}

func build_components(bytes: *[u8]) -> Components {
  let prefix = prefix_len(bytes);
  let root = if has_root(bytes) { root_len(bytes) } else { 0usize };
  let phase = if prefix > 0 {
    0u8
  } else if has_root(bytes) {
    1u8
  } else {
    2u8
  };
  Components {
    path: bytes,
    prefix_len: prefix,
    root_start: prefix,
    root_len: root,
    has_root: has_root(bytes),
    index: prefix + root,
    phase: phase,
    started: false,
  }
}

func make_component(
  bytes: *[u8],
  kind: ComponentKind,
  start: usize,
  end: usize,
) -> Component {
  Component {
    bytes: &bytes[start..end],
    kind: kind,
    start: start,
    end: end,
  }
}

func next_component(state: *mut Components) -> Option<Component> {
  let bytes = (*state).path;
  if (*state).phase == 0u8 {
    let prefix = (*state).prefix_len;
    (*state).started = true;
    (*state).phase = if (*state).has_root { 1u8 } else { 2u8 };
    return Option::Some(make_component(bytes, ComponentKind::Prefix, 0usize, prefix));
  }
  if (*state).phase == 1u8 {
    let start = (*state).root_start;
    let end = start + (*state).root_len;
    (*state).started = true;
    (*state).phase = 2u8;
    return Option::Some(make_component(bytes, ComponentKind::RootDir, start, end));
  }
  if (*state).phase == 3u8 {
    return Option::None;
  }
  let length = bytes.len();
  let mut index = (*state).index;
  while index < length {
    while index < length && is_separator(bytes[index]) {
      index += 1;
    }
    if index >= length {
      (*state).index = index;
      (*state).phase = 3u8;
      return Option::None;
    }
    let start = index;
    while index < length && !is_separator(bytes[index]) {
      index += 1;
    }
    let end = index;
    (*state).index = index;
    let size = end - start;
    if size == 1 && bytes[start] == 46u8 {
      if !(*state).started {
        (*state).started = true;
        return Option::Some(make_component(bytes, ComponentKind::CurDir, start, end));
      }
      continue;
    }
    if size == 2 && bytes[start] == 46u8 && bytes[start + 1] == 46u8 {
      (*state).started = true;
      return Option::Some(make_component(bytes, ComponentKind::ParentDir, start, end));
    }
    (*state).started = true;
    return Option::Some(make_component(bytes, ComponentKind::Normal, start, end));
  }
  (*state).index = index;
  (*state).phase = 3u8;
  Option::None
}

impl Iterator for Components {
  type Item = Component;

  func has_next(self: *Components) -> bool {
    let mut probe = *self;
    match next_component(&mut probe) {
      Option::Some(_) => true,
      Option::None => false,
    }
  }

  func next(self: *mut Components) -> Component {
    match next_component(self) {
      Option::Some(component) => component,
      Option::None => panic("path components iterator is exhausted"),
    }
  }
}

func same_bytes(left: *[u8], right: *[u8]) -> bool {
  if left.len() != right.len() {
    return false;
  }
  let mut index = 0usize;
  while index < left.len() {
    if left[index] != right[index] {
      return false;
    }
    index += 1;
  }
  true
}

/// Scalar position of one component, used where returning a borrowed
/// component would keep the iterator borrowed across the next scan.
internal struct ComponentRange {
  start: usize,
  end: usize,
  kind: ComponentKind,
}

impl Copy for ComponentRange {}

/// Returns the final component's byte range and kind.
func last_component_range(bytes: *[u8]) -> Option<ComponentRange> {
  let mut iterator = build_components(bytes);
  if !iterator.has_next() {
    return Option::None;
  }
  let mut start = 0usize;
  let mut end = 0usize;
  let mut kind = ComponentKind::Normal;
  while iterator.has_next() {
    let component = iterator.next();
    start = component.start;
    end = component.end;
    kind = component.kind;
  }
  Option::Some(ComponentRange { start: start, end: end, kind: kind })
}

func same_component(left: Component, right: Component) -> bool {
  if !(left.kind == right.kind) {
    return false;
  }
  match left.kind {
    ComponentKind::RootDir => true,
    ComponentKind::CurDir => true,
    ComponentKind::ParentDir => true,
    ComponentKind::Normal => same_bytes(left.bytes, right.bytes),
    ComponentKind::Prefix => same_bytes(left.bytes, right.bytes),
  }
}
