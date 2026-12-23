//! `seal remove`: remove a dependency and check the project.

use std::path::Path;
use std::process::ExitCode;

use seal_registry::github::managed_snapshot;

use crate::cli::check::check;
use crate::cli::dependency::{manifest_path, print_lock_diff, remove_dependency};
use crate::cli::{CheckArgs, Cli, RemoveArgs, Selection};
use crate::ui;

pub(crate) fn run(cli: &Cli, root: &Path, args: &RemoveArgs) -> ExitCode {
    if !args.yes && !args.dry_run {
        return ui::error(
            "E8024",
            "`seal remove` changes the manifest; pass `--yes` or inspect it with `--dry-run`",
        );
    }
    let project = match crate::cli::load(cli, root) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let path = match manifest_path(&project, args.package.as_deref()) {
        Ok(path) => path,
        Err(message) => return ui::error("E8024", &message),
    };
    let old_manifest = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            return ui::error(
                "E8011",
                &format!("cannot read `{}`: {error}", path.display()),
            );
        }
    };
    let manifest_dir = path.parent().unwrap_or(root);
    let (new_manifest, removed_path) = match remove_dependency(&path, &args.name) {
        Ok(result) => result,
        Err(message) => return ui::error("E8024", &message),
    };
    let snapshot = removed_path
        .as_deref()
        .and_then(|relative| managed_snapshot(root, &manifest_dir.join(relative)));
    if let Err(error) = std::fs::write(&path, &new_manifest) {
        return ui::error(
            "E8011",
            &format!("cannot write `{}`: {error}", path.display()),
        );
    }
    let options = crate::cli::project_options(cli);
    let project = match seal_project::Project::load_with(root, &options) {
        Ok(project) => project,
        Err(error) => {
            let _ = std::fs::write(&path, &old_manifest);
            return ui::error(error.code(), error.message());
        }
    };
    if args.dry_run {
        let _ = std::fs::write(&path, &old_manifest);
        println!("would remove `{}` from `{}`", args.name, path.display());
        if let Some(snapshot) = &snapshot {
            if snapshot_still_used(&project, snapshot) {
                println!(
                    "would keep GitHub snapshot {} because another dependency uses it",
                    snapshot.display()
                );
            } else {
                println!("would remove GitHub snapshot {}", snapshot.display());
            }
        }
        print_lock_diff(None, &project.lockfile);
        return ExitCode::SUCCESS;
    }
    let old_lock = std::fs::read_to_string(root.join("seal.lock")).ok();
    print_lock_diff(None, &project.lockfile);
    if let Err(error) = project.write_lockfile() {
        restore(&path, &old_manifest, root, old_lock.as_deref());
        return ui::error(error.code(), error.message());
    }
    ui::status(cli, &format!("Removed {}", args.name));
    let code = check(
        cli,
        root,
        &CheckArgs {
            selection: Selection::default_for_command(),
            check_codegen: false,
            jobs: None,
            no_cache: false,
            time_passes: false,
            max_errors: None,
            remap_path_prefix: Vec::new(),
        },
    );
    if code != ExitCode::SUCCESS {
        restore(&path, &old_manifest, root, old_lock.as_deref());
        ui::warning("rolled back the manifest and lockfile because `seal check` failed");
        return code;
    }
    if let Some(snapshot) = &snapshot {
        if snapshot_still_used(&project, snapshot) {
            ui::status(
                cli,
                &format!(
                    "Kept GitHub snapshot {} because another dependency uses it",
                    snapshot.display()
                ),
            );
        } else if let Err(error) = remove_snapshot(snapshot) {
            restore(&path, &old_manifest, root, old_lock.as_deref());
            return ui::error(
                "E8011",
                &format!(
                    "cannot remove the GitHub snapshot `{}`: {error}; rolled back the removal",
                    snapshot.display()
                ),
            );
        } else {
            ui::status(
                cli,
                &format!("Removed GitHub snapshot {}", snapshot.display()),
            );
        }
    }
    code
}

fn snapshot_still_used(project: &seal_project::Project, snapshot: &Path) -> bool {
    project.packages.iter().any(|package| {
        package
            .root
            .canonicalize()
            .map_or(true, |root| root.starts_with(snapshot))
    })
}

fn remove_snapshot(snapshot: &Path) -> std::io::Result<()> {
    std::fs::remove_dir_all(snapshot)?;
    let mut current = snapshot.parent();
    for _ in 0..3 {
        let Some(directory) = current else {
            break;
        };
        let _ = std::fs::remove_dir(directory);
        current = directory.parent();
    }
    Ok(())
}

fn restore(path: &Path, manifest: &str, root: &Path, lock: Option<&str>) {
    let _ = std::fs::write(path, manifest);
    let lock_path = root.join("seal.lock");
    match lock {
        Some(lock) => {
            let _ = std::fs::write(lock_path, lock);
        }
        None => {
            let _ = std::fs::remove_file(lock_path);
        }
    }
}
