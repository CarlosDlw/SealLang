//! Per-action temporary directories with cleanup on every exit path.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A unique work directory below the cache temp root.
///
/// The directory is removed when the guard drops, so success, failure, and
/// cancellation all clean up without repeating explicit removal calls at each
/// return site.
pub(crate) struct WorkDir {
    path: PathBuf,
}

impl WorkDir {
    /// Creates a fresh directory named `<prefix>-<pid>-<nonce>`.
    pub(crate) fn create(temp_root: &Path, prefix: &str) -> std::io::Result<Self> {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let nonce = now
            .saturating_mul(1_000_000)
            .saturating_add(u128::from(sequence));
        let path = temp_root.join(format!("{prefix}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    /// Returns the directory path.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::WorkDir;

    #[test]
    fn dropping_the_guard_removes_the_work_directory() {
        let root = std::env::temp_dir().join(format!(
            "seal-build-workdir-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("test root");
        let path = {
            let work = WorkDir::create(&root, "action").expect("work directory");
            let path = work.path().to_path_buf();
            assert!(path.is_dir());
            std::fs::write(path.join("nested.tmp"), b"data").expect("nested file");
            path
        };
        assert!(!path.exists(), "the guard removes the directory on drop");
        let _ = std::fs::remove_dir_all(&root);
    }
}
