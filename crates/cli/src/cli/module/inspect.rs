//! Read-only module queries.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use seal_project::{Package, Project};
use serde::Serialize;

use super::scan::{self, Scan};
use crate::cli::ModuleSelection;

/// One source file that contributes to a module.
#[derive(Clone, Debug)]
pub(crate) struct ModuleFile {
    /// Path relative to the package root.
    pub(crate) relative: String,
    /// Lexical facts from the file.
    pub(crate) scan: Scan,
    /// Targets that compile this file.
    pub(crate) targets: Vec<String>,
}

/// One module in a package, including every file that contributes to it.
#[derive(Clone, Debug)]
pub(crate) struct Module {
    /// Package index.
    pub(crate) package: usize,
    /// Package name.
    pub(crate) package_name: String,
    /// Package root.
    pub(crate) package_root: PathBuf,
    /// Module path.
    pub(crate) name: String,
    /// Files that contribute to the module.
    pub(crate) files: Vec<ModuleFile>,
    /// Targets that compile at least one file.
    pub(crate) targets: Vec<String>,
    /// Whether the module is in the public API of its package.
    pub(crate) exposed: bool,
}

/// A source file that contributes to a module, as exposed by `module list`.
#[derive(Clone, Debug)]
pub(crate) struct ImportRef {
    /// Importing module.
    pub(crate) module: String,
    /// Imported path.
    pub(crate) path: String,
    /// Whether the import re-exports the name.
    pub(crate) public: bool,
    /// Source file relative to the package root.
    pub(crate) file: String,
}

/// Resolves the package and target filters.
pub(crate) fn selected_packages(
    project: &Project,
    selection: &ModuleSelection,
) -> Result<Vec<usize>, String> {
    if let Some(name) = &selection.package {
        let (index, _) = project
            .package_by_name(name)
            .ok_or_else(|| format!("the project has no package named `{name}`"))?;
        return Ok(vec![index]);
    }
    Ok(project
        .packages
        .iter()
        .enumerate()
        .filter(|(_, package)| matches!(package.source, seal_project::PackageSource::Path))
        .map(|(index, _)| index)
        .collect())
}

/// Collects every module selected by `selection`.
pub(crate) fn collect(
    project: &Project,
    selection: &ModuleSelection,
) -> Result<Vec<Module>, String> {
    let packages = selected_packages(project, selection)?;
    let mut modules = Vec::new();
    for package_index in packages {
        let package = project.package(package_index);
        if let Some(target) = &selection.target {
            if package.target(target).is_none() {
                return Err(format!(
                    "the package `{}` has no target named `{target}`",
                    package.name
                ));
            }
        }
        let mut package_modules = package_modules(package_index, package)?;
        if let Some(target) = selection.target.as_deref() {
            package_modules.retain_mut(|module| {
                module
                    .files
                    .retain(|file| file.targets.iter().any(|name| name == target));
                module.targets.retain(|name| name == target);
                !module.files.is_empty() || module.name == "root"
            });
        }
        modules.extend(package_modules);
    }
    modules.sort_by(|left, right| {
        left.package_name
            .cmp(&right.package_name)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(modules)
}

fn package_modules(package_index: usize, package: &Package) -> Result<Vec<Module>, String> {
    let mut by_name: BTreeMap<String, Vec<ModuleFile>> = BTreeMap::new();
    let target_names: BTreeMap<PathBuf, Vec<String>> = package
        .targets
        .iter()
        .flat_map(|target| {
            target
                .files
                .iter()
                .map(move |file| (file.clone(), target.name.clone()))
        })
        .fold(BTreeMap::new(), |mut map, (file, target)| {
            map.entry(file).or_default().push(target);
            map
        });
    let mut all_files: BTreeSet<PathBuf> = package.files.iter().cloned().collect();
    all_files.extend(target_names.keys().cloned());
    for file in all_files {
        let scan = scan::scan(&file)?;
        let relative = file
            .strip_prefix(&package.root)
            .unwrap_or(&file)
            .display()
            .to_string();
        let targets = target_names.get(&file).cloned().unwrap_or_default();
        by_name
            .entry(scan.module.clone())
            .or_default()
            .push(ModuleFile {
                relative,
                scan,
                targets,
            });
    }
    let exposed: BTreeSet<String> = package
        .manifest
        .package
        .as_ref()
        .and_then(|manifest| manifest.api.as_ref())
        .map_or_else(
            || BTreeSet::from(["root".to_owned()]),
            |api| api.expose.iter().cloned().collect(),
        );
    let mut modules: Vec<Module> = by_name
        .into_iter()
        .map(|(name, mut files)| {
            files.sort_by(|left, right| left.relative.cmp(&right.relative));
            let mut targets: Vec<String> = files
                .iter()
                .flat_map(|file| file.targets.iter().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            targets.sort();
            Module {
                package: package_index,
                package_name: package.name.clone(),
                package_root: package.root.clone(),
                exposed: exposed.contains(&name),
                name,
                files,
                targets,
            }
        })
        .collect();
    if !modules.iter().any(|module| module.name == "root") {
        modules.push(Module {
            package: package_index,
            package_name: package.name.clone(),
            package_root: package.root.clone(),
            exposed: exposed.contains("root"),
            name: "root".to_owned(),
            files: Vec::new(),
            targets: Vec::new(),
        });
    }
    modules.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(modules)
}

/// Returns the modules that import `module`.
pub(crate) fn consumers(modules: &[Module], package: usize, module: &str) -> Vec<ImportRef> {
    let mut seen = BTreeSet::new();
    for candidate in modules
        .iter()
        .filter(|candidate| candidate.package == package)
    {
        for file in &candidate.files {
            for import in &file.scan.imports {
                if import.path == module || import.path.starts_with(&format!("{module}::")) {
                    seen.insert((
                        candidate.name.clone(),
                        import.path.clone(),
                        file.relative.clone(),
                        import.public,
                    ));
                }
            }
        }
    }
    seen.into_iter()
        .map(|(module, path, file, public)| ImportRef {
            module,
            path,
            file,
            public,
        })
        .collect()
}

/// Finds one module by name. A duplicate name across packages is an error
/// unless the caller selected a package.
pub(crate) fn find<'a>(
    modules: &'a [Module],
    name: &str,
    selection: &ModuleSelection,
) -> Result<&'a Module, String> {
    let name = name.trim_start_matches("root::");
    let matches: Vec<&Module> = modules
        .iter()
        .filter(|module| module.name == name)
        .collect();
    match matches.as_slice() {
        [] => {
            let suggestions: Vec<String> = modules
                .iter()
                .filter(|module| module.name.contains(name) || name.contains(&module.name))
                .map(|module| format!("{}::{}", module.package_name, module.name))
                .take(5)
                .collect();
            let mut message = format!("no module named `{name}`");
            if !suggestions.is_empty() {
                message.push_str(&format!("; did you mean {}?", suggestions.join(", ")));
            }
            Err(message)
        }
        [module] => Ok(module),
        _ if selection.package.is_some() => Ok(matches[0]),
        _ => {
            let packages: Vec<&str> = matches
                .iter()
                .map(|module| module.package_name.as_str())
                .collect();
            Err(format!(
                "`{name}` exists in several packages ({}); select one with `-p <PACKAGE>`",
                packages.join(", ")
            ))
        }
    }
}

/// Renders the human-readable module list.
pub(crate) fn render_list(modules: &[Module]) -> String {
    let mut output = String::new();
    let mut current = "";
    for module in modules {
        if current != module.package_name {
            if !current.is_empty() {
                output.push('\n');
            }
            current = &module.package_name;
            output.push_str(&format!(
                "{} ({})\n",
                module.package_name,
                module.package_root.display()
            ));
        }
        let visibility = if module.exposed { "public" } else { "internal" };
        let targets = if module.targets.is_empty() {
            "no target".to_owned()
        } else {
            module.targets.join(", ")
        };
        output.push_str(&format!(
            "  {} [{visibility}; targets: {targets}]\n",
            module.name
        ));
        for file in &module.files {
            output.push_str(&format!("    {}\n", file.relative));
        }
    }
    output
}

/// Renders one module with its files, imports, and consumers.
pub(crate) fn render_show(module: &Module, modules: &[Module]) -> String {
    let mut output = String::new();
    output.push_str(&format!(
        "module {}::{}\n",
        module.package_name, module.name
    ));
    output.push_str(&format!("package: {}\n", module.package_name));
    output.push_str(&format!(
        "visibility: {}\n",
        if module.exposed { "public" } else { "internal" }
    ));
    output.push_str("files:\n");
    if module.files.is_empty() {
        output.push_str("  (virtual root module)\n");
    }
    for file in &module.files {
        output.push_str(&format!("  {}\n", file.relative));
        if !file.targets.is_empty() {
            output.push_str(&format!("    targets: {}\n", file.targets.join(", ")));
        }
        for item in &file.scan.public_items {
            output.push_str(&format!("    public {} {}\n", item.kind, item.name));
        }
        for import in &file.scan.imports {
            let reexport = if import.public { " (re-export)" } else { "" };
            output.push_str(&format!("    use {}{reexport}\n", import.path));
        }
    }
    let consumers = consumers(modules, module.package, &module.name);
    if !consumers.is_empty() {
        output.push_str("consumers:\n");
        for consumer in consumers {
            let reexport = if consumer.public { " (re-export)" } else { "" };
            output.push_str(&format!(
                "  {}::{} via {}{reexport}\n",
                module.package_name, consumer.module, consumer.path
            ));
        }
    }
    output
}

/// Serializable form used by `--json`.
#[derive(Serialize)]
pub(crate) struct ModuleJson {
    version: u32,
    name: String,
    package: String,
    root: String,
    exposed: bool,
    targets: Vec<String>,
    files: Vec<FileJson>,
    consumers: Vec<ConsumerJson>,
}

#[derive(Serialize)]
struct FileJson {
    path: String,
    targets: Vec<String>,
    imports: Vec<ImportJson>,
    public_items: Vec<ItemJson>,
}

#[derive(Serialize)]
struct ImportJson {
    path: String,
    public: bool,
}

#[derive(Serialize)]
struct ItemJson {
    kind: String,
    name: String,
}

#[derive(Serialize)]
struct ConsumerJson {
    module: String,
    path: String,
    file: String,
    public: bool,
}

impl ModuleJson {
    /// Serializes one module.
    pub(crate) fn from_module(module: &Module, modules: &[Module]) -> Self {
        Self {
            version: 1,
            name: module.name.clone(),
            package: module.package_name.clone(),
            root: module.package_root.display().to_string(),
            exposed: module.exposed,
            targets: module.targets.clone(),
            files: module
                .files
                .iter()
                .map(|file| FileJson {
                    path: file.relative.clone(),
                    targets: file.targets.clone(),
                    imports: file
                        .scan
                        .imports
                        .iter()
                        .map(|import| ImportJson {
                            path: import.path.clone(),
                            public: import.public,
                        })
                        .collect(),
                    public_items: file
                        .scan
                        .public_items
                        .iter()
                        .map(|item| ItemJson {
                            kind: item.kind.clone(),
                            name: item.name.clone(),
                        })
                        .collect(),
                })
                .collect(),
            consumers: consumers(modules, module.package, &module.name)
                .into_iter()
                .map(|consumer| ConsumerJson {
                    module: consumer.module,
                    path: consumer.path,
                    file: consumer.file,
                    public: consumer.public,
                })
                .collect(),
        }
    }
}

/// Serializes the module list.
pub(crate) fn json_list(modules: &[Module]) -> Result<String, String> {
    #[derive(Serialize)]
    struct ListJson {
        version: u32,
        modules: Vec<ModuleJson>,
    }
    let document = ListJson {
        version: 1,
        modules: modules
            .iter()
            .map(|module| ModuleJson::from_module(module, modules))
            .collect(),
    };
    serde_json::to_string_pretty(&document)
        .map(|text| format!("{text}\n"))
        .map_err(|error| format!("cannot serialize modules: {error}"))
}
