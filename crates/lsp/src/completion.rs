//! Protocol conversion for completion.

use lsp_types::{
    ClientCapabilities, CompletionItem as LspCompletionItem, CompletionItemKind,
    CompletionItemLabelDetails, CompletionList, CompletionTextEdit, Documentation,
    InsertTextFormat, MarkupContent, MarkupKind, TextEdit,
};
use seal_ide::{CompletionInsert, CompletionItem, CompletionKind, CompletionResult};
use seal_vfs::{LineIndex, PositionEncoding};

use crate::convert;

/// The completion capabilities the client advertised.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CompletionClient {
    /// Whether the client accepts snippet text.
    pub(crate) snippets: bool,
    /// Whether the client renders label details.
    pub(crate) label_details: bool,
    /// Whether the client accepts Markdown documentation.
    pub(crate) markdown: bool,
    /// Whether the client accepts deprecation tags.
    pub(crate) tags: bool,
}

impl CompletionClient {
    /// Reads the completion capabilities of a client.
    pub(crate) fn from_capabilities(capabilities: &ClientCapabilities) -> Self {
        let Some(item) = capabilities
            .text_document
            .as_ref()
            .and_then(|document| document.completion.as_ref())
            .and_then(|completion| completion.completion_item.as_ref())
        else {
            return Self::default();
        };
        let markdown = item
            .documentation_format
            .as_ref()
            .is_none_or(|formats| formats.contains(&MarkupKind::Markdown));
        Self {
            snippets: item.snippet_support.unwrap_or(false),
            label_details: item.label_details_support.unwrap_or(false),
            markdown,
            tags: item.tag_support.is_some(),
        }
    }
}

/// Converts one completion result into the protocol list.
pub(crate) fn response(
    index: &LineIndex,
    encoding: PositionEncoding,
    client: CompletionClient,
    result: &CompletionResult,
) -> CompletionList {
    CompletionList {
        is_incomplete: result.is_incomplete,
        items: result
            .items
            .iter()
            .map(|item| convert_item(index, encoding, client, item))
            .collect(),
    }
}

/// Converts one item.
fn convert_item(
    index: &LineIndex,
    encoding: PositionEncoding,
    client: CompletionClient,
    item: &CompletionItem,
) -> LspCompletionItem {
    #[allow(deprecated)]
    LspCompletionItem {
        label: item.label.clone(),
        label_details: if client.label_details {
            item.label_detail
                .as_ref()
                .map(|detail| CompletionItemLabelDetails {
                    detail: detail.detail.clone(),
                    description: detail.description.clone(),
                })
        } else {
            None
        },
        kind: Some(kind(item.kind)),
        detail: detail(item, client),
        documentation: item.documentation.as_ref().map(|docs| {
            Documentation::MarkupContent(MarkupContent {
                kind: if client.markdown {
                    MarkupKind::Markdown
                } else {
                    MarkupKind::PlainText
                },
                value: docs.clone(),
            })
        }),
        deprecated: item.deprecated.then_some(true),
        preselect: None,
        sort_text: Some(item.sort_text.clone()),
        filter_text: Some(item.filter_text.clone()),
        insert_text: None,
        insert_text_format: Some(match item.insert {
            CompletionInsert::Text(_) => InsertTextFormat::PLAIN_TEXT,
            CompletionInsert::Snippet(_) => InsertTextFormat::SNIPPET,
        }),
        insert_text_mode: None,
        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
            range: convert::range(index, item.replace, encoding),
            new_text: item.insert.text().to_owned(),
        })),
        additional_text_edits: (!item.additional_edits.is_empty()).then(|| {
            item.additional_edits
                .iter()
                .map(|edit| TextEdit {
                    range: convert::range(index, edit.range, encoding),
                    new_text: edit.text.clone(),
                })
                .collect()
        }),
        command: None,
        commit_characters: None,
        data: None,
        tags: if client.tags && item.deprecated {
            Some(vec![lsp_types::CompletionItemTag::DEPRECATED])
        } else {
            None
        },
    }
}

/// Folds the description into `detail` when the client has no label details.
fn detail(item: &CompletionItem, client: CompletionClient) -> Option<String> {
    if client.label_details {
        return item.detail.clone();
    }
    let description = item
        .label_detail
        .as_ref()
        .and_then(|detail| detail.description.as_deref());
    match (item.detail.as_deref(), description) {
        (Some(detail), Some(description)) => Some(format!("{detail} — {description}")),
        (Some(detail), None) => Some(detail.to_owned()),
        (None, Some(description)) => Some(description.to_owned()),
        (None, None) => None,
    }
}

/// Maps the editor-neutral kind to the protocol kind.
fn kind(kind: CompletionKind) -> CompletionItemKind {
    match kind {
        CompletionKind::Function | CompletionKind::Method | CompletionKind::Builtin => {
            CompletionItemKind::FUNCTION
        }
        CompletionKind::Field | CompletionKind::Variable => CompletionItemKind::VARIABLE,
        CompletionKind::Struct | CompletionKind::Union | CompletionKind::TypeAlias => {
            CompletionItemKind::STRUCT
        }
        CompletionKind::Enum => CompletionItemKind::ENUM,
        CompletionKind::Variant => CompletionItemKind::ENUM_MEMBER,
        CompletionKind::Trait => CompletionItemKind::INTERFACE,
        CompletionKind::Module => CompletionItemKind::MODULE,
        CompletionKind::Constant => CompletionItemKind::CONSTANT,
        CompletionKind::Static => CompletionItemKind::VARIABLE,
        CompletionKind::OpaqueType => CompletionItemKind::STRUCT,
        CompletionKind::TypeParameter => CompletionItemKind::TYPE_PARAMETER,
        CompletionKind::Macro => CompletionItemKind::FUNCTION,
        CompletionKind::Keyword => CompletionItemKind::KEYWORD,
        CompletionKind::Snippet => CompletionItemKind::SNIPPET,
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::{
        ClientCapabilities, CompletionClientCapabilities, CompletionItemCapability, MarkupKind,
        TextDocumentClientCapabilities,
    };

    use super::CompletionClient;

    #[test]
    fn a_client_without_completion_support_gets_no_optional_fields() {
        let client = CompletionClient::from_capabilities(&ClientCapabilities::default());
        assert_eq!(client, CompletionClient::default());
    }

    #[test]
    fn snippet_label_and_markdown_support_are_read() {
        let capabilities = ClientCapabilities {
            text_document: Some(TextDocumentClientCapabilities {
                completion: Some(CompletionClientCapabilities {
                    completion_item: Some(CompletionItemCapability {
                        snippet_support: Some(true),
                        label_details_support: Some(true),
                        documentation_format: Some(vec![MarkupKind::Markdown]),
                        ..CompletionItemCapability::default()
                    }),
                    ..CompletionClientCapabilities::default()
                }),
                ..TextDocumentClientCapabilities::default()
            }),
            ..ClientCapabilities::default()
        };
        let client = CompletionClient::from_capabilities(&capabilities);
        assert!(client.snippets);
        assert!(client.label_details);
        assert!(client.markdown);
    }
}
