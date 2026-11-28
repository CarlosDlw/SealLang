use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path};
use std::sync::Arc;

use url::Url;

/// A path that could not be used as a virtual file path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    /// The path is empty.
    Empty,
    /// The path is not absolute.
    Relative(String),
    /// The path contains a NUL byte.
    Nul,
    /// The URI uses a scheme other than `file`.
    NotFileUri(String),
    /// The URI or path could not be parsed.
    Invalid(String),
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("path is empty"),
            Self::Relative(path) => write!(f, "path `{path}` is not absolute"),
            Self::Nul => f.write_str("path contains a NUL byte"),
            Self::NotFileUri(scheme) => write!(f, "URI scheme `{scheme}` is not supported"),
            Self::Invalid(value) => write!(f, "invalid path `{value}`"),
        }
    }
}

impl std::error::Error for PathError {}

/// A normalized, interned, absolute file path.
///
/// Normalization removes `.` components, resolves `..` inside the filesystem
/// root, uses `/` internally on every platform, and preserves the display form
/// for diagnostics. Equality and hashing use the platform comparison key:
/// case-folded on case-insensitive file systems and byte-exact everywhere else.
#[derive(Clone)]
pub struct VfsPath {
    display: Arc<str>,
    key: Arc<str>,
}

impl VfsPath {
    /// Normalizes an absolute path.
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, PathError> {
        let raw = raw.as_ref();
        if raw.is_empty() {
            return Err(PathError::Empty);
        }
        if raw.contains('\0') {
            return Err(PathError::Nul);
        }
        let normalized = normalize(raw)?;
        Ok(Self::from_normalized(normalized))
    }

    /// Converts a `file:` URI into a normalized path.
    ///
    /// Percent escapes are decoded by the URL parser. Any other scheme is
    /// rejected explicitly; the server never guesses at a virtual file system.
    pub fn from_uri(uri: &str) -> Result<Self, PathError> {
        let url = Url::parse(uri).map_err(|_| PathError::Invalid(uri.to_owned()))?;
        if url.scheme() != "file" {
            return Err(PathError::NotFileUri(url.scheme().to_owned()));
        }
        let path = url
            .to_file_path()
            .map_err(|()| PathError::Invalid(uri.to_owned()))?;
        let path = path
            .to_str()
            .ok_or_else(|| PathError::Invalid(uri.to_owned()))?;
        Self::parse(path)
    }

    /// Returns this path as a `file:` URI.
    ///
    /// Paths that cannot be represented as URIs (which the normalizer rejects
    /// up front) return `None` instead of producing a lossy string.
    pub fn to_uri(&self) -> Option<String> {
        Url::from_file_path(Path::new(self.display.as_ref()))
            .ok()
            .map(|url| url.to_string())
    }

    /// Returns the normalized display form.
    #[inline]
    pub fn as_str(&self) -> &str {
        &self.display
    }

    /// Returns the platform comparison key.
    #[inline]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Returns the parent directory, or `None` at the filesystem root.
    pub fn parent(&self) -> Option<Self> {
        let trimmed = self.display.trim_end_matches('/');
        let position = trimmed.rfind('/')?;
        let parent = if position == 0 {
            "/"
        } else {
            &trimmed[..position]
        };
        Some(Self::from_normalized(parent.to_owned()))
    }

    /// Returns the last path segment, or `None` at the filesystem root.
    pub fn file_name(&self) -> Option<&str> {
        let trimmed = self.display.trim_end_matches('/');
        let position = trimmed.rfind('/')?;
        let name = &trimmed[position + 1..];
        if name.is_empty() { None } else { Some(name) }
    }

    /// Appends a relative path and normalizes the result.
    pub fn join(&self, relative: impl AsRef<str>) -> Result<Self, PathError> {
        let relative = relative.as_ref();
        if relative.is_empty() {
            return Ok(self.clone());
        }
        let combined = format!("{}/{}", self.display.trim_end_matches('/'), relative);
        Self::parse(combined)
    }

    /// Returns `true` when `self` is `other` or a descendant of it, on a
    /// component boundary.
    ///
    /// `/a/bc` is not inside `/a/b`; `/a/b/c` is.
    pub fn is_within(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        let root = other.display.trim_end_matches('/');
        if root.is_empty() {
            // Filesystem root contains every absolute path.
            return true;
        }
        self.display
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
    }

    fn from_normalized(normalized: String) -> Self {
        let key = comparison_key(&normalized);
        Self {
            display: Arc::from(normalized),
            key: Arc::from(key),
        }
    }
}

impl fmt::Debug for VfsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display)
    }
}

impl fmt::Display for VfsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display)
    }
}

impl PartialEq for VfsPath {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for VfsPath {}

impl PartialOrd for VfsPath {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for VfsPath {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key.cmp(&other.key)
    }
}

impl Hash for VfsPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

fn normalize(raw: &str) -> Result<String, PathError> {
    let mut out = String::with_capacity(raw.len());
    let mut has_root = false;
    for component in Path::new(raw).components() {
        match component {
            Component::Prefix(prefix) => {
                let text = prefix.as_os_str().to_string_lossy();
                if text.is_empty() {
                    return Err(PathError::Invalid(raw.to_owned()));
                }
                out.push_str(&text);
            }
            Component::RootDir => {
                has_root = true;
                if !out.ends_with('/') {
                    out.push('/');
                }
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if !has_root {
                    return Err(PathError::Relative(raw.to_owned()));
                }
                pop_segment(&mut out);
            }
            Component::Normal(segment) => {
                if !has_root {
                    return Err(PathError::Relative(raw.to_owned()));
                }
                let segment = segment
                    .to_str()
                    .ok_or_else(|| PathError::Invalid(raw.to_owned()))?;
                if !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(segment);
            }
        }
    }
    if !has_root || out.is_empty() {
        return Err(PathError::Relative(raw.to_owned()));
    }
    Ok(out)
}

fn pop_segment(path: &mut String) {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => path.truncate(1),
        Some(position) => path.truncate(position),
        None => {
            // Only the root or a drive prefix remains; stay at that root.
            let keep = trimmed.len();
            path.truncate(keep);
            path.push('/');
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn comparison_key(path: &str) -> String {
    path.to_lowercase()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn comparison_key(path: &str) -> String {
    path.to_owned()
}
