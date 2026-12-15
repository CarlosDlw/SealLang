module sys;

// Platform path syntax and OS-string encoding rules.
//
// `path` calls only these helpers, never a C library directly. Unix treats a
// path as arbitrary non-NUL bytes and recognizes `/` as the separator. Windows
// recognizes both `/` and `\`, keeps drive and UNC prefixes, and validates the
// canonical WTF-8 byte representation used at the portable boundary.

@cfg(target.os == "windows")
internal func is_separator(byte: u8) -> bool {
  byte == 47u8 || byte == 92u8
}

@cfg(target.os != "windows")
internal func is_separator(byte: u8) -> bool {
  byte == 47u8
}

@cfg(target.os == "windows")
internal func separator_byte() -> u8 {
  92u8
}

@cfg(target.os != "windows")
internal func separator_byte() -> u8 {
  47u8
}

@cfg(target.os == "windows")
func is_ascii_letter(byte: u8) -> bool {
  (byte >= 65u8 && byte <= 90u8) || (byte >= 97u8 && byte <= 122u8)
}

@cfg(target.os == "windows")
func is_windows_separator(byte: u8) -> bool {
  byte == 47u8 || byte == 92u8
}

/// Returns the byte length of the Windows root prefix, or zero when there is
/// no drive, UNC, verbatim, or device prefix.
@cfg(target.os == "windows")
internal func prefix_len(path: *[u8]) -> usize {
  let length = path.len();
  if length >= 2 && path[0] == 92u8 && path[1] == 92u8 {
    // Verbatim prefix `\\?\`.
    if length >= 4 && path[2] == 63u8 && path[3] == 92u8 {
      // Verbatim UNC prefix `\\?\UNC\server\share`.
      if length >= 8
        && path[4] == 85u8
        && path[5] == 78u8
        && path[6] == 67u8
        && path[7] == 92u8
      {
        let mut index = 8usize;
        let server_start = index;
        while index < length && !is_windows_separator(path[index]) {
          index += 1;
        }
        if index == server_start || index >= length {
          return 4usize;
        }
        index += 1;
        let share_start = index;
        while index < length && !is_windows_separator(path[index]) {
          index += 1;
        }
        if index == share_start {
          return 4usize;
        }
        return index;
      }
      // Verbatim disk prefix `\\?\C:`.
      if length >= 6
        && is_ascii_letter(path[4])
        && path[5] == 58u8
      {
        return 6usize;
      }
      return 4usize;
    }
    // Device namespace prefix `\\.\`.
    if length >= 4 && path[2] == 46u8 && path[3] == 92u8 {
      return 4usize;
    }
    // UNC prefix `\\server\share`.
    let mut index = 2usize;
    let server_start = index;
    while index < length && !is_windows_separator(path[index]) {
      index += 1;
    }
    if index == server_start || index >= length {
      return 0usize;
    }
    index += 1;
    let share_start = index;
    while index < length && !is_windows_separator(path[index]) {
      index += 1;
    }
    if index == share_start {
      return 0usize;
    }
    return index;
  }
  // Drive prefix `C:`.
  if length >= 2 && is_ascii_letter(path[0]) && path[1] == 58u8 {
    return 2usize;
  }
  0usize
}

@cfg(target.os == "windows")
func is_unc_prefix(path: *[u8]) -> bool {
  let length = path.len();
  if length < 2 || path[0] != 92u8 || path[1] != 92u8 {
    return false;
  }
  if length >= 4 && path[2] == 63u8 && path[3] == 92u8 {
    return length >= 8
      && path[4] == 85u8
      && path[5] == 78u8
      && path[6] == 67u8
      && path[7] == 92u8;
  }
  if length >= 4 && path[2] == 46u8 && path[3] == 92u8 {
    return false;
  }
  true
}

/// Returns one when a root separator follows the prefix.
@cfg(target.os == "windows")
internal func root_len(path: *[u8]) -> usize {
  let prefix = prefix_len(path);
  if prefix < path.len() && is_windows_separator(path[prefix]) {
    1usize
  } else {
    0usize
  }
}

@cfg(target.os == "windows")
internal func has_root(path: *[u8]) -> bool {
  if root_len(path) > 0 {
    return true;
  }
  let prefix = prefix_len(path);
  prefix > 0 && prefix == path.len() && is_unc_prefix(path)
}

@cfg(target.os == "windows")
internal func is_absolute(path: *[u8]) -> bool {
  let prefix = prefix_len(path);
  if prefix == 0 {
    return false;
  }
  if root_len(path) > 0 {
    return true;
  }
  if is_unc_prefix(path) && prefix == path.len() {
    return true;
  }
  // A device namespace path such as `\\.\pipe` names an absolute device.
  path.len() >= 4 && path[2] == 46u8 && path[3] == 92u8
}

@cfg(target.os != "windows")
internal func prefix_len(path: *[u8]) -> usize {
  let _ = path;
  0usize
}

@cfg(target.os != "windows")
internal func root_len(path: *[u8]) -> usize {
  if path.len() > 0 && path[0] == 47u8 {
    1usize
  } else {
    0usize
  }
}

@cfg(target.os != "windows")
internal func has_root(path: *[u8]) -> bool {
  root_len(path) > 0
}

@cfg(target.os != "windows")
internal func is_absolute(path: *[u8]) -> bool {
  has_root(path)
}

@cfg(target.os != "windows")
internal func is_valid_os_bytes(bytes: *[u8]) -> bool {
  let _ = bytes;
  true
}

@cfg(target.os == "windows")
func is_continuation(byte: u8) -> bool {
  byte >= 0x80u8 && byte <= 0xbfu8
}

/// Validates canonical WTF-8 for a Windows OS string.
///
/// ASCII, valid UTF-8 scalar values, and unpaired UTF-16 surrogates encoded as
/// three-byte sequences are accepted. Surrogate pairs must use the four-byte
/// scalar form; a separate high-surrogate sequence followed by a low-surrogate
/// sequence is rejected so every UTF-16 code-unit sequence has exactly one
/// representation.
@cfg(target.os == "windows")
internal func is_valid_os_bytes(bytes: *[u8]) -> bool {
  let length = bytes.len();
  let mut index = 0usize;
  let mut pending_high = false;
  while index < length {
    let first = bytes[index];
    if first <= 0x7fu8 {
      pending_high = false;
      index += 1;
      continue;
    }
    if first >= 0xc2u8 && first <= 0xdfu8 {
      if length - index < 2 || !is_continuation(bytes[index + 1]) {
        return false;
      }
      pending_high = false;
      index += 2;
      continue;
    }
    if first >= 0xe0u8 && first <= 0xefu8 {
      if length - index < 3 || !is_continuation(bytes[index + 2]) {
        return false;
      }
      let second = bytes[index + 1];
      let lower = if first == 0xe0u8 { 0xa0u8 } else { 0x80u8 };
      let upper = if first == 0xedu8 { 0xbfu8 } else { 0xbfu8 };
      if second < lower || second > upper {
        return false;
      }
      let scalar =
        ((first as u32 - 0xe0u32) * 4096u32)
          + ((second as u32 - 0x80u32) * 64u32)
          + (bytes[index + 2] as u32 - 0x80u32);
      if scalar >= 0xd800u32 && scalar <= 0xdbffu32 {
        pending_high = true;
      } else if scalar >= 0xdc00u32 && scalar <= 0xdfffu32 {
        if pending_high {
          return false;
        }
        pending_high = false;
      } else {
        pending_high = false;
      }
      index += 3;
      continue;
    }
    if first >= 0xf0u8 && first <= 0xf4u8 {
      if length - index < 4
        || !is_continuation(bytes[index + 2])
        || !is_continuation(bytes[index + 3])
      {
        return false;
      }
      let second = bytes[index + 1];
      let lower = if first == 0xf0u8 { 0x90u8 } else { 0x80u8 };
      let upper = if first == 0xf4u8 { 0x8fu8 } else { 0xbfu8 };
      if second < lower || second > upper {
        return false;
      }
      pending_high = false;
      index += 4;
      continue;
    }
    return false;
  }
  true
}
