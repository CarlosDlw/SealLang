//! Server configuration.
//!
//! Configuration is owned by the server and is total: a missing object, an
//! unknown key, or a value of the wrong type leaves the previous/default value
//! in place and records a warning. Initialization never fails because of a
//! client setting.
//!
//! The wire shape is the VS Code section for this extension:
//!
//! ```json
//! {"seal": {"diagnostics": {"enable": true, "initialSweep": true, "maxPerFile": 500}}}
//! ```
//!
//! `initializationOptions` and `workspace/didChangeConfiguration` use the same
//! shape. A top-level object without `seal` is accepted as the section itself,
//! which keeps other clients usable without a wrapper.

use serde_json::Value;

/// The default cap on published diagnostics per file.
pub(crate) const DEFAULT_MAX_PER_FILE: usize = 500;
/// The largest accepted per-file cap.
pub(crate) const MAX_MAX_PER_FILE: usize = 10_000;

/// The diagnostics section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiagnosticsConfig {
    /// Whether any diagnostic is computed or published.
    pub(crate) enable: bool,
    /// Whether the background syntax/header sweep runs after `initialized`.
    pub(crate) initial_sweep: bool,
    /// The maximum number of diagnostics published for one file.
    pub(crate) max_per_file: usize,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            enable: true,
            initial_sweep: true,
            max_per_file: DEFAULT_MAX_PER_FILE,
        }
    }
}

/// The complete server configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Config {
    /// The diagnostics configuration.
    pub(crate) diagnostics: DiagnosticsConfig,
}

impl Config {
    /// Parses `initializationOptions`.
    pub(crate) fn from_initialization(options: Option<&Value>) -> (Self, Vec<String>) {
        let mut config = Self::default();
        let mut warnings = Vec::new();
        if let Some(options) = options {
            config.apply(options, &mut warnings);
        }
        (config, warnings)
    }

    /// Applies a `workspace/didChangeConfiguration` settings object.
    pub(crate) fn apply_settings(&mut self, settings: &Value) -> Vec<String> {
        let mut warnings = Vec::new();
        self.apply(settings, &mut warnings);
        warnings
    }

    fn apply(&mut self, value: &Value, warnings: &mut Vec<String>) {
        if value.is_null() {
            return;
        }
        let Some(section) = section(value, "settings", warnings) else {
            return;
        };
        let Some(diagnostics) = diagnostics_section(section, warnings) else {
            return;
        };
        apply_bool(
            diagnostics,
            "enable",
            &mut self.diagnostics.enable,
            warnings,
        );
        apply_bool(
            diagnostics,
            "initialSweep",
            &mut self.diagnostics.initial_sweep,
            warnings,
        );
        apply_max_per_file(diagnostics, &mut self.diagnostics.max_per_file, warnings);
    }
}

/// Returns the `seal` section, or the value itself when there is no wrapper.
fn section<'a>(value: &'a Value, path: &str, warnings: &mut Vec<String>) -> Option<&'a Value> {
    let Some(object) = value.as_object() else {
        warnings.push(format!("{path} must be an object; keeping the defaults"));
        return None;
    };
    match object.get("seal") {
        Some(seal) => match seal.as_object() {
            Some(_) => Some(seal),
            None => {
                warnings.push(format!(
                    "{path}.seal must be an object; keeping the defaults"
                ));
                None
            }
        },
        None => Some(value),
    }
}

/// Returns the `diagnostics` section.
fn diagnostics_section<'a>(section: &'a Value, warnings: &mut Vec<String>) -> Option<&'a Value> {
    let Some(object) = section.as_object() else {
        warnings.push("seal.diagnostics must be an object; keeping the defaults".to_owned());
        return None;
    };
    match object.get("diagnostics") {
        Some(diagnostics) => {
            if diagnostics.is_object() {
                Some(diagnostics)
            } else {
                warnings
                    .push("seal.diagnostics must be an object; keeping the defaults".to_owned());
                None
            }
        }
        None => None,
    }
}

fn apply_bool(section: &Value, key: &str, target: &mut bool, warnings: &mut Vec<String>) {
    let Some(value) = section.get(key) else {
        return;
    };
    match value.as_bool() {
        Some(value) => *target = value,
        None => warnings.push(format!(
            "seal.diagnostics.{key} must be a boolean; keeping {}",
            *target
        )),
    }
}

fn apply_max_per_file(section: &Value, target: &mut usize, warnings: &mut Vec<String>) {
    let Some(value) = section.get("maxPerFile") else {
        return;
    };
    let Some(number) = value.as_u64() else {
        warnings.push(format!(
            "seal.diagnostics.maxPerFile must be an integer; keeping {target}"
        ));
        return;
    };
    if number == 0 || number > MAX_MAX_PER_FILE as u64 {
        warnings.push(format!(
            "seal.diagnostics.maxPerFile must be between 1 and {MAX_MAX_PER_FILE}; keeping {target}"
        ));
        return;
    }
    *target = number as usize;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Config, DEFAULT_MAX_PER_FILE, DiagnosticsConfig};

    #[test]
    fn defaults_are_stable_and_complete() {
        let config = Config::default();
        assert!(config.diagnostics.enable);
        assert!(config.diagnostics.initial_sweep);
        assert_eq!(config.diagnostics.max_per_file, DEFAULT_MAX_PER_FILE);
    }

    #[test]
    fn initialization_options_are_read_from_the_seal_section() {
        let options = json!({
            "seal": {
                "diagnostics": {
                    "enable": false,
                    "initialSweep": false,
                    "maxPerFile": 42,
                }
            }
        });
        let (config, warnings) = Config::from_initialization(Some(&options));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            config.diagnostics,
            DiagnosticsConfig {
                enable: false,
                initial_sweep: false,
                max_per_file: 42,
            }
        );
    }

    #[test]
    fn a_top_level_diagnostics_object_is_accepted() {
        let options = json!({"diagnostics": {"maxPerFile": 7}});
        let (config, warnings) = Config::from_initialization(Some(&options));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.diagnostics.max_per_file, 7);
    }

    #[test]
    fn wrong_types_and_ranges_keep_the_previous_value() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {
                "diagnostics": {
                    "enable": "yes",
                    "initialSweep": 1,
                    "maxPerFile": 0,
                }
            }
        }));
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert_eq!(config, Config::default());
    }

    #[test]
    fn an_out_of_range_cap_is_rejected() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {"diagnostics": {"maxPerFile": 10_001}}
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(config.diagnostics.max_per_file, DEFAULT_MAX_PER_FILE);
    }

    #[test]
    fn a_non_object_section_is_reported() {
        let (config, warnings) = Config::from_initialization(Some(&json!("broken")));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(config, Config::default());
    }

    #[test]
    fn a_changed_setting_replaces_only_its_field() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {"diagnostics": {"maxPerFile": 12}}
        }));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(config.diagnostics.enable);
        assert!(config.diagnostics.initial_sweep);
        assert_eq!(config.diagnostics.max_per_file, 12);
    }
}
