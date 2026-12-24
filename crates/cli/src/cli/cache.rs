//! `seal cache`: inspect, verify, prune, and explain the local cache.

use std::path::Path;
use std::process::ExitCode;

use seal_build::cache as cache_store;
use seal_cas::{ActionCache, Digest};

use crate::cli::{CacheArgs, CacheCommand, Cli};
use crate::ui;

/// Runs one cache operation.
pub(crate) fn cache(cli: &Cli, root: &Path, args: &CacheArgs) -> ExitCode {
    let project = match crate::cli::load(cli, root) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let root = cache_store::root_for_project(&project.root);
    match &args.command {
        CacheCommand::Stats => stats(cli, &root),
        CacheCommand::Verify => verify(cli, &root),
        CacheCommand::Prune {
            max_size,
            older_than,
        } => prune(cli, &project, &root, *max_size, *older_than),
        CacheCommand::Explain { key } => {
            if !root.exists() {
                return ui::error(
                    "E8040",
                    &format!("the cache `{}` does not exist", root.display()),
                );
            }
            let cache = match ActionCache::open(&root) {
                Ok(cache) => cache,
                Err(error) => return ui::error(error.code(), &error.to_string()),
            };
            explain(cli, &cache, key)
        }
    }
}

fn stats(cli: &Cli, root: &Path) -> ExitCode {
    let stats = match cache_store::stats(root) {
        Ok(stats) => stats,
        Err(error) => return ui::error(error.code(), error.message()),
    };
    println!("cache: {}", root.display());
    println!(
        "objects: {} ({} bytes)",
        stats.objects.entries, stats.objects.bytes
    );
    println!(
        "actions: {} ({} bytes)",
        stats.actions.entries, stats.actions.bytes
    );
    println!(
        "expand: {} ({} bytes)",
        stats.expand.entries, stats.expand.bytes
    );
    println!(
        "query-payloads: {} ({} bytes)",
        stats.query_payloads.entries, stats.query_payloads.bytes
    );
    println!("tmp: {} ({} bytes)", stats.tmp.entries, stats.tmp.bytes);
    println!(
        "locks: {} ({} bytes)",
        stats.locks.entries, stats.locks.bytes
    );
    println!(
        "other: {} ({} bytes)",
        stats.other.entries, stats.other.bytes
    );
    println!(
        "total: {} ({} bytes)",
        stats.total.entries, stats.total.bytes
    );
    ui::verbose(cli, "run `seal cache verify` to hash every object");
    ExitCode::SUCCESS
}

fn verify(cli: &Cli, root: &Path) -> ExitCode {
    let report = match cache_store::verify(root) {
        Ok(report) => report,
        Err(error) => return ui::error(error.code(), error.message()),
    };
    println!(
        "verified {} object(s); {} corrupt",
        report.objects.checked,
        report.objects.corrupt.len()
    );
    println!(
        "verified {} action record(s); {} corrupt",
        report.actions.checked,
        report.actions.corrupt.len()
    );
    println!(
        "verified {} query payload(s); {} corrupt, {} obsolete",
        report.query_payloads.checked,
        report.query_payloads.corrupt.len(),
        report.query_payloads.obsolete.len()
    );
    println!(
        "verified {} expansion entr{}; {} corrupt",
        report.expansion_checked,
        if report.expansion_checked == 1 {
            "y"
        } else {
            "ies"
        },
        report.expansion_corrupt.len()
    );
    for object in &report.objects.corrupt {
        eprintln!(
            "warning[E8040]: `{}` hashes to `{}`, expected `{}`",
            object.path.display(),
            object.actual,
            object.expected
        );
    }
    for path in &report.actions.corrupt {
        eprintln!(
            "warning[E8040]: action record `{}` is corrupt",
            path.display()
        );
    }
    for path in &report.query_payloads.corrupt {
        eprintln!(
            "warning[E8040]: query payload `{}` is corrupt and was discarded",
            path.display()
        );
    }
    for path in &report.query_payloads.obsolete {
        eprintln!(
            "warning: query payload `{}` uses an old format and was discarded",
            path.display()
        );
    }
    for path in &report.expansion_corrupt {
        eprintln!(
            "warning[E8040]: expansion entry `{}` is corrupt and was discarded",
            path.display()
        );
    }
    let corrupt = !report.objects.corrupt.is_empty()
        || !report.actions.corrupt.is_empty()
        || !report.query_payloads.corrupt.is_empty()
        || !report.expansion_corrupt.is_empty();
    if !corrupt {
        ui::verbose(cli, "the cache is valid");
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn prune(
    cli: &Cli,
    project: &seal_project::Project,
    root: &Path,
    max_size: Option<u64>,
    older_than: Option<u64>,
) -> ExitCode {
    let max_size = match max_size {
        Some(max_size) => max_size,
        None => match crate::cli::config::cache_max_bytes(project) {
            Ok(max_size) => max_size,
            Err(code) => return code,
        },
    };
    let options = cache_store::PruneOptions {
        max_size: Some(max_size),
        older_than,
    };
    let report = match cache_store::prune(root, &options) {
        Ok(report) => report,
        Err(error) => return ui::error(error.code(), error.message()),
    };
    if report.skipped_active {
        ui::status(
            cli,
            "another build is using the cache; skipped content pruning",
        );
    } else {
        ui::status(
            cli,
            &format!(
                "removed {} entry(ies), reclaimed {} bytes; {} bytes remain",
                report.removed(),
                report.bytes_reclaimed,
                report.remaining_bytes
            ),
        );
    }
    ExitCode::SUCCESS
}

fn explain(cli: &Cli, cache: &ActionCache, key: &str) -> ExitCode {
    let key = match Digest::parse(key) {
        Ok(key) => key,
        Err(error) => return ui::error(error.code(), &error.to_string()),
    };
    let record = match cache.lookup(key) {
        Ok(Some(record)) => record,
        Ok(None) => {
            return ui::error("E8040", &format!("no action record for the key `{key}`"));
        }
        Err(error) => return ui::error(error.code(), &error.to_string()),
    };
    println!("key: {key}");
    println!("kind: {}", record.kind);
    if !record.command.is_empty() {
        println!("command: {}", record.command.join(" "));
    }
    println!("inputs:");
    for input in &record.inputs {
        println!("  {} {}", input.digest, input.path);
    }
    println!("environment:");
    for (name, digest) in &record.env {
        println!("  {name} {digest}");
    }
    println!("outputs:");
    for output in &record.outputs {
        println!("  {} {} ({:o})", output.digest, output.name, output.mode);
    }
    ui::verbose(cli, "environment values are stored only as digests");
    ExitCode::SUCCESS
}
