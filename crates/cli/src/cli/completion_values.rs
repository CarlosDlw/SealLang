//! Dynamic completion candidates for project-specific values.
//!
//! These functions are intentionally best-effort: completion runs on a hot
//! path and must never print an error or fail a shell. An unreadable or invalid
//! project simply contributes no candidates, while static command and flag
//! completion keeps working.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::PathBuf;

use clap_complete::engine::CompletionCandidate;
use seal_manifest::TargetKind;
use seal_project::{PackageSource, Project};

use super::module::scan;

pub(crate) fn packages(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(project) = load() else {
        return Vec::new();
    };
    candidates(
        current,
        project
            .packages
            .iter()
            .filter(|package| matches!(package.source, PackageSource::Path))
            .map(|package| package.name.clone()),
    )
}

pub(crate) fn targets(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(project) = load() else {
        return Vec::new();
    };
    candidates(
        current,
        project
            .packages
            .iter()
            .filter(|package| matches!(package.source, PackageSource::Path))
            .flat_map(|package| {
                let targets = package.targets.iter().map(|target| target.name.clone());
                let groups = package
                    .group_targets(None)
                    .into_iter()
                    .map(|target| target.name);
                targets.chain(groups)
            }),
    )
}

pub(crate) fn bins(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(project) = load() else {
        return Vec::new();
    };
    candidates(
        current,
        project
            .packages
            .iter()
            .filter(|package| matches!(package.source, PackageSource::Path))
            .flat_map(|package| package.targets.iter())
            .filter(|target| target.kind == TargetKind::Bin)
            .map(|target| target.name.clone()),
    )
}

pub(crate) fn profiles(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(project) = load() else {
        return Vec::new();
    };
    candidates(current, project.profiles.keys().cloned())
}

pub(crate) fn features(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(project) = load() else {
        return Vec::new();
    };
    candidates(
        current,
        project
            .packages
            .iter()
            .filter(|package| matches!(package.source, PackageSource::Path))
            .filter_map(|package| package.manifest.package.as_ref())
            .flat_map(|package| package.features.names().map(str::to_owned)),
    )
}

pub(crate) fn modules(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(project) = load() else {
        return Vec::new();
    };
    let mut values = BTreeSet::from(["root".to_owned()]);
    for package in &project.packages {
        if !matches!(package.source, PackageSource::Path) {
            continue;
        }
        let files = package.files.iter().chain(
            package
                .targets
                .iter()
                .flat_map(|target| target.files.iter()),
        );
        for file in files {
            if let Ok(scan) = scan::scan(file) {
                values.insert(scan.module);
            }
        }
    }
    candidates(current, values)
}

fn load() -> Option<Project> {
    Project::load(&project_root()).ok()
}

fn project_root() -> std::path::PathBuf {
    let mut root = PathBuf::from(".");
    let mut args = std::env::args_os().skip(1);
    while let Some(argument) = args.next() {
        if argument == "--" {
            continue;
        }
        if argument == "--project" {
            if let Some(path) = args.next() {
                root = PathBuf::from(path);
            }
            continue;
        }
        if let Some(value) = argument
            .to_str()
            .and_then(|value| value.strip_prefix("--project="))
        {
            root = PathBuf::from(value);
        }
    }
    root
}

fn candidates(
    current: &OsStr,
    values: impl IntoIterator<Item = String>,
) -> Vec<CompletionCandidate> {
    let Some(prefix) = current.to_str() else {
        return Vec::new();
    };
    let mut values: Vec<String> = values
        .into_iter()
        .filter(|value| value.starts_with(prefix))
        .collect();
    values.sort();
    values.dedup();
    values.into_iter().map(CompletionCandidate::new).collect()
}
