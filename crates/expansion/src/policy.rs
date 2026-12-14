//! The authority and build-machine inputs of one macro invocation.
//!
//! A macro declares capabilities; the package that invokes it grants or denies
//! them. This module finds the invoking package's manifest, computes the
//! effective grant, and exposes only the configuration and environment names the
//! manifest declares. The values are read once per invocation and are part of
//! the expansion's inputs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::context::EngineContext;
use seal_def::DefId;
use seal_hir::Hir;
use seal_manifest::{Manifest, PackageManifest};
use seal_span::{FileName, Span};
use seal_supermacro::{BudgetLimits, Capability, ConfigValue, Grants};
use seal_symbol::Interner;

/// One invoking package's effective macro policy.
#[derive(Clone, Debug)]
pub struct MacroPolicy {
    /// Directory that contains the invoking package.
    root: PathBuf,
    /// Configuration tables declared under `[package.metadata]`.
    metadata: Option<toml::Value>,
    /// Declared environment entries and their defaults.
    env: BTreeMap<String, DeclaredEnv>,
    /// Capabilities denied for the macro's defining package.
    denied: BTreeSet<Capability>,
    /// The package whose macro is being invoked.
    definition_package: String,
    /// The manifest line that produced each denial, for the diagnostic.
    policy_lines: BTreeMap<Capability, String>,
    /// The macro whose configuration table this invocation reads.
    macro_name: String,
    /// A lower step cap the invoking package applies to this dependency.
    max_steps: Option<u64>,
    /// The declared inputs the invocation has read, without their values.
    ///
    /// Shared rather than copied: a run that leaves the lowering pass records
    /// what it read in the same set the invoking package reports, so an
    /// invocation's reads survive the policy travelling to a worker.
    reads: Arc<Mutex<BTreeSet<String>>>,
}

/// One declared environment name.
#[derive(Clone, Debug)]
struct DeclaredEnv {
    default: String,
}

impl MacroPolicy {
    /// Builds the policy for a call at `span` to `definition`.
    ///
    /// The manifest is the nearest `seal.toml` above the calling file, which is
    /// the package that owns the call. A source file with no manifest is treated
    /// as a workspace package with no declared configuration or environment.
    pub fn for_call(
        engine: &EngineContext<'_>,
        hir: &Hir,
        interner: &Interner,
        span: Span,
        definition: DefId,
    ) -> Self {
        let definition_package = package_name(hir, interner, definition);
        let Some(path) = engine
            .source_map()
            .file(span.file())
            .and_then(|file| match file.name() {
                FileName::Real(path) => Some(path.clone()),
                FileName::Virtual(_) => None,
            })
        else {
            return Self::without_manifest(definition_package);
        };
        let Some(manifest_path) = find_manifest(&path) else {
            return Self::without_manifest(definition_package);
        };
        let Ok(loaded) = seal_manifest::load(&manifest_path) else {
            return Self::without_manifest(definition_package);
        };
        let manifest = loaded.manifest;
        let root = manifest_path
            .parent()
            .map_or_else(|| path.clone(), Path::to_path_buf);
        let definition_manifest = engine
            .source_map()
            .file(hir.definitions().get(definition).span.file())
            .and_then(|file| file.name().as_real_path().map(Path::to_path_buf))
            .and_then(|path| find_manifest(&path));
        let same_package = definition_manifest.as_deref() == Some(manifest_path.as_path());
        Self::from_manifest(
            manifest,
            root,
            definition_package,
            same_package,
            interner
                .resolve(hir.definitions().name(definition))
                .to_owned(),
        )
    }

    /// Builds the policy when the call has no package manifest.
    fn without_manifest(definition_package: String) -> Self {
        Self {
            root: PathBuf::new(),
            metadata: None,
            env: BTreeMap::new(),
            denied: BTreeSet::new(),
            definition_package,
            policy_lines: BTreeMap::new(),
            macro_name: String::new(),
            max_steps: None,
            reads: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    /// Builds the policy from a parsed manifest.
    fn from_manifest(
        manifest: Manifest,
        root: PathBuf,
        definition_package: String,
        same_package: bool,
        macro_name: String,
    ) -> Self {
        let (metadata, env) = match &manifest.package {
            Some(entry) => (entry.metadata.clone(), declared_env(entry)),
            None => (None, BTreeMap::new()),
        };
        let mut denied = BTreeSet::new();
        let mut policy_lines = BTreeMap::new();
        let mut max_steps = None;
        // A dependency's macros start from least authority: build-machine reads
        // are denied unless the workspace opts in for that package.
        if !same_package {
            for capability in [Capability::Source, Capability::Config, Capability::Env] {
                denied.insert(capability);
                policy_lines.insert(
                    capability,
                    format!("[macro-policy.{definition_package}] deny includes `{capability}`"),
                );
            }
        }
        if let Some(policy) = manifest.macro_policy.get(&definition_package) {
            for name in &policy.allow {
                if let Some(capability) = Capability::from_name(name) {
                    denied.remove(&capability);
                    policy_lines.remove(&capability);
                }
            }
            max_steps = policy.max_steps;
            for name in &policy.deny {
                if let Some(capability) = Capability::from_name(name) {
                    denied.insert(capability);
                    policy_lines.insert(
                        capability,
                        format!("[macro-policy.{definition_package}] deny includes `{capability}`"),
                    );
                }
            }
        }
        Self {
            root,
            metadata,
            env,
            denied,
            definition_package,
            policy_lines,
            macro_name,
            max_steps,
            reads: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    /// Returns the effective grant for `declared`.
    pub fn grants(&self, declared: &[Capability]) -> Grants {
        let mut grants = Grants::from_capabilities(Capability::ALWAYS);
        for capability in declared {
            grants.insert(*capability);
        }
        for capability in &self.denied {
            grants.remove(*capability);
        }
        grants
    }

    /// Returns the capability and policy line that deny it, if any.
    pub fn denial(&self, declared: &[Capability]) -> Option<(Capability, &str)> {
        for capability in Capability::ALL {
            if (Capability::ALWAYS.contains(&capability) || declared.contains(&capability))
                && self.denied.contains(&capability)
            {
                return Some((
                    capability,
                    self.policy_lines
                        .get(&capability)
                        .map_or("the package policy denies this capability", String::as_str),
                ));
            }
        }
        None
    }

    /// Returns a configuration value declared for this macro.
    pub fn config(&self, key: &str) -> Option<ConfigValue> {
        let table = self
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get(&self.macro_name))
            .or(self.metadata.as_ref())?;
        let mut value = table;
        for segment in key.split('.') {
            value = value.get(segment)?;
        }
        toml_value(value)
    }

    /// Returns the sorted configuration keys declared for this macro.
    pub fn config_keys(&self) -> Vec<String> {
        let table = self
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get(&self.macro_name))
            .or(self.metadata.as_ref());
        let mut keys: Vec<String> = table
            .and_then(toml::Value::as_table)
            .map(|table| table.keys().cloned().collect())
            .unwrap_or_default();
        keys.sort_unstable();
        keys
    }

    /// Reads a declared environment value, or its default.
    pub fn env(&self, name: &str) -> Option<String> {
        let declared = self.env.get(name)?;
        Some(
            std::env::var(name)
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| declared.default.clone()),
        )
    }

    /// Returns the shared read set, so the kernel records into the same one.
    pub fn reads_handle(&self) -> Arc<Mutex<BTreeSet<String>>> {
        Arc::clone(&self.reads)
    }

    /// Records one declared input the invocation read.
    pub fn record_read(&self, descriptor: String) {
        self.reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(descriptor);
    }

    /// Returns the read descriptors, sorted, without values.
    pub fn reads(&self) -> Vec<String> {
        self.reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// Returns the limits this invocation actually gets.
    ///
    /// The declaration is already clamped to the language ceiling. The invoking
    /// package may lower the step allowance further, and nothing can raise it.
    pub fn limits_for(&self, declaration: &BudgetLimits) -> BudgetLimits {
        let mut limits = *declaration;
        limits.steps = limits
            .steps
            .min(BudgetLimits::CEILING_STEPS)
            .min(self.max_steps.unwrap_or(u64::MAX));
        limits.heap_bytes = limits.heap_bytes.min(BudgetLimits::CEILING_HEAP_BYTES);
        limits
    }

    /// Returns a stable identity for the authority and declared inputs.
    ///
    /// The expansion cache is keyed by this value as well as the call, so a
    /// policy change, a configuration edit, or a changed environment value cannot
    /// reuse an expansion produced under different inputs.
    pub fn fingerprint(&self) -> seal_hash::Fingerprint {
        let mut hasher = seal_hash::StableHasher::new();
        hasher.write_str(&self.definition_package);
        hasher.write_str(&self.macro_name);
        hasher.write_u64(self.max_steps.unwrap_or(0));
        hasher.write_length(self.denied.len());
        for capability in &self.denied {
            hasher.write_str(capability.name());
        }
        if let Some(metadata) = &self.metadata {
            hasher.write_str(&metadata.to_string());
        }
        hasher.write_length(self.env.len());
        for (name, entry) in &self.env {
            hasher.write_str(name);
            hasher.write_str(
                &std::env::var(name)
                    .ok()
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| entry.default.clone()),
            );
        }
        hasher.finish()
    }

    /// Returns the package root the call belongs to.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the package whose macro is being invoked.
    pub fn definition_package(&self) -> &str {
        &self.definition_package
    }
}

/// Reads the manifest's declared environment entries.
fn declared_env(package: &PackageManifest) -> BTreeMap<String, DeclaredEnv> {
    package
        .env
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                DeclaredEnv {
                    default: value.default_value().to_owned(),
                },
            )
        })
        .collect()
}

/// Finds the nearest `seal.toml` above `path`.
fn find_manifest(path: &Path) -> Option<PathBuf> {
    let mut directory = path.parent()?;
    loop {
        let candidate = directory.join("seal.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        directory = directory.parent()?;
    }
}

/// Returns the name of the package that declares `definition`.
fn package_name(hir: &Hir, interner: &Interner, definition: DefId) -> String {
    let package = hir.definitions().get(definition).package;
    interner.resolve(hir.package(package).name).to_owned()
}

/// Converts a TOML value into the macro-visible configuration value.
fn toml_value(value: &toml::Value) -> Option<ConfigValue> {
    match value {
        toml::Value::String(value) => Some(ConfigValue::Text(value.clone())),
        toml::Value::Integer(value) => Some(ConfigValue::Integer(i128::from(*value))),
        toml::Value::Boolean(value) => Some(ConfigValue::Boolean(*value)),
        toml::Value::Array(values) => values
            .iter()
            .map(toml_value)
            .collect::<Option<Vec<_>>>()
            .map(ConfigValue::List),
        toml::Value::Float(value) => Some(ConfigValue::Text(value.to_string())),
        toml::Value::Datetime(value) => Some(ConfigValue::Text(value.to_string())),
        toml::Value::Table(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seal_manifest::{MacroEnvValue, MacroPolicyManifest, Manifest, PackageManifest};

    fn manifest(name: &str, same: &str) -> (Manifest, String) {
        let package = PackageManifest {
            name: name.to_owned(),
            env: [
                (
                    "GREETING".to_owned(),
                    MacroEnvValue::Default("hello".to_owned()),
                ),
                (
                    "SECRET".to_owned(),
                    MacroEnvValue::Detailed(seal_manifest::MacroEnvDetail {
                        default: "hidden".to_owned(),
                        secret: true,
                    }),
                ),
            ]
            .into_iter()
            .collect(),
            metadata: Some(toml::Value::Table(
                [(
                    "demo".to_owned(),
                    toml::Value::Table(
                        [
                            ("answer".to_owned(), toml::Value::Integer(41)),
                            ("tags".to_owned(), toml::Value::Array(Vec::new())),
                        ]
                        .into_iter()
                        .collect(),
                    ),
                )]
                .into_iter()
                .collect(),
            )),
            ..PackageManifest::default()
        };
        let manifest = Manifest {
            package: Some(package),
            ..Manifest::default()
        };
        (manifest, same.to_owned())
    }

    #[test]
    fn a_package_macro_starts_with_every_declared_capability() {
        let (manifest, definition) = manifest("demo", "demo");
        let policy = MacroPolicy::from_manifest(
            manifest,
            PathBuf::from("/tmp/demo"),
            definition,
            true,
            "demo".to_owned(),
        );
        let declared = [Capability::Source, Capability::Config, Capability::Env];
        assert!(policy.denial(&declared).is_none());
        let grants = policy.grants(&declared);
        for capability in declared {
            assert!(grants.contains(capability));
        }
    }

    #[test]
    fn a_dependency_macro_starts_without_build_machine_reads() {
        let (manifest, definition) = manifest("dep", "demo");
        let policy = MacroPolicy::from_manifest(
            manifest,
            PathBuf::from("/tmp/demo"),
            definition,
            false,
            "demo".to_owned(),
        );
        let declared = [Capability::Source, Capability::Config, Capability::Env];
        assert!(policy.denial(&declared).is_some());
        let grants = policy.grants(&declared);
        assert!(!grants.contains(Capability::Source));
        assert!(!grants.contains(Capability::Config));
        assert!(!grants.contains(Capability::Env));
        assert!(grants.contains(Capability::Query));
    }

    #[test]
    fn a_policy_entry_restores_and_denies_capabilities() {
        let (mut manifest, definition) = manifest("dep", "demo");
        manifest.macro_policy.insert(
            definition.clone(),
            MacroPolicyManifest {
                allow: vec!["source".to_owned()],
                deny: vec!["config".to_owned()],
                max_steps: None,
            },
        );
        let policy = MacroPolicy::from_manifest(
            manifest,
            PathBuf::from("/tmp/demo"),
            definition,
            false,
            "demo".to_owned(),
        );
        let declared = [Capability::Source, Capability::Config, Capability::Env];
        let grants = policy.grants(&declared);
        assert!(grants.contains(Capability::Source));
        assert!(!grants.contains(Capability::Config));
        assert!(!grants.contains(Capability::Env));
        let (denied, line) = policy.denial(&declared).expect("a denial remains");
        assert!(denied == Capability::Config || denied == Capability::Env);
        assert!(line.contains("macro-policy"));
    }

    #[test]
    fn a_policy_step_cap_lowers_the_declared_budget() {
        let (mut manifest, definition) = manifest("dep", "demo");
        manifest.macro_policy.insert(
            definition.clone(),
            MacroPolicyManifest {
                allow: Vec::new(),
                deny: Vec::new(),
                max_steps: Some(5_000),
            },
        );
        let policy = MacroPolicy::from_manifest(
            manifest,
            PathBuf::from("/tmp/demo"),
            definition,
            false,
            "demo".to_owned(),
        );
        let declared = BudgetLimits {
            steps: 20_000_000,
            heap_bytes: 2 * BudgetLimits::CEILING_HEAP_BYTES,
            ..BudgetLimits::default()
        };
        let limits = policy.limits_for(&declared);
        assert_eq!(limits.steps, 5_000);
        assert_eq!(limits.heap_bytes, BudgetLimits::CEILING_HEAP_BYTES);
    }

    #[test]
    fn declared_environment_uses_the_process_value_or_its_default() {
        let (manifest, definition) = manifest("demo", "demo");
        let policy = MacroPolicy::from_manifest(
            manifest,
            PathBuf::from("/tmp/demo"),
            definition,
            true,
            "demo".to_owned(),
        );
        assert_eq!(policy.env("GREETING").as_deref(), Some("hello"));
        assert_eq!(policy.env("UNKNOWN"), None);
    }

    #[test]
    fn configuration_reads_only_the_macro_table() {
        let (manifest, definition) = manifest("demo", "demo");
        let policy = MacroPolicy::from_manifest(
            manifest,
            PathBuf::from("/tmp/demo"),
            definition,
            true,
            "demo".to_owned(),
        );
        assert_eq!(policy.config("answer"), Some(ConfigValue::Integer(41)));
        assert_eq!(policy.config("missing"), None);
        assert_eq!(
            policy.config_keys(),
            vec!["answer".to_owned(), "tags".to_owned()]
        );
        assert_eq!(
            policy.config_keys(),
            vec!["answer".to_owned(), "tags".to_owned()]
        );
    }
}
