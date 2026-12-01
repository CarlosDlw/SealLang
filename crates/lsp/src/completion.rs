//! Protocol conversion for completion and its resolve request.

use lsp_types::{
    ClientCapabilities, CompletionItem as LspCompletionItem, CompletionItemKind,
    CompletionItemLabelDetails, CompletionList, CompletionTextEdit, Documentation,
    InsertTextFormat, MarkupContent, MarkupKind, TextEdit,
};
use seal_ide::{
    CompletionInsert, CompletionItem, CompletionKind, CompletionResult, CompletionTarget,
};
use seal_vfs::{LineIndex, PositionEncoding, TextRange};
use serde::{Deserialize, Serialize};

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
    /// Whether the client resolves documentation through `completionItem/resolve`.
    pub(crate) resolve: bool,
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
        let resolve = item.resolve_support.as_ref().is_some_and(|support| {
            support
                .properties
                .iter()
                .any(|property| property == "documentation")
        });
        Self {
            snippets: item.snippet_support.unwrap_or(false),
            label_details: item.label_details_support.unwrap_or(false),
            markdown,
            tags: item.tag_support.is_some(),
            resolve,
        }
    }
}

/// The server-owned `data` payload of a declaration-backed item.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct TargetData {
    v: u8,
    path: String,
    start: u32,
    end: u32,
}

/// The `data` version this server writes and accepts.
const DATA_VERSION: u8 = 1;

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
        documentation: item
            .documentation
            .as_ref()
            .map(|docs| documentation(client, docs)),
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
        data: resolve_data(item, client),
        tags: if client.tags && item.deprecated {
            Some(vec![lsp_types::CompletionItemTag::DEPRECATED])
        } else {
            None
        },
    }
}

/// Returns the `data` payload when the client can resolve the item.
fn resolve_data(item: &CompletionItem, client: CompletionClient) -> Option<serde_json::Value> {
    if !client.resolve {
        return None;
    }
    let target = item.target.as_ref()?;
    serde_json::to_value(TargetData {
        v: DATA_VERSION,
        path: target.path.clone(),
        start: target.range.start,
        end: target.range.end,
    })
    .ok()
}

/// Reads the resolve target out of an item the client sent back.
///
/// An unknown version, a missing field, or a malformed range answers `None`;
/// the caller returns the item unchanged.
pub(crate) fn target(item: &LspCompletionItem) -> Option<CompletionTarget> {
    let data = item.data.clone()?;
    let data: TargetData = serde_json::from_value(data).ok()?;
    if data.v != DATA_VERSION || data.end < data.start {
        return None;
    }
    Some(CompletionTarget {
        path: data.path,
        range: TextRange::new(data.start, data.end),
    })
}

/// Adds resolved documentation to an item the client sent back.
pub(crate) fn apply_docs(
    client: CompletionClient,
    item: &mut LspCompletionItem,
    docs: Option<String>,
) {
    if let Some(docs) = docs {
        item.documentation = Some(documentation(client, &docs));
    }
}

/// Renders documentation in the client's preferred format.
fn documentation(client: CompletionClient, docs: &str) -> Documentation {
    if client.markdown {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: docs.to_owned(),
        })
    } else {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::PlainText,
            value: plaintext(docs),
        })
    }
}

/// Renders Markdown docs as readable plain text.
///
/// Fence markers are dropped, headings lose their `#` prefix, emphasis markers
/// and inline code backticks are removed, and a Markdown link keeps its text.
/// The input is the shared renderer's output, already capped and sanitized.
pub(crate) fn plaintext(markdown: &str) -> String {
    let mut output = String::with_capacity(markdown.len());
    for (index, line) in markdown.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            continue;
        }
        let mut line = trimmed;
        if let Some(rest) = heading_prefix(line) {
            line = rest;
        }
        let line = line.strip_prefix("> ").unwrap_or(line);
        if index > 0 {
            output.push('\n');
        }
        strip_inline(line, &mut output);
    }
    while output.ends_with('\n') {
        output.pop();
    }
    output
}

/// Returns the text after a Markdown heading prefix.
fn heading_prefix(line: &str) -> Option<&str> {
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &line[hashes..];
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    Some(rest)
}

/// Removes inline code, emphasis markers, and links from one line.
fn strip_inline(line: &str, output: &mut String) {
    let mut rest = line;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("![") {
            // An image keeps its alt text, not its target.
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix('[')
            && let Some((text, after)) = split_link(after)
        {
            output.push_str(text);
            rest = after;
            continue;
        }
        for marker in ["**", "__", "~~", "*", "`"] {
            if let Some(after) = rest.strip_prefix(marker) {
                rest = after;
                break;
            }
        }
        if rest.is_empty()
            || ["**", "__", "~~", "*", "`"]
                .iter()
                .any(|marker| rest.starts_with(marker))
        {
            continue;
        }
        let character = rest.chars().next().expect("the line is not empty");
        output.push(character);
        rest = &rest[character.len_utf8()..];
    }
}

/// Splits `text](target)` and returns the text plus the rest after the link.
fn split_link(line: &str) -> Option<(&str, &str)> {
    let close = line.find("](")?;
    let text = &line[..close];
    let after = &line[close + 2..];
    let end = after.find(')')?;
    Some((text, &after[end + 1..]))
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
        ClientCapabilities, CompletionClientCapabilities, CompletionItemCapability,
        CompletionItemCapabilityResolveSupport, MarkupKind, TextDocumentClientCapabilities,
    };

    use super::{CompletionClient, plaintext};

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
        assert!(!client.resolve);
    }

    #[test]
    fn resolve_support_requires_documentation_in_the_property_list() {
        let capabilities = |properties: Vec<&str>| ClientCapabilities {
            text_document: Some(TextDocumentClientCapabilities {
                completion: Some(CompletionClientCapabilities {
                    completion_item: Some(CompletionItemCapability {
                        resolve_support: Some(CompletionItemCapabilityResolveSupport {
                            properties: properties.into_iter().map(str::to_owned).collect(),
                        }),
                        ..CompletionItemCapability::default()
                    }),
                    ..CompletionClientCapabilities::default()
                }),
                ..TextDocumentClientCapabilities::default()
            }),
            ..ClientCapabilities::default()
        };
        assert!(CompletionClient::from_capabilities(&capabilities(vec!["documentation"])).resolve);
        assert!(!CompletionClient::from_capabilities(&capabilities(vec!["detail"])).resolve);
    }

    #[test]
    fn plaintext_drops_fences_emphasis_and_link_targets() {
        let markdown = "# Title\n\n```seal\nfunc value()\n```\n\nSome **bold** and *italic* `code` with [a link](https://example.com).";
        let text = plaintext(markdown);
        assert_eq!(
            text,
            "Title\n\nfunc value()\n\nSome bold and italic code with a link."
        );
        assert!(!text.contains("```"));
        assert!(!text.contains("**"));
        assert!(!text.contains("https://example.com"));
    }
}
