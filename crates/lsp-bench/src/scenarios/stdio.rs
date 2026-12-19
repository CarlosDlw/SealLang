//! Spawned `seal-lsp` measurements over stdio.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Options, Scenario, sample};
use crate::client::{StdioClient, process_rss_and_threads};
use crate::fixture::{
    Fixture, functions_source, huge_code_actions_source, huge_completion_source,
    huge_diagnostics_source, huge_docs_source, macro_heavy_source, small_source, workspace_files,
};
use crate::measure::MetricsData;

fn capabilities() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-8"]},
        "textDocument": {
            "hover": {"contentFormat": ["markdown"]},
            "completion": {"completionItem": {"snippetSupport": true}},
            "signatureHelp": {"contextSupport": true},
            "inlayHint": {},
            "diagnostic": {"dynamicRegistration": false}
        },
        "workspace": {
            "inlayHint": {"refreshSupport": true},
            "workspaceFolders": true
        }
    })
}

fn ensure_result<'a>(response: &'a Value, context: &str) -> Result<&'a Value, String> {
    if let Some(error) = response.get("error") {
        return Err(format!("{context} returned an error: {error}"));
    }
    response
        .get("result")
        .ok_or_else(|| format!("{context} returned no result: {response}"))
}

fn warm_analysis(client: &mut StdioClient, uri: &str) -> Result<(), String> {
    let response = client.request(
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": uri}}),
    )?;
    ensure_result(&response, "analysis warmup")?;
    Ok(())
}

fn line_char_at(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count();
    let column = before
        .rsplit_once('\n')
        .map_or(before.len(), |(_, tail)| tail.len());
    (
        u32::try_from(line).unwrap_or(0),
        u32::try_from(column).unwrap_or(0),
    )
}

fn position_at(text: &str, needle: &str, extra: usize) -> Result<Value, String> {
    let offset = text
        .find(needle)
        .ok_or_else(|| format!("fixture has no `{needle}`"))?
        + extra;
    let (line, character) = line_char_at(text, offset);
    Ok(json!({"line": line, "character": character}))
}

fn full_range(text: &str) -> Value {
    let lines = u32::try_from(text.lines().count()).unwrap_or(0);
    json!({
        "start": {"line": 0, "character": 0},
        "end": {"line": lines, "character": 0}
    })
}

fn start_client(options: &Options) -> Result<StdioClient, String> {
    StdioClient::start(options.server.as_deref(), options.deterministic, &[])
}

fn open_document(client: &mut StdioClient, uri: &str, text: &str) -> Result<(), String> {
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri,
                "languageId": "seal",
                "version": 1,
                "text": text
            }
        }),
    )
}

fn warm_text(scenario: Scenario) -> String {
    match scenario {
        Scenario::WarmHover
        | Scenario::WarmInlay
        | Scenario::WarmSemanticTokens
        | Scenario::WarmPullDiagnostics
        | Scenario::ThreadProcessRss => functions_source(300),
        Scenario::WarmCompletion | Scenario::WarmSignature => small_source().to_owned(),
        _ => small_source().to_owned(),
    }
}

fn warm_request(
    scenario: Scenario,
    uri: &str,
    text: &str,
) -> Result<(&'static str, Value), String> {
    match scenario {
        Scenario::WarmHover | Scenario::ThreadProcessRss => Ok((
            "textDocument/hover",
            json!({
                "textDocument": {"uri": uri},
                "position": position_at(text, "f0", 0)?
            }),
        )),
        Scenario::WarmCompletion => {
            let marker = "let value = ";
            let offset = text.find(marker).ok_or("no completion marker")? + marker.len();
            let (line, character) = line_char_at(text, offset);
            Ok((
                "textDocument/completion",
                json!({
                    "textDocument": {"uri": uri},
                    "position": {"line": line, "character": character}
                }),
            ))
        }
        Scenario::WarmSignature => {
            let marker = "helper(1";
            let offset = text.find(marker).ok_or("no signature marker")? + "helper(".len() + 1;
            let (line, character) = line_char_at(text, offset);
            Ok((
                "textDocument/signatureHelp",
                json!({
                    "textDocument": {"uri": uri},
                    "position": {"line": line, "character": character}
                }),
            ))
        }
        Scenario::WarmInlay => Ok((
            "textDocument/inlayHint",
            json!({
                "textDocument": {"uri": uri},
                "range": full_range(text)
            }),
        )),
        Scenario::WarmSemanticTokens => Ok((
            "textDocument/semanticTokens/full",
            json!({"textDocument": {"uri": uri}}),
        )),
        Scenario::WarmPullDiagnostics => Ok((
            "textDocument/diagnostic",
            json!({"textDocument": {"uri": uri}}),
        )),
        _ => Err(format!(
            "scenario `{}` has no warm request",
            scenario.name()
        )),
    }
}

fn delta_from_status(
    before: &MetricsData,
    status: &Value,
    pid: u32,
) -> Result<MetricsData, String> {
    let now = MetricsData::from_status(status);
    let mut delta = now.delta_since(before);
    let (rss_kb, _) = process_rss_and_threads(pid);
    if rss_kb > 0 {
        delta.rss_kb = rss_kb;
    }
    Ok(delta)
}

fn bytes_of(value: &Value) -> u64 {
    u64::try_from(
        serde_json::to_vec(value)
            .map(|bytes| bytes.len())
            .unwrap_or(0),
    )
    .unwrap_or(0)
}

/// Runs one stdio sample.
pub(super) fn run_sample(
    scenario: Scenario,
    index: usize,
    options: &Options,
) -> Result<super::Sample, String> {
    match scenario {
        Scenario::ColdInitialize => run_cold(index, options),
        Scenario::WarmHover
        | Scenario::WarmCompletion
        | Scenario::WarmSignature
        | Scenario::WarmInlay
        | Scenario::WarmSemanticTokens
        | Scenario::WarmPullDiagnostics => run_warm(scenario, index, options),
        Scenario::SingleKeystrokeEdit => run_edit(index, options),
        Scenario::SaveBatch100 => run_save_batch(index, options),
        Scenario::MacroHeavy5k => run_named_warm(scenario, 5_000, index, options),
        Scenario::MacroHeavy20k => run_named_warm(scenario, 20_000, index, options),
        Scenario::HugeHover => run_huge_hover(index, options),
        Scenario::HugeDiagnostics => run_huge_diagnostics(index, options),
        Scenario::HugeCompletion => run_huge_completion(index, options),
        Scenario::HugeCodeActions => run_huge_code_actions(index, options),
        Scenario::InvalidSync => run_invalid_sync(index, options),
        Scenario::RapidEditDuringRequest => run_rapid_edit(index, options),
        Scenario::CancellationStorm => run_cancellation_storm(index, options),
        Scenario::ThreadProcessRss => run_thread_rss(index, options),
        Scenario::StalledClient | Scenario::CheckerTimeoutGrandchild => {
            super::process::run_sample(scenario, index, options)
        }
    }
}

fn run_cold(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = huge_docs_source(300);
    let fixture = Fixture::workspace("cold", "src/main.sl", &text);
    let started = Instant::now();
    let mut client = start_client(options)?;
    let initialize = client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?;
    ensure_result(&initialize, "initialize")?;
    let status = client.wait_for_sweep(Duration::from_secs(60))?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let mut metrics = MetricsData::from_status(&status);
    let (rss, threads) = process_rss_and_threads(client.pid());
    if rss > 0 {
        metrics.rss_kb = rss;
    }
    let payload = bytes_of(&initialize);
    client.finish()?;
    Ok(sample(
        Scenario::ColdInitialize,
        "stdio",
        index,
        elapsed_us,
        metrics,
        Some(payload),
        Some(json!({"threads": threads})),
    ))
}

fn run_warm(scenario: Scenario, index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = warm_text(scenario);
    let fixture = Fixture::workspace("warm", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    let initialize = client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?;
    ensure_result(&initialize, "initialize")?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    warm_analysis(&mut client, &uri)?;
    let (method, params) = warm_request(scenario, &uri, &text)?;
    ensure_result(&client.request(method, params.clone())?, "warmup")?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    let response = client.request(method, params)?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let result = ensure_result(&response, method)?;
    let status = client.status()?;
    let mut metrics = delta_from_status(&before, &status, client.pid())?;
    let (rss, _) = process_rss_and_threads(client.pid());
    if rss > 0 {
        metrics.rss_kb = rss;
    }
    let payload = bytes_of(result);
    client.finish()?;
    Ok(sample(
        scenario,
        "stdio",
        index,
        elapsed_us,
        metrics,
        Some(payload),
        None,
    ))
}

fn run_edit(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = functions_source(800);
    let fixture = Fixture::workspace("edit", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    warm_analysis(&mut client, &uri)?;
    let hover = json!({
        "textDocument": {"uri": uri},
        "position": position_at(&text, "f0", 0)?
    });
    ensure_result(
        &client.request("textDocument/hover", hover.clone())?,
        "warmup hover",
    )?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{
                "range": {
                    "start": {"line": 2, "character": 0},
                    "end": {"line": 2, "character": 0}
                },
                "text": " "
            }]
        }),
    )?;
    let response = client.request(
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": uri}}),
    )?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    ensure_result(&response, "diagnostics after edit")?;
    let _ = hover;
    let status = client.status()?;
    let metrics = delta_from_status(&before, &status, client.pid())?;
    client.finish()?;
    Ok(sample(
        Scenario::SingleKeystrokeEdit,
        "stdio",
        index,
        elapsed_us,
        metrics,
        None,
        None,
    ))
}

fn run_save_batch(index: usize, options: &Options) -> Result<super::Sample, String> {
    let files = workspace_files(100);
    let fixture = Fixture::workspace(
        "save-batch",
        "src/main.sl",
        "module main;\nfunc main() -> i32 { 0 }\n",
    );
    for (path, text) in &files {
        fixture.write(path, text);
    }
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    let before = MetricsData::from_status(&client.status()?);
    let mut changes = Vec::with_capacity(files.len());
    for (path, text) in &files {
        fixture.write(path, &format!("{text}// saved\n"));
        changes.push(json!({"uri": fixture.uri(path), "type": 2}));
    }
    let started = Instant::now();
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": changes}),
    )?;
    let status = client.status()?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let metrics = delta_from_status(&before, &status, client.pid())?;
    client.finish()?;
    Ok(sample(
        Scenario::SaveBatch100,
        "stdio",
        index,
        elapsed_us,
        metrics,
        None,
        Some(json!({"files": files.len()})),
    ))
}

fn run_named_warm(
    scenario: Scenario,
    lines: usize,
    index: usize,
    options: &Options,
) -> Result<super::Sample, String> {
    let text = macro_heavy_source(lines);
    let fixture = Fixture::workspace("macro", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let started = Instant::now();
    let mut client = start_client(options)?;
    let initialize = client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?;
    let result = ensure_result(&initialize, "initialize")?;
    open_document(&mut client, &uri, &text)?;
    let status = client.wait_for_sweep(Duration::from_secs(120))?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let mut metrics = MetricsData::from_status(&status);
    let (rss, _) = process_rss_and_threads(client.pid());
    if rss > 0 {
        metrics.rss_kb = rss;
    }
    let payload = bytes_of(result);
    client.finish()?;
    Ok(sample(
        scenario,
        "stdio",
        index,
        elapsed_us,
        metrics,
        Some(payload),
        Some(json!({"lines": lines, "phase": "initialize-and-first-sweep"})),
    ))
}

fn run_huge_hover(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = huge_docs_source(3_000);
    let fixture = Fixture::workspace("huge-hover", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    warm_analysis(&mut client, &uri)?;
    let params = json!({
        "textDocument": {"uri": uri},
        "position": position_at(&text, "documented", 0)?
    });
    ensure_result(
        &client.request("textDocument/hover", params.clone())?,
        "warmup hover",
    )?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    let response = client.request("textDocument/hover", params)?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let result = ensure_result(&response, "hover")?;
    let status = client.status()?;
    let metrics = delta_from_status(&before, &status, client.pid())?;
    let payload = bytes_of(result);
    client.finish()?;
    Ok(sample(
        Scenario::HugeHover,
        "stdio",
        index,
        elapsed_us,
        metrics,
        Some(payload),
        None,
    ))
}

fn run_huge_diagnostics(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = huge_diagnostics_source(300);
    let fixture = Fixture::workspace("huge-diagnostics", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    let params = json!({"textDocument": {"uri": uri}});
    ensure_result(
        &client.request("textDocument/diagnostic", params.clone())?,
        "warmup diagnostics",
    )?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    let response = client.request("textDocument/diagnostic", params)?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let result = ensure_result(&response, "diagnostics")?;
    let status = client.status()?;
    let metrics = delta_from_status(&before, &status, client.pid())?;
    let payload = bytes_of(result);
    client.finish()?;
    Ok(sample(
        Scenario::HugeDiagnostics,
        "stdio",
        index,
        elapsed_us,
        metrics,
        Some(payload),
        None,
    ))
}

fn run_huge_completion(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = huge_completion_source(500);
    let fixture = Fixture::workspace("huge-completion", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    warm_analysis(&mut client, &uri)?;
    let marker = "let value = ";
    let offset = text.rfind(marker).ok_or("no completion marker")? + marker.len();
    let (line, character) = line_char_at(&text, offset);
    let params = json!({
        "textDocument": {"uri": uri},
        "position": {"line": line, "character": character}
    });
    ensure_result(
        &client.request("textDocument/completion", params.clone())?,
        "warmup completion",
    )?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    let response = client.request("textDocument/completion", params)?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let result = ensure_result(&response, "completion")?;
    let status = client.status()?;
    let metrics = delta_from_status(&before, &status, client.pid())?;
    let payload = bytes_of(result);
    client.finish()?;
    Ok(sample(
        Scenario::HugeCompletion,
        "stdio",
        index,
        elapsed_us,
        metrics,
        Some(payload),
        None,
    ))
}

fn run_huge_code_actions(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = huge_code_actions_source(300);
    let fixture = Fixture::workspace("huge-actions", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    warm_analysis(&mut client, &uri)?;
    let params = json!({
        "textDocument": {"uri": uri},
        "range": full_range(&text),
        "context": {"diagnostics": []}
    });
    ensure_result(
        &client.request("textDocument/codeAction", params.clone())?,
        "warmup code actions",
    )?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    let response = client.request("textDocument/codeAction", params)?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let result = ensure_result(&response, "code actions")?;
    let status = client.status()?;
    let metrics = delta_from_status(&before, &status, client.pid())?;
    let payload = bytes_of(result);
    client.finish()?;
    Ok(sample(
        Scenario::HugeCodeActions,
        "stdio",
        index,
        elapsed_us,
        metrics,
        Some(payload),
        None,
    ))
}

fn run_invalid_sync(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = functions_source(300);
    let fixture = Fixture::workspace("invalid-sync", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    warm_analysis(&mut client, &uri)?;
    let hover = json!({
        "textDocument": {"uri": uri},
        "position": position_at(&text, "f0", 0)?
    });
    ensure_result(
        &client.request("textDocument/hover", hover.clone())?,
        "warmup hover",
    )?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": uri, "version": 0},
            "contentChanges": [{
                "range": {
                    "start": {"line": 99_999, "character": 99_999},
                    "end": {"line": 99_999, "character": 99_999}
                },
                "text": "broken"
            }]
        }),
    )?;
    let response = client.request("textDocument/hover", hover)?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    ensure_result(&response, "hover after invalid sync")?;
    let status = client.status()?;
    let metrics = delta_from_status(&before, &status, client.pid())?;
    client.finish()?;
    Ok(sample(
        Scenario::InvalidSync,
        "stdio",
        index,
        elapsed_us,
        metrics,
        None,
        Some(json!({"invalidSync": "stale-version-out-of-range"})),
    ))
}

fn run_rapid_edit(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = functions_source(1_500);
    let fixture = Fixture::workspace("rapid-edit", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    warm_analysis(&mut client, &uri)?;
    let tokens = json!({"textDocument": {"uri": uri}});
    ensure_result(
        &client.request("textDocument/semanticTokens/full", tokens.clone())?,
        "warmup",
    )?;
    let before = MetricsData::from_status(&client.status()?);
    let id = client.next_id();
    let started = Instant::now();
    client.send_request(id, "textDocument/semanticTokens/full", tokens)?;
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{
                "range": {
                    "start": {"line": 2, "character": 0},
                    "end": {"line": 2, "character": 0}
                },
                "text": " "
            }]
        }),
    )?;
    let response = client.wait_for_response(id, Duration::from_secs(30))?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let outcome = if let Some(error) = response.get("error") {
        json!({"status": "error", "code": error.get("code"), "message": error.get("message")})
    } else {
        json!({"status": "ok"})
    };
    let status = client.status()?;
    let metrics = delta_from_status(&before, &status, client.pid())?;
    client.finish()?;
    Ok(sample(
        Scenario::RapidEditDuringRequest,
        "stdio",
        index,
        elapsed_us,
        metrics,
        None,
        Some(outcome),
    ))
}

fn run_cancellation_storm(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = macro_heavy_source(5_000);
    let fixture = Fixture::workspace("cancel-storm", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    let marker = "answer!()";
    let offset = text.find(marker).ok_or("no cancellation marker")?;
    let (line, character) = line_char_at(&text, offset);
    let hover = json!({
        "textDocument": {"uri": uri},
        "position": {"line": line, "character": character}
    });
    let before = MetricsData::from_status(&client.status()?);
    let count = 50;
    let mut ids = Vec::with_capacity(count);
    let started = Instant::now();
    for _ in 0..count {
        let id = client.next_id();
        client.send_request(id, "textDocument/hover", hover.clone())?;
        ids.push(id);
    }
    let active_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = client.status()?;
        let active = status["metrics"]["gauges"]["activeTasks"]
            .as_u64()
            .unwrap_or(0);
        if active > 0 {
            break;
        }
        if Instant::now() >= active_deadline {
            return Err(format!("no hover task became active: {status}"));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    for id in &ids {
        client.notify("$/cancelRequest", json!({"id": id}))?;
    }
    let mut answered = 0usize;
    for id in ids {
        let _ = client.wait_for_response(id, Duration::from_secs(30))?;
        answered += 1;
    }
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let status = client.status()?;
    let observation_p95_us = status["cancellation"]["cancelObservation"]["p95Ns"]
        .as_u64()
        .unwrap_or(0)
        / 1_000;
    let metrics = delta_from_status(&before, &status, client.pid())?;
    client.finish()?;
    Ok(sample(
        Scenario::CancellationStorm,
        "stdio",
        index,
        elapsed_us,
        metrics,
        None,
        Some(json!({
            "requests": count,
            "answered": answered,
            "observationP95Us": observation_p95_us,
        })),
    ))
}

fn run_thread_rss(index: usize, options: &Options) -> Result<super::Sample, String> {
    let text = functions_source(500);
    let fixture = Fixture::workspace("thread-rss", "src/main.sl", &text);
    let uri = fixture.uri("src/main.sl");
    let mut client = start_client(options)?;
    ensure_result(
        &client.initialize(&fixture.root_uri(), capabilities(), Value::Null)?,
        "initialize",
    )?;
    open_document(&mut client, &uri, &text)?;
    client.wait_for_sweep(Duration::from_secs(60))?;
    warm_analysis(&mut client, &uri)?;
    let params = json!({
        "textDocument": {"uri": uri},
        "position": position_at(&text, "f0", 0)?
    });
    ensure_result(
        &client.request("textDocument/hover", params.clone())?,
        "warmup hover",
    )?;
    let before = MetricsData::from_status(&client.status()?);
    let started = Instant::now();
    let response = client.request("textDocument/hover", params)?;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let result = ensure_result(&response, "hover")?;
    let status = client.status()?;
    let mut metrics = delta_from_status(&before, &status, client.pid())?;
    let (rss, threads) = process_rss_and_threads(client.pid());
    if rss > 0 {
        metrics.rss_kb = rss;
    }
    let payload = bytes_of(result);
    client.finish()?;
    Ok(sample(
        Scenario::ThreadProcessRss,
        "stdio",
        index,
        elapsed_us,
        metrics,
        Some(payload),
        Some(json!({"threads": threads})),
    ))
}
