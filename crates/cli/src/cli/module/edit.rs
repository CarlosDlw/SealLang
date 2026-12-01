//! Source and manifest edits for `seal module`.
//!
//! Every edit is first computed, then written together, and rolled back if the
//! project no longer loads. The manifest is edited through `toml_edit` so
//! comments and unrelated formatting survive.

use std::path::{Component, Path, PathBuf};

use seal_project::{Package, Project};
use toml_edit::{Array, DocumentMut, Item, Table, Value};

use super::inspect;
use super::scan;
use crate::cli::{ModuleAddArgs, ModuleExposeArgs, ModuleMoveArgs, ModuleNewArgs, ModuleSelection};

/// A file that will be created, replaced, or deleted.
pub(crate) struct Change {
    path: PathBuf,
    old: Option<String>,
    new: Option<String>,
    action: &'static str,
}

impl Change {
    fn create(path: PathBuf, contents: String) -> Self {
        Self {
            path,
            old: None,
            new: Some(contents),
            action: "create",
        }
    }

    pub(crate) fn update(path: PathBuf, old: String, new: String) -> Self {
        Self {
            path,
            old: Some(old),
            new: Some(new),
            action: "update",
        }
    }

    pub(crate) fn delete(path: PathBuf, old: String) -> Self {
        Self {
            path,
            old: Some(old),
            new: None,
            action: "delete",
        }
    }
}

/// Creates a module and, optionally, an integration test.
pub(crate) fn create(project: &Project, args: &ModuleNewArgs) -> Result<Vec<PathBuf>, String> {
    let (package_index, package) = package(project, &args.selection)?;
    let module = validate_module(&args.module)?;
    let relative = args
        .file
        .clone()
        .unwrap_or_else(|| PathBuf::from("src").join(module.replace("::", "/") + ".sl"));
    let file = package_path(package, &relative)?;
    if file.exists() {
        return Err(format!("`{}` already exists", file.display()));
    }
    if let Some(target) = &args.selection.target {
        if package.target(target).is_none() {
            return Err(format!(
                "the package `{}` has no target named `{target}`",
                package.name
            ));
        }
    }
    if args.test && !args.public {
        return Err(
            "an integration test imports the module through the public package alias; pass `--public` with `--test`"
                .to_owned(),
        );
    }
    if args.test && package.library().is_none() {
        return Err(
            "an integration test needs a library target; binary packages cannot import their own executable from a test"
                .to_owned(),
        );
    }
    let test_relative = PathBuf::from("tests").join(format!(
        "{}.sl",
        module.rsplit("::").next().unwrap_or("module")
    ));
    let test_file = package_path(package, &test_relative)?;
    if args.test && test_file.exists() {
        return Err(format!("`{}` already exists", test_file.display()));
    }
    let source = format!("module {module};\n");
    let mut changes = vec![Change::create(file.clone(), source)];
    if args.test {
        let alias = package.name.replace('-', "_");
        changes.push(Change::create(
            test_file,
            format!(
                "use {alias}::{module};\n\ntest func module_is_reachable() {{\n  assert(true);\n}}\n"
            ),
        ));
    }
    let manifest_path = package.root.join("seal.toml");
    let old_manifest = read(&manifest_path)?;
    let mut document: DocumentMut = old_manifest
        .parse()
        .map_err(|error| format!("cannot parse `{}`: {error}", manifest_path.display()))?;
    let mut manifest_changed = false;
    if args.public {
        manifest_changed |= expose_in_document(&mut document, &module, &package.name)?;
    }
    manifest_changed |= wire_source(
        &mut document,
        package,
        args.selection.target.as_deref(),
        &relative,
    )?;
    if args.test && !package.manifest.targets.is_empty() {
        manifest_changed |= add_test_target(&mut document, &test_relative)?;
    }
    if manifest_changed {
        changes.push(Change::update(
            manifest_path,
            old_manifest,
            document.to_string(),
        ));
    }
    if args.dry_run {
        print_changes(&changes);
        return Ok(Vec::new());
    }
    let expected = args
        .selection
        .target
        .as_deref()
        .map(|target| (target.to_owned(), relative.clone()));
    apply(project, changes, |loaded| match expected.as_ref() {
        Some((target_name, relative)) => {
            check_target(loaded, project, package_index, target_name, relative)
        }
        None => Ok(()),
    })
}

/// Registers an existing source file in a target/package source set.
pub(crate) fn add(project: &Project, args: &ModuleAddArgs) -> Result<Vec<PathBuf>, String> {
    if !args.yes && !args.dry_run {
        return Err("`seal module add` changes a manifest; pass `--yes` or `--dry-run`".to_owned());
    }
    let (package_index, package) = package(project, &args.selection)?;
    let module = validate_module(&args.module)?;
    let file = package_path(package, &args.file)?;
    if !file.is_file() {
        return Err(format!("`{}` is not a file", file.display()));
    }
    let scanned = scan::scan(&file)?;
    if scanned.module != module {
        return Err(format!(
            "`{}` declares module `{}`, not `{module}`",
            args.file.display(),
            scanned.module
        ));
    }
    if let Some(target) = &args.selection.target {
        if package.target(target).is_none() {
            return Err(format!(
                "the package `{}` has no target named `{target}`",
                package.name
            ));
        }
    }
    let relative = file
        .strip_prefix(&package.root)
        .map_err(|_| format!("`{}` is outside package `{}`", file.display(), package.name))?
        .to_path_buf();
    let manifest_path = package.root.join("seal.toml");
    let old_manifest = read(&manifest_path)?;
    let mut document: DocumentMut = old_manifest
        .parse()
        .map_err(|error| format!("cannot parse `{}`: {error}", manifest_path.display()))?;
    if !wire_source(
        &mut document,
        package,
        args.selection.target.as_deref(),
        &relative,
    )? {
        return Err(format!(
            "`{}` is already in the package source set",
            relative.display()
        ));
    }
    let changes = vec![Change::update(
        manifest_path,
        old_manifest,
        document.to_string(),
    )];
    if args.dry_run {
        print_changes(&changes);
        return Ok(Vec::new());
    }
    let expected = args
        .selection
        .target
        .as_deref()
        .map(|target| (target.to_owned(), relative.clone()));
    apply(project, changes, |loaded| match expected.as_ref() {
        Some((target_name, relative)) => {
            check_target(loaded, project, package_index, target_name, relative)
        }
        None => Ok(()),
    })
}

/// Renames a module path in source declarations, local imports, and the API.
pub(crate) fn rename(project: &Project, args: &ModuleMoveArgs) -> Result<Vec<PathBuf>, String> {
    if !args.yes && !args.dry_run {
        return Err(
            "`seal module move` changes source files; pass `--yes` or `--dry-run`".to_owned(),
        );
    }
    if args.selection.target.is_some() {
        return Err(
            "`seal module move` is package-wide; do not combine it with `--target`".to_owned(),
        );
    }
    let old = validate_module(&args.module)?;
    let new = validate_module(&args.to)?;
    if old == new {
        return Err(format!("module `{old}` already has that path"));
    }
    let (_, package) = package(project, &args.selection)?;
    let existing = package
        .files
        .iter()
        .chain(
            package
                .targets
                .iter()
                .flat_map(|target| target.files.iter()),
        )
        .filter_map(|file| scan::scan(file).ok())
        .any(|scan| scan.module == new);
    if existing {
        return Err(format!(
            "the package `{}` already has a module named `{new}`",
            package.name
        ));
    }
    let mut files: std::collections::BTreeSet<PathBuf> = package.files.iter().cloned().collect();
    files.extend(
        package
            .targets
            .iter()
            .flat_map(|target| target.files.iter().cloned()),
    );
    let mut changes = Vec::new();
    for path in files {
        let old_text = read(&path)?;
        let scan = match scan::scan(&path) {
            Ok(scan) => scan,
            Err(_) => continue,
        };
        let mut replacements: Vec<(usize, usize, String)> = Vec::new();
        if let Some((start, end)) = scan.module_span {
            if let Some(raw) = old_text.get(start..end)
                && let Some(replacement) = renamed_path(raw, &old, &new)
            {
                replacements.push((start, end, replacement));
            }
        }
        let self_alias = package.name.replace('-', "_");
        for (import, span) in scan.imports.iter().zip(&scan.import_spans) {
            let local = import.path == old || import.path.starts_with(&format!("{old}::"));
            let through_self = import
                .path
                .strip_prefix(&format!("{self_alias}::"))
                .is_some_and(|rest| rest == old || rest.starts_with(&format!("{old}::")));
            if (local || through_self)
                && let Some(raw) = old_text.get(span.0..span.1)
                && let Some(replacement) = renamed_import(raw, &old, &new, &self_alias)
            {
                replacements.push((span.0, span.1, replacement));
            }
        }
        if replacements.is_empty() {
            continue;
        }
        replacements.sort_by_key(|(start, _, _)| *start);
        let mut new_text = old_text.clone();
        for (start, end, replacement) in replacements.into_iter().rev() {
            new_text.replace_range(start..end, &replacement);
        }
        if new_text != old_text {
            changes.push(Change::update(path, old_text, new_text));
        }
    }
    let manifest_path = package.root.join("seal.toml");
    let old_manifest = read(&manifest_path)?;
    let mut document: DocumentMut = old_manifest
        .parse()
        .map_err(|error| format!("cannot parse `{}`: {error}", manifest_path.display()))?;
    if rename_api_expose(&mut document, &old, &new)? {
        changes.push(Change::update(
            manifest_path,
            old_manifest,
            document.to_string(),
        ));
    }
    if changes.is_empty() {
        return Err(format!(
            "the package `{}` has no module named `{old}`",
            package.name
        ));
    }
    if args.dry_run {
        print_changes(&changes);
        return Ok(Vec::new());
    }
    apply(project, changes, |_| Ok(()))
}

/// Adds a module to `[package.api] expose`.
pub(crate) fn expose(project: &Project, args: &ModuleExposeArgs) -> Result<Vec<PathBuf>, String> {
    if !args.yes && !args.dry_run {
        return Err(
            "`seal module expose` changes the public API; pass `--yes` or `--dry-run`".to_owned(),
        );
    }
    let module = validate_module(&args.module)?;
    let modules = inspect::collect(project, &args.selection)?;
    let found = inspect::find(&modules, &module, &args.selection)?;
    let package_index = found.package;
    let package = project.package(package_index);
    let manifest_path = package.root.join("seal.toml");
    let old_manifest = read(&manifest_path)?;
    let mut document: DocumentMut = old_manifest
        .parse()
        .map_err(|error| format!("cannot parse `{}`: {error}", manifest_path.display()))?;
    if !expose_in_document(&mut document, &module, &package.name)? {
        return Err(format!(
            "the package `{}` already exposes `{module}`",
            package.name
        ));
    }
    let changes = vec![Change::update(
        manifest_path,
        old_manifest,
        document.to_string(),
    )];
    if args.dry_run {
        print_changes(&changes);
        return Ok(Vec::new());
    }
    apply(project, changes, |_| Ok(()))
}

pub(crate) fn package<'a>(
    project: &'a Project,
    selection: &ModuleSelection,
) -> Result<(usize, &'a Package), String> {
    let index = if let Some(name) = &selection.package {
        project
            .package_by_name(name)
            .map(|(index, _)| index)
            .ok_or_else(|| format!("the project has no package named `{name}`"))?
    } else {
        project
            .default_package()
            .map_err(|error| error.message().to_owned())?
    };
    let package = project.package(index);
    if !matches!(package.source, seal_project::PackageSource::Path) {
        return Err(format!(
            "the package `{}` is not a local package and cannot be edited",
            package.name
        ));
    }
    Ok((index, package))
}

pub(crate) fn validate_module(module: &str) -> Result<String, String> {
    let module = module.trim().trim_start_matches("root::");
    if module.is_empty() {
        return Err("the module path cannot be empty".to_owned());
    }
    for segment in module.split("::") {
        if !is_identifier(segment) || segment == "root" {
            return Err(format!(
                "`{module}` is not a valid module path; use identifiers separated by `::`"
            ));
        }
    }
    Ok(module.to_owned())
}

fn is_identifier(segment: &str) -> bool {
    let mut chars = segment.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_alphabetic())
        && chars.all(|character| character == '_' || character.is_alphanumeric())
}

fn package_path(package: &Package, relative: &Path) -> Result<PathBuf, String> {
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(format!(
            "`{}` must stay inside package `{}`",
            relative.display(),
            package.name
        ));
    }
    let path = package.root.join(relative);
    if !path.starts_with(&package.root) {
        return Err(format!(
            "`{}` must stay inside package `{}`",
            relative.display(),
            package.name
        ));
    }
    Ok(path)
}

fn wire_source(
    document: &mut DocumentMut,
    package: &Package,
    target: Option<&str>,
    relative: &Path,
) -> Result<bool, String> {
    let relative = relative.to_string_lossy().replace('\\', "/");
    if let Some(target_name) = target {
        let declaration = package.manifest.targets.get(target_name);
        if declaration.is_some_and(|target| !target.sources.is_empty()) {
            return append_target_extra_source(document, target_name, &relative);
        }
    }
    let covered_by_default =
        relative == "src/main.sl" || relative == "src/lib.sl" || relative.starts_with("src/");
    let has_package_sources = package
        .manifest
        .package
        .as_ref()
        .is_some_and(|package| !package.sources.is_empty());
    if covered_by_default && !has_package_sources {
        return Ok(false);
    }
    let package = document
        .get_mut("package")
        .and_then(Item::as_table_mut)
        .ok_or_else(|| "the manifest has no `[package]` table".to_owned())?;
    if package.get("sources").is_none() {
        let mut array = Array::new();
        array.push("src/**/*.sl");
        array.push(relative);
        package.insert("sources", Item::Value(Value::Array(array)));
        return Ok(true);
    }
    append_array_in_table(document, "package", "sources", &relative)
}

fn add_test_target(document: &mut DocumentMut, relative: &Path) -> Result<bool, String> {
    let stem = relative
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| format!("`{}` has no file stem", relative.display()))?;
    let targets = document
        .entry("targets")
        .or_insert(Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| "`[targets]` is not a table".to_owned())?;
    if targets.contains_key(stem) {
        return Err(format!(
            "the manifest already has a target named `{stem}`; choose a different test module name"
        ));
    }
    let mut table = Table::new();
    table.insert("kind", Item::Value(Value::from("test")));
    let mut sources = Array::new();
    sources.push(relative.to_string_lossy().replace('\\', "/"));
    table.insert("sources", Item::Value(Value::Array(sources)));
    targets.insert(stem, Item::Table(table));
    Ok(true)
}

fn renamed_path(raw: &str, old: &str, new: &str) -> Option<String> {
    let rest = raw.strip_prefix(old)?;
    Some(format!("{new}{rest}"))
}

fn renamed_import(raw: &str, old: &str, new: &str, self_alias: &str) -> Option<String> {
    if let Some(rest) = raw.strip_prefix("root::") {
        let rest = rest.strip_prefix(old)?;
        return Some(format!("root::{new}{rest}"));
    }
    if let Some(rest) = raw.strip_prefix(&format!("{self_alias}::")) {
        let rest = rest.strip_prefix(old)?;
        return Some(format!("{self_alias}::{new}{rest}"));
    }
    renamed_path(raw, old, new)
}

fn rename_api_expose(document: &mut DocumentMut, old: &str, new: &str) -> Result<bool, String> {
    let Some(api) = document
        .get_mut("package")
        .and_then(Item::as_table_mut)
        .and_then(|package| package.get_mut("api"))
        .and_then(Item::as_table_mut)
    else {
        return Ok(false);
    };
    let Some(expose) = api
        .get_mut("expose")
        .and_then(Item::as_value_mut)
        .and_then(Value::as_array_mut)
    else {
        return Ok(false);
    };
    let mut changed = false;
    for value in expose.iter_mut() {
        let Some(path) = value.as_str() else {
            continue;
        };
        if path == old || path.starts_with(&format!("{old}::")) {
            let replacement = format!("{new}{}", &path[old.len()..]);
            *value = Value::from(replacement);
            changed = true;
        }
    }
    Ok(changed)
}

fn expose_in_document(
    document: &mut DocumentMut,
    module: &str,
    package: &str,
) -> Result<bool, String> {
    let package = document
        .get_mut("package")
        .and_then(Item::as_table_mut)
        .ok_or_else(|| format!("the package `{package}` has no `[package]` table"))?;
    let api = package
        .entry("api")
        .or_insert(Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| "`[package.api]` is not a table".to_owned())?;
    if api.get("expose").is_none() {
        let mut array = Array::new();
        array.push(module);
        api.insert("expose", Item::Value(Value::Array(array)));
        return Ok(true);
    }
    let expose = api
        .get_mut("expose")
        .and_then(Item::as_value_mut)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "`package.api.expose` is not an array".to_owned())?;
    if expose.iter().any(|value| value.as_str() == Some(module)) {
        return Ok(false);
    }
    expose.push(module);
    Ok(true)
}

fn append_target_extra_source(
    document: &mut DocumentMut,
    target: &str,
    value: &str,
) -> Result<bool, String> {
    let table = document
        .get_mut("targets")
        .and_then(Item::as_table_mut)
        .and_then(|targets| targets.get_mut(target))
        .and_then(Item::as_table_mut)
        .ok_or_else(|| format!("the manifest has no `[targets.{target}]` table"))?;
    if table.get("extra-sources").is_none() {
        let mut array = Array::new();
        array.push(value);
        table.insert("extra-sources", Item::Value(Value::Array(array)));
        return Ok(true);
    }
    let array = table
        .get_mut("extra-sources")
        .and_then(Item::as_value_mut)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("`targets.{target}.extra-sources` is not an array"))?;
    if array.iter().any(|entry| entry.as_str() == Some(value)) {
        return Ok(false);
    }
    array.push(value);
    Ok(true)
}

fn append_array_in_table(
    document: &mut DocumentMut,
    table_name: &str,
    key: &str,
    value: &str,
) -> Result<bool, String> {
    let table = document
        .get_mut(table_name)
        .and_then(Item::as_table_mut)
        .ok_or_else(|| format!("the manifest has no `[{table_name}]` table"))?;
    let array = table
        .get_mut(key)
        .and_then(Item::as_value_mut)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("`{table_name}.{key}` is not an array"))?;
    if array.iter().any(|entry| entry.as_str() == Some(value)) {
        return Ok(false);
    }
    array.push(value);
    Ok(true)
}

pub(crate) fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))
}

pub(crate) fn print_changes(changes: &[Change]) {
    for change in changes {
        println!("would {} `{}`", change.action, change.path.display());
    }
}

/// Writes every change, reloads the project, and rolls everything back unless
/// `verify` accepts the result.
pub(crate) fn apply<F>(
    project: &Project,
    changes: Vec<Change>,
    verify: F,
) -> Result<Vec<PathBuf>, String>
where
    F: FnOnce(&Project) -> Result<(), String>,
{
    let mut written = Vec::new();
    for change in &changes {
        match &change.new {
            Some(new) => {
                if let Some(parent) = change.path.parent()
                    && let Err(error) = std::fs::create_dir_all(parent)
                {
                    rollback(&written, changes.as_slice());
                    return Err(format!("cannot create `{}`: {error}", parent.display()));
                }
                if let Err(error) = std::fs::write(&change.path, new) {
                    written.push(change.path.clone());
                    rollback(&written, changes.as_slice());
                    return Err(format!("cannot write `{}`: {error}", change.path.display()));
                }
            }
            None => {
                if let Err(error) = std::fs::remove_file(&change.path) {
                    written.push(change.path.clone());
                    rollback(&written, changes.as_slice());
                    return Err(format!(
                        "cannot remove `{}`: {error}",
                        change.path.display()
                    ));
                }
            }
        }
        written.push(change.path.clone());
    }
    let loaded = match Project::load(&project.root) {
        Ok(loaded) => loaded,
        Err(error) => {
            rollback(&written, changes.as_slice());
            return Err(format!(
                "the edited project no longer loads ({}); {}",
                error.code(),
                error.message()
            ));
        }
    };
    if let Err(message) = verify(&loaded) {
        rollback(&written, changes.as_slice());
        return Err(message);
    }
    Ok(written)
}

fn check_target(
    loaded: &Project,
    project: &Project,
    package: usize,
    target_name: &str,
    relative: &Path,
) -> Result<(), String> {
    let target = loaded
        .package(package)
        .target(target_name)
        .ok_or_else(|| format!("the edited package has no target `{target_name}`"))?;
    let expected = project.package(package).root.join(relative);
    let expected = expected.canonicalize().unwrap_or(expected);
    if target.files.iter().any(|file| file == &expected) {
        return Ok(());
    }
    Err(format!(
        "`{}` is still not part of target `{target_name}`; add it to `extra-sources` manually",
        relative.display()
    ))
}

fn rollback(written: &[PathBuf], changes: &[Change]) {
    for path in written {
        if let Some(change) = changes.iter().find(|change| &change.path == path) {
            match &change.old {
                Some(old) => {
                    let _ = std::fs::write(path, old);
                }
                None => {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}
