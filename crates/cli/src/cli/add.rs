//! `seal add`: edit a manifest, resolve, and check the project.

use std::path::Path;
use std::process::ExitCode;

use seal_registry::github::{GitHubInstalled, GitHubSource};

use crate::cli::check::check;
use crate::cli::dependency::{
    add_dependency, add_path_dependency, manifest_path, parse_spec, print_lock_diff, relative_path,
};
use crate::cli::{AddArgs, CheckArgs, Cli, Selection};
use crate::ui;

pub(crate) fn run(cli: &Cli, root: &Path, args: &AddArgs) -> ExitCode {
    if !args.yes && !args.dry_run {
        return ui::error(
            "E8024",
            "`seal add` changes the manifest; pass `--yes` or inspect it with `--dry-run`",
        );
    }
    if let Some(repo) = &args.git {
        return run_github(cli, root, args, repo);
    }
    let Some(spec_text) = args.spec.as_deref() else {
        return ui::error(
            "E8024",
            "`seal add` needs a dependency spec or `--git <REPO>`",
        );
    };
    run_registry(cli, root, args, spec_text)
}

fn run_registry(cli: &Cli, root: &Path, args: &AddArgs, spec_text: &str) -> ExitCode {
    let spec = match parse_spec(spec_text) {
        Ok(spec) => spec,
        Err(message) => return ui::error("E8024", &message),
    };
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
    let new_manifest = match add_dependency(
        &path,
        &spec,
        &args.features,
        args.optional,
        !args.no_default_features,
    ) {
        Ok(text) => text,
        Err(message) => return ui::error("E8024", &message),
    };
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
        println!(
            "would add `{}` with `{}` to `{}`",
            spec.package,
            spec.requirement,
            path.display()
        );
        print_lock_diff(None, &project.lockfile);
        return ExitCode::SUCCESS;
    }
    let old_lock = std::fs::read_to_string(root.join("seal.lock")).ok();
    print_lock_diff(None, &project.lockfile);
    if let Err(error) = project.write_lockfile() {
        restore(&path, &old_manifest, root, old_lock.as_deref());
        return ui::error(error.code(), error.message());
    }
    ui::status(cli, &format!("Added {} {}", spec.package, spec.requirement));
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
    }
    code
}

struct GitSpec {
    alias: Option<String>,
    requirement: Option<String>,
}

fn run_github(cli: &Cli, root: &Path, args: &AddArgs, repo: &str) -> ExitCode {
    let source = match GitHubSource::parse(repo)
        .and_then(|source| source.with_rev(args.rev.as_deref()))
        .and_then(|source| source.with_subdir(args.path.as_deref()))
    {
        Ok(source) => source,
        Err(error) => return ui::error(error.code(), error.message()),
    };
    let spec = match args
        .spec
        .as_deref()
        .map(|text| parse_git_spec(text, &source))
        .transpose()
    {
        Ok(spec) => spec.unwrap_or(GitSpec {
            alias: None,
            requirement: None,
        }),
        Err(message) => return ui::error("E8024", &message),
    };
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
    let old_lock = std::fs::read_to_string(root.join("seal.lock")).ok();
    let installed = match seal_registry::github::install(&project.root, &source, cli.offline) {
        Ok(installed) => installed,
        Err(error) => return ui::error(error.code(), error.message()),
    };
    if let Some(requirement) = &spec.requirement {
        let parsed = match semver::VersionReq::parse(requirement) {
            Ok(parsed) => parsed,
            Err(error) => {
                cleanup_snapshot(root, &installed);
                return ui::error(
                    "E8024",
                    &format!("the version requirement `{requirement}` is invalid: {error}"),
                );
            }
        };
        let version = match semver::Version::parse(&installed.package_version) {
            Ok(version) => version,
            Err(error) => {
                cleanup_snapshot(root, &installed);
                return ui::error(
                    "E8027",
                    &format!(
                        "the package `{}` has the invalid version `{}`: {error}",
                        installed.package_name, installed.package_version
                    ),
                );
            }
        };
        if !parsed.matches(&version) {
            cleanup_snapshot(root, &installed);
            return ui::error(
                "E8023",
                &format!(
                    "the GitHub package `{}` is {}, which does not satisfy `{requirement}`",
                    installed.package_name, installed.package_version
                ),
            );
        }
    }
    let alias = match &spec.alias {
        Some(alias) => alias.clone(),
        None => match derive_alias(&installed.package_name) {
            Ok(alias) => alias,
            Err(message) => {
                cleanup_snapshot(root, &installed);
                return ui::error("E8024", &message);
            }
        },
    };
    let manifest_dir = path.parent().unwrap_or(&project.root);
    let relative = match relative_path(manifest_dir, &project.root.join(&installed.package_path)) {
        Ok(relative) => relative,
        Err(message) => {
            cleanup_snapshot(root, &installed);
            return ui::error("E8011", &message);
        }
    };
    let new_manifest = match add_path_dependency(
        &path,
        &alias,
        &relative,
        &args.features,
        args.optional,
        !args.no_default_features,
    ) {
        Ok(text) => text,
        Err(message) => {
            cleanup_snapshot(root, &installed);
            return ui::error("E8024", &message);
        }
    };
    if let Err(error) = std::fs::write(&path, &new_manifest) {
        cleanup_snapshot(root, &installed);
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
            cleanup_snapshot(root, &installed);
            return ui::error(error.code(), error.message());
        }
    };
    let has_library = project
        .packages
        .iter()
        .any(|package| package.root == installed.package_root && package.library().is_some());
    if !has_library {
        let _ = std::fs::write(&path, &old_manifest);
        cleanup_snapshot(root, &installed);
        return ui::error(
            "E8027",
            &format!(
                "the GitHub package `{}` has no library target and cannot be used as a dependency",
                installed.package_name
            ),
        );
    }
    if args.dry_run {
        let _ = std::fs::write(&path, &old_manifest);
        cleanup_snapshot(root, &installed);
        println!(
            "would add `{}` = {{ path = \"{}\" }} to `{}`",
            alias,
            relative,
            path.display()
        );
        print_lock_diff(None, &project.lockfile);
        return ExitCode::SUCCESS;
    }
    print_lock_diff(None, &project.lockfile);
    if let Err(error) = project.write_lockfile() {
        restore(&path, &old_manifest, root, old_lock.as_deref());
        cleanup_snapshot(root, &installed);
        return ui::error(error.code(), error.message());
    }
    ui::status(
        cli,
        &format!(
            "Added {} {} from GitHub ({} {})",
            alias, installed.package_version, installed.owner, installed.repo
        ),
    );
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
        cleanup_snapshot(root, &installed);
        ui::warning(
            "rolled back the manifest, lockfile, and GitHub snapshot because `seal check` failed",
        );
    }
    code
}

fn parse_git_spec(text: &str, source: &GitHubSource) -> Result<GitSpec, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("the dependency spec cannot be empty".to_owned());
    }
    if trimmed.contains('/') && !trimmed.starts_with('@') && !trimmed.contains('@') {
        let identity = GitHubSource::parse(trimmed).map_err(|error| error.message().to_owned())?;
        if identity.full_name() != source.full_name() {
            return Err(format!(
                "`{text}` does not match the GitHub repository `{}`",
                source.full_name()
            ));
        }
        return Ok(GitSpec {
            alias: None,
            requirement: None,
        });
    }
    let parsed = parse_spec(trimmed)?;
    let requirement = (parsed.requirement != "*").then_some(parsed.requirement);
    Ok(GitSpec {
        alias: Some(parsed.alias),
        requirement,
    })
}

fn derive_alias(package: &str) -> Result<String, String> {
    let base = package.rsplit('/').next().unwrap_or(package);
    let alias = base.replace('-', "_");
    let mut characters = alias.chars();
    let valid = characters
        .next()
        .is_some_and(|character| character == '_' || character.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric());
    if valid {
        Ok(alias)
    } else {
        Err(format!(
            "the package `{package}` has no valid import alias; pass an explicit alias before `--git`"
        ))
    }
}

fn cleanup_snapshot(root: &Path, installed: &GitHubInstalled) {
    if !installed.created {
        return;
    }
    let snapshot = root.join(&installed.snapshot);
    let _ = std::fs::remove_dir_all(&snapshot);
    if let Some(parent) = snapshot.parent() {
        let _ = std::fs::remove_dir(parent);
        if let Some(grandparent) = parent.parent() {
            let _ = std::fs::remove_dir(grandparent);
        }
    }
    let _ = std::fs::remove_dir(root.join("deps"));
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
