//! `seal module`: inspect, validate, create, and manage source modules.

mod check;
mod edit;
mod inspect;
mod remove;
pub(crate) mod scan;

use std::path::Path;
use std::process::ExitCode;

use seal_project::{GraphKind, Project};

use crate::cli::{
    Cli, ModuleAddArgs, ModuleArgs, ModuleCheckArgs, ModuleCommand, ModuleExplainArgs,
    ModuleExposeArgs, ModuleGraphArgs, ModuleListArgs, ModuleMoveArgs, ModuleNewArgs,
    ModuleRemoveArgs, ModuleShowArgs,
};
use crate::ui;

/// Dispatches one `seal module` operation.
pub(crate) fn run(cli: &Cli, root: &Path, args: &ModuleArgs) -> ExitCode {
    let project = match crate::cli::load(cli, root) {
        Ok(project) => project,
        Err(code) => return code,
    };
    match &args.command {
        ModuleCommand::List(args) => list(&project, args),
        ModuleCommand::Show(args) => show(&project, args),
        ModuleCommand::Graph(args) => graph(&project, args),
        ModuleCommand::Check(args) => check(&project, args),
        ModuleCommand::Explain(args) => explain(&project, args),
        ModuleCommand::New(args) => create(cli, &project, args),
        ModuleCommand::Add(args) => add(cli, &project, args),
        ModuleCommand::Expose(args) => expose(cli, &project, args),
        ModuleCommand::Move(args) => rename(cli, &project, args),
        ModuleCommand::Remove(args) => delete(cli, &project, args),
    }
}

fn list(project: &Project, args: &ModuleListArgs) -> ExitCode {
    let modules = match inspect::collect(project, &args.selection) {
        Ok(modules) => modules,
        Err(message) => return ui::error("E8005", &message),
    };
    if args.json {
        match inspect::json_list(&modules) {
            Ok(text) => print!("{text}"),
            Err(message) => return ui::error("E8011", &message),
        }
    } else {
        print!("{}", inspect::render_list(&modules));
    }
    ExitCode::SUCCESS
}

fn show(project: &Project, args: &ModuleShowArgs) -> ExitCode {
    let modules = match inspect::collect(project, &args.selection) {
        Ok(modules) => modules,
        Err(message) => return ui::error("E8005", &message),
    };
    let module = match inspect::find(&modules, &args.module, &args.selection) {
        Ok(module) => module,
        Err(message) => return ui::error("E2081", &message),
    };
    let module = match filter_target(module, args.selection.target.as_deref()) {
        Some(module) => module,
        None => {
            return ui::error(
                "E8003",
                &format!(
                    "module `{}` is not compiled by target `{}`",
                    module.name,
                    args.selection.target.as_deref().unwrap_or_default()
                ),
            );
        }
    };
    if args.json {
        match serde_json::to_string_pretty(&inspect::ModuleJson::from_module(&module, &modules)) {
            Ok(text) => println!("{text}"),
            Err(error) => return ui::error("E8011", &format!("cannot serialize module: {error}")),
        }
    } else {
        print!("{}", inspect::render_show(&module, &modules));
    }
    ExitCode::SUCCESS
}

fn filter_target(module: &inspect::Module, target: Option<&str>) -> Option<inspect::Module> {
    let Some(target) = target else {
        return Some(module.clone());
    };
    let mut module = module.clone();
    module
        .files
        .retain(|file| file.targets.iter().any(|name| name == target));
    module.targets.retain(|name| name == target);
    if module.files.is_empty() && module.name != "root" {
        return None;
    }
    Some(module)
}

fn graph(project: &Project, args: &ModuleGraphArgs) -> ExitCode {
    let modules = match inspect::collect(project, &args.selection) {
        Ok(modules) => modules,
        Err(message) => return ui::error("E8005", &message),
    };
    let allowed: std::collections::BTreeSet<(usize, String)> = modules
        .iter()
        .map(|module| (module.package, module.name.clone()))
        .collect();
    let mut graph = project.graph(GraphKind::Modules);
    graph.nodes.retain(|node| {
        node.package.is_some_and(|package| {
            node.id
                .split_once("::")
                .is_some_and(|(_, module)| allowed.contains(&(package, module.to_owned())))
        })
    });
    let ids: std::collections::BTreeSet<String> =
        graph.nodes.iter().map(|node| node.id.clone()).collect();
    graph
        .edges
        .retain(|edge| ids.contains(&edge.from) && ids.contains(&edge.to));
    let graph = match &args.focus {
        Some(focus) => match graph.focused(focus, args.reverse) {
            Some(graph) => graph,
            None => {
                return ui::error(
                    "E8013",
                    &format!("the module graph has no node named `{focus}`"),
                );
            }
        },
        None => {
            if args.reverse {
                graph.reversed()
            } else {
                graph
            }
        }
    };
    match crate::cli::graph::render(&graph, args.format) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => ui::error("E8013", &message),
    }
}

fn check(project: &Project, args: &ModuleCheckArgs) -> ExitCode {
    let modules = match inspect::collect(project, &args.selection) {
        Ok(modules) => modules,
        Err(message) => return ui::error("E8005", &message),
    };
    let report = match check::report(project, &modules, &args.selection) {
        Ok(report) => report,
        Err(message) => return ui::error("E8005", &message),
    };
    if args.json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => return ui::error("E8011", &format!("cannot serialize report: {error}")),
        }
    } else {
        print!("{}", check::render(&report));
    }
    if report.errors() > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn explain(project: &Project, args: &ModuleExplainArgs) -> ExitCode {
    let modules = match inspect::collect(project, &args.selection) {
        Ok(modules) => modules,
        Err(message) => return ui::error("E8005", &message),
    };
    let query = args.query.trim().trim_start_matches("root::");
    if let Ok(module) = inspect::find(&modules, query, &args.selection) {
        return show(
            project,
            &ModuleShowArgs {
                module: module.name.clone(),
                selection: args.selection.clone(),
                json: args.json,
            },
        );
    }
    // An import may name a dependency alias rather than a local module.
    if let Some(root) = query.split("::").next() {
        for package in &project.packages {
            if let Some(dependency) = package
                .dependencies
                .iter()
                .find(|dependency| dependency.alias == root)
            {
                let target = project.package(dependency.package);
                println!(
                    "`{query}` resolves through dependency alias `{root}` to package `{}` ({})",
                    target.name, target.version
                );
                return ExitCode::SUCCESS;
            }
        }
    }
    ui::error(
        "E2081",
        &format!(
            "no local module or dependency alias matches `{}`",
            args.query
        ),
    )
}

fn create(cli: &Cli, project: &Project, args: &ModuleNewArgs) -> ExitCode {
    match edit::create(project, args) {
        Ok(paths) => {
            for path in paths {
                ui::status(cli, &format!("Created {}", path.display()));
            }
            ExitCode::SUCCESS
        }
        Err(message) => ui::error("E8005", &message),
    }
}

fn add(cli: &Cli, project: &Project, args: &ModuleAddArgs) -> ExitCode {
    match edit::add(project, args) {
        Ok(paths) => {
            for path in paths {
                ui::status(cli, &format!("Registered {}", path.display()));
            }
            ExitCode::SUCCESS
        }
        Err(message) => ui::error("E8005", &message),
    }
}

fn rename(cli: &Cli, project: &Project, args: &ModuleMoveArgs) -> ExitCode {
    match edit::rename(project, args) {
        Ok(paths) => {
            for path in paths {
                ui::status(cli, &format!("Updated {}", path.display()));
            }
            ExitCode::SUCCESS
        }
        Err(message) => ui::error("E8005", &message),
    }
}

fn delete(cli: &Cli, project: &Project, args: &ModuleRemoveArgs) -> ExitCode {
    match remove::remove(project, args) {
        Ok(paths) => {
            if !args.dry_run {
                ui::status(cli, &format!("Removed module `{}`", args.module));
                for path in paths {
                    ui::detail(cli, &path.display().to_string());
                }
            }
            ExitCode::SUCCESS
        }
        Err(message) => ui::error("E8005", &message),
    }
}

fn expose(cli: &Cli, project: &Project, args: &ModuleExposeArgs) -> ExitCode {
    match edit::expose(project, args) {
        Ok(paths) => {
            for path in paths {
                ui::status(cli, &format!("Updated {}", path.display()));
            }
            ExitCode::SUCCESS
        }
        Err(message) => ui::error("E8005", &message),
    }
}
