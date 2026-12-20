//! The semantic token legend, its fixed indices, and the delta cache.
//!
//! A client caches the legend for the session, so the order is part of the
//! protocol contract: a new type may only be appended, never inserted or
//! removed. The compiler crate produces editor-neutral kinds; this module maps
//! them to the positions the editor knows.
//!
//! The same module owns the per-file token cache and the edit computation. The
//! cache stores the flat `Vec<u32>` the client receives, so an edit is an index
//! into that array and no conversion is needed to apply it.

use std::collections::VecDeque;
use std::fmt::Write as _;

use lsp_types::{SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
use seal_ide::{SemanticToken, SemanticTokenKind};
use seal_vfs::{LineIndex, PositionEncoding};

use crate::budget::{SEMANTIC_TOKEN_MAX_BYTES, SEMANTIC_TOKEN_MAX_COUNT};
use crate::freshness::FreshnessStamp;

/// The token types, in legend order.
pub(crate) const TOKEN_TYPES: [&str; 18] = [
    "namespace",
    "type",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "function",
    "method",
    "macro",
    "keyword",
    "modifier",
    "comment",
    "string",
    "number",
    "operator",
    "decorator",
    "constParameter",
];

/// The token modifiers, in legend order.
///
/// The order matches the bit positions [`seal_ide::TokenModifiers`] assigns, so
/// the wire value is the bit set itself.
pub(crate) const TOKEN_MODIFIERS: [&str; 9] = [
    "declaration",
    "definition",
    "readonly",
    "static",
    "deprecated",
    "defaultLibrary",
    "unsafe",
    "documentation",
    "modification",
];

/// Builds the legend the server advertises in `initialize`.
pub(crate) fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TOKEN_TYPES
            .iter()
            .map(|name| SemanticTokenType::new(name))
            .collect(),
        token_modifiers: TOKEN_MODIFIERS
            .iter()
            .map(|name| SemanticTokenModifier::new(name))
            .collect(),
    }
}

/// Returns the legend index of a token type.
pub(crate) fn token_type(kind: SemanticTokenKind) -> u32 {
    let index = match kind {
        SemanticTokenKind::Namespace => 0,
        SemanticTokenKind::Type => 1,
        SemanticTokenKind::TypeParameter => 2,
        SemanticTokenKind::Parameter => 3,
        SemanticTokenKind::Variable => 4,
        SemanticTokenKind::Property => 5,
        SemanticTokenKind::EnumMember => 6,
        SemanticTokenKind::Function => 7,
        SemanticTokenKind::Method => 8,
        SemanticTokenKind::Macro => 9,
        SemanticTokenKind::Keyword => 10,
        SemanticTokenKind::Modifier => 11,
        SemanticTokenKind::Comment => 12,
        SemanticTokenKind::String => 13,
        SemanticTokenKind::Number => 14,
        SemanticTokenKind::Operator => 15,
        SemanticTokenKind::Decorator => 16,
        SemanticTokenKind::ConstParameter => 17,
    };
    debug_assert_eq!(
        TOKEN_TYPES[usize::try_from(index).expect("the legend is small")],
        token_type_name(kind)
    );
    index
}

/// Returns the legend spelling of a token type.
fn token_type_name(kind: SemanticTokenKind) -> &'static str {
    match kind {
        SemanticTokenKind::Namespace => "namespace",
        SemanticTokenKind::Type => "type",
        SemanticTokenKind::TypeParameter => "typeParameter",
        SemanticTokenKind::Parameter => "parameter",
        SemanticTokenKind::Variable => "variable",
        SemanticTokenKind::Property => "property",
        SemanticTokenKind::EnumMember => "enumMember",
        SemanticTokenKind::Function => "function",
        SemanticTokenKind::Method => "method",
        SemanticTokenKind::Macro => "macro",
        SemanticTokenKind::Keyword => "keyword",
        SemanticTokenKind::Modifier => "modifier",
        SemanticTokenKind::Comment => "comment",
        SemanticTokenKind::String => "string",
        SemanticTokenKind::Number => "number",
        SemanticTokenKind::Operator => "operator",
        SemanticTokenKind::Decorator => "decorator",
        SemanticTokenKind::ConstParameter => "constParameter",
    }
}

/// The most array bytes the server keeps across every cached file.
pub(crate) const MAX_TOKEN_CACHE_BYTES: usize = 4 * 1024 * 1024;

/// How many files that are no longer open may keep a token entry.
pub(crate) const MAX_CLOSED_TOKEN_FILES: usize = 16;

/// A wire-ready semantic-token array: five packed `u32` fields per token.
///
/// The cache and the prepared response path both keep this representation.
/// Serialization writes the flat array directly, so no intermediate
/// `Vec<SemanticToken>` or string-array conversion is needed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PackedTokens {
    data: Vec<u32>,
}

impl PackedTokens {
    /// Wraps an existing flat array.
    #[cfg(test)]
    pub(crate) fn from_data(data: Vec<u32>) -> Self {
        debug_assert_eq!(data.len() % TOKEN_FIELDS, 0, "a token is five fields");
        Self { data }
    }

    /// Returns the flat fields.
    pub(crate) fn data(&self) -> &[u32] {
        &self.data
    }

    /// Returns the number of wire tokens.
    #[cfg(test)]
    pub(crate) fn token_count(&self) -> usize {
        self.data.len() / TOKEN_FIELDS
    }

    /// Returns the stored array bytes.
    pub(crate) fn bytes(&self) -> usize {
        self.data.len() * std::mem::size_of::<u32>()
    }
}

/// Why a token array was rejected by a payload cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TokenCapExceeded {
    /// Tokens seen when the cap tripped.
    pub(crate) tokens: usize,
    /// Estimated wire bytes seen when the cap tripped.
    pub(crate) bytes: usize,
}

/// Packs semantic tokens directly into the wire representation under the caps.
///
/// Returns `Err` as soon as either the token count or the estimated wire
/// payload crosses its limit; the caller then answers with a controlled empty
/// token result carrying the request's stamp and result id.
pub(crate) fn pack_tokens(
    index: &LineIndex,
    encoding: PositionEncoding,
    tokens: &[SemanticToken],
) -> Result<PackedTokens, TokenCapExceeded> {
    pack_tokens_bounded(
        index,
        encoding,
        tokens,
        SEMANTIC_TOKEN_MAX_COUNT,
        SEMANTIC_TOKEN_MAX_BYTES,
    )
}

/// Packs tokens with explicit limits; tests use small values to hit the caps.
pub(crate) fn pack_tokens_bounded(
    index: &LineIndex,
    encoding: PositionEncoding,
    tokens: &[SemanticToken],
    max_tokens: usize,
    max_bytes: usize,
) -> Result<PackedTokens, TokenCapExceeded> {
    let mut data = Vec::new();
    let mut previous_line = 0u32;
    let mut previous_start = 0u32;
    let mut count = 0usize;
    let mut wire_bytes = 64usize;
    for token in tokens {
        seal_cancel::checkpoint();
        for (line, start, length) in crate::convert::line_segments(index, encoding, token.range) {
            if length == 0 {
                continue;
            }
            let delta_line = line.saturating_sub(previous_line);
            let delta_start = if delta_line == 0 {
                start.saturating_sub(previous_start)
            } else {
                start
            };
            let token_type = token_type(token.kind);
            let modifiers = token.modifiers.bits();
            count = count.saturating_add(1);
            for value in [delta_line, delta_start, length, token_type, modifiers] {
                wire_bytes = wire_bytes
                    .saturating_add(decimal_bytes(value))
                    .saturating_add(1);
            }
            if count > max_tokens || wire_bytes > max_bytes {
                return Err(TokenCapExceeded {
                    tokens: count,
                    bytes: wire_bytes,
                });
            }
            data.extend_from_slice(&[delta_line, delta_start, length, token_type, modifiers]);
            previous_line = line;
            previous_start = start;
        }
    }
    Ok(PackedTokens { data })
}

fn decimal_bytes(value: u32) -> usize {
    match value {
        0..=9 => 1,
        10..=99 => 2,
        100..=999 => 3,
        1_000..=9_999 => 4,
        10_000..=99_999 => 5,
        100_000..=999_999 => 6,
        1_000_000..=9_999_999 => 7,
        10_000_000..=99_999_999 => 8,
        100_000_000..=999_999_999 => 9,
        _ => 10,
    }
}

/// Writes a full semantic-tokens result body directly from packed fields.
pub(crate) fn full_result_json(result_id: Option<&str>, data: &PackedTokens) -> String {
    let mut output = String::with_capacity(data.data.len().saturating_mul(3) + 64);
    if let Some(result_id) = result_id {
        output.push_str("{\"resultId\":");
        output.push_str(&json_string(result_id));
        output.push_str(",\"data\":[");
    } else {
        output.push_str("{\"data\":[");
    }
    let fields = data.data();
    for (index, value) in fields.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        write!(&mut output, "{value}").expect("writing to a String cannot fail");
    }
    output.push_str("]}");
    output
}

/// Writes a semantic-tokens delta result body directly from edits.
pub(crate) fn delta_result_json(result_id: Option<&str>, edits: &[TokenEdit]) -> String {
    let mut output = String::with_capacity(128);
    output.push('{');
    if let Some(result_id) = result_id {
        output.push_str("\"resultId\":");
        output.push_str(&json_string(result_id));
        output.push(',');
    }
    output.push_str("\"edits\":[");
    for (position, edit) in edits.iter().enumerate() {
        seal_cancel::checkpoint();
        if position > 0 {
            output.push(',');
        }
        write!(
            &mut output,
            "{{\"start\":{},\"deleteCount\":{}",
            edit.start, edit.delete_count
        )
        .expect("writing to a String cannot fail");
        if !edit.data.is_empty() {
            output.push_str(",\"data\":[");
            for (index, value) in edit.data.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write!(&mut output, "{value}").expect("writing to a String cannot fail");
            }
            output.push(']');
        }
        output.push('}');
    }
    output.push_str("]}");
    output
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).expect("serializing a string cannot fail")
}

/// The last token array emitted for one file.
///
/// `result_id` names the revision the array was computed at. A delta is served
/// only when the client echoes that exact id: the entry may describe an older
/// revision, because an edit is exactly when a delta is useful. Anything else
/// answers a full array instead of risking an edit against an array the client
/// does not hold.
pub(crate) struct TokenCache {
    /// The stamped state the array describes.
    pub(crate) stamp: FreshnessStamp,
    /// The id the client echoes.
    pub(crate) result_id: String,
    /// The packed protocol array.
    pub(crate) data: PackedTokens,
}

impl TokenCache {
    /// Creates the entry of one stamped state.
    pub(crate) fn new(stamp: FreshnessStamp, result_id: String, data: PackedTokens) -> Self {
        Self {
            stamp,
            result_id,
            data,
        }
    }

    /// Returns the bytes the array occupies.
    pub(crate) fn bytes(&self) -> usize {
        self.data.bytes()
    }
}

/// One replacement inside a flat token array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TokenEdit {
    /// The first array index replaced.
    pub(crate) start: u32,
    /// How many array entries are removed.
    pub(crate) delete_count: u32,
    /// The entries inserted instead.
    pub(crate) data: Vec<u32>,
}

/// The number of `u32` fields in one wire token.
const TOKEN_FIELDS: usize = 5;

/// Computes the single edit that turns `old` into `new`.
///
/// Edits are token aligned: `start` and `delete_count` are flat array indexes,
/// but a partial token cannot be replaced by valid token data. Returns `None`
/// when the changed middle covers more than half of the old array; a full
/// response is cheaper for the client than a diff that large. Two equal arrays
/// produce an empty edit list, not a full response.
pub(crate) fn delta(old: &[u32], new: &[u32]) -> Option<Vec<TokenEdit>> {
    debug_assert_eq!(old.len() % TOKEN_FIELDS, 0, "a token is five fields");
    debug_assert_eq!(new.len() % TOKEN_FIELDS, 0, "a token is five fields");
    let old_tokens = old.len() / TOKEN_FIELDS;
    let new_tokens = new.len() / TOKEN_FIELDS;
    let common = old_tokens.min(new_tokens);
    let prefix = (0..common)
        .take_while(|index| token_at(old, *index) == token_at(new, *index))
        .count();
    let max_suffix = common - prefix;
    let suffix = (0..max_suffix)
        .take_while(|index| {
            token_at(old, old_tokens - 1 - index) == token_at(new, new_tokens - 1 - index)
        })
        .count();
    if prefix == old_tokens && prefix == new_tokens {
        return Some(Vec::new());
    }
    let old_middle = old_tokens - prefix - suffix;
    let new_middle = new_tokens - prefix - suffix;
    if old_middle.max(new_middle) > old_tokens / 2 {
        return None;
    }
    let start = prefix * TOKEN_FIELDS;
    let end = new.len() - suffix * TOKEN_FIELDS;
    Some(vec![TokenEdit {
        start: u32::try_from(start).expect("an array shorter than u32::MAX"),
        delete_count: u32::try_from(old_middle * TOKEN_FIELDS)
            .expect("an array shorter than u32::MAX"),
        data: new[start..end].to_vec(),
    }])
}

/// Borrows one wire token from a flat array.
fn token_at(data: &[u32], index: usize) -> &[u32] {
    &data[index * TOKEN_FIELDS..(index + 1) * TOKEN_FIELDS]
}

/// Evicts entries until both cache limits hold.
///
/// The order is insertion order; a recently stored entry is at the back, so the
/// front is the oldest. Open files count against the byte cap but not against
/// the closed-file cap.
pub(crate) fn evict(
    order: &mut VecDeque<seal_vfs::FileId>,
    entries: &mut std::collections::HashMap<seal_vfs::FileId, TokenCache>,
    bytes: &mut usize,
    is_open: impl Fn(seal_vfs::FileId) -> bool,
) {
    while *bytes > MAX_TOKEN_CACHE_BYTES {
        let Some(file) = order.pop_front() else {
            break;
        };
        if let Some(entry) = entries.remove(&file) {
            *bytes -= entry.bytes();
        }
    }
    loop {
        let closed = entries.keys().filter(|file| !is_open(**file)).count();
        if closed <= MAX_CLOSED_TOKEN_FILES {
            break;
        }
        let Some(position) = order
            .iter()
            .position(|file| entries.contains_key(file) && !is_open(*file))
        else {
            break;
        };
        let file = order.remove(position).expect("the position is valid");
        if let Some(entry) = entries.remove(&file) {
            *bytes -= entry.bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::Arc;

    use lsp_types::SemanticTokenType;
    use seal_ide::SemanticToken;
    use seal_vfs::{Change, ChangeBatch, FileId, Vfs, VfsPath};

    use super::{MAX_CLOSED_TOKEN_FILES, MAX_TOKEN_CACHE_BYTES, TokenCache, delta, evict};
    use crate::freshness::{DocumentStamp, FreshnessStamp};
    use seal_ide::AnalysisStamp;

    fn stamp(file: FileId, revision: u64) -> FreshnessStamp {
        FreshnessStamp {
            document: DocumentStamp::new(file, Some(1), Some("x"), 1),
            analysis: AnalysisStamp {
                revision,
                project_generation: 0,
                view_generation: 0,
                view: 0,
            },
            checker_epoch: 0,
        }
    }

    fn files(count: usize) -> Vec<FileId> {
        let vfs = Vfs::new();
        let mut batch = ChangeBatch::new();
        let mut paths = Vec::new();
        for index in 0..count {
            let path = VfsPath::parse(format!("/cache-{index}.sl")).expect("path parses");
            batch.push(Change::SetOverlay {
                path: path.clone(),
                text: Arc::from("x"),
                version: 1,
            });
            paths.push(path);
        }
        let change = vfs.apply(&batch);
        assert!(change.changed.len() == count);
        paths
            .iter()
            .map(|path| change.vfs.file_id(path).expect("the path was registered"))
            .collect()
    }

    #[test]
    fn a_constant_token_uses_the_variable_type() {
        assert_eq!(
            token_type(SemanticTokenKind::Variable),
            4,
            "the legend index a client caches"
        );
        assert_eq!(
            token_type_name(SemanticTokenKind::Variable),
            "variable",
            "a free constant and an associated one share the token type"
        );
    }

    #[test]
    fn closed_entries_are_capped() {
        let ids = files(50);
        let mut order = VecDeque::new();
        let mut entries = HashMap::new();
        let mut bytes = 0;
        for id in &ids {
            let cache = TokenCache::new(
                stamp(*id, 0),
                "t1:0".to_owned(),
                super::PackedTokens::from_data(vec![0; 5]),
            );
            bytes += cache.bytes();
            entries.insert(*id, cache);
            order.push_back(*id);
        }
        evict(&mut order, &mut entries, &mut bytes, |_| false);
        assert_eq!(entries.len(), MAX_CLOSED_TOKEN_FILES);
        assert_eq!(bytes, MAX_CLOSED_TOKEN_FILES * 5 * 4);
        assert_eq!(order.len(), MAX_CLOSED_TOKEN_FILES);
    }

    #[test]
    fn the_byte_cap_evicts_the_oldest_entry() {
        let ids = files(17);
        let mut order = VecDeque::new();
        let mut entries = HashMap::new();
        let mut bytes = 0;
        for id in &ids {
            let cache = TokenCache::new(
                stamp(*id, 0),
                "t1:0".to_owned(),
                super::PackedTokens::from_data(vec![0; 70_000]),
            );
            bytes += cache.bytes();
            entries.insert(*id, cache);
            order.push_back(*id);
        }
        assert!(bytes > MAX_TOKEN_CACHE_BYTES);
        evict(&mut order, &mut entries, &mut bytes, |_| true);
        assert!(bytes <= MAX_TOKEN_CACHE_BYTES);
        assert!(entries.len() < ids.len());
        assert!(!entries.contains_key(&ids[0]));
    }

    fn apply(old: &[u32], edit: &super::TokenEdit) -> Vec<u32> {
        let start = edit.start as usize;
        let mut next = old[..start].to_vec();
        next.extend_from_slice(&edit.data);
        next.extend_from_slice(&old[start + edit.delete_count as usize..]);
        next
    }

    #[test]
    fn the_entry_keeps_its_stamp_and_result_id() {
        let file = files(1)[0];
        let stamp = stamp(file, 7);
        let cache = TokenCache::new(
            stamp,
            "t1:7".to_owned(),
            super::PackedTokens::from_data(vec![1, 2, 3, 4, 5]),
        );
        assert_eq!(cache.stamp, stamp);
        assert_eq!(cache.result_id, "t1:7");
        assert_eq!(cache.bytes(), 5 * 4);
    }

    #[test]
    fn one_changed_token_is_one_edit() {
        let old = [0, 0, 6, 10, 0, 0, 7, 4, 1, 2];
        let new = [0, 0, 6, 10, 0, 0, 7, 5, 1, 2];
        let edits = delta(&old, &new).expect("a small change is a delta");
        assert_eq!(edits.len(), 1);
        assert_eq!(apply(&old, &edits[0]), new);
    }

    #[test]
    fn deleting_the_tail_produces_one_edit() {
        let old = [0, 0, 6, 10, 0, 0, 7, 4, 1, 2];
        let new = [0, 0, 6, 10, 0];
        let edits = delta(&old, &new).expect("a small deletion is a delta");
        assert_eq!(apply(&old, &edits[0]), new);
        assert!(edits[0].data.is_empty());
    }

    #[test]
    fn equal_arrays_produce_no_edits() {
        let data = [0, 0, 6, 10, 0];
        assert_eq!(delta(&data, &data), Some(Vec::new()));
    }

    #[test]
    fn a_large_change_falls_back_to_full() {
        let old = [1, 1, 1, 1, 1];
        let new = [2, 2, 2, 2, 2, 3, 3, 3, 3, 3];
        assert_eq!(delta(&old, &new), None);
    }

    #[test]
    fn an_empty_previous_array_falls_back_to_full() {
        assert_eq!(delta(&[], &[1, 2, 3, 4, 5]), None);
    }

    use super::{TOKEN_MODIFIERS, TOKEN_TYPES, legend, token_type, token_type_name};
    use seal_ide::{
        AnalysisHost, CancellationToken, Edition, Package, PackageFile, Project, SemanticTokenKind,
        TokenModifiers,
    };
    use seal_vfs::PositionEncoding;
    use seal_workspace::Workspace;

    fn performance_source(lines: usize) -> String {
        let mut text = String::with_capacity(lines * 48);
        let mut written = 0;
        let mut index = 0;
        while written < lines {
            text.push_str(&format!(
                "func f{index}(value: i32) -> i32 {{\n  let next = value + 1;\n  next\n}}\n"
            ));
            written += 4;
            index += 1;
        }
        let mut trimmed = text.lines().take(lines).collect::<Vec<_>>().join("\n");
        trimmed.push('\n');
        trimmed
    }

    #[test]
    #[ignore = "performance evidence, run in release"]
    fn delta_after_a_one_character_edit_meets_the_budget() {
        let mut text = performance_source(5_000);
        let mut host = AnalysisHost::new(Arc::new(Vfs::new()), Workspace::new());
        let path = VfsPath::parse("/ws/main.sl").expect("path parses");
        let mut batch = ChangeBatch::new();
        batch.push(Change::SetOverlay {
            path: path.clone(),
            text: Arc::from(text.as_str()),
            version: 1,
        });
        let change = host.vfs().apply(&batch);
        let file = change.vfs.file_id(&path).expect("the path is registered");
        host.apply_vfs_change(&change);
        host.set_project(Project {
            packages: vec![Package {
                name: "perf".to_owned(),
                edition: Edition::CURRENT,
                files: vec![PackageFile {
                    file,
                    primary: true,
                }],
                exposed: vec![Vec::new()],
                dependencies: Vec::new(),
                cfg: Default::default(),
                prelude: None,
                stdlib: false,
            }],
            primary: 0,
        })
        .expect("the project is valid");

        let cancel = CancellationToken::new();
        let snapshot = host.snapshot();
        let index = snapshot.vfs().line_index(file).expect("a line index");
        let tokens = snapshot
            .semantic_tokens(file, &cancel)
            .expect("the warmup succeeds")
            .expect("the file has text");
        let mut old = crate::convert::semantic_token_data(&index, PositionEncoding::Utf8, &tokens);
        drop(snapshot);

        let mut samples = Vec::with_capacity(100);
        for edit in 0..100 {
            let position = text.find("value").expect("a parameter") + "value".len();
            text.insert(position, ' ');
            let mut batch = ChangeBatch::new();
            batch.push(Change::SetOverlay {
                path: path.clone(),
                text: Arc::from(text.as_str()),
                version: edit + 2,
            });
            let change = host.vfs().apply(&batch);
            host.apply_vfs_change(&change);

            let started = std::time::Instant::now();
            let snapshot = host.snapshot();
            let index = snapshot.vfs().line_index(file).expect("a line index");
            let tokens = snapshot
                .semantic_tokens(file, &cancel)
                .expect("analysis succeeds")
                .expect("the file has text");
            let new = crate::convert::semantic_token_data(&index, PositionEncoding::Utf8, &tokens);
            let edits = delta(&old, &new).expect("a one-character edit is a small delta");
            assert_eq!(edits.len(), 1);
            samples.push(started.elapsed());
            old = new;
        }
        samples.sort_unstable();
        let p50 = samples[50];
        let p95 = samples[95];
        let p99 = samples[99];
        eprintln!("delta, 5k lines: p50 {p50:?}, p95 {p95:?}, p99 {p99:?}");
        assert!(p95 <= std::time::Duration::from_millis(20), "{p95:?}");
    }

    #[test]
    fn the_legend_has_one_name_per_kind() {
        assert_eq!(TOKEN_TYPES.len(), 18);
        assert_eq!(TOKEN_MODIFIERS.len(), 9);
        let legend = legend();
        assert_eq!(legend.token_types.len(), TOKEN_TYPES.len());
        assert_eq!(legend.token_modifiers.len(), TOKEN_MODIFIERS.len());
        for (index, name) in TOKEN_TYPES.iter().enumerate() {
            assert_eq!(legend.token_types[index], SemanticTokenType::new(name));
        }
    }

    #[test]
    fn every_kind_maps_to_a_distinct_index() {
        let mut indices: Vec<u32> = [
            SemanticTokenKind::Namespace,
            SemanticTokenKind::Type,
            SemanticTokenKind::TypeParameter,
            SemanticTokenKind::ConstParameter,
            SemanticTokenKind::Parameter,
            SemanticTokenKind::Variable,
            SemanticTokenKind::Property,
            SemanticTokenKind::EnumMember,
            SemanticTokenKind::Function,
            SemanticTokenKind::Method,
            SemanticTokenKind::Macro,
            SemanticTokenKind::Keyword,
            SemanticTokenKind::Modifier,
            SemanticTokenKind::Comment,
            SemanticTokenKind::String,
            SemanticTokenKind::Number,
            SemanticTokenKind::Operator,
            SemanticTokenKind::Decorator,
        ]
        .into_iter()
        .map(token_type)
        .collect();
        indices.sort_unstable();
        indices.dedup();
        assert_eq!(indices.len(), TOKEN_TYPES.len());
    }

    #[test]
    fn modifier_bits_follow_the_legend_order() {
        assert_eq!(
            TokenModifiers::DECLARATION.bits(),
            1 << TOKEN_MODIFIERS
                .iter()
                .position(|name| *name == "declaration")
                .expect("declaration is in the legend")
        );
        assert_eq!(
            TokenModifiers::DEFAULT_LIBRARY.bits(),
            1 << TOKEN_MODIFIERS
                .iter()
                .position(|name| *name == "defaultLibrary")
                .expect("defaultLibrary is in the legend")
        );
    }

    #[test]
    fn packed_tokens_match_the_protocol_array_and_delta() {
        use seal_vfs::LineIndex;
        let index =
            LineIndex::new(Arc::from("func f() { let x = 1; }\n")).expect("the line index builds");
        let tokens = vec![
            SemanticToken {
                range: seal_vfs::TextRange::new(0, 4),
                kind: SemanticTokenKind::Function,
                modifiers: TokenModifiers::DECLARATION,
            },
            SemanticToken {
                range: seal_vfs::TextRange::new(9, 10),
                kind: SemanticTokenKind::Variable,
                modifiers: TokenModifiers::NONE,
            },
        ];
        let packed =
            super::pack_tokens(&index, PositionEncoding::Utf8, &tokens).expect("under the cap");
        let old_single =
            crate::convert::semantic_token_data(&index, PositionEncoding::Utf8, &tokens[..1]);
        assert_eq!(packed.token_count(), 2);
        assert_eq!(packed.data().len(), 10);
        assert_eq!(old_single, packed.data()[..5]);
        let mut old = packed.data().to_vec();
        old[9] = 1;
        let edits = delta(&old, packed.data()).expect("small delta");
        assert_eq!(apply(&old, &edits[0]), packed.data());
        let json = super::full_result_json(Some("t1:1"), &packed);
        assert!(json.starts_with("{\"resultId\":\"t1:1\",\"data\":["));
        assert!(json.ends_with("]}"));
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(
            parsed["data"].as_array().expect("data array").len(),
            packed.data().len()
        );
        let delta_json = super::delta_result_json(Some("t1:1"), &edits);
        let parsed: serde_json::Value = serde_json::from_str(&delta_json).expect("valid JSON");
        assert_eq!(parsed["edits"][0]["start"], edits[0].start);
        assert!(
            parsed["edits"][0]["data"]
                .as_array()
                .expect("edit data")
                .len()
                == edits[0].data.len()
        );
    }

    #[test]
    fn packed_tokens_trip_the_token_and_byte_caps() {
        use seal_vfs::LineIndex;
        let index =
            LineIndex::new(Arc::from("let a = 1;\nlet b = 2;\n")).expect("the line index builds");
        let tokens = vec![
            SemanticToken {
                range: seal_vfs::TextRange::new(0, 3),
                kind: SemanticTokenKind::Keyword,
                modifiers: TokenModifiers::NONE,
            },
            SemanticToken {
                range: seal_vfs::TextRange::new(11, 14),
                kind: SemanticTokenKind::Keyword,
                modifiers: TokenModifiers::NONE,
            },
        ];
        let overflow =
            super::pack_tokens_bounded(&index, PositionEncoding::Utf8, &tokens, 1, 1024 * 1024)
                .unwrap_err();
        assert_eq!(overflow.tokens, 2);
        let overflow = super::pack_tokens_bounded(&index, PositionEncoding::Utf8, &tokens, 100, 10)
            .unwrap_err();
        assert!(overflow.bytes > 10);
    }

    #[test]
    fn full_result_json_omits_an_absent_result_id() {
        use seal_vfs::LineIndex;
        let index = LineIndex::new(Arc::from("")).expect("the line index builds");
        let packed =
            super::pack_tokens(&index, PositionEncoding::Utf8, &[]).expect("empty is valid");
        assert_eq!(super::full_result_json(None, &packed), "{\"data\":[]}");
    }
}
