//! The out-of-process on-save checker.
//!
//! The server never links LLVM. It runs `seal check` as a child process, parses
//! the newline-delimited JSON schema 1 emitted by `--message-format=json`, and
//! converts the records into editor diagnostics. Every input is untrusted: a
//! malformed line, an unknown schema, a missing label, and an oversized line
//! are warnings, never panics.
//!
//! The compiler keeps the detail of a diagnostic in its primary label (`note`
//! and `help` lines carry the rest), so the conversion folds the label, the
//! notes, and the helps into the single message the protocol carries. Without
//! it an editor shows only the headline, such as `mismatched types`, and loses
//! what the command line prints under it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use lsp_types::DiagnosticSeverity;
#[cfg(test)]
use lsp_types::{
    Diagnostic as LspDiagnostic, DiagnosticRelatedInformation, Location, NumberOrString, Position,
    Range,
};
use seal_vfs::VfsPath;
#[cfg(test)]
use seal_vfs::{FileId, PositionEncoding, Vfs};
use serde::Deserialize;

/// The largest accepted NDJSON line.
pub(crate) const MAX_LINE_BYTES: usize = 1024 * 1024;
/// The largest accepted diagnostic count from one run.
pub(crate) const MAX_DIAGNOSTICS: usize = 10_000;
/// The largest accepted diagnostic count in one parsed run.
pub(crate) const MAX_RECORDS: usize = 20_000;

/// One parsed check diagnostic, in the schema's path and byte space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckDiagnostic {
    /// The absolute source path reported by the compiler.
    pub(crate) file: String,
    /// The inclusive byte start.
    pub(crate) start: u32,
    /// The exclusive byte end.
    pub(crate) end: u32,
    /// The mapped severity.
    pub(crate) severity: DiagnosticSeverity,
    /// The stable error code, when present.
    pub(crate) code: Option<String>,
    /// The primary message.
    pub(crate) message: String,
    /// Secondary labels, rendered as related information.
    pub(crate) related: Vec<CheckRelated>,
}

/// One secondary label of a check diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckRelated {
    /// The absolute source path.
    pub(crate) file: String,
    /// The inclusive byte start.
    pub(crate) start: u32,
    /// The exclusive byte end.
    pub(crate) end: u32,
    /// The label text.
    pub(crate) message: String,
}

/// The outcome of parsing one child's stdout.
#[derive(Debug, Default)]
pub(crate) struct ParseResult {
    /// The accepted diagnostics, de-duplicated and capped.
    pub(crate) diagnostics: Vec<CheckDiagnostic>,
    /// Human-readable reasons for records that were skipped.
    pub(crate) warnings: Vec<String>,
}

impl CheckDiagnostic {
    /// Converts this record to a protocol diagnostic for one loaded file.
    ///
    /// Offsets outside the file are clamped to its length. Related labels for
    /// files that are not loaded are omitted; the primary range still renders.
    #[cfg(test)]
    pub(crate) fn to_lsp(
        &self,
        vfs: &Vfs,
        file: FileId,
        encoding: PositionEncoding,
    ) -> Option<LspDiagnostic> {
        let index = vfs.line_index(file)?;
        let length = vfs.text(file).map_or(0, |text| text.len() as u32);
        let start = self.start.min(self.end).min(length);
        let end = self.end.max(self.start).min(length);
        let range = Range::new(
            position(index.position(start, encoding)),
            position(index.position(end, encoding)),
        );
        let related = self
            .related
            .iter()
            .filter_map(|related| {
                let path = VfsPath::parse(&related.file).ok()?;
                let related_file = vfs.file_id(&path)?;
                let index = vfs.line_index(related_file)?;
                let length = vfs.text(related_file).map_or(0, |text| text.len() as u32);
                let start = related.start.min(related.end).min(length);
                let end = related.end.max(related.start).min(length);
                let uri = path.to_uri()?.parse().ok()?;
                Some(DiagnosticRelatedInformation {
                    location: Location::new(
                        uri,
                        Range::new(
                            position(index.position(start, encoding)),
                            position(index.position(end, encoding)),
                        ),
                    ),
                    message: related.message.clone(),
                })
            })
            .collect::<Vec<_>>();
        Some(LspDiagnostic {
            range,
            severity: Some(self.severity),
            code: self.code.clone().map(NumberOrString::String),
            code_description: None,
            source: Some("seal".to_owned()),
            message: self.message.clone(),
            related_information: (!related.is_empty()).then_some(related),
            tags: None,
            data: crate::diagnostics::diagnostic_data(self.code.as_deref()),
        })
    }
}

#[cfg(test)]
fn position((line, character): (u32, u32)) -> Position {
    Position::new(line, character)
}

#[derive(Deserialize)]
struct Record {
    schema_version: u32,
    level: String,
    code: Option<String>,
    message: String,
    #[serde(default)]
    labels: Vec<Label>,
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    helps: Vec<String>,
    #[serde(default)]
    expansion: Option<RecordExpansion>,
}

#[derive(Deserialize)]
struct RecordExpansion {
    call_site: ExpansionCallSite,
}

#[derive(Deserialize)]
struct ExpansionCallSite {
    file: Option<String>,
    byte_start: Option<u32>,
    byte_end: Option<u32>,
}

#[derive(Deserialize)]
struct Label {
    file: Option<String>,
    byte_start: Option<u32>,
    byte_end: Option<u32>,
    #[serde(default)]
    is_primary: bool,
    #[serde(default)]
    label: String,
}

/// Parses newline-delimited schema-1 diagnostics.
pub(crate) fn parse(lines: &[String]) -> ParseResult {
    let mut result = ParseResult::default();
    let mut seen = std::collections::HashSet::new();
    for (number, line) in lines.iter().enumerate() {
        if result.diagnostics.len() >= MAX_DIAGNOSTICS {
            result.warnings.push(format!(
                "checker output exceeded {MAX_DIAGNOSTICS} diagnostics"
            ));
            break;
        }
        if number >= MAX_RECORDS {
            result
                .warnings
                .push(format!("checker output exceeded {MAX_RECORDS} lines"));
            break;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let record: Record = match serde_json::from_str(line) {
            Ok(record) => record,
            Err(error) => {
                result.warnings.push(format!(
                    "skipping malformed checker line {}: {error}",
                    number + 1
                ));
                continue;
            }
        };
        if record.schema_version != 1 {
            result.warnings.push(format!(
                "skipping checker line {} with unsupported schema version {}",
                number + 1,
                record.schema_version
            ));
            continue;
        }
        let Some(diagnostic) = convert(record) else {
            result.warnings.push(format!(
                "skipping checker line {} without a usable source label",
                number + 1
            ));
            continue;
        };
        let key = (
            diagnostic.file.clone(),
            diagnostic.start,
            diagnostic.end,
            severity_rank(diagnostic.severity),
            diagnostic.code.clone(),
            diagnostic.message.clone(),
            diagnostic
                .related
                .iter()
                .map(|related| {
                    (
                        related.file.clone(),
                        related.start,
                        related.end,
                        related.message.clone(),
                    )
                })
                .collect::<Vec<_>>(),
        );
        if seen.insert(key) {
            result.diagnostics.push(diagnostic);
        }
    }
    result.diagnostics.truncate(MAX_DIAGNOSTICS);
    result
}

fn convert(record: Record) -> Option<CheckDiagnostic> {
    let usable = |label: &Label| label.file.as_ref().is_some_and(|file| !file.is_empty());
    let primary_index = record
        .labels
        .iter()
        .position(|label| label.is_primary && usable(label))
        .or_else(|| record.labels.iter().position(usable));
    let Some(primary_index) = primary_index else {
        // Code generation errors such as an invalid entry have no source span.
        // They still belong to the package's primary file, which the server
        // supplies when the path is empty. A record with unusable labels is
        // skipped instead of guessing which label was meant.
        if record.labels.is_empty() {
            return Some(CheckDiagnostic {
                file: String::new(),
                start: 0,
                end: 0,
                severity: severity(&record.level),
                code: record.code,
                message: compose_message(&record.message, None, &record.notes, &record.helps),
                related: Vec::new(),
            });
        }
        return None;
    };
    let primary = &record.labels[primary_index];
    let message = compose_message(
        &record.message,
        Some(&primary.label),
        &record.notes,
        &record.helps,
    );
    let file = primary.file.clone()?;
    let mut related: Vec<CheckRelated> = record
        .labels
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != primary_index)
        .filter_map(|(_, label)| {
            Some(CheckRelated {
                file: label.file.clone()?,
                start: label.byte_start?,
                end: label.byte_end?,
                message: label.label.clone(),
            })
        })
        .collect();
    if let Some(expansion) = &record.expansion
        && let (Some(file), Some(start), Some(end)) = (
            expansion.call_site.file.clone(),
            expansion.call_site.byte_start,
            expansion.call_site.byte_end,
        )
    {
        related.push(CheckRelated {
            file,
            start,
            end,
            message: "the expansion starts here".to_owned(),
        });
    }
    Some(CheckDiagnostic {
        file,
        start: primary.byte_start?,
        end: primary.byte_end?,
        severity: severity(&record.level),
        code: record.code,
        message,
        related,
    })
}

/// Builds the one message the protocol carries for a check record.
///
/// The order matches the command-line renderer: the headline, the primary
/// label, then the notes and the helps. Blank entries are dropped so a record
/// without extra text keeps its message unchanged.
fn compose_message(
    message: &str,
    label: Option<&str>,
    notes: &[String],
    helps: &[String],
) -> String {
    let (composed, _) = crate::diagnostics::compose_message_bounded(
        message,
        label,
        notes.iter().cloned(),
        helps.iter().cloned(),
        true,
    );
    composed
}

fn severity(level: &str) -> DiagnosticSeverity {
    match level {
        "warning" => DiagnosticSeverity::WARNING,
        "note" | "help" => DiagnosticSeverity::INFORMATION,
        _ => DiagnosticSeverity::ERROR,
    }
}

fn severity_rank(severity: DiagnosticSeverity) -> u8 {
    match severity {
        DiagnosticSeverity::ERROR => 0,
        DiagnosticSeverity::WARNING => 1,
        DiagnosticSeverity::INFORMATION => 2,
        DiagnosticSeverity::HINT => 3,
        _ => 4,
    }
}

/// Returns whether an absolute source path belongs to a workspace root.
pub(crate) fn is_within_root(file: &str, root: &str) -> bool {
    let Ok(file) = VfsPath::parse(file) else {
        return false;
    };
    let Ok(root) = VfsPath::parse(root) else {
        return false;
    };
    file.is_within(&root)
}

/// Resolves the checker executable.
///
/// The explicit setting wins even when it is missing, so the spawn failure is
/// reported with the configured path. Automatic candidates must be regular
/// files.
pub(crate) fn resolve_executable(
    configured: &str,
    environment: Option<&OsStr>,
    current_exe: &Path,
    current_dir: &Path,
    path: Option<&OsStr>,
) -> Option<PathBuf> {
    if !configured.is_empty() {
        return Some(PathBuf::from(configured));
    }
    let name = if cfg!(windows) { "seal.exe" } else { "seal" };
    let mut candidates = Vec::new();
    if let Some(value) = environment {
        candidates.push(PathBuf::from(value));
    }
    if let Some(parent) = current_exe.parent() {
        candidates.push(parent.join(name));
    }
    candidates.push(current_dir.join("target/debug").join(name));
    candidates.push(current_dir.join("target/release").join(name));
    if let Some(paths) = path {
        candidates.extend(std::env::split_paths(paths).map(|entry| entry.join(name)));
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use lsp_types::DiagnosticSeverity;
    use seal_vfs::{PositionEncoding, Vfs};

    use super::{CheckDiagnostic, is_within_root, parse, resolve_executable};

    fn line(payload: &str) -> String {
        payload.to_owned()
    }

    fn valid() -> String {
        line(
            r#"{"schema_version":1,"level":"error","code":"E5001","message":"moved value","labels":[{"file":"/ws/src/main.sl","byte_start":4,"byte_end":8,"is_primary":true,"label":"here"},{"file":"/ws/src/other.sl","byte_start":1,"byte_end":2,"is_primary":false,"label":"first move"}]}"#,
        )
    }

    #[test]
    fn valid_lines_are_mapped_with_related_labels() {
        let parsed = parse(&[valid()]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.diagnostics.len(), 1);
        let diagnostic = &parsed.diagnostics[0];
        assert_eq!(diagnostic.file, "/ws/src/main.sl");
        assert_eq!((diagnostic.start, diagnostic.end), (4, 8));
        assert_eq!(diagnostic.severity, DiagnosticSeverity::ERROR);
        assert_eq!(diagnostic.code.as_deref(), Some("E5001"));
        assert_eq!(diagnostic.message, "moved value\nhere");
        assert_eq!(diagnostic.related.len(), 1);
        assert_eq!(diagnostic.related[0].message, "first move");
    }

    #[test]
    fn unknown_schemas_invalid_json_and_empty_lines_are_skipped() {
        let parsed = parse(&[
            String::new(),
            line(r#"{"schema_version":2,"level":"error","message":"x","labels":[]}"#),
            line("not json"),
            valid(),
        ]);
        assert_eq!(parsed.diagnostics.len(), 1);
        assert_eq!(parsed.warnings.len(), 2, "{:?}", parsed.warnings);
    }

    #[test]
    fn a_record_without_labels_is_kept_for_the_primary_file() {
        let parsed = parse(&[line(
            r#"{"schema_version":1,"level":"error","code":"E6001","message":"bad entry","labels":[]}"#,
        )]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.diagnostics.len(), 1);
        assert!(parsed.diagnostics[0].file.is_empty());
        assert_eq!(
            (parsed.diagnostics[0].start, parsed.diagnostics[0].end),
            (0, 0)
        );
    }

    #[test]
    fn the_primary_label_is_folded_into_the_message() {
        let parsed = parse(&[line(
            r#"{"schema_version":1,"level":"error","code":"E3001","message":"mismatched types","labels":[{"file":"/ws/src/main.sl","byte_start":13,"byte_end":16,"is_primary":true,"label":"expected `i32`, found `char`"}]}"#,
        )]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(
            parsed.diagnostics[0].message,
            "mismatched types\nexpected `i32`, found `char`"
        );
    }

    #[test]
    fn empty_labels_and_blank_notes_leave_the_message_unchanged() {
        let parsed = parse(&[
            line(
                r#"{"schema_version":1,"level":"error","code":"E1001","message":"the entry is missing","labels":[{"file":"/ws/src/main.sl","byte_start":0,"byte_end":1,"is_primary":true,"label":""}],"notes":["  "],"helps":[]}"#,
            ),
            line(
                r#"{"schema_version":1,"level":"error","code":"E1002","message":"bad entry","labels":[]}"#,
            ),
        ]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.diagnostics[0].message, "the entry is missing");
        assert_eq!(parsed.diagnostics[1].message, "bad entry");
    }

    #[test]
    fn an_expansion_call_site_becomes_related_information() {
        let parsed = parse(&[line(
            r#"{"schema_version":1,"level":"error","code":"E3002","message":"bad","labels":[{"file":"/ws/src/main.sl","byte_start":4,"byte_end":8,"is_primary":true,"label":""}],"expansion":{"rule":0,"mark":1,"parent":null,"call_site":{"file":"/ws/src/main.sl","byte_start":10,"byte_end":15}}}"#,
        )]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        let related = &parsed.diagnostics[0].related;
        assert_eq!(related.len(), 1, "{related:?}");
        assert_eq!(related[0].file, "/ws/src/main.sl");
        assert_eq!((related[0].start, related[0].end), (10, 15));
        assert_eq!(related[0].message, "the expansion starts here");
    }

    #[test]
    fn notes_and_helps_follow_the_message() {
        let parsed = parse(&[line(
            r#"{"schema_version":1,"level":"error","code":"E3001","message":"mismatched types","labels":[{"file":"/ws/src/main.sl","byte_start":13,"byte_end":16,"is_primary":true,"label":"expected `i32`, found `char`"}],"notes":["a note"],"helps":["a `char` is a Unicode scalar value; write `'c' as i32`"]}"#,
        )]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(
            parsed.diagnostics[0].message,
            "mismatched types\nexpected `i32`, found `char`\n\na note\n\na `char` is a Unicode scalar value; write `'c' as i32`"
        );
    }

    #[test]
    fn records_with_unusable_labels_are_skipped() {
        let parsed = parse(&[line(
            r#"{"schema_version":1,"level":"error","message":"x","labels":[{"file":null,"byte_start":null,"byte_end":null,"is_primary":true,"label":""}]}"#,
        )]);
        assert!(parsed.diagnostics.is_empty());
        assert_eq!(parsed.warnings.len(), 1, "{:?}", parsed.warnings);
    }

    #[test]
    fn duplicates_are_removed_and_the_first_record_wins() {
        let parsed = parse(&[valid(), valid()]);
        assert_eq!(parsed.diagnostics.len(), 1);
    }

    #[test]
    fn records_with_different_related_labels_are_distinct() {
        let first = line(
            r#"{"schema_version":1,"level":"error","code":"E5001","message":"same","labels":[{"file":"/ws/src/main.sl","byte_start":4,"byte_end":8,"is_primary":true,"label":""},{"file":"/ws/src/other.sl","byte_start":1,"byte_end":2,"is_primary":false,"label":"first"}]}"#,
        );
        let second = first.replace("\"first\"", "\"second\"");
        let parsed = parse(&[first.clone(), second, first]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.diagnostics.len(), 2);
        assert_eq!(parsed.diagnostics[0].related[0].message, "first");
        assert_eq!(parsed.diagnostics[1].related[0].message, "second");
    }

    #[test]
    fn severity_levels_map_to_editor_levels() {
        let warning = valid().replace("\"level\":\"error\"", "\"level\":\"warning\"");
        let note = valid().replace("\"level\":\"error\"", "\"level\":\"note\"");
        let bug = valid().replace("\"level\":\"error\"", "\"level\":\"bug\"");
        assert_eq!(
            parse(&[warning]).diagnostics[0].severity,
            DiagnosticSeverity::WARNING
        );
        assert_eq!(
            parse(&[note]).diagnostics[0].severity,
            DiagnosticSeverity::INFORMATION
        );
        assert_eq!(
            parse(&[bug]).diagnostics[0].severity,
            DiagnosticSeverity::ERROR
        );
    }

    #[test]
    fn an_associated_constant_error_keeps_its_code_and_span() {
        // `seal check` reports a mismatched associated constant type on the
        // constant's own name, so the editor marks that name and not the impl.
        let parsed = parse(&[line(
            r#"{"schema_version":1,"level":"error","code":"E3140","message":"the associated constant `MAX` has type `i64`, but the trait declares `i32`","labels":[{"file":"/ws/src/main.sl","byte_start":8,"byte_end":11,"is_primary":true,"label":"this definition has type `i64`"},{"file":"/ws/src/main.sl","byte_start":1,"byte_end":4,"is_primary":false,"label":"the trait declares `i32` here"}]}"#,
        )]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.diagnostics.len(), 1);
        let diagnostic = &parsed.diagnostics[0];
        assert_eq!(diagnostic.code.as_deref(), Some("E3140"));
        assert_eq!((diagnostic.start, diagnostic.end), (8, 11));
        assert_eq!(diagnostic.related.len(), 1, "the declaration is a label");

        let text = "  const MAX: i64 = 1;\n";
        let path = seal_vfs::VfsPath::parse("/ws/src/main.sl").expect("path");
        let mut batch = seal_vfs::ChangeBatch::new();
        batch.push(seal_vfs::Change::SetOverlay {
            path: path.clone(),
            text: std::sync::Arc::from(text),
            version: 1,
        });
        let change = Vfs::new().apply(&batch);
        let vfs = change.vfs;
        let file = vfs.file_id(&path).expect("file");
        let mapped = diagnostic
            .to_lsp(&vfs, file, PositionEncoding::Utf8)
            .expect("mapped");
        assert_eq!(
            mapped.code,
            Some(lsp_types::NumberOrString::String("E3140".to_owned()))
        );
        assert_eq!(mapped.range.start, lsp_types::Position::new(0, 8));
        assert_eq!(mapped.range.end, lsp_types::Position::new(0, 11));
        assert!(mapped.message.starts_with("the associated constant `MAX`"));
    }

    #[test]
    fn offsets_are_clamped_to_the_loaded_file() {
        let path = seal_vfs::VfsPath::parse("/ws/src/main.sl").expect("path");
        let mut batch = seal_vfs::ChangeBatch::new();
        batch.push(seal_vfs::Change::SetOverlay {
            path: path.clone(),
            text: std::sync::Arc::from("abcdef"),
            version: 1,
        });
        let change = Vfs::new().apply(&batch);
        let vfs = change.vfs;
        let file = vfs.file_id(&path).expect("file");
        let diagnostic = CheckDiagnostic {
            file: "/ws/src/main.sl".to_owned(),
            start: 4,
            end: 99,
            severity: DiagnosticSeverity::ERROR,
            code: None,
            message: "clamped".to_owned(),
            related: Vec::new(),
        };
        let mapped = diagnostic
            .to_lsp(&vfs, file, PositionEncoding::Utf16)
            .expect("mapped");
        assert_eq!(mapped.range.start, lsp_types::Position::new(0, 4));
        assert_eq!(mapped.range.end, lsp_types::Position::new(0, 6));
    }

    #[test]
    fn paths_outside_the_root_are_rejected() {
        assert!(is_within_root("/ws/src/main.sl", "/ws"));
        assert!(!is_within_root("/ws-other/src/main.sl", "/ws"));
        assert!(!is_within_root("relative/main.sl", "/ws"));
        assert!(!is_within_root("/ws/src/main.sl", "relative"));
    }

    #[test]
    fn configured_and_discovered_checker_paths_are_used() {
        let root = std::env::temp_dir().join(format!(
            "seal-lsp-checker-resolve-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let debug = root.join("target/debug");
        std::fs::create_dir_all(&debug).expect("directory");
        let executable = debug.join(if cfg!(windows) { "seal.exe" } else { "seal" });
        std::fs::write(&executable, b"stub").expect("file");
        assert_eq!(
            resolve_executable(
                "/explicit/seal",
                None,
                Path::new("/nowhere/seal-lsp"),
                &root,
                None
            ),
            Some(PathBuf::from("/explicit/seal"))
        );
        assert_eq!(
            resolve_executable("", None, Path::new("/nowhere/seal-lsp"), &root, None),
            Some(executable.clone())
        );
        assert_eq!(
            resolve_executable(
                "",
                Some(executable.as_os_str()),
                Path::new("/nowhere/seal-lsp"),
                Path::new("/other"),
                None
            ),
            Some(executable)
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
