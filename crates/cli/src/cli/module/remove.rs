//! `seal module remove`: delete a module, its wiring, and its files.
//!
//! The removal is a plan before it is a write. Modules that still import the
//! target are reported first, so a removal that would break the build writes
//! nothing. The manifest edits and the file deletions are applied together and
//! are rolled back unless the module wiring still checks, which is the same
//! transaction `new`, `add`, `expose`, and `move` use.

use std::collections::BTreeSet;
use std::path::PathBuf;

use seal_project::Project;
use toml_edit::{DocumentMut, Item, Table};

use super::check;
use super::edit::{self, Change};
use super::inspect::{self, ImportRef};
use crate::cli::{ModuleRemoveArgs, ModuleSelection};
use crate::ui;

/// Removes a module, its public API entry, its wiring, and its files.
pub(crate) fn remove(project: &Project, args: &ModuleRemoveArgs) -> Result<Vec<PathBuf>, String> {
    if !args.yes && !args.dry_run {
        return Err(
            "`seal module remove` deletes source files; pass `--yes` or `--dry-run`".to_owned(),
        );
    }
    if args.selection.target.is_some() {
        return Err(
            "`seal module remove` is package-wide; do not combine it with `--target`".to_owned(),
        );
    }
    let (_, package) = edit::package(project, &args.selection)?;
    if args.module.trim().trim_start_matches("root::") == "root" {
        return Err(
            "the root module holds the package's primary source and cannot be removed".to_owned(),
        );
    }
    let module = edit::validate_module(&args.module)?;
    let modules = inspect::collect(project, &args.selection)?;
    let found = inspect::find(&modules, &module, &args.selection)?;
    let own: BTreeSet<&str> = found
        .files
        .iter()
        .map(|file| file.relative.as_str())
        .collect();
    let consumers: Vec<ImportRef> = inspect::consumers(&modules, found.package, &found.name)
        .into_iter()
        .filter(|consumer| !own.contains(consumer.file.as_str()))
        .collect();
    if !consumers.is_empty() && !args.dry_run {
        return Err(still_imported(&found.name, &consumers));
    }

    let manifest_path = package.root.join("seal.toml");
    let old_manifest = edit::read(&manifest_path)?;
    let mut document: DocumentMut = old_manifest
        .parse()
        .map_err(|error| format!("cannot parse `{}`: {error}", manifest_path.display()))?;
    let mut manifest_changed = false;
    for file in &found.files {
        manifest_changed |= unregister(&mut document, &wired_path(&file.relative))?;
    }
    manifest_changed |= unpublished(&mut document, &found.name)?;

    let mut changes = Vec::new();
    if manifest_changed {
        changes.push(Change::update(
            manifest_path,
            old_manifest,
            document.to_string(),
        ));
    }
    if !args.keep_files {
        for file in &found.files {
            let path = package.root.join(&file.relative);
            let old = edit::read(&path)?;
            changes.push(Change::delete(path, old));
        }
    }
    if changes.is_empty() {
        let hint = if args.keep_files {
            "; `--keep-files` keeps the sources, and no source set names them"
        } else {
            "; no source set names its files"
        };
        return Err(format!(
            "nothing to remove for `{}` in the package `{}`{hint}",
            found.name, package.name
        ));
    }
    if args.dry_run {
        edit::print_changes(&changes);
        if !consumers.is_empty() {
            ui::warning(&still_imported(&found.name, &consumers));
        }
        return Ok(Vec::new());
    }

    // The wiring check runs on the edited project, so a removal that leaves the
    // package exposing or compiling something that no longer exists is undone.
    let selection = ModuleSelection {
        package: Some(package.name.clone()),
        target: None,
    };
    edit::apply(project, changes, |loaded| verify(loaded, &selection))
}

/// Reports the modules that still import a module and would break without it.
fn still_imported(module: &str, consumers: &[ImportRef]) -> String {
    let mut message =
        format!("`{module}` is still imported, so removing it would break the build:");
    for consumer in consumers.iter().take(5) {
        message.push_str(&format!(
            "\n  {}: {} imports `{}`",
            consumer.module, consumer.file, consumer.path
        ));
    }
    if consumers.len() > 5 {
        message.push_str(&format!("\n  ... and {} more", consumers.len() - 5));
    }
    message.push_str("\nremove those imports first, or keep the module");
    message
}

fn verify(loaded: &Project, selection: &ModuleSelection) -> Result<(), String> {
    let modules = inspect::collect(loaded, selection)?;
    let report = check::report(loaded, &modules, selection)?;
    if report.errors() == 0 {
        return Ok(());
    }
    Err(format!(
        "the module wiring no longer checks, so the removal was rolled back:\n{}\nrun `seal module check` for the same report",
        check::render(&report)
    ))
}

/// Returns the manifest spelling of a file path: forward slashes, package
/// relative.
fn wired_path(relative: &str) -> String {
    relative.replace('\\', "/")
}

/// Drops a file from every source set that names it explicitly.
fn unregister(document: &mut DocumentMut, relative: &str) -> Result<bool, String> {
    let mut changed = remove_entry(document, &["package"], "sources", relative)?;
    let targets: Vec<String> = match document.get("targets").and_then(Item::as_table) {
        Some(table) => table.iter().map(|(name, _)| name.to_owned()).collect(),
        None => Vec::new(),
    };
    for target in targets {
        for key in ["sources", "extra-sources", "include"] {
            changed |= remove_entry(document, &["targets", &target], key, relative)?;
        }
    }
    Ok(changed)
}

/// Removes one array entry and drops the array when it becomes empty, so the
/// manifest falls back to its defaults instead of keeping `sources = []`.
fn remove_entry(
    document: &mut DocumentMut,
    path: &[&str],
    key: &str,
    relative: &str,
) -> Result<bool, String> {
    let Some(table) = table_mut(document, path) else {
        return Ok(false);
    };
    let Some(entry) = table.get_mut(key) else {
        return Ok(false);
    };
    let array = entry.as_array_mut().ok_or_else(|| {
        format!(
            "`{}.{key}` is not an array, so the removal cannot edit it",
            path.join(".")
        )
    })?;
    let before = array.len();
    array.retain(|value| value.as_str() != Some(relative));
    let removed = array.len() != before;
    if removed && array.is_empty() {
        table.remove(key);
    }
    Ok(removed)
}

/// Removes the module and its descendants from `[package.api] expose`.
fn unpublished(document: &mut DocumentMut, module: &str) -> Result<bool, String> {
    let Some(package) = document.get_mut("package").and_then(Item::as_table_mut) else {
        return Ok(false);
    };
    let Some(api) = package.get_mut("api").and_then(Item::as_table_mut) else {
        return Ok(false);
    };
    let Some(entry) = api.get_mut("expose") else {
        return Ok(false);
    };
    let array = entry
        .as_array_mut()
        .ok_or_else(|| "`package.api.expose` is not an array".to_owned())?;
    let prefix = format!("{module}::");
    let before = array.len();
    array.retain(|value| {
        value
            .as_str()
            .is_none_or(|path| path != module && !path.starts_with(&prefix))
    });
    let removed = array.len() != before;
    if removed && array.is_empty() {
        api.remove("expose");
    }
    if removed && api.is_empty() {
        package.remove("api");
    }
    Ok(removed)
}

fn table_mut<'a>(document: &'a mut DocumentMut, path: &[&str]) -> Option<&'a mut Table> {
    let (first, rest) = path.split_first()?;
    let mut table = document.get_mut(first)?.as_table_mut()?;
    for segment in rest {
        table = table.get_mut(segment)?.as_table_mut()?;
    }
    Some(table)
}
