//! Selection tests for `seal run`.

use std::collections::BTreeSet;

use crate::cli::build::{Mode, select_jobs};

use super::{load, sample_project, selection};

fn job_names(jobs: &[crate::cli::build::Job]) -> BTreeSet<&str> {
    jobs.iter().map(|job| job.target.as_str()).collect()
}

#[test]
fn run_selection_contains_only_binaries_by_default() {
    let fixture = sample_project("run-executables");
    let project = load(&fixture);
    let jobs = select_jobs(&project, &selection(), Mode::Run).expect("run selection");
    assert_eq!(
        job_names(&jobs),
        BTreeSet::from(["main"]),
        "tests, benches, examples, libraries, and generators are not default run targets"
    );
}

#[test]
fn a_single_runnable_package_needs_no_default_member() {
    let fixture = super::fixture("run-unique-package");
    super::write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"ws\"\nmembers = [\"apps/*\"]\n",
    );
    super::write(
        &fixture.root.join("apps/only/seal.toml"),
        "[package]\nname = \"only\"\nversion = \"0.1.0\"\n",
    );
    super::write(
        &fixture.root.join("apps/only/src/main.sl"),
        "func main() -> i32 { 0 }\n",
    );
    super::write(
        &fixture.root.join("apps/other/seal.toml"),
        "[package]\nname = \"other\"\nversion = \"0.1.0\"\n",
    );
    super::write(
        &fixture.root.join("apps/other/src/lib.sl"),
        "public func value() -> i32 { 1 }\n",
    );
    let project = load(&fixture);
    let jobs = select_jobs(&project, &selection(), Mode::Run).expect("unique runnable package");
    assert_eq!(job_names(&jobs), BTreeSet::from(["only"]));
}

#[test]
fn an_explicit_target_selects_a_generator_for_run() {
    let fixture = sample_project("run-generator");
    let project = load(&fixture);
    let mut selection = selection();
    selection.targets.push("codegen".to_owned());
    let jobs = select_jobs(&project, &selection, Mode::Run).expect("explicit generator selection");
    assert_eq!(job_names(&jobs), BTreeSet::from(["codegen"]));
}

#[test]
fn an_explicit_binary_narrows_the_run_selection_to_one_job() {
    let fixture = sample_project("run-explicit");
    let project = load(&fixture);
    let mut selection = selection();
    selection.targets.push("main".to_owned());
    let jobs = select_jobs(&project, &selection, Mode::Run).expect("explicit run selection");
    assert_eq!(job_names(&jobs), BTreeSet::from(["main"]));
    assert_eq!(jobs.len(), 1);
}
