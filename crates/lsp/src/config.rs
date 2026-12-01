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
//! {"seal": {
//!   "diagnostics": {"enable": true, "initialSweep": true, "maxPerFile": 500},
//!   "check": {"onSave": "analysis", "path": "", "timeoutSeconds": 30, "offline": false},
//!   "inlayHints": {
//!     "enable": true, "typeHints": true, "parameterHints": true,
//!     "genericHints": true, "returnTypeHints": true
//!   },
//!   "signatureHelp": {"enable": true}
//! }}
//! ```
//!
//! `initializationOptions` and `workspace/didChangeConfiguration` use the same
//! shape. A top-level object without `seal` is accepted as the section itself,
//! which keeps other clients usable without a wrapper.

use std::time::Duration;

use serde_json::Value;

/// The default completion item cap.
pub(crate) const DEFAULT_COMPLETION_MAX_ITEMS: usize = 500;
/// The smallest accepted completion item cap.
pub(crate) const MIN_COMPLETION_MAX_ITEMS: usize = 50;
/// The largest accepted completion item cap.
pub(crate) const MAX_COMPLETION_MAX_ITEMS: usize = 2_000;
/// The default cap on published diagnostics per file.
pub(crate) const DEFAULT_MAX_PER_FILE: usize = 500;
/// The largest accepted per-file cap.
pub(crate) const MAX_MAX_PER_FILE: usize = 10_000;
/// The default budget of one checker process.
pub(crate) const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest accepted checker budget.
pub(crate) const MAX_CHECK_TIMEOUT_SECONDS: u64 = 300;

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

/// How the on-save checker runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CheckMode {
    /// No compiler process runs on save.
    #[default]
    Off,
    /// The frontend and borrow checker run; no code is generated.
    Analysis,
    /// The frontend, borrow checker, and code generation run.
    Codegen,
}

impl CheckMode {
    /// Returns the wire name of the mode.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Analysis => "analysis",
            Self::Codegen => "codegen",
        }
    }
}

/// The on-save checker section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckConfig {
    /// Whether and how deeply the compiler runs on save.
    pub(crate) mode: CheckMode,
    /// An explicit `seal` executable; empty resolves automatically.
    pub(crate) path: String,
    /// The budget after which the child is killed.
    pub(crate) timeout: Duration,
    /// Whether the checker resolves dependencies from the lockfile only.
    pub(crate) offline: bool,
}

impl Default for CheckConfig {
    fn default() -> Self {
        Self {
            mode: CheckMode::Off,
            path: String::new(),
            timeout: DEFAULT_CHECK_TIMEOUT,
            offline: false,
        }
    }
}

/// The inlay-hint categories and the master switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InlayHintsConfig {
    /// Whether any inlay hint is returned.
    pub(crate) enable: bool,
    /// Whether inferred binding and closure-parameter types are returned.
    pub(crate) type_hints: bool,
    /// Whether call parameter names are returned.
    pub(crate) parameter_hints: bool,
    /// Whether inferred generic arguments are returned.
    pub(crate) generic_hints: bool,
    /// Whether inferred non-unit return types are returned.
    pub(crate) return_type_hints: bool,
}

impl Default for InlayHintsConfig {
    fn default() -> Self {
        Self {
            enable: true,
            type_hints: true,
            parameter_hints: true,
            generic_hints: true,
            return_type_hints: true,
        }
    }
}

/// The completion section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompletionConfig {
    /// Whether completion runs at all.
    pub(crate) enable: bool,
    /// Whether names from other modules may add an import edit.
    pub(crate) auto_import: bool,
    /// Whether structural snippets are offered.
    pub(crate) snippets: bool,
    /// The maximum number of items one response carries.
    pub(crate) max_items: usize,
}

impl Default for CompletionConfig {
    fn default() -> Self {
        Self {
            enable: true,
            auto_import: true,
            snippets: true,
            max_items: DEFAULT_COMPLETION_MAX_ITEMS,
        }
    }
}

/// The signature-help section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SignatureHelpConfig {
    /// Whether a request computes anything at all.
    pub(crate) enable: bool,
}

impl Default for SignatureHelpConfig {
    fn default() -> Self {
        Self { enable: true }
    }
}

/// The complete server configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Config {
    /// The diagnostics configuration.
    pub(crate) diagnostics: DiagnosticsConfig,
    /// The on-save checker configuration.
    pub(crate) check: CheckConfig,
    /// The inlay-hint configuration.
    pub(crate) inlay_hints: InlayHintsConfig,
    /// The completion configuration.
    pub(crate) completion: CompletionConfig,
    /// The signature-help configuration.
    pub(crate) signature_help: SignatureHelpConfig,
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
        if let Some(diagnostics) = diagnostics_section(section, warnings) {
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
        if let Some(check) = check_section(section, warnings) {
            apply_check(check, &mut self.check, warnings);
        }
        if let Some(inlay_hints) = inlay_hints_section(section, warnings) {
            apply_inlay_hints(inlay_hints, &mut self.inlay_hints, warnings);
        }
        if let Some(completion) = completion_section(section, warnings) {
            apply_completion(completion, &mut self.completion, warnings);
        }
        if let Some(signature_help) = signature_help_section(section, warnings) {
            apply_signature_help(signature_help, &mut self.signature_help, warnings);
        }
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

/// Returns the `check` section.
fn check_section<'a>(section: &'a Value, warnings: &mut Vec<String>) -> Option<&'a Value> {
    let object = section.as_object()?;
    match object.get("check") {
        Some(check) => {
            if check.is_object() {
                Some(check)
            } else {
                warnings.push("seal.check must be an object; keeping the defaults".to_owned());
                None
            }
        }
        None => None,
    }
}

/// Returns the `completion` section.
fn completion_section<'a>(section: &'a Value, warnings: &mut Vec<String>) -> Option<&'a Value> {
    let object = section.as_object()?;
    match object.get("completion") {
        Some(completion) => {
            if completion.is_object() {
                Some(completion)
            } else {
                warnings.push("seal.completion must be an object; keeping the defaults".to_owned());
                None
            }
        }
        None => None,
    }
}

/// Returns the `signatureHelp` section.
fn signature_help_section<'a>(section: &'a Value, warnings: &mut Vec<String>) -> Option<&'a Value> {
    let object = section.as_object()?;
    match object.get("signatureHelp") {
        Some(signature_help) => {
            if signature_help.is_object() {
                Some(signature_help)
            } else {
                warnings
                    .push("seal.signatureHelp must be an object; keeping the defaults".to_owned());
                None
            }
        }
        None => None,
    }
}

/// Returns the `inlayHints` section.
fn inlay_hints_section<'a>(section: &'a Value, warnings: &mut Vec<String>) -> Option<&'a Value> {
    let object = section.as_object()?;
    match object.get("inlayHints") {
        Some(inlay_hints) => {
            if inlay_hints.is_object() {
                Some(inlay_hints)
            } else {
                warnings.push("seal.inlayHints must be an object; keeping the defaults".to_owned());
                None
            }
        }
        None => None,
    }
}

fn apply_completion(section: &Value, target: &mut CompletionConfig, warnings: &mut Vec<String>) {
    for (key, field) in [
        ("enable", &mut target.enable),
        ("autoImport", &mut target.auto_import),
        ("snippets", &mut target.snippets),
    ] {
        let Some(value) = section.get(key) else {
            continue;
        };
        match value.as_bool() {
            Some(value) => *field = value,
            None => warnings.push(format!(
                "seal.completion.{key} must be a boolean; keeping {}",
                *field
            )),
        }
    }
    let Some(value) = section.get("maxItems") else {
        return;
    };
    let Some(number) = value.as_u64() else {
        warnings.push(format!(
            "seal.completion.maxItems must be an integer; keeping {}",
            target.max_items
        ));
        return;
    };
    if !(MIN_COMPLETION_MAX_ITEMS as u64..=MAX_COMPLETION_MAX_ITEMS as u64).contains(&number) {
        warnings.push(format!(
            "seal.completion.maxItems must be between {MIN_COMPLETION_MAX_ITEMS} and {MAX_COMPLETION_MAX_ITEMS}; keeping {}",
            target.max_items
        ));
        return;
    }
    target.max_items = number as usize;
}

fn apply_signature_help(
    section: &Value,
    target: &mut SignatureHelpConfig,
    warnings: &mut Vec<String>,
) {
    let Some(value) = section.get("enable") else {
        return;
    };
    match value.as_bool() {
        Some(value) => target.enable = value,
        None => warnings.push(format!(
            "seal.signatureHelp.enable must be a boolean; keeping {}",
            target.enable
        )),
    }
}

fn apply_check(section: &Value, target: &mut CheckConfig, warnings: &mut Vec<String>) {
    if let Some(value) = section.get("onSave") {
        match value.as_str() {
            Some("off") => target.mode = CheckMode::Off,
            Some("analysis") => target.mode = CheckMode::Analysis,
            Some("codegen") => target.mode = CheckMode::Codegen,
            Some(other) => warnings.push(format!(
                "seal.check.onSave must be `off`, `analysis`, or `codegen`; keeping `{}` (got `{other}`)",
                target.mode.as_str()
            )),
            None => warnings.push(format!(
                "seal.check.onSave must be a string; keeping `{}`",
                target.mode.as_str()
            )),
        }
    }
    if let Some(value) = section.get("path") {
        match value.as_str() {
            Some(path) => target.path = path.to_owned(),
            None => warnings
                .push("seal.check.path must be a string; keeping the previous path".to_owned()),
        }
    }
    if let Some(value) = section.get("timeoutSeconds") {
        match value.as_u64() {
            Some(seconds) if (1..=MAX_CHECK_TIMEOUT_SECONDS).contains(&seconds) => {
                target.timeout = Duration::from_secs(seconds);
            }
            Some(_) => warnings.push(format!(
                "seal.check.timeoutSeconds must be between 1 and {MAX_CHECK_TIMEOUT_SECONDS}; keeping {}",
                target.timeout.as_secs()
            )),
            None => warnings.push(format!(
                "seal.check.timeoutSeconds must be an integer; keeping {}",
                target.timeout.as_secs()
            )),
        }
    }
    if let Some(value) = section.get("offline") {
        match value.as_bool() {
            Some(offline) => target.offline = offline,
            None => warnings.push(format!(
                "seal.check.offline must be a boolean; keeping {}",
                target.offline
            )),
        }
    }
}

fn apply_inlay_hints(section: &Value, target: &mut InlayHintsConfig, warnings: &mut Vec<String>) {
    apply_inlay_bool(section, "enable", &mut target.enable, warnings);
    apply_inlay_bool(section, "typeHints", &mut target.type_hints, warnings);
    apply_inlay_bool(
        section,
        "parameterHints",
        &mut target.parameter_hints,
        warnings,
    );
    apply_inlay_bool(section, "genericHints", &mut target.generic_hints, warnings);
    apply_inlay_bool(
        section,
        "returnTypeHints",
        &mut target.return_type_hints,
        warnings,
    );
}

fn apply_inlay_bool(section: &Value, key: &str, target: &mut bool, warnings: &mut Vec<String>) {
    let Some(value) = section.get(key) else {
        return;
    };
    match value.as_bool() {
        Some(value) => *target = value,
        None => warnings.push(format!(
            "seal.inlayHints.{key} must be a boolean; keeping {}",
            *target
        )),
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

    use std::time::Duration;

    use super::{
        CheckConfig, CheckMode, CompletionConfig, Config, DEFAULT_CHECK_TIMEOUT,
        DEFAULT_COMPLETION_MAX_ITEMS, DEFAULT_MAX_PER_FILE, DiagnosticsConfig, InlayHintsConfig,
        SignatureHelpConfig,
    };

    #[test]
    fn defaults_are_stable_and_complete() {
        let config = Config::default();
        assert!(config.diagnostics.enable);
        assert!(config.diagnostics.initial_sweep);
        assert_eq!(config.diagnostics.max_per_file, DEFAULT_MAX_PER_FILE);
        assert_eq!(config.check.mode, CheckMode::Off);
        assert!(config.check.path.is_empty());
        assert_eq!(config.check.timeout, DEFAULT_CHECK_TIMEOUT);
        assert!(!config.check.offline);
        assert_eq!(config.inlay_hints, InlayHintsConfig::default());
        assert!(config.inlay_hints.enable);
        assert!(config.inlay_hints.type_hints);
        assert!(config.inlay_hints.parameter_hints);
        assert!(config.inlay_hints.generic_hints);
        assert!(config.inlay_hints.return_type_hints);
        assert_eq!(config.completion, CompletionConfig::default());
        assert!(config.completion.enable);
        assert!(config.completion.auto_import);
        assert!(config.completion.snippets);
        assert_eq!(config.completion.max_items, DEFAULT_COMPLETION_MAX_ITEMS);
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
    fn the_check_section_is_parsed_without_a_diagnostics_section() {
        let options = json!({
            "seal": {
                "check": {
                    "onSave": "codegen",
                    "path": "/opt/seal/bin/seal",
                    "timeoutSeconds": 12,
                    "offline": true,
                }
            }
        });
        let (config, warnings) = Config::from_initialization(Some(&options));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            config.check,
            CheckConfig {
                mode: CheckMode::Codegen,
                path: "/opt/seal/bin/seal".to_owned(),
                timeout: Duration::from_secs(12),
                offline: true,
            }
        );
        assert_eq!(config.diagnostics, DiagnosticsConfig::default());
    }

    #[test]
    fn an_invalid_check_section_keeps_every_previous_value() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {
                "check": {
                    "onSave": "always",
                    "path": 7,
                    "timeoutSeconds": 0,
                    "offline": "yes",
                }
            }
        }));
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert_eq!(config, Config::default());
    }

    #[test]
    fn changing_the_check_mode_starts_from_the_previous_configuration() {
        let mut config = Config::from_initialization(Some(&json!({
            "seal": {"check": {"onSave": "analysis", "offline": true}}
        })))
        .0;
        let warnings = config.apply_settings(&json!({
            "seal": {"check": {"onSave": "codegen"}}
        }));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.check.mode, CheckMode::Codegen);
        assert!(config.check.offline);
    }

    #[test]
    fn inlay_hint_settings_are_parsed_independently() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {"inlayHints": {
                "enable": false,
                "typeHints": false,
                "parameterHints": false,
                "genericHints": false,
                "returnTypeHints": false,
            }}
        }));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            config.inlay_hints,
            InlayHintsConfig {
                enable: false,
                type_hints: false,
                parameter_hints: false,
                generic_hints: false,
                return_type_hints: false,
            }
        );

        let warnings = config.apply_settings(&json!({
            "seal": {"inlayHints": {"genericHints": true}}
        }));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(config.inlay_hints.generic_hints);
        assert!(!config.inlay_hints.type_hints);
    }

    #[test]
    fn invalid_inlay_hint_settings_warn_and_keep_previous_values() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {"inlayHints": {
                "enable": "yes",
                "typeHints": 1,
                "parameterHints": null,
                "genericHints": [],
                "returnTypeHints": {},
            }}
        }));
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert_eq!(config.inlay_hints, InlayHintsConfig::default());
    }

    #[test]
    fn a_non_object_inlay_hint_section_is_reported() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({"seal": {"inlayHints": true}}));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(config.inlay_hints, InlayHintsConfig::default());
    }

    #[test]
    fn completion_settings_are_parsed_independently() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {"completion": {
                "enable": false,
                "autoImport": false,
                "snippets": false,
                "maxItems": 250,
            }}
        }));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            config.completion,
            CompletionConfig {
                enable: false,
                auto_import: false,
                snippets: false,
                max_items: 250,
            }
        );
        let warnings = config.apply_settings(&json!({
            "seal": {"completion": {"snippets": true}}
        }));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(config.completion.snippets);
        assert!(!config.completion.enable);
    }

    #[test]
    fn invalid_completion_settings_warn_and_keep_previous_values() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {"completion": {
                "enable": "yes",
                "autoImport": 1,
                "snippets": null,
                "maxItems": 0,
            }}
        }));
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert_eq!(config.completion, CompletionConfig::default());

        let warnings = config.apply_settings(&json!({
            "seal": {"completion": {"maxItems": 10_000}}
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(config.completion.max_items, DEFAULT_COMPLETION_MAX_ITEMS);
    }

    #[test]
    fn a_non_object_completion_section_is_reported() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({"seal": {"completion": true}}));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(config.completion, CompletionConfig::default());
    }

    #[test]
    fn the_extension_defaults_match_the_server_defaults() {
        let manifest = std::fs::read_to_string(format!(
            "{}/../../editors/vscode/package.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .expect("the extension manifest is readable");
        let manifest: serde_json::Value =
            serde_json::from_str(&manifest).expect("the extension manifest is valid JSON");
        let properties = &manifest["contributes"]["configuration"]["properties"];
        for key in [
            "seal.inlayHints.enable",
            "seal.inlayHints.typeHints",
            "seal.inlayHints.parameterHints",
            "seal.inlayHints.genericHints",
            "seal.inlayHints.returnTypeHints",
            "seal.completion.enable",
            "seal.completion.autoImport",
            "seal.completion.snippets",
            "seal.signatureHelp.enable",
        ] {
            assert_eq!(properties[key]["type"], "boolean", "{key} is a boolean");
            assert_eq!(properties[key]["default"], true, "{key} defaults to true");
        }
        assert!(InlayHintsConfig::default().enable);
        assert!(SignatureHelpConfig::default().enable);
        assert_eq!(properties["seal.completion.maxItems"]["type"], "number");
        assert_eq!(
            properties["seal.completion.maxItems"]["default"],
            DEFAULT_COMPLETION_MAX_ITEMS
        );
        assert_eq!(properties["seal.completion.maxItems"]["minimum"], 50);
        assert_eq!(properties["seal.completion.maxItems"]["maximum"], 2_000);
        assert_eq!(
            CompletionConfig::default().max_items,
            DEFAULT_COMPLETION_MAX_ITEMS
        );
    }

    #[test]
    fn signature_help_can_be_disabled() {
        let mut config = Config::default();
        assert!(config.signature_help.enable);
        let warnings = config.apply_settings(&json!({
            "seal": {"signatureHelp": {"enable": false}}
        }));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!config.signature_help.enable);
        assert!(config.completion.enable, "other sections keep their values");
    }

    #[test]
    fn a_non_boolean_signature_help_value_warns() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({
            "seal": {"signatureHelp": {"enable": "no"}}
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(config.signature_help.enable);
    }

    #[test]
    fn a_non_object_signature_help_section_is_reported() {
        let mut config = Config::default();
        let warnings = config.apply_settings(&json!({"seal": {"signatureHelp": 3}}));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(config.signature_help, SignatureHelpConfig::default());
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
        assert_eq!(config.check, CheckConfig::default());
    }
}
