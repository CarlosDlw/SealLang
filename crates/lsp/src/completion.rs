//! Protocol conversion for completion and its resolve request.
//!
//! The module also owns the revision-bound result cache: the editor-neutral
//! list is expensive to compute, and repeating a request at the same position
//! on the same revision must not lower the package again.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use lsp_types::{
    ClientCapabilities, CompletionItem as LspCompletionItem, CompletionItemKind,
    CompletionItemLabelDetails, CompletionList, CompletionTextEdit, Documentation,
    InsertTextFormat, MarkupContent, MarkupKind, TextEdit,
};
use seal_ide::{
    CompletionInsert, CompletionItem, CompletionKind, CompletionOptions, CompletionResult,
    CompletionTarget,
};
use seal_vfs::{FileId, LineIndex, PositionEncoding, TextRange};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::budget::{
    Budget, COMPLETION_DOCS_MAX_BYTES, COMPLETION_LABEL_MAX_BYTES, COMPLETION_TOTAL_MAX_BYTES,
    truncate_text,
};
use crate::convert;
use crate::freshness::FreshnessStamp;
use seal_metrics::{Counter, increment};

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
    /// Packs the presentation flags into the smallest cache-key form.
    pub(crate) fn presentation(self) -> u8 {
        u8::from(self.label_details)
            | (u8::from(self.markdown) << 1)
            | (u8::from(self.tags) << 2)
            | (u8::from(self.resolve) << 3)
    }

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

/// The most completion results the server keeps at once.
pub(crate) const MAX_COMPLETION_CACHE_ENTRIES: usize = 64;
/// The most bytes the cached results may occupy.
pub(crate) const MAX_COMPLETION_CACHE_BYTES: usize = 8 * 1024 * 1024;

/// Everything one cached result depends on.
///
/// The word range is not repeated: it is a function of the file text, which
/// the document and analysis stamp already pin down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CompletionKey {
    stamp: FreshnessStamp,
    offset: u32,
    options: CompletionOptions,
    presentation: u8,
}

impl CompletionKey {
    /// Builds the key of one request.
    pub(crate) fn new(
        stamp: FreshnessStamp,
        offset: u32,
        options: CompletionOptions,
        presentation: u8,
    ) -> Self {
        Self {
            stamp,
            offset,
            options,
            presentation,
        }
    }
}

/// One prepared completion list and the metadata the dispatcher reports.
pub(crate) struct PreparedCompletion {
    /// The serialized `CompletionList` body, ready to embed in a response.
    pub(crate) body: Box<RawValue>,
    /// Number of items in the list.
    pub(crate) items: usize,
    /// Number of items carrying an auto-import edit.
    pub(crate) auto_imports: usize,
    /// Whether the list is partial.
    pub(crate) is_incomplete: bool,
    /// Accounted cache bytes.
    pub(crate) bytes: usize,
}

/// One cached result and its accounted size.
struct CacheEntry {
    result: Arc<PreparedCompletion>,
    bytes: usize,
}

/// The counters `seal/status` reports for the completion cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CompletionCacheStats {
    /// How many results are cached.
    pub(crate) entries: usize,
    /// How many bytes the results occupy.
    pub(crate) bytes: usize,
    /// How many requests were answered from the cache.
    pub(crate) hits: u64,
}

/// The revision- and option-bound completion cache.
///
/// Insertion order is the eviction order; a hit moves the key to the back, so
/// the position the editor keeps asking about survives a stream of others.
#[derive(Default)]
pub(crate) struct CompletionCache {
    entries: HashMap<CompletionKey, CacheEntry>,
    order: VecDeque<CompletionKey>,
    bytes: usize,
    hits: u64,
}

impl CompletionCache {
    /// Returns the cached result for exactly this key.
    pub(crate) fn get(&mut self, key: &CompletionKey) -> Option<Arc<PreparedCompletion>> {
        let entry = self.entries.get(key)?;
        let result = Arc::clone(&entry.result);
        self.order.retain(|cached| cached != key);
        self.order.push_back(*key);
        self.hits += 1;
        Some(result)
    }

    /// Stores one prepared result, dropping any older entry for the same key.
    pub(crate) fn insert(&mut self, key: CompletionKey, result: Arc<PreparedCompletion>) {
        self.remove(&key);
        let bytes = result.bytes;
        self.bytes += bytes;
        self.entries.insert(key, CacheEntry { result, bytes });
        self.order.push_back(key);
        self.evict();
    }

    /// Drops one key's cached result.
    fn remove(&mut self, key: &CompletionKey) {
        if let Some(entry) = self.entries.remove(key) {
            self.bytes -= entry.bytes;
        }
        self.order.retain(|cached| cached != key);
    }

    /// Drops every cached result of one file.
    pub(crate) fn remove_file(&mut self, file: FileId) {
        let keys: Vec<CompletionKey> = self
            .entries
            .keys()
            .filter(|key| key.stamp.document.file == file)
            .copied()
            .collect();
        for key in keys {
            self.remove(&key);
        }
    }

    /// Drops every cached result.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }

    /// Returns the size and hit counters.
    pub(crate) fn stats(&self) -> CompletionCacheStats {
        CompletionCacheStats {
            entries: self.entries.len(),
            bytes: self.bytes,
            hits: self.hits,
        }
    }

    /// Evicts the least recently used results until both limits hold.
    fn evict(&mut self) {
        while self.entries.len() > MAX_COMPLETION_CACHE_ENTRIES
            || self.bytes > MAX_COMPLETION_CACHE_BYTES
        {
            let Some(key) = self.order.pop_front() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&key) {
                self.bytes -= entry.bytes;
            }
        }
    }
}

/// Converts and serializes one completion result under the payload caps.
///
/// The returned raw body is shared by the response and the cache, so a cache
/// hit copies the already serialized bytes instead of converting again.
pub(crate) fn prepare_response(
    index: &LineIndex,
    encoding: PositionEncoding,
    client: CompletionClient,
    result: &CompletionResult,
) -> Result<PreparedCompletion, serde_json::Error> {
    let _serialization = seal_metrics::Timer::start(seal_metrics::Stage::Serialization);
    let mut budget = Budget::new(COMPLETION_TOTAL_MAX_BYTES, usize::MAX);
    let mut truncated = false;
    let mut items = Vec::new();
    for item in &result.items {
        seal_cancel::checkpoint();
        let (converted, item_truncated, bytes) =
            convert_item(index, encoding, client, item, &mut budget);
        truncated |= item_truncated;
        if bytes.is_none() {
            break;
        }
        let Some(converted) = converted else {
            break;
        };
        items.push(converted);
    }
    let auto_imports = items
        .iter()
        .filter(|item| item.additional_text_edits.is_some())
        .count();
    let mut list = CompletionList {
        is_incomplete: result.is_incomplete || truncated,
        items,
    };
    let raw = loop {
        seal_cancel::checkpoint();
        let raw = serde_json::value::to_raw_value(&list)?;
        if raw.get().len() <= COMPLETION_TOTAL_MAX_BYTES || list.items.is_empty() {
            break raw;
        }
        truncated = true;
        let len = raw.get().len();
        let count = list.items.len();
        let excess = len - COMPLETION_TOTAL_MAX_BYTES;
        let average = (len / count.max(1)).max(1);
        let drop = (excess / average).max(1).min(count);
        list.items.truncate(count - drop);
        list.is_incomplete = true;
    };
    if truncated || result.is_incomplete {
        increment(Counter::CompletionTruncations);
    }
    let bytes = raw.get().len() + 64;
    Ok(PreparedCompletion {
        items: list.items.len(),
        auto_imports,
        is_incomplete: list.is_incomplete,
        bytes,
        body: raw,
    })
}

/// Returns a prepared empty completion list for the common empty answer.
pub(crate) fn empty_response() -> PreparedCompletion {
    let raw = serde_json::value::to_raw_value(&CompletionList {
        is_incomplete: false,
        items: Vec::new(),
    })
    .unwrap_or_else(|_| {
        RawValue::from_string("{\"isIncomplete\":false,\"items\":[]}".to_owned())
            .expect("the literal is valid JSON")
    });
    PreparedCompletion {
        bytes: raw.get().len() + 64,
        body: raw,
        items: 0,
        auto_imports: 0,
        is_incomplete: false,
    }
}

/// Converts one item within the shared budget.
///
/// Returns the item, whether any field was shortened, and the accounted bytes;
/// `None` bytes means the budget rejected the item.
fn convert_item(
    index: &LineIndex,
    encoding: PositionEncoding,
    client: CompletionClient,
    item: &CompletionItem,
    budget: &mut Budget,
) -> (Option<LspCompletionItem>, bool, Option<usize>) {
    let (label, label_truncated) = truncate_text(&item.label, COMPLETION_LABEL_MAX_BYTES, "…");
    let detail_text = detail(item, client);
    let (detail_text, detail_truncated) = match detail_text {
        Some(text) => {
            let (bounded, shortened) = truncate_text(&text, COMPLETION_LABEL_MAX_BYTES * 4, "…");
            (Some(bounded), shortened)
        }
        None => (None, false),
    };
    let (documentation_value, docs_truncated) = match &item.documentation {
        Some(docs) => {
            let (documentation, shortened) = documentation_bounded(client, docs);
            (Some(documentation), shortened)
        }
        None => (None, false),
    };
    let mut bytes = label.len()
        + detail_text.as_ref().map_or(0, String::len)
        + item.sort_text.len()
        + item.filter_text.len()
        + item.insert.text().len()
        + item
            .additional_edits
            .iter()
            .map(|edit| edit.text.len() + 64)
            .sum::<usize>()
        + item.label_detail.as_ref().map_or(0, |label| {
            label.detail.as_ref().map_or(0, String::len)
                + label.description.as_ref().map_or(0, String::len)
        })
        + item.target.as_ref().map_or(0, |target| target.path.len())
        + documentation_value.as_ref().map_or(0, |value| match value {
            Documentation::MarkupContent(content) => content.value.len(),
            Documentation::String(text) => text.len(),
        })
        + 192;
    // JSON escaping can expand strings; account a bounded margin.
    bytes = bytes.saturating_add(bytes / 8);
    if !budget.take(bytes) {
        budget.mark_omitted();
        return (None, true, None);
    }
    let converted = {
        #[allow(deprecated)]
        LspCompletionItem {
            label,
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
            detail: detail_text,
            documentation: documentation_value,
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
    };
    let truncated = label_truncated || detail_truncated || docs_truncated;
    (Some(converted), truncated, Some(bytes))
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
///
/// Returns whether the documentation was shortened by the docs cap.
pub(crate) fn apply_docs(
    client: CompletionClient,
    item: &mut LspCompletionItem,
    docs: Option<String>,
) -> bool {
    if let Some(docs) = docs {
        let (documentation, truncated) = documentation_bounded(client, &docs);
        item.documentation = Some(documentation);
        if truncated {
            increment(Counter::CompletionTruncations);
        }
        return truncated;
    }
    false
}

/// Renders documentation in the client's preferred format within the cap.
fn documentation_bounded(client: CompletionClient, docs: &str) -> (Documentation, bool) {
    let (bounded, truncated) = truncate_text(docs, COMPLETION_DOCS_MAX_BYTES, "…");
    if client.markdown {
        (
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: bounded,
            }),
            truncated,
        )
    } else {
        (
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::PlainText,
                value: plaintext(&bounded),
            }),
            truncated,
        )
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
        seal_cancel::checkpoint();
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
        CompletionItemCapabilityResolveSupport, CompletionItemKind, MarkupKind,
        TextDocumentClientCapabilities,
    };

    use std::sync::Arc;

    use seal_ide::{
        CompletionInsert, CompletionItem, CompletionKind, CompletionOptions, CompletionOrigin,
        CompletionResult,
    };
    use seal_vfs::{
        Change, ChangeBatch, FileId, LineIndex, PositionEncoding, TextRange, Vfs, VfsPath,
    };

    use super::{
        COMPLETION_DOCS_MAX_BYTES, COMPLETION_LABEL_MAX_BYTES, COMPLETION_TOTAL_MAX_BYTES,
        CompletionCache, CompletionCacheStats, CompletionClient, CompletionKey,
        MAX_COMPLETION_CACHE_BYTES, MAX_COMPLETION_CACHE_ENTRIES, kind, plaintext,
        prepare_response,
    };
    use crate::freshness::{DocumentStamp, FreshnessStamp};
    use seal_ide::AnalysisStamp;

    fn files(count: usize) -> Vec<FileId> {
        let vfs = Vfs::new();
        let mut batch = ChangeBatch::new();
        let paths: Vec<VfsPath> = (0..count)
            .map(|index| VfsPath::parse(format!("/ws/file{index}.sl")).expect("the path parses"))
            .collect();
        for path in &paths {
            batch.push(Change::SetOverlay {
                path: path.clone(),
                text: Arc::from("func main() {}\n"),
                version: 1,
            });
        }
        let change = vfs.apply(&batch);
        paths
            .iter()
            .map(|path| change.vfs.file_id(path).expect("the path is registered"))
            .collect()
    }

    fn key(file: FileId, revision: u64, offset: u32) -> CompletionKey {
        let stamp = FreshnessStamp {
            document: DocumentStamp::new(file, Some(1), Some("func main() {}\n"), 1),
            analysis: AnalysisStamp {
                revision,
                project_generation: 0,
                view_generation: 0,
                view: 0,
            },
            checker_epoch: 0,
        };
        CompletionKey::new(stamp, offset, CompletionOptions::default(), 0)
    }

    fn result(payload: usize) -> Arc<super::PreparedCompletion> {
        let body = serde_json::value::to_raw_value(&serde_json::json!({
            "isIncomplete": false,
            "items": [{"label": "x", "detail": "x".repeat(payload)}],
        }))
        .expect("the test body serializes");
        let bytes = body.get().len() + 64;
        Arc::new(super::PreparedCompletion {
            body,
            items: 1,
            auto_imports: 0,
            is_incomplete: false,
            bytes,
        })
    }

    #[test]
    fn a_constant_and_a_method_keep_their_protocol_kinds() {
        assert_eq!(
            kind(CompletionKind::Constant),
            CompletionItemKind::CONSTANT,
            "a free constant and an associated one share the completion kind"
        );
        assert_eq!(
            kind(CompletionKind::Method),
            CompletionItemKind::FUNCTION,
            "a method is offered as a function"
        );
    }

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

    #[test]
    fn oversized_labels_docs_and_totals_are_bounded() {
        let index = LineIndex::new(Arc::from("func main() {}\n")).expect("the index builds");
        let client = CompletionClient::default();
        let item = |index: usize| CompletionItem {
            label: format!("item{index}_{}", "l".repeat(4_000)),
            kind: CompletionKind::Function,
            detail: Some("detail".to_owned()),
            label_detail: None,
            documentation: Some(format!("docs {index} {}", "d".repeat(40_000))),
            insert: CompletionInsert::Text("x".repeat(50_000)),
            replace: TextRange::new(0, 1),
            sort_text: "0".to_owned(),
            filter_text: "item".to_owned(),
            deprecated: false,
            additional_edits: Vec::new(),
            target: None,
            origin: CompletionOrigin::CurrentFile,
        };
        let result = CompletionResult {
            items: (0..100).map(item).collect(),
            is_incomplete: false,
        };
        let prepared =
            prepare_response(&index, PositionEncoding::Utf8, client, &result).expect("prepared");
        assert!(prepared.is_incomplete);
        assert!(prepared.items < result.items.len());
        assert!(prepared.body.get().len() <= COMPLETION_TOTAL_MAX_BYTES);
        let parsed: serde_json::Value =
            serde_json::from_str(prepared.body.get()).expect("valid JSON");
        let items = parsed["items"].as_array().expect("items");
        assert_eq!(items.len(), prepared.items);
        let label = items[0]["label"].as_str().expect("label");
        assert!(label.len() <= COMPLETION_LABEL_MAX_BYTES);
        let docs = items[0]["documentation"]["value"].as_str().expect("docs");
        assert!(docs.len() <= COMPLETION_DOCS_MAX_BYTES);
        assert!(docs.ends_with('…'));
    }

    #[test]
    fn a_hit_requires_the_exact_revision_offset_options_and_presentation() {
        let files = files(1);
        let file = files[0];
        let mut cache = CompletionCache::default();
        assert!(cache.get(&key(file, 3, 2)).is_none());
        cache.insert(key(file, 3, 2), result(0));
        assert!(cache.get(&key(file, 3, 2)).is_some());
        assert_eq!(cache.stats().hits, 1);
        assert!(
            cache.get(&key(file, 4, 2)).is_none(),
            "a new revision misses"
        );
        assert!(cache.get(&key(file, 3, 3)).is_none(), "a new offset misses");
        let mut other_options = key(file, 3, 2);
        other_options.options = CompletionOptions {
            snippets: false,
            ..CompletionOptions::default()
        };
        assert!(
            cache.get(&other_options).is_none(),
            "a new option set misses"
        );
        let mut other_client = key(file, 3, 2);
        other_client.presentation = 1;
        assert!(
            cache.get(&other_client).is_none(),
            "a new presentation misses"
        );
        assert_eq!(cache.stats().hits, 1, "only a hit is counted");
    }

    #[test]
    fn a_repeated_key_replaces_its_old_result() {
        let files = files(1);
        let file = files[0];
        let mut cache = CompletionCache::default();
        cache.insert(key(file, 1, 0), result(0));
        cache.insert(key(file, 2, 0), result(1));
        assert_eq!(cache.stats().entries, 2);
        cache.insert(key(file, 2, 0), result(2));
        assert_eq!(cache.stats().entries, 2, "the key is replaced, not added");
    }

    #[test]
    fn removing_a_file_and_clearing_release_the_bytes() {
        let files = files(2);
        let mut cache = CompletionCache::default();
        cache.insert(key(files[0], 1, 0), result(0));
        cache.insert(key(files[1], 1, 0), result(0));
        assert!(cache.stats().bytes > 0);
        cache.remove_file(files[0]);
        assert_eq!(cache.stats().entries, 1);
        cache.clear();
        assert_eq!(cache.stats(), CompletionCacheStats::default());
    }

    #[test]
    fn the_entry_cap_evicts_the_least_recently_used() {
        let files = files(1);
        let file = files[0];
        let mut cache = CompletionCache::default();
        for offset in 0..MAX_COMPLETION_CACHE_ENTRIES {
            cache.insert(key(file, 1, offset as u32), result(0));
        }
        let first = key(file, 1, 0);
        assert!(cache.get(&first).is_some(), "the first entry is cached");
        cache.insert(key(file, 1, MAX_COMPLETION_CACHE_ENTRIES as u32), result(0));
        assert_eq!(cache.stats().entries, MAX_COMPLETION_CACHE_ENTRIES);
        assert!(
            cache.get(&first).is_some(),
            "a recently used entry is not the first eviction"
        );
        assert!(
            cache.get(&key(file, 1, 1)).is_none(),
            "the oldest untouched entry is evicted"
        );
    }

    #[test]
    fn the_byte_cap_evicts_in_insertion_order() {
        let files = files(3);
        let payload = MAX_COMPLETION_CACHE_BYTES / 2;
        let mut cache = CompletionCache::default();
        for file in &files {
            cache.insert(key(*file, 1, 0), result(payload));
        }
        let stats = cache.stats();
        assert!(stats.bytes <= MAX_COMPLETION_CACHE_BYTES, "{stats:?}");
        assert!(stats.entries < files.len(), "{stats:?}");
        assert!(
            cache.get(&key(files[0], 1, 0)).is_none(),
            "the oldest entry is evicted first"
        );
        assert!(cache.get(&key(files[2], 1, 0)).is_some());
    }
}
