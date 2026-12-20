//! Diagnostic conversion, structured deduplication, budgeting, and prepared
//! publish/pull payloads.
//!
//! Every conversion runs on a worker. It enforces the per-diagnostic and
//! per-file limits before returning, so neither the dispatcher nor the outgoing
//! queue ever holds an unbounded diagnostic list.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::str::FromStr;

use lsp_types::{
    Diagnostic as LspDiagnostic, DiagnosticRelatedInformation, DocumentDiagnosticReport,
    DocumentDiagnosticReportResult, FullDocumentDiagnosticReport, Location, NumberOrString,
    PublishDiagnosticsParams, Range, RelatedFullDocumentDiagnosticReport,
    RelatedUnchangedDocumentDiagnosticReport, UnchangedDocumentDiagnosticReport, Uri,
};
use seal_ide::{Diagnostic, RelatedDiagnostic};
use seal_vfs::{FileId, PositionEncoding, Vfs};

use crate::budget::{
    DIAGNOSTIC_FILE_MAX_BYTES, DIAGNOSTIC_ITEM_MAX_BYTES, DIAGNOSTIC_MESSAGE_MAX_BYTES,
    DIAGNOSTIC_RELATED_MAX_COUNT, DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES, append_bounded,
};
use crate::freshness::{FreshnessStamp, pull_result_id};
use crate::prepared::PreparedMessage;

/// The marker appended to shortened diagnostic text.
const MESSAGE_MARKER: &str = "\n… (diagnostic truncated)";

/// One converted diagnostic and whether any field was shortened or omitted.
pub(crate) struct ConvertedDiagnostic {
    /// The converted protocol diagnostic, when the file has a line index.
    pub(crate) diagnostic: Option<LspDiagnostic>,
    /// Whether a field, related entry, or tag/data was shortened or omitted.
    pub(crate) truncated: bool,
}

/// Composes a diagnostic message within the protocol message cap.
pub(crate) fn compose_message_bounded(
    primary: &str,
    label: Option<&str>,
    notes: impl Iterator<Item = String>,
    helps: impl Iterator<Item = String>,
    trim_parts: bool,
) -> (String, bool) {
    let marker = MESSAGE_MARKER;
    let content_limit = DIAGNOSTIC_MESSAGE_MAX_BYTES.saturating_sub(marker.len());
    let mut output = String::new();
    let mut truncated = false;
    let mut append = |piece: &str| -> bool {
        if truncated {
            return false;
        }
        if output.len() + piece.len() <= content_limit {
            output.push_str(piece);
            true
        } else {
            let _ = append_bounded(&mut output, piece, content_limit);
            truncated = true;
            false
        }
    };
    append(primary);
    if let Some(label) = label {
        let label = label.trim();
        if !label.is_empty() && append("\n") {
            append(label);
        }
    }
    for entry in notes.chain(helps) {
        seal_cancel::checkpoint();
        let entry = if trim_parts { entry.trim() } else { &entry };
        if trim_parts && entry.is_empty() {
            continue;
        }
        if !append("\n\n") {
            break;
        }
        if !append(entry) {
            break;
        }
    }
    if truncated {
        output.push_str(marker);
    }
    (output, truncated)
}

/// Converts one IDE diagnostic with per-diagnostic limits.
pub(crate) fn ide_diagnostic(
    vfs: &Vfs,
    file: FileId,
    encoding: PositionEncoding,
    diagnostic: &Diagnostic,
) -> ConvertedDiagnostic {
    let Some(index) = vfs.line_index(file) else {
        return ConvertedDiagnostic {
            diagnostic: None,
            truncated: false,
        };
    };
    let (message, message_truncated) = compose_message_bounded(
        &diagnostic.message,
        Some(&diagnostic.label),
        diagnostic.notes.iter().cloned(),
        diagnostic.helps.iter().cloned(),
        false,
    );
    let mut truncated = message_truncated;
    let mut related = Vec::new();
    for (position, entry) in diagnostic.related.iter().enumerate() {
        if position >= DIAGNOSTIC_RELATED_MAX_COUNT {
            truncated = true;
            break;
        }
        let Some(information) = related_information_of(vfs, encoding, entry, &mut truncated) else {
            continue;
        };
        related.push(information);
    }
    if let Some(expansion) = &diagnostic.expansion
        && related.len() < DIAGNOSTIC_RELATED_MAX_COUNT
        && let Some(information) =
            related_information_of(vfs, encoding, &expansion.call_site, &mut truncated)
    {
        related.push(information);
    }
    let tags: Vec<lsp_types::DiagnosticTag> = diagnostic
        .tags
        .iter()
        .map(|tag| match tag {
            seal_ide::DiagnosticTag::Deprecated => lsp_types::DiagnosticTag::DEPRECATED,
            seal_ide::DiagnosticTag::Unnecessary => lsp_types::DiagnosticTag::UNNECESSARY,
        })
        .collect();
    let data = diagnostic_data(diagnostic.code.as_deref());
    let mut converted = LspDiagnostic {
        range: crate::convert::range(&index, diagnostic.range, encoding),
        severity: Some(crate::convert::severity(diagnostic.severity)),
        code: diagnostic.code.clone().map(NumberOrString::String),
        code_description: None,
        source: Some("seal".to_owned()),
        message,
        related_information: (!related.is_empty()).then_some(related),
        tags: (!tags.is_empty()).then_some(tags),
        data,
    };
    fit_diagnostic_to_budget(&mut converted, &mut truncated);
    ConvertedDiagnostic {
        diagnostic: Some(converted),
        truncated,
    }
}

/// Builds the opaque data payload shared by frontend and checker diagnostics.
///
/// Both sources can report the same error for one file. Their editor-visible
/// identity is the same only when metadata such as `data` also agrees, so the
/// two conversions must not label their origin differently.
pub(crate) fn diagnostic_data(code: Option<&str>) -> Option<serde_json::Value> {
    code.map(|code| serde_json::json!({ "code": code }))
}

/// Converts one checker diagnostic with per-diagnostic limits.
pub(crate) fn check_diagnostic(
    vfs: &Vfs,
    file: FileId,
    encoding: PositionEncoding,
    diagnostic: &crate::checker::CheckDiagnostic,
) -> ConvertedDiagnostic {
    let Some(index) = vfs.line_index(file) else {
        return ConvertedDiagnostic {
            diagnostic: None,
            truncated: false,
        };
    };
    let length = vfs.text(file).map_or(0, |text| text.len() as u32);
    let start = diagnostic.start.min(diagnostic.end).min(length);
    let end = diagnostic.end.max(diagnostic.start).min(length);
    let range = Range::new(
        point(index.position(start, encoding)),
        point(index.position(end, encoding)),
    );
    let (message, mut truncated) = crate::budget::truncate_text(
        &diagnostic.message,
        DIAGNOSTIC_MESSAGE_MAX_BYTES,
        MESSAGE_MARKER,
    );
    let mut related = Vec::new();
    for (position, entry) in diagnostic.related.iter().enumerate() {
        if position >= DIAGNOSTIC_RELATED_MAX_COUNT {
            truncated = true;
            break;
        }
        let Some((uri, location_range)) =
            related_location(vfs, encoding, &entry.file, entry.start, entry.end)
        else {
            continue;
        };
        let (text, shortened) =
            crate::budget::truncate_text(&entry.message, DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES, "…");
        if shortened {
            truncated = true;
        }
        related.push(DiagnosticRelatedInformation {
            location: Location::new(uri, location_range),
            message: text,
        });
    }
    let mut converted = LspDiagnostic {
        range,
        severity: Some(diagnostic.severity),
        code: diagnostic.code.clone().map(NumberOrString::String),
        code_description: None,
        source: Some("seal".to_owned()),
        message,
        related_information: (!related.is_empty()).then_some(related),
        tags: None,
        data: diagnostic_data(diagnostic.code.as_deref()),
    };
    fit_diagnostic_to_budget(&mut converted, &mut truncated);
    ConvertedDiagnostic {
        diagnostic: Some(converted),
        truncated,
    }
}

fn fit_diagnostic_to_budget(diagnostic: &mut LspDiagnostic, truncated: &mut bool) {
    if diagnostic.message.len() > DIAGNOSTIC_MESSAGE_MAX_BYTES {
        let (bounded, shortened) = crate::budget::truncate_text(
            &diagnostic.message,
            DIAGNOSTIC_MESSAGE_MAX_BYTES,
            MESSAGE_MARKER,
        );
        diagnostic.message = bounded;
        *truncated |= shortened;
    }
    if let Some(related) = diagnostic.related_information.as_mut() {
        if related.len() > DIAGNOSTIC_RELATED_MAX_COUNT {
            related.truncate(DIAGNOSTIC_RELATED_MAX_COUNT);
            *truncated = true;
        }
        for information in related.iter_mut() {
            if information.message.len() > DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES {
                let (bounded, shortened) = crate::budget::truncate_text(
                    &information.message,
                    DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES,
                    "…",
                );
                information.message = bounded;
                *truncated |= shortened;
            }
        }
    }
    // Trim any remaining per-diagnostic excess by dropping the least critical
    // payload pieces deterministically: data, then trailing related entries,
    // then tags, then message bytes.
    while diagnostic_serialized_len(diagnostic) > DIAGNOSTIC_ITEM_MAX_BYTES {
        if diagnostic.data.take().is_some() {
            *truncated = true;
            continue;
        }
        if let Some(related) = diagnostic.related_information.as_mut() {
            if related.pop().is_some() {
                *truncated = true;
                if related.is_empty() {
                    diagnostic.related_information = None;
                }
                continue;
            }
        }
        if diagnostic.tags.take().is_some() {
            *truncated = true;
            continue;
        }
        if diagnostic.code_description.take().is_some() {
            *truncated = true;
            continue;
        }
        let current = diagnostic.message.len();
        if current == 0 {
            break;
        }
        let target = current / 2;
        let (bounded, shortened) =
            crate::budget::truncate_text(&diagnostic.message, target, MESSAGE_MARKER);
        diagnostic.message = bounded;
        *truncated |= shortened;
        debug_assert!(diagnostic_serialized_len(diagnostic) <= DIAGNOSTIC_ITEM_MAX_BYTES);
    }
}

/// Returns a safe upper estimate of the serialized size of one diagnostic.
pub(crate) fn diagnostic_serialized_len(diagnostic: &LspDiagnostic) -> usize {
    serde_json::to_string(diagnostic).map_or(usize::MAX, |text| text.len())
}

fn point((line, character): (u32, u32)) -> lsp_types::Position {
    lsp_types::Position::new(line, character)
}

fn related_location(
    vfs: &Vfs,
    encoding: PositionEncoding,
    file: &str,
    start: u32,
    end: u32,
) -> Option<(Uri, Range)> {
    let path = seal_vfs::VfsPath::parse(file).ok()?;
    let related_file = vfs.file_id(&path)?;
    let index = vfs.line_index(related_file)?;
    let length = vfs.text(related_file).map_or(0, |text| text.len() as u32);
    let start = start.min(end).min(length);
    let end = end.max(start).min(length);
    let uri = Uri::from_str(&path.to_uri()?).ok()?;
    let range = Range::new(
        point(index.position(start, encoding)),
        point(index.position(end, encoding)),
    );
    Some((uri, range))
}

fn related_information_of(
    vfs: &Vfs,
    encoding: PositionEncoding,
    related: &RelatedDiagnostic,
    truncated: &mut bool,
) -> Option<DiagnosticRelatedInformation> {
    let uri = vfs.path(related.file)?.to_uri()?;
    let uri = Uri::from_str(&uri).ok()?;
    let index = vfs.line_index(related.file)?;
    let (message, shortened) =
        crate::budget::truncate_text(&related.message, DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES, "…");
    *truncated |= shortened;
    Some(DiagnosticRelatedInformation {
        location: Location::new(uri, crate::convert::range(&index, related.range, encoding)),
        message,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum CodeKey {
    Number(i32),
    String(String),
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct RelatedKey {
    uri: String,
    start_line: u32,
    start_character: u32,
    end_line: u32,
    end_character: u32,
    message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct DiagnosticKey {
    range: (u32, u32, u32, u32),
    severity: Option<u8>,
    code: CodeKey,
    source: Option<String>,
    code_description: Option<String>,
    message: String,
    related: Vec<RelatedKey>,
    tags: Vec<u8>,
    data: Option<Vec<u8>>,
}

/// The editor-visible identity used to collapse the same error reported twice.
///
/// Frontend and checker diagnostics for one mistake can differ in message,
/// related entries, tags, or payload details; their location, code, and
/// severity are what identify the same error.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SemanticKey {
    range: (u32, u32, u32, u32),
    severity: Option<u8>,
    code: CodeKey,
}

fn normalize_range(range: Range) -> (u32, u32, u32, u32) {
    let start = (range.start.line, range.start.character);
    let end = (range.end.line, range.end.character);
    let (start, end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    (start.0, start.1, end.0, end.1)
}

fn code_key(diagnostic: &LspDiagnostic) -> CodeKey {
    match &diagnostic.code {
        Some(NumberOrString::Number(code)) => CodeKey::Number(*code),
        Some(NumberOrString::String(code)) => CodeKey::String(code.clone()),
        None => CodeKey::Missing,
    }
}

fn semantic_key(diagnostic: &LspDiagnostic) -> SemanticKey {
    SemanticKey {
        range: normalize_range(diagnostic.range),
        severity: diagnostic.severity.map(severity_code),
        code: code_key(diagnostic),
    }
}

fn related_key(entry: &DiagnosticRelatedInformation) -> RelatedKey {
    RelatedKey {
        uri: entry.location.uri.as_str().to_owned(),
        start_line: entry.location.range.start.line,
        start_character: entry.location.range.start.character,
        end_line: entry.location.range.end.line,
        end_character: entry.location.range.end.character,
        message: entry.message.clone(),
    }
}

fn tag_code(tag: &lsp_types::DiagnosticTag) -> u8 {
    if *tag == lsp_types::DiagnosticTag::UNNECESSARY {
        1
    } else if *tag == lsp_types::DiagnosticTag::DEPRECATED {
        2
    } else {
        3
    }
}

fn diagnostic_key(diagnostic: &LspDiagnostic) -> DiagnosticKey {
    let severity = diagnostic.severity.map(severity_code);
    let mut related: Vec<RelatedKey> = diagnostic
        .related_information
        .as_ref()
        .map(|entries| entries.iter().map(related_key).collect())
        .unwrap_or_default();
    related.sort();
    let mut tags: Vec<u8> = diagnostic
        .tags
        .as_ref()
        .map(|tags| tags.iter().map(tag_code).collect())
        .unwrap_or_default();
    tags.sort_unstable();
    let data = diagnostic
        .data
        .as_ref()
        .and_then(|value| serde_json::to_vec(value).ok());
    let code_description = diagnostic
        .code_description
        .as_ref()
        .map(|description| description.href.as_str().to_owned());
    DiagnosticKey {
        range: normalize_range(diagnostic.range),
        severity,
        code: code_key(diagnostic),
        source: diagnostic.source.clone(),
        code_description,
        message: diagnostic.message.clone(),
        related,
        tags,
        data,
    }
}

fn severity_code(severity: lsp_types::DiagnosticSeverity) -> u8 {
    match severity {
        lsp_types::DiagnosticSeverity::ERROR => 0,
        lsp_types::DiagnosticSeverity::WARNING => 1,
        lsp_types::DiagnosticSeverity::INFORMATION => 2,
        lsp_types::DiagnosticSeverity::HINT => 3,
        _ => 4,
    }
}

/// Combines the messages of two reports of the same error without losing text.
fn merge_messages(left: &str, right: &str) -> String {
    if left == right {
        return left.to_owned();
    }
    if left.contains(right) {
        return left.to_owned();
    }
    if right.contains(left) {
        return right.to_owned();
    }
    let mut parts = [left, right];
    parts.sort_unstable();
    format!("{}\n{}", parts[0], parts[1])
}

fn merge_related(
    left: Option<Vec<DiagnosticRelatedInformation>>,
    right: Option<Vec<DiagnosticRelatedInformation>>,
) -> Option<Vec<DiagnosticRelatedInformation>> {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for entry in left
        .into_iter()
        .flatten()
        .chain(right.into_iter().flatten())
    {
        if seen.insert(related_key(&entry)) {
            entries.push(entry);
        }
    }
    if entries.is_empty() {
        return None;
    }
    entries.sort_by(|left, right| related_key(left).cmp(&related_key(right)));
    Some(entries)
}

fn merge_tags(
    left: Option<Vec<lsp_types::DiagnosticTag>>,
    right: Option<Vec<lsp_types::DiagnosticTag>>,
) -> Option<Vec<lsp_types::DiagnosticTag>> {
    let mut tags = left.unwrap_or_default();
    for tag in right.into_iter().flatten() {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    if tags.is_empty() {
        return None;
    }
    tags.sort_by_key(|tag| tag_code(tag));
    Some(tags)
}

fn merge_diagnostic(into: &mut LspDiagnostic, from: LspDiagnostic) {
    if into.code.is_none() {
        into.code = from.code;
    }
    if into.code_description.is_none() {
        into.code_description = from.code_description;
    }
    if into.source.is_none() {
        into.source = from.source;
    }
    if into.data.is_none() {
        into.data = from.data;
    }
    into.message = merge_messages(&into.message, &from.message);
    into.related_information =
        merge_related(into.related_information.take(), from.related_information);
    into.tags = merge_tags(into.tags.take(), from.tags);
}

/// Sorts one diagnostic's related entries into their canonical order.
fn sort_diagnostic(diagnostic: &mut LspDiagnostic) {
    if let Some(related) = diagnostic.related_information.as_mut() {
        related.sort_by(|left, right| related_key(left).cmp(&related_key(right)));
    }
}

/// Sorts diagnostics and their related entries into a stable canonical order.
pub(crate) fn sort_diagnostics(diagnostics: &mut [LspDiagnostic]) {
    for diagnostic in diagnostics.iter_mut() {
        sort_diagnostic(diagnostic);
    }
    diagnostics.sort_by(|left, right| diagnostic_key(left).cmp(&diagnostic_key(right)));
}

/// Removes duplicate diagnostics and merges reports of the same error.
///
/// Reports with the same normalized range, code, and severity are collapsed;
/// their messages, related entries, tags, and optional metadata are combined.
pub(crate) fn deduplicate_diagnostics(diagnostics: &mut Vec<LspDiagnostic>) -> usize {
    let before = diagnostics.len();
    let mut kept: Vec<LspDiagnostic> = Vec::with_capacity(before);
    let mut index_by_key: HashMap<SemanticKey, usize> = HashMap::with_capacity(before);
    for diagnostic in diagnostics.drain(..) {
        let key = semantic_key(&diagnostic);
        if let Some(index) = index_by_key.get(&key).copied() {
            merge_diagnostic(&mut kept[index], diagnostic);
        } else {
            index_by_key.insert(key, kept.len());
            kept.push(diagnostic);
        }
    }
    *diagnostics = kept;
    before - diagnostics.len()
}

/// Deduplicates, sorts, trims, and caps one file's diagnostics deterministically.
///
/// Returns the kept list and whether anything was removed by a limit.
pub(crate) fn cap_diagnostics(
    mut diagnostics: Vec<LspDiagnostic>,
    max_per_file: usize,
) -> (Vec<LspDiagnostic>, bool) {
    sort_diagnostics(&mut diagnostics);
    deduplicate_diagnostics(&mut diagnostics);
    sort_diagnostics(&mut diagnostics);
    let mut kept = Vec::new();
    let mut total_bytes = 0usize;
    let mut truncated = false;
    for mut diagnostic in diagnostics {
        seal_cancel::checkpoint();
        if kept.len() >= max_per_file {
            truncated = true;
            break;
        }
        let mut fitted = false;
        if diagnostic_serialized_len(&diagnostic) > DIAGNOSTIC_ITEM_MAX_BYTES {
            fit_diagnostic_to_budget(&mut diagnostic, &mut fitted);
            truncated |= fitted;
        }
        let bytes = diagnostic_serialized_len(&diagnostic);
        if bytes == usize::MAX || total_bytes.saturating_add(bytes) > DIAGNOSTIC_FILE_MAX_BYTES {
            truncated = true;
            break;
        }
        total_bytes = total_bytes.saturating_add(bytes);
        kept.push(diagnostic);
    }
    (kept, truncated)
}

/// Hashes the editor-visible fields of a converted list deterministically.
pub(crate) fn diagnostics_digest(diagnostics: &[LspDiagnostic]) -> u64 {
    let mut keys: Vec<DiagnosticKey> = diagnostics.iter().map(diagnostic_key).collect();
    keys.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for key in &keys {
        seal_cancel::checkpoint();
        key.hash(&mut hasher);
    }
    hasher.finish()
}

/// Builds a prepared pull-diagnostics response.
pub(crate) fn prepare_pull_response(
    id: seal_lsp_rpc::RequestId,
    stamp: Option<&FreshnessStamp>,
    previous: Option<&str>,
    diagnostics: Vec<LspDiagnostic>,
) -> Result<PreparedMessage, serde_json::Error> {
    let digest = diagnostics_digest(&diagnostics);
    let result_id = stamp.map(|stamp| pull_result_id(stamp, digest));
    let response = match &result_id {
        Some(result_id) if previous == Some(result_id.as_str()) => {
            DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Unchanged(
                RelatedUnchangedDocumentDiagnosticReport {
                    related_documents: None,
                    unchanged_document_diagnostic_report: UnchangedDocumentDiagnosticReport {
                        result_id: result_id.clone(),
                    },
                },
            ))
        }
        _ => DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(
            RelatedFullDocumentDiagnosticReport {
                related_documents: None,
                full_document_diagnostic_report: FullDocumentDiagnosticReport {
                    result_id,
                    items: diagnostics,
                },
            },
        )),
    };
    PreparedMessage::result(id, response)
}

/// Builds a prepared push-diagnostics notification.
pub(crate) fn prepare_publish_notification(
    uri: Uri,
    version: Option<i32>,
    diagnostics: Vec<LspDiagnostic>,
) -> Result<PreparedMessage, serde_json::Error> {
    PreparedMessage::notification(
        "textDocument/publishDiagnostics",
        PublishDiagnosticsParams {
            uri,
            diagnostics,
            version,
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::{
        Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, Location, NumberOrString,
        Position, Range,
    };
    use seal_vfs::{Change, ChangeBatch, PositionEncoding, Vfs, VfsPath};

    use super::{
        DIAGNOSTIC_FILE_MAX_BYTES, DIAGNOSTIC_ITEM_MAX_BYTES, DIAGNOSTIC_MESSAGE_MAX_BYTES,
        DIAGNOSTIC_RELATED_MAX_COUNT, DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES, MESSAGE_MARKER,
        cap_diagnostics, check_diagnostic, compose_message_bounded, deduplicate_diagnostics,
        diagnostic_serialized_len, diagnostics_digest, ide_diagnostic,
    };
    use crate::checker::{CheckDiagnostic, CheckRelated};

    fn diagnostic(line: u32, message: &str) -> Diagnostic {
        Diagnostic {
            range: Range::new(Position::new(line, 0), Position::new(line, 1)),
            severity: Some(DiagnosticSeverity::ERROR),
            code: Some(NumberOrString::String("E1".to_owned())),
            code_description: None,
            source: Some("seal".to_owned()),
            message: message.to_owned(),
            related_information: None,
            tags: None,
            data: None,
        }
    }

    #[test]
    fn dedup_uses_range_code_and_severity_and_merges_details() {
        let base = diagnostic(1, "same");
        let mut diagnostics = vec![base.clone(), base.clone()];
        assert_eq!(deduplicate_diagnostics(&mut diagnostics), 1);
        let mut with_details = base.clone();
        with_details.message = "same\nmore detail".to_owned();
        with_details.tags = Some(vec![lsp_types::DiagnosticTag::UNNECESSARY]);
        with_details.data = Some(serde_json::json!({"code": "E1"}));
        with_details.code_description = Some(lsp_types::CodeDescription {
            href: "https://seal.example/E1".parse().expect("URI"),
        });
        with_details.related_information = Some(vec![DiagnosticRelatedInformation {
            location: Location::new(
                "file:///ws/other.sl".parse().expect("URI"),
                Range::new(Position::new(2, 0), Position::new(2, 1)),
            ),
            message: "other".to_owned(),
        }]);
        let mut different_message = base.clone();
        different_message.message = "the same error in another wording".to_owned();
        let mut reversed_range = base.clone();
        reversed_range.range = Range::new(Position::new(1, 1), Position::new(1, 0));
        reversed_range.related_information = Some(vec![DiagnosticRelatedInformation {
            location: Location::new(
                "file:///ws/second.sl".parse().expect("URI"),
                Range::new(Position::new(3, 0), Position::new(3, 1)),
            ),
            message: "second".to_owned(),
        }]);
        let mut different_severity = base.clone();
        different_severity.severity = Some(DiagnosticSeverity::WARNING);
        let mut different_code = base.clone();
        different_code.code = Some(NumberOrString::String("E2".to_owned()));
        let mut different_range = base.clone();
        different_range.range = Range::new(Position::new(2, 0), Position::new(2, 1));
        let mut variants = vec![
            base.clone(),
            with_details,
            different_message,
            reversed_range,
            different_severity,
            different_code,
            different_range,
        ];
        assert_eq!(deduplicate_diagnostics(&mut variants), 3);
        assert_eq!(variants.len(), 4);
        let merged = &variants[0];
        assert!(merged.message.contains("more detail"));
        assert!(merged.message.contains("another wording"));
        assert_eq!(merged.data, Some(serde_json::json!({"code": "E1"})));
        assert!(merged.code_description.is_some());
        assert_eq!(
            merged.tags,
            Some(vec![lsp_types::DiagnosticTag::UNNECESSARY])
        );
        let related = merged.related_information.as_ref().expect("related merged");
        assert_eq!(related.len(), 2);
        assert_eq!(related[0].location.uri.as_str(), "file:///ws/other.sl");
        assert_eq!(related[1].location.uri.as_str(), "file:///ws/second.sl");
    }

    #[test]
    fn output_and_digest_are_sorted_before_the_cap() {
        let mut late = diagnostic(5, "late");
        late.related_information = Some(vec![
            DiagnosticRelatedInformation {
                location: Location::new(
                    "file:///ws/b.sl".parse().expect("URI"),
                    Range::new(Position::new(0, 0), Position::new(0, 1)),
                ),
                message: "b".to_owned(),
            },
            DiagnosticRelatedInformation {
                location: Location::new(
                    "file:///ws/a.sl".parse().expect("URI"),
                    Range::new(Position::new(0, 0), Position::new(0, 1)),
                ),
                message: "a".to_owned(),
            },
        ]);
        let early = diagnostic(1, "early");
        let (kept, _) = cap_diagnostics(vec![late.clone(), early.clone()], 10);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].range.start.line, 1);
        assert_eq!(kept[1].range.start.line, 5);
        let related = kept[1].related_information.as_ref().expect("related");
        assert_eq!(related[0].location.uri.as_str(), "file:///ws/a.sl");
        assert_eq!(related[1].location.uri.as_str(), "file:///ws/b.sl");
        assert_eq!(
            diagnostics_digest(&[late.clone(), early.clone()]),
            diagnostics_digest(&[early.clone(), late.clone()])
        );
        let (capped, truncated) = cap_diagnostics(vec![diagnostic(5, "late"), early], 1);
        assert!(truncated);
        assert_eq!(capped[0].range.start.line, 1);
    }

    #[test]
    fn frontend_and_checker_diagnostics_for_the_same_error_collapse() {
        let vfs = Vfs::new();
        let path = VfsPath::parse("/ws/main.sl").expect("path");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from("func main() {}\n"),
            version: 1,
        });
        let change = vfs.apply(&batch);
        let vfs = change.vfs;
        let file = vfs.file_id(&path).expect("file id");
        let frontend = seal_ide::Diagnostic {
            severity: seal_ide::Severity::Error,
            code: Some("E4011".to_owned()),
            message: "a constant context cannot call a non-`const` function".to_owned(),
            range: seal_vfs::TextRange::new(0, 4),
            helps: vec![
                "declare the callee as `const func`, or move the call to run time".to_owned(),
            ],
            ..seal_ide::Diagnostic::default()
        };
        let checker = CheckDiagnostic {
            file: "/ws/main.sl".to_owned(),
            start: 0,
            end: 4,
            severity: DiagnosticSeverity::ERROR,
            code: Some("E4011".to_owned()),
            message: "a constant context cannot call a non-`const` function\n\n\
                      declare the callee as `const func`, or move the call to run time"
                .to_owned(),
            related: Vec::new(),
        };
        let converted_frontend = ide_diagnostic(&vfs, file, PositionEncoding::Utf16, &frontend)
            .diagnostic
            .expect("the frontend diagnostic converts");
        let converted_checker = check_diagnostic(&vfs, file, PositionEncoding::Utf16, &checker)
            .diagnostic
            .expect("the checker diagnostic converts");
        assert_eq!(converted_frontend.data, converted_checker.data);
        let (kept, _) = cap_diagnostics(vec![converted_frontend, converted_checker], 10);
        assert_eq!(kept.len(), 1, "the same error must appear once: {kept:?}");
    }

    #[test]
    fn message_composition_trims_parts_and_appends_the_marker() {
        let long = "x".repeat(DIAGNOSTIC_MESSAGE_MAX_BYTES * 2);
        let (message, truncated) = compose_message_bounded(
            "primary",
            Some("  label  "),
            ["".to_owned(), long.clone()].into_iter(),
            [long].into_iter(),
            true,
        );
        assert!(truncated);
        assert!(message.len() <= DIAGNOSTIC_MESSAGE_MAX_BYTES);
        assert!(message.ends_with(MESSAGE_MARKER));
        assert!(message.starts_with("primary\nlabel"));
    }

    #[test]
    fn caps_trim_messages_related_entries_and_the_file_budget() {
        let mut large = diagnostic(1, &"m".repeat(DIAGNOSTIC_MESSAGE_MAX_BYTES * 3));
        large.related_information = Some(
            (0..DIAGNOSTIC_RELATED_MAX_COUNT + 6)
                .map(|index| DiagnosticRelatedInformation {
                    location: Location::new(
                        "file:///ws/other.sl".parse().expect("URI"),
                        Range::new(
                            Position::new(index as u32, 0),
                            Position::new(index as u32, 1),
                        ),
                    ),
                    message: "r".repeat(DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES * 2),
                })
                .collect(),
        );
        let (kept, truncated) = cap_diagnostics(vec![large], 8);
        assert!(truncated);
        assert_eq!(kept.len(), 1);
        assert!(kept[0].message.len() <= DIAGNOSTIC_MESSAGE_MAX_BYTES);
        assert!(kept[0].message.ends_with(MESSAGE_MARKER));
        let related = kept[0].related_information.as_ref().expect("related");
        assert_eq!(related.len(), DIAGNOSTIC_RELATED_MAX_COUNT);
        assert!(
            related
                .iter()
                .all(|entry| entry.message.len() <= DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES)
        );
        assert!(diagnostic_serialized_len(&kept[0]) <= DIAGNOSTIC_ITEM_MAX_BYTES);

        let mut many = Vec::new();
        for line in 0..200 {
            let mut entry = diagnostic(line, &"d".repeat(15_000));
            entry.code = Some(NumberOrString::String(format!("E{line}")));
            many.push(entry);
        }
        let (kept, truncated) = cap_diagnostics(many, 1000);
        assert!(truncated);
        let total: usize = kept.iter().map(diagnostic_serialized_len).sum();
        assert!(total <= DIAGNOSTIC_FILE_MAX_BYTES, "{total}");
        let (empty, truncated) = cap_diagnostics(vec![diagnostic(1, "one")], 0);
        assert!(empty.is_empty());
        assert!(truncated);
    }

    #[test]
    fn checker_conversion_is_bounded_before_it_reaches_the_dispatcher() {
        let vfs = Vfs::new();
        let path = VfsPath::parse("/ws/main.sl").expect("path");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from("func main() {}\n"),
            version: 1,
        });
        let change = vfs.apply(&batch);
        let vfs = change.vfs;
        let file = vfs.file_id(&path).expect("file id");
        let related = (0..DIAGNOSTIC_RELATED_MAX_COUNT + 4)
            .map(|_index| CheckRelated {
                file: "/ws/main.sl".to_owned(),
                start: 100,
                end: 200,
                message: "related ".repeat(DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES),
            })
            .collect();
        let source = CheckDiagnostic {
            file: "/ws/main.sl".to_owned(),
            start: 50,
            end: 5,
            severity: DiagnosticSeverity::ERROR,
            code: Some("E5001".to_owned()),
            message: "message ".repeat(DIAGNOSTIC_MESSAGE_MAX_BYTES),
            related,
        };
        let converted = check_diagnostic(&vfs, file, PositionEncoding::Utf16, &source);
        assert!(converted.truncated);
        let diagnostic = converted.diagnostic.expect("the diagnostic converts");
        assert!(diagnostic.message.len() <= DIAGNOSTIC_MESSAGE_MAX_BYTES);
        assert!(diagnostic.message.ends_with(MESSAGE_MARKER));
        let related = diagnostic.related_information.as_ref().expect("related");
        assert_eq!(related.len(), DIAGNOSTIC_RELATED_MAX_COUNT);
        assert!(
            related
                .iter()
                .all(|entry| entry.message.len() <= DIAGNOSTIC_RELATED_MESSAGE_MAX_BYTES)
        );
        assert_eq!(diagnostic.range.end, Position::new(1, 0));
        assert!(diagnostic_serialized_len(&diagnostic) <= DIAGNOSTIC_ITEM_MAX_BYTES);
    }

    #[test]
    fn truncation_markers_keep_json_valid_across_utf8_boundaries() {
        for unit in ["a", "é", "😀", "{", "\""] {
            for repeat in [0usize, 1, 50, 8191, 8192, 8193, 20_000] {
                let mut huge = diagnostic(1, &unit.repeat(repeat));
                huge.related_information = Some(vec![DiagnosticRelatedInformation {
                    location: Location::new(
                        "file:///ws/other.sl".parse().expect("URI"),
                        Range::new(Position::new(0, 0), Position::new(0, 1)),
                    ),
                    message: unit.repeat(repeat),
                }]);
                let (kept, _) = cap_diagnostics(vec![huge], 10);
                assert_eq!(kept.len(), 1);
                let serialized =
                    serde_json::to_string(&kept[0]).expect("the diagnostic serializes");
                assert!(serialized.len() <= DIAGNOSTIC_ITEM_MAX_BYTES);
                let parsed: Diagnostic =
                    serde_json::from_str(&serialized).expect("the JSON parses back");
                assert_eq!(parsed.message.len(), kept[0].message.len());
            }
        }
    }
}
