//! In-process IDE measurements.

use std::sync::Arc;
use std::time::Instant;

use seal_ide::{
    AnalysisHost, CancellationToken, CompletionOptions, Edition, Package, PackageFile, Project,
};
use seal_metrics::MetricsSnapshot;
use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};
use seal_workspace::Workspace;

use super::{Options, Scenario, sample};
use crate::client::process_rss_and_threads;
use crate::fixture::{
    functions_source, huge_completion_source, huge_diagnostics_source, huge_docs_source,
    macro_heavy_source, position_of, small_source,
};
use crate::measure::MetricsData;

struct HostFixture {
    host: AnalysisHost,
    file: FileId,
    text: String,
}

fn open(host: &mut AnalysisHost, path: &str, text: &str) -> FileId {
    let path = VfsPath::parse(path).expect("the fixture path parses");
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path: path.clone(),
        text: Arc::from(text),
        version: 1,
    });
    let change = host.vfs().apply(&batch);
    let file = change.vfs.file_id(&path).expect("the path is registered");
    host.apply_vfs_change(&change);
    file
}

fn package(name: &str, files: Vec<FileId>) -> Package {
    Package {
        name: name.to_owned(),
        edition: Edition::CURRENT,
        files: files
            .into_iter()
            .enumerate()
            .map(|(index, file)| PackageFile {
                file,
                primary: index == 0,
            })
            .collect(),
        exposed: vec![Vec::new()],
        dependencies: Vec::new(),
        cfg: Default::default(),
        prelude: None,
        stdlib: false,
    }
}

fn host_with(path: &str, text: &str) -> HostFixture {
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, path, text);
    host.set_project(Project {
        packages: vec![package("bench", vec![file])],
        primary: 0,
    })
    .expect("the fixture project is valid");
    HostFixture {
        host,
        file,
        text: text.to_owned(),
    }
}

fn byte_offset(text: &str, line: u32, column: u32) -> Result<u32, String> {
    let target = usize::try_from(line).map_err(|error| error.to_string())?;
    let mut offset = 0usize;
    for (current_line, segment) in text.split_inclusive('\n').enumerate() {
        if current_line == target {
            let column = usize::try_from(column).map_err(|error| error.to_string())?;
            let content = segment.trim_end_matches(['\r', '\n']);
            if column > content.len() {
                return Err("column is outside the fixture line".to_owned());
            }
            return u32::try_from(offset + column).map_err(|error| error.to_string());
        }
        offset += segment.len();
    }
    Err("line is outside the fixture".to_owned())
}

fn snapshot_metrics(before: &MetricsSnapshot) -> MetricsData {
    let after = seal_metrics::snapshot();
    let (rss_kb, _) = process_rss_and_threads(std::process::id());
    MetricsData::from_snapshot(&after, rss_kb).delta_since(&MetricsData::from_snapshot(before, 0))
}

fn feature_offset(fixture: &HostFixture, scenario: Scenario) -> Result<u32, String> {
    match scenario {
        Scenario::WarmHover
        | Scenario::MacroHeavy5k
        | Scenario::MacroHeavy20k
        | Scenario::HugeHover
        | Scenario::ThreadProcessRss => {
            let needle = if scenario == Scenario::HugeHover {
                "documented"
            } else if matches!(scenario, Scenario::MacroHeavy5k | Scenario::MacroHeavy20k) {
                "answer"
            } else {
                "f0"
            };
            let (line, column) = position_of(&fixture.text, needle, 0)
                .ok_or_else(|| format!("fixture has no `{needle}`"))?;
            byte_offset(&fixture.text, line, column)
        }
        _ => Ok(0),
    }
}

fn run_feature(
    fixture: &HostFixture,
    scenario: Scenario,
    offset: u32,
) -> Result<(usize, u64), String> {
    let token = CancellationToken::new();
    let snapshot = fixture.host.snapshot();
    match scenario {
        Scenario::WarmHover
        | Scenario::MacroHeavy5k
        | Scenario::MacroHeavy20k
        | Scenario::HugeHover
        | Scenario::ThreadProcessRss => {
            let result = snapshot
                .hover(fixture.file, offset, &token)
                .map_err(|error| format!("hover failed: {error}"))?;
            let bytes = format!("{result:?}").len();
            Ok((bytes, 0))
        }
        Scenario::WarmCompletion | Scenario::HugeCompletion => {
            let result = snapshot
                .completion(fixture.file, offset, CompletionOptions::default(), &token)
                .map_err(|error| format!("completion failed: {error}"))?
                .ok_or_else(|| "completion returned no result".to_owned())?;
            let bytes = format!("{result:?}").len();
            Ok((bytes, 0))
        }
        Scenario::WarmSignature => {
            let result = snapshot
                .signature_help(fixture.file, offset, None, &token)
                .map_err(|error| format!("signature help failed: {error}"))?;
            let bytes = format!("{result:?}").len();
            Ok((bytes, 0))
        }
        Scenario::WarmInlay => {
            let result = snapshot
                .inlay_hints(fixture.file, &token)
                .map_err(|error| format!("inlay hints failed: {error}"))?;
            let bytes = format!("{result:?}").len();
            Ok((bytes, 0))
        }
        Scenario::WarmSemanticTokens => {
            let result = snapshot
                .semantic_tokens(fixture.file, &token)
                .map_err(|error| format!("semantic tokens failed: {error}"))?;
            let bytes = format!("{result:?}").len();
            Ok((bytes, 0))
        }
        Scenario::WarmPullDiagnostics | Scenario::HugeDiagnostics => {
            let result = snapshot
                .file_diagnostics(fixture.file, &token)
                .map_err(|error| format!("diagnostics failed: {error}"))?;
            let bytes = format!("{result:?}").len();
            Ok((bytes, 0))
        }
        _ => Err(format!("scenario `{}` is not a feature", scenario.name())),
    }
}

fn offset_for(scenario: Scenario, text: &str) -> Result<u32, String> {
    match scenario {
        Scenario::WarmCompletion => {
            let marker = "let value = ";
            let index = text
                .find(marker)
                .ok_or_else(|| "fixture has no completion marker".to_owned())?;
            u32::try_from(index + marker.len()).map_err(|error| error.to_string())
        }
        Scenario::HugeCompletion => {
            let marker = "let value = ";
            let index = text
                .rfind(marker)
                .ok_or_else(|| "fixture has no completion marker".to_owned())?;
            u32::try_from(index + marker.len()).map_err(|error| error.to_string())
        }
        Scenario::WarmSignature => {
            let marker = "helper(1";
            let index = text
                .find(marker)
                .ok_or_else(|| "fixture has no signature marker".to_owned())?;
            u32::try_from(index + "helper(".len() + 1).map_err(|error| error.to_string())
        }
        _ => Ok(0),
    }
}

/// Runs one in-process sample.
pub(super) fn run_sample(
    scenario: Scenario,
    index: usize,
    _options: &Options,
) -> Result<super::Sample, String> {
    seal_metrics::reset();
    match scenario {
        Scenario::ColdInitialize => run_cold(index),
        Scenario::SingleKeystrokeEdit => run_edit(index),
        Scenario::WarmHover
        | Scenario::WarmCompletion
        | Scenario::WarmSignature
        | Scenario::WarmInlay
        | Scenario::WarmSemanticTokens
        | Scenario::WarmPullDiagnostics
        | Scenario::MacroHeavy5k
        | Scenario::MacroHeavy20k
        | Scenario::HugeHover
        | Scenario::HugeDiagnostics
        | Scenario::HugeCompletion
        | Scenario::ThreadProcessRss => run_warm(scenario, index),
        _ => Err(format!(
            "scenario `{}` has no in-process mode",
            scenario.name()
        )),
    }
}

fn run_cold(index: usize) -> Result<super::Sample, String> {
    let text = functions_source(500);
    let before = seal_metrics::snapshot();
    let started = Instant::now();
    let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
    let file = open(&mut host, "/ws/main.sl", &text);
    host.set_project(Project {
        packages: vec![package("bench", vec![file])],
        primary: 0,
    })
    .map_err(|error| error.to_string())?;
    let token = CancellationToken::new();
    let snapshot = host.snapshot();
    snapshot
        .semantic_tokens(file, &token)
        .map_err(|error| format!("cold semantic tokens failed: {error}"))?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let metrics = snapshot_metrics(&before);
    Ok(sample(
        Scenario::ColdInitialize,
        "inproc",
        index,
        elapsed_us,
        metrics,
        None,
        None,
    ))
}

fn warm_fixture(scenario: Scenario) -> HostFixture {
    match scenario {
        Scenario::WarmHover
        | Scenario::WarmInlay
        | Scenario::WarmSemanticTokens
        | Scenario::WarmPullDiagnostics
        | Scenario::ThreadProcessRss => host_with("/ws/main.sl", &functions_source(300)),
        Scenario::WarmCompletion | Scenario::WarmSignature => {
            host_with("/ws/main.sl", small_source())
        }
        Scenario::MacroHeavy5k => host_with("/ws/main.sl", &macro_heavy_source(5_000)),
        Scenario::MacroHeavy20k => host_with("/ws/main.sl", &macro_heavy_source(20_000)),
        Scenario::HugeHover => host_with("/ws/main.sl", &huge_docs_source(3_000)),
        Scenario::HugeDiagnostics => host_with("/ws/main.sl", &huge_diagnostics_source(300)),
        Scenario::HugeCompletion => host_with("/ws/main.sl", &huge_completion_source(500)),
        _ => host_with("/ws/main.sl", small_source()),
    }
}

fn run_warm(scenario: Scenario, index: usize) -> Result<super::Sample, String> {
    let fixture = warm_fixture(scenario);
    let offset = if matches!(
        scenario,
        Scenario::WarmHover
            | Scenario::MacroHeavy5k
            | Scenario::MacroHeavy20k
            | Scenario::HugeHover
            | Scenario::ThreadProcessRss
    ) {
        feature_offset(&fixture, scenario)?
    } else {
        offset_for(scenario, &fixture.text)?
    };
    let _ = run_feature(&fixture, scenario, offset)?;
    let before = seal_metrics::snapshot();
    let started = Instant::now();
    let (bytes, _) = run_feature(&fixture, scenario, offset)?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let mut metrics = snapshot_metrics(&before);
    let (rss, threads) = process_rss_and_threads(std::process::id());
    metrics.rss_kb = rss;
    let details = if scenario == Scenario::ThreadProcessRss {
        Some(serde_json::json!({"threads": threads}))
    } else {
        None
    };
    Ok(sample(
        scenario,
        "inproc",
        index,
        elapsed_us,
        metrics,
        Some(u64::try_from(bytes).unwrap_or(u64::MAX)),
        details,
    ))
}

fn run_edit(index: usize) -> Result<super::Sample, String> {
    let base = functions_source(800);
    let mut fixture = host_with("/ws/main.sl", &base);
    let offset = feature_offset(&fixture, Scenario::ThreadProcessRss)?;
    let _ = run_feature(&fixture, Scenario::ThreadProcessRss, offset)?;
    let edit_offset = base.find("let next").unwrap_or(0);
    let mut edited = base.clone();
    edited.insert(edit_offset, ' ');
    let before = seal_metrics::snapshot();
    let started = Instant::now();
    let path = VfsPath::parse("/ws/main.sl").map_err(|error| error.to_string())?;
    let mut batch = ChangeBatch::new();
    batch.push(Change::SetOverlay {
        path,
        text: Arc::from(edited.as_str()),
        version: 2 + i32::try_from(index).unwrap_or(0),
    });
    let change = fixture.host.vfs().apply(&batch);
    fixture.host.apply_vfs_change(&change);
    let token = CancellationToken::new();
    fixture
        .host
        .snapshot()
        .hover(fixture.file, offset, &token)
        .map_err(|error| format!("hover after edit failed: {error}"))?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let metrics = snapshot_metrics(&before);
    Ok(sample(
        Scenario::SingleKeystrokeEdit,
        "inproc",
        index,
        elapsed_us,
        metrics,
        None,
        None,
    ))
}
