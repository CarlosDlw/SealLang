use std::collections::BTreeMap;
use std::str::FromStr;

use lsp_types::{
    CodeAction, CodeActionKind, Diagnostic as LspDiagnostic, DiagnosticRelatedInformation,
    DiagnosticSeverity, DiagnosticTag as LspDiagnosticTag, DocumentChanges,
    DocumentSymbol as LspDocumentSymbol, Location, NumberOrString, OneOf,
    OptionalVersionedTextDocumentIdentifier, Position, Range, SymbolKind as LspSymbolKind,
    TextDocumentEdit, TextEdit, Uri, WorkspaceEdit,
};
use seal_ide::{Applicability, Diagnostic, DiagnosticTag, DocumentSymbol, Severity, SymbolKind};
use seal_vfs::{FileId, LineIndex, PositionEncoding, TextRange, Vfs};

/// Converts a byte offset into a protocol position.
pub(crate) fn position(index: &LineIndex, offset: u32, encoding: PositionEncoding) -> Position {
    let (line, character) = index.position(offset, encoding);
    Position::new(line, character)
}

/// Converts a byte range into a protocol range.
pub(crate) fn range(index: &LineIndex, range: TextRange, encoding: PositionEncoding) -> Range {
    Range {
        start: position(index, range.start, encoding),
        end: position(index, range.end, encoding),
    }
}

/// Converts a document symbol and its children.
#[allow(deprecated)]
pub(crate) fn document_symbol(
    index: &LineIndex,
    encoding: PositionEncoding,
    symbol: &DocumentSymbol,
) -> LspDocumentSymbol {
    LspDocumentSymbol {
        name: symbol.name.clone(),
        detail: symbol.detail.clone(),
        kind: symbol_kind(symbol.kind),
        tags: None,
        deprecated: None,
        range: range(index, symbol.range, encoding),
        selection_range: range(index, symbol.selection_range, encoding),
        children: if symbol.children.is_empty() {
            None
        } else {
            Some(
                symbol
                    .children
                    .iter()
                    .map(|child| document_symbol(index, encoding, child))
                    .collect(),
            )
        },
    }
}

/// Converts a diagnostic and every location it carries.
///
/// Returns `None` when the primary file has no line index, because no protocol
/// range can be produced without the current text.
pub(crate) fn diagnostic(
    vfs: &Vfs,
    file: FileId,
    encoding: PositionEncoding,
    diagnostic: &Diagnostic,
) -> Option<LspDiagnostic> {
    let index = vfs.line_index(file)?;
    let mut message = diagnostic.message.clone();
    for note in &diagnostic.notes {
        message.push_str("\n\n");
        message.push_str(note);
    }
    for help in &diagnostic.helps {
        message.push_str("\n\n");
        message.push_str(help);
    }
    let mut related_information = Vec::new();
    for related in &diagnostic.related {
        if let Some(information) = related_information_of(vfs, encoding, related) {
            related_information.push(information);
        }
    }
    if let Some(expansion) = &diagnostic.expansion
        && let Some(information) = related_information_of(vfs, encoding, &expansion.call_site)
    {
        related_information.push(information);
    }
    let tags: Vec<LspDiagnosticTag> = diagnostic
        .tags
        .iter()
        .map(|tag| match tag {
            DiagnosticTag::Deprecated => LspDiagnosticTag::DEPRECATED,
            DiagnosticTag::Unnecessary => LspDiagnosticTag::UNNECESSARY,
        })
        .collect();
    Some(LspDiagnostic {
        range: range(&index, diagnostic.range, encoding),
        severity: Some(severity(diagnostic.severity)),
        code: diagnostic.code.clone().map(NumberOrString::String),
        code_description: None,
        source: Some("seal".to_owned()),
        message,
        related_information: (!related_information.is_empty()).then_some(related_information),
        tags: (!tags.is_empty()).then_some(tags),
        data: diagnostic
            .code
            .as_ref()
            .map(|code| serde_json::json!({ "code": code })),
    })
}

fn related_information_of(
    vfs: &Vfs,
    encoding: PositionEncoding,
    related: &seal_ide::RelatedDiagnostic,
) -> Option<DiagnosticRelatedInformation> {
    let path = vfs.path(related.file)?;
    let uri = Uri::from_str(&path.to_uri()?).ok()?;
    let index = vfs.line_index(related.file)?;
    Some(DiagnosticRelatedInformation {
        location: Location::new(uri, range(&index, related.range, encoding)),
        message: related.message.clone(),
    })
}

/// Builds the quick fixes that intersect a request range.
///
/// A suggestion is kept only when every file edit can be mapped; a partial fix
/// would silently change only part of what the compiler proposed.
pub(crate) fn code_actions(
    vfs: &Vfs,
    file: FileId,
    request: TextRange,
    encoding: PositionEncoding,
    diagnostics: &[Diagnostic],
) -> Vec<CodeAction> {
    let mut actions = Vec::new();
    for entry in diagnostics {
        if entry.range.start > request.end || request.start > entry.range.end {
            continue;
        }
        let Some(converted) = diagnostic(vfs, file, encoding, entry) else {
            continue;
        };
        for suggestion in &entry.suggestions {
            let Some(edit) = workspace_edit(vfs, encoding, suggestion) else {
                continue;
            };
            let title = if suggestion.message.is_empty() {
                format!("Fix: {}", entry.message)
            } else {
                suggestion.message.clone()
            };
            actions.push(CodeAction {
                title,
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![converted.clone()]),
                edit: Some(edit),
                command: None,
                is_preferred: Some(suggestion.applicability == Applicability::MachineApplicable),
                disabled: None,
                data: None,
            });
        }
    }
    actions
}

fn workspace_edit(
    vfs: &Vfs,
    encoding: PositionEncoding,
    suggestion: &seal_ide::Suggestion,
) -> Option<WorkspaceEdit> {
    let mut by_file: BTreeMap<FileId, Vec<TextEdit>> = BTreeMap::new();
    for edit in &suggestion.edits {
        let index = vfs.line_index(edit.file)?;
        by_file.entry(edit.file).or_default().push(TextEdit {
            range: range(&index, edit.range, encoding),
            new_text: edit.text.clone(),
        });
    }
    if by_file.is_empty() {
        return None;
    }
    let mut edits = Vec::with_capacity(by_file.len());
    for (file, file_edits) in by_file {
        let path = vfs.path(file)?;
        let uri = Uri::from_str(&path.to_uri()?).ok()?;
        edits.push(TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier {
                uri,
                version: vfs.overlay_version(file),
            },
            edits: file_edits.into_iter().map(OneOf::Left).collect(),
        });
    }
    Some(WorkspaceEdit {
        changes: None,
        document_changes: Some(DocumentChanges::Edits(edits)),
        change_annotations: None,
    })
}

/// Maps an editor-neutral symbol kind to its protocol value.
pub(crate) fn symbol_kind(kind: SymbolKind) -> LspSymbolKind {
    match kind {
        SymbolKind::Module => LspSymbolKind::NAMESPACE,
        SymbolKind::Function => LspSymbolKind::FUNCTION,
        SymbolKind::Constant => LspSymbolKind::CONSTANT,
        SymbolKind::Struct => LspSymbolKind::STRUCT,
        SymbolKind::Enum => LspSymbolKind::ENUM,
        SymbolKind::Interface => LspSymbolKind::INTERFACE,
        SymbolKind::TypeAlias => LspSymbolKind::TYPE_PARAMETER,
        SymbolKind::Macro => LspSymbolKind::OBJECT,
        SymbolKind::Other => LspSymbolKind::OBJECT,
    }
}

/// Maps a severity to its protocol value.
pub(crate) fn severity(severity: Severity) -> DiagnosticSeverity {
    match severity {
        Severity::Error => DiagnosticSeverity::ERROR,
        Severity::Warning => DiagnosticSeverity::WARNING,
        Severity::Information => DiagnosticSeverity::INFORMATION,
        Severity::Hint => DiagnosticSeverity::HINT,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::{DiagnosticSeverity, DocumentChanges, OneOf, SymbolKind as LspSymbolKind};
    use seal_ide::{
        Applicability, Diagnostic, DiagnosticTag, DocumentSymbol, RelatedDiagnostic, Severity,
        Suggestion, SuggestionEdit, SymbolKind,
    };
    use seal_vfs::{
        Change, ChangeBatch, FileId, LineIndex, PositionEncoding, TextRange, Vfs, VfsPath,
    };

    use super::{code_actions, diagnostic, document_symbol, symbol_kind};

    fn index(text: &str) -> LineIndex {
        LineIndex::new(Arc::from(text)).expect("index")
    }

    fn file(text: &str) -> (Arc<Vfs>, FileId) {
        let vfs = Vfs::new();
        let path = VfsPath::parse("/ws/main.sl").expect("path");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(text),
            version: 1,
        });
        let change = vfs.apply(&batch);
        let file = change.vfs.file_id(&path).expect("file");
        (change.vfs, file)
    }

    #[test]
    fn byte_offsets_become_utf16_positions() {
        let index = index("a\u{1f600}b\nnext");
        let symbol = DocumentSymbol {
            name: "s".to_owned(),
            detail: None,
            kind: SymbolKind::Struct,
            range: TextRange::new(0, 6),
            selection_range: TextRange::new(5, 6),
            children: Vec::new(),
        };
        let converted = document_symbol(&index, PositionEncoding::Utf16, &symbol);
        assert_eq!(converted.range.start, lsp_types::Position::new(0, 0));
        assert_eq!(converted.range.end, lsp_types::Position::new(0, 4));
        assert_eq!(
            converted.selection_range.start,
            lsp_types::Position::new(0, 3)
        );
    }

    #[test]
    fn symbol_kinds_have_protocol_values() {
        assert_eq!(symbol_kind(SymbolKind::Function), LspSymbolKind::FUNCTION);
        assert_eq!(symbol_kind(SymbolKind::Enum), LspSymbolKind::ENUM);
        assert_eq!(symbol_kind(SymbolKind::Other), LspSymbolKind::OBJECT);
    }

    #[test]
    fn severity_maps_to_the_protocol_scale() {
        assert_eq!(
            super::severity(seal_ide::Severity::Error),
            DiagnosticSeverity::ERROR
        );
    }

    #[test]
    fn rich_fields_become_related_information_tags_and_data() {
        let (vfs, file) = file("use first::Thing;\nfunc main() {}\n");
        let source = Diagnostic {
            severity: Severity::Warning,
            code: Some("E2083".to_owned()),
            lint: Some("deprecated".to_owned()),
            message: "the name is deprecated".to_owned(),
            range: TextRange::new(0, 15),
            related: vec![RelatedDiagnostic {
                file,
                range: TextRange::new(4, 9),
                message: "first defined here".to_owned(),
            }],
            notes: vec!["a note".to_owned()],
            helps: vec!["a help".to_owned()],
            suggestions: vec![Suggestion {
                message: "remove the import".to_owned(),
                applicability: Applicability::MachineApplicable,
                edits: vec![SuggestionEdit {
                    file,
                    range: TextRange::new(0, 16),
                    text: String::new(),
                }],
            }],
            tags: vec![DiagnosticTag::Deprecated, DiagnosticTag::Unnecessary],
            expansion: None,
        };
        let converted = diagnostic(&vfs, file, PositionEncoding::Utf8, &source)
            .expect("the file has a line index");
        assert!(converted.message.ends_with("a note\n\na help"));
        let related = converted.related_information.expect("related information");
        assert_eq!(related.len(), 1);
        assert_eq!(related[0].message, "first defined here");
        assert_eq!(related[0].location.range.start.character, 4);
        assert_eq!(
            converted.tags,
            Some(vec![
                lsp_types::DiagnosticTag::DEPRECATED,
                lsp_types::DiagnosticTag::UNNECESSARY
            ])
        );
        assert_eq!(converted.data, Some(serde_json::json!({"code": "E2083"})));

        let actions = code_actions(
            &vfs,
            file,
            TextRange::new(4, 5),
            PositionEncoding::Utf8,
            std::slice::from_ref(&source),
        );
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "remove the import");
        assert_eq!(actions[0].kind, Some(lsp_types::CodeActionKind::QUICKFIX));
        assert_eq!(actions[0].is_preferred, Some(true));
        let Some(DocumentChanges::Edits(edits)) = actions[0]
            .edit
            .as_ref()
            .and_then(|edit| edit.document_changes.as_ref())
        else {
            panic!("the action edits the file");
        };
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].text_document.version, Some(1));
        assert!(matches!(edits[0].edits[0], OneOf::Left(_)));
    }
}
