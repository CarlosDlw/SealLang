//! Validation for module/source wiring.

use std::collections::BTreeSet;

use seal_project::Project;
use serde::Serialize;

use super::inspect::{self, Module};
use crate::cli::ModuleSelection;

/// One diagnostic produced by `seal module check`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Diagnostic {
    /// Stable machine-readable identifier.
    pub(crate) code: String,
    /// `error` or `warning`.
    pub(crate) severity: String,
    /// Human-readable explanation.
    pub(crate) message: String,
    /// Package name.
    pub(crate) package: String,
    /// Module involved, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) module: Option<String>,
    /// File involved, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) file: Option<String>,
    /// Suggested next action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) suggestion: Option<String>,
}

/// The complete check report.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Report {
    /// Schema version.
    pub(crate) version: u32,
    /// Whether the check found no errors.
    pub(crate) ok: bool,
    /// Diagnostics in deterministic order.
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Report {
    /// Returns the number of error-level diagnostics.
    pub(crate) fn errors(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == "error")
            .count()
    }
}

/// Builds the report for the selected packages.
pub(crate) fn report(
    project: &Project,
    modules: &[Module],
    selection: &ModuleSelection,
) -> Result<Report, String> {
    let mut diagnostics = Vec::new();
    for package_index in inspect::selected_packages(project, selection)? {
        let package = project.package(package_index);
        if let Some(target) = &selection.target {
            if package.target(target).is_none() {
                return Err(format!(
                    "the package `{}` has no target named `{target}`",
                    package.name
                ));
            }
        }
        let package_modules: Vec<&Module> = modules
            .iter()
            .filter(|module| module.package == package_index)
            .collect();
        let mut local_names: BTreeSet<String> = BTreeSet::new();
        for module in &package_modules {
            local_names.insert(module.name.clone());
            let mut current = String::new();
            for segment in module.name.split("::") {
                if !current.is_empty() {
                    current.push_str("::");
                }
                current.push_str(segment);
                local_names.insert(current.clone());
            }
        }
        local_names.insert("root".to_owned());
        let mut aliases: BTreeSet<String> = package
            .dependencies
            .iter()
            .map(|dependency| dependency.alias.clone())
            .collect();
        aliases.insert("root".to_owned());
        aliases.insert(package.name.replace('-', "_"));

        let exposed: Vec<String> = package
            .manifest
            .package
            .as_ref()
            .and_then(|manifest| manifest.api.as_ref())
            .map(|api| api.expose.clone())
            .unwrap_or_else(|| vec!["root".to_owned()]);
        for name in exposed {
            if !local_names.contains(&name) {
                diagnostics.push(Diagnostic {
                    code: "E2081".to_owned(),
                    severity: "error".to_owned(),
                    message: format!(
                        "the package `{}` exposes `{name}`, but no source file declares that module",
                        package.name
                    ),
                    package: package.name.clone(),
                    module: Some(name.clone()),
                    file: None,
                    suggestion: Some(format!(
                        "create the module with `seal module new {name} -p {}`",
                        package.name
                    )),
                });
            }
        }

        for module in package_modules {
            for file in &module.files {
                if file.targets.is_empty() {
                    diagnostics.push(Diagnostic {
                        code: "module.file-not-in-target".to_owned(),
                        severity: "warning".to_owned(),
                        message: format!(
                            "`{}` is not compiled by any target in package `{}`",
                            file.relative, package.name
                        ),
                        package: package.name.clone(),
                        module: Some(module.name.clone()),
                        file: Some(file.relative.clone()),
                        suggestion: Some(
                            "add the file to a target's `sources` or `extra-sources`".to_owned(),
                        ),
                    });
                }
                for import in &file.scan.imports {
                    let root = import.path.split("::").next().unwrap_or_default();
                    if root.is_empty() || local_names.contains(root) || aliases.contains(root) {
                        continue;
                    }
                    diagnostics.push(Diagnostic {
                        code: "module.unknown-import".to_owned(),
                        severity: "warning".to_owned(),
                        message: format!(
                            "`{}` imports `{}`, but `{root}` is not a local module or dependency alias",
                            file.relative, import.path
                        ),
                        package: package.name.clone(),
                        module: Some(module.name.clone()),
                        file: Some(file.relative.clone()),
                        suggestion: Some(
                            "declare the dependency or expose the local module".to_owned(),
                        ),
                    });
                }
            }
        }
    }
    diagnostics.sort_by(|left, right| {
        left.package
            .cmp(&right.package)
            .then_with(|| left.module.cmp(&right.module))
            .then_with(|| left.file.cmp(&right.file))
            .then_with(|| left.code.cmp(&right.code))
    });
    let ok = diagnostics
        .iter()
        .all(|diagnostic| diagnostic.severity != "error");
    Ok(Report {
        version: 1,
        ok,
        diagnostics,
    })
}

/// Renders a human-readable check report.
pub(crate) fn render(report: &Report) -> String {
    if report.diagnostics.is_empty() {
        return "module check: ok\n".to_owned();
    }
    let mut output = String::new();
    for diagnostic in &report.diagnostics {
        output.push_str(&format!(
            "{}[{}]: {}\n",
            diagnostic.severity, diagnostic.code, diagnostic.message
        ));
        if let Some(suggestion) = &diagnostic.suggestion {
            output.push_str(&format!("  help: {suggestion}\n"));
        }
    }
    output
}
