//! Macro capability policy.
//!
//! An invoking package can deny or restore capabilities for a dependency's
//! macros. The table is keyed by package name; a package without an entry uses
//! the default policy, which denies `source`, `config`, and `env` for every
//! dependency and grants everything for a macro of the package itself.

use serde::Deserialize;

/// The `[macro-policy.<package>]` table.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct MacroPolicyManifest {
    /// Capabilities restored for this dependency.
    #[serde(default)]
    pub allow: Vec<String>,
    /// Capabilities denied for this dependency.
    #[serde(default)]
    pub deny: Vec<String>,
    /// A lower step cap for this dependency's macros.
    ///
    /// The cap can only lower the value a macro declares; the language ceiling
    /// remains the upper bound, and no manifest can raise it.
    #[serde(default, rename = "max-steps")]
    pub max_steps: Option<u64>,
}
