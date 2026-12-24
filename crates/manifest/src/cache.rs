//! Local cache configuration.

use serde::Deserialize;

/// The root `[cache]` table.
///
/// The budget bounds the total bytes kept under `seal/cache`. The CLI resolves
/// an explicit `SEAL_CACHE_MAX_SIZE` before this value and falls back to the
/// built-in default when both are absent.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct CacheManifest {
    /// Maximum total cache bytes to keep after automatic or manual pruning.
    #[serde(default)]
    pub max_size: Option<u64>,
}
