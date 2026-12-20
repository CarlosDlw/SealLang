//! Signature help on the wire.
//!
//! The editor-neutral model carries byte ranges inside the label; the protocol
//! indexes a label's parameters in UTF-16 code units, so this module walks each
//! label once and converts. Everything a client may not render — offsets in a
//! client without `labelOffsetSupport`, per-signature `activeParameter` in a
//! client without `activeParameterSupport` — is negotiated here.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use lsp_types::{
    ClientCapabilities, Documentation, MarkupContent, MarkupKind, ParameterInformation,
    ParameterLabel, SignatureHelp, SignatureInformation,
};
use seal_ide::{Signature, SignatureHelp as Help};
use seal_lsp_rpc::RequestId;
use seal_metrics::{Counter, increment};

use crate::budget::{
    Budget, SIGNATURE_DOCS_MAX_BYTES, SIGNATURE_MAX_COUNT, SIGNATURE_TOTAL_MAX_BYTES, truncate_text,
};
use crate::convert;
use crate::freshness::FreshnessStamp;
use crate::prepared::PreparedMessage;

/// The signature-help capabilities the client advertised.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SignatureClient {
    /// Whether the client accepts a parameter label as UTF-16 offsets.
    pub(crate) label_offsets: bool,
    /// Whether the client accepts Markdown documentation.
    pub(crate) markdown: bool,
    /// Whether the client reads `SignatureInformation.activeParameter`.
    pub(crate) active_parameter: bool,
    /// Whether the client sends the retrigger context.
    pub(crate) context_support: bool,
}

impl SignatureClient {
    /// Reads the signature-help capabilities of a client.
    pub(crate) fn from_capabilities(capabilities: &ClientCapabilities) -> Self {
        let Some(help) = capabilities
            .text_document
            .as_ref()
            .and_then(|document| document.signature_help.as_ref())
        else {
            return Self::default();
        };
        let information = help.signature_information.as_ref();
        let markdown = information
            .and_then(|information| information.documentation_format.as_ref())
            .is_none_or(|formats| formats.contains(&MarkupKind::Markdown));
        Self {
            label_offsets: information
                .and_then(|information| information.parameter_information.as_ref())
                .and_then(|parameters| parameters.label_offset_support)
                .unwrap_or(false),
            markdown,
            active_parameter: information
                .and_then(|information| information.active_parameter_support)
                .unwrap_or(false),
            context_support: help.context_support.unwrap_or(false),
        }
    }
}

/// The number of sanitized documentation values kept in the signature cache.
pub(crate) const MAX_SIGNATURE_DOC_ENTRIES: usize = 256;
/// The accounted bytes of sanitized documentation values kept in the cache.
pub(crate) const MAX_SIGNATURE_DOC_BYTES: usize = 4 * 1024 * 1024;

/// Identity of one documentation sanitization result.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DocKey {
    stamp: FreshnessStamp,
    markdown: bool,
    label: String,
    docs: String,
}

struct DocEntry {
    documentation: Documentation,
    truncated: bool,
    bytes: usize,
}

#[derive(Default)]
struct DocCacheState {
    entries: HashMap<DocKey, DocEntry>,
    order: VecDeque<DocKey>,
    bytes: usize,
}

/// Bounded, stamp-bound cache of sanitized signature documentation.
#[derive(Default)]
pub(crate) struct SignatureDocCache {
    state: Mutex<DocCacheState>,
}

impl SignatureDocCache {
    /// Returns the bounded sanitized documentation for one signature identity.
    ///
    /// The identity includes the request stamp, the documentation format, the
    /// signature label, and its raw documentation. Concurrent requests for the
    /// same identity serialize on the cache lock and sanitize once.
    pub(crate) fn documentation(
        &self,
        client: SignatureClient,
        stamp: FreshnessStamp,
        label: &str,
        docs: &str,
    ) -> (Documentation, bool) {
        let key = DocKey {
            stamp,
            markdown: client.markdown,
            label: label.to_owned(),
            docs: docs.to_owned(),
        };
        let mut state = lock(&self.state);
        if let Some(entry) = state.entries.get(&key) {
            let result = (entry.documentation.clone(), entry.truncated);
            state.order.retain(|cached| cached != &key);
            state.order.push_back(key);
            return result;
        }
        let (documentation, truncated) = documentation_bounded(client, docs);
        let bytes = key_bytes(&key) + documentation_bytes(&documentation);
        state.bytes += bytes;
        state.entries.insert(
            key.clone(),
            DocEntry {
                documentation: documentation.clone(),
                truncated,
                bytes,
            },
        );
        state.order.push_back(key);
        evict(&mut state);
        (documentation, truncated)
    }

    /// Drops every cached documentation value.
    pub(crate) fn clear(&self) {
        let mut state = lock(&self.state);
        state.entries.clear();
        state.order.clear();
        state.bytes = 0;
    }

    /// Returns the number of cached values and their accounted bytes.
    #[cfg(test)]
    pub(crate) fn stats(&self) -> (usize, usize) {
        let state = lock(&self.state);
        (state.entries.len(), state.bytes)
    }
}

fn key_bytes(key: &DocKey) -> usize {
    std::mem::size_of::<DocKey>() + key.label.len() + key.docs.len()
}

fn documentation_bytes(documentation: &Documentation) -> usize {
    std::mem::size_of::<Documentation>()
        + match documentation {
            Documentation::MarkupContent(content) => content.value.len(),
            Documentation::String(text) => text.len(),
        }
}

fn evict(state: &mut DocCacheState) {
    while state.entries.len() > MAX_SIGNATURE_DOC_ENTRIES || state.bytes > MAX_SIGNATURE_DOC_BYTES {
        let Some(key) = state.order.pop_front() else {
            break;
        };
        if let Some(entry) = state.entries.remove(&key) {
            state.bytes = state.bytes.saturating_sub(entry.bytes);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

/// A prepared signature-help answer and its signature count.
pub(crate) struct PreparedSignature {
    /// The serialized response.
    pub(crate) message: PreparedMessage,
    /// Number of signatures kept after caps.
    pub(crate) signatures: usize,
}

/// Converts and serializes one answer with a shared documentation cache.
pub(crate) fn prepare_response_with_cache(
    id: RequestId,
    help: &Help,
    client: SignatureClient,
    stamp: FreshnessStamp,
    cache: &Arc<SignatureDocCache>,
) -> Result<PreparedSignature, serde_json::Error> {
    let (response, truncated) = response_budgeted(help, client, Some((cache, stamp)));
    if truncated {
        increment(Counter::SignatureTruncations);
    }
    let signatures = response.signatures.len();
    let message = PreparedMessage::result(id, response)?;
    Ok(PreparedSignature {
        message,
        signatures,
    })
}

/// Converts one answer into the protocol value.
#[cfg(test)]
pub(crate) fn response(help: &Help, client: SignatureClient) -> SignatureHelp {
    let (response, truncated) = response_budgeted(help, client, None);
    if truncated {
        increment(Counter::SignatureTruncations);
    }
    response
}

/// Converts one answer within the signature, documentation, and total budgets.
fn response_budgeted(
    help: &Help,
    client: SignatureClient,
    cache: Option<(&SignatureDocCache, FreshnessStamp)>,
) -> (SignatureHelp, bool) {
    let mut budget = Budget::new(SIGNATURE_TOTAL_MAX_BYTES, SIGNATURE_MAX_COUNT);
    let mut signatures = Vec::new();
    let mut truncated = false;
    for (index, signature) in help.signatures.iter().enumerate() {
        seal_cancel::checkpoint();
        if budget.remaining_items() == 0 {
            truncated = true;
            break;
        }
        let (mut converted, signature_truncated, bytes) =
            information(signature, client, index, help, cache);
        if !budget.take(bytes) {
            truncated = true;
            if signatures.is_empty() {
                // A single signature larger than the whole response still
                // answers with a bounded label instead of an empty shape.
                let remaining = budget.remaining_bytes().max(128);
                let (label, shortened) =
                    truncate_text(&signature.label, remaining.saturating_sub(96), "…");
                truncated |= shortened;
                converted.label = label;
                converted.parameters = None;
                signatures.push(converted);
            }
            break;
        }
        truncated |= signature_truncated;
        signatures.push(converted);
    }
    (
        SignatureHelp {
            signatures,
            active_signature: help.active_signature.map(|index| index as u32),
            active_parameter: help.active_parameter.map(|index| index as u32),
        },
        truncated,
    )
}

/// Converts one signature and estimates its response bytes.
fn information(
    signature: &Signature,
    client: SignatureClient,
    index: usize,
    help: &Help,
    cache: Option<(&SignatureDocCache, FreshnessStamp)>,
) -> (SignatureInformation, bool, usize) {
    let mut truncated = false;
    let offsets = client
        .label_offsets
        .then(|| parameter_utf16_offsets(&signature.label, &signature.parameters));
    let mut parameters = Vec::with_capacity(signature.parameters.len());
    let mut parameter_bytes = 0usize;
    for (position, parameter) in signature.parameters.iter().enumerate() {
        seal_cancel::checkpoint();
        let label = if let Some(offsets) = &offsets {
            ParameterLabel::LabelOffsets(offsets[position])
        } else {
            ParameterLabel::Simple(parameter.label.clone())
        };
        parameter_bytes += parameter.label.len() + 32;
        parameters.push(ParameterInformation {
            label,
            documentation: None,
        });
    }
    let (documentation, docs_truncated) =
        signature
            .documentation
            .as_ref()
            .map_or((None, false), |docs| {
                let (documentation, shortened) = match cache {
                    Some((cache, stamp)) => {
                        cache.documentation(client, stamp, &signature.label, docs)
                    }
                    None => documentation_bounded(client, docs),
                };
                (Some(documentation), shortened)
            });
    truncated |= docs_truncated;
    // The per-signature index overrides the top-level one, so it is only sent
    // when the client reads it and this is the selected signature.
    let active_parameter = if client.active_parameter
        && help.active_signature == Some(index)
        && help.active_parameter.is_some()
    {
        help.active_parameter.map(|index| index as u32)
    } else {
        None
    };
    let documentation_bytes = documentation.as_ref().map_or(0, |docs| match docs {
        Documentation::MarkupContent(content) => content.value.len(),
        Documentation::String(text) => text.len(),
    });
    let bytes = signature.label.len() + parameter_bytes + documentation_bytes + 128;
    (
        SignatureInformation {
            label: signature.label.clone(),
            documentation,
            parameters: Some(parameters),
            active_parameter,
        },
        truncated,
        bytes,
    )
}

/// Renders documentation in the client's preferred format within the cap.
fn documentation_bounded(client: SignatureClient, docs: &str) -> (Documentation, bool) {
    let negative = if !client.markdown {
        crate::completion::plaintext(docs).len()
    } else {
        0
    };
    let (bounded, truncated) = truncate_text(docs, SIGNATURE_DOCS_MAX_BYTES, "…");
    if client.markdown {
        let mut value = convert::sanitize_markdown(&bounded);
        let mut sanitized_truncated = false;
        if value.len() > SIGNATURE_DOCS_MAX_BYTES {
            let (short, _) = truncate_text(&value, SIGNATURE_DOCS_MAX_BYTES, "…");
            value = short;
            sanitized_truncated = true;
        }
        (
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            }),
            truncated || sanitized_truncated,
        )
    } else {
        let _ = negative;
        (
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::PlainText,
                value: crate::completion::plaintext(&bounded),
            }),
            truncated,
        )
    }
}

/// Converts every parameter byte range into UTF-16 offsets in one label pass.
///
/// The label is walked once while sorted boundary events consume the characters
/// whose end lies at or before each boundary. Offsets past the label clamp to
/// its UTF-16 length, matching the protocol rule for a malformed range.
fn parameter_utf16_offsets(label: &str, parameters: &[seal_ide::Parameter]) -> Vec<[u32; 2]> {
    let mut offsets = vec![[0u32; 2]; parameters.len()];
    if parameters.is_empty() {
        return offsets;
    }
    let mut boundaries: Vec<(u32, usize, usize)> = Vec::with_capacity(parameters.len() * 2);
    for (index, parameter) in parameters.iter().enumerate() {
        seal_cancel::checkpoint();
        boundaries.push((parameter.range.start, index, 0));
        boundaries.push((parameter.range.end, index, 1));
    }
    boundaries.sort_unstable_by_key(|&(offset, index, side)| (offset, index, side));
    let mut characters = label.char_indices().peekable();
    let mut units = 0u32;
    for (target, index, side) in boundaries {
        while let Some(&(start, character)) = characters.peek() {
            if start + character.len_utf8() <= target as usize {
                units = units.saturating_add(character.len_utf16() as u32);
                characters.next();
            } else {
                break;
            }
        }
        offsets[index][side] = units;
    }
    offsets
}

/// Converts a byte offset inside `label` into UTF-16 code units.
///
/// The protocol indexes a label by UTF-16 code units, which is what a
/// JavaScript client slices with. An offset past the label clamps to its length
/// instead of panicking on a malformed range.
#[cfg(test)]
fn utf16_offset(label: &str, offset: u32) -> u32 {
    label
        .char_indices()
        .take_while(|(start, character)| start + character.len_utf8() <= offset as usize)
        .map(|(_, character)| character.len_utf16() as u32)
        .sum()
}

#[cfg(test)]
mod tests {
    use lsp_types::{
        ClientCapabilities, MarkupKind, ParameterInformationSettings, ParameterLabel,
        SignatureHelpClientCapabilities, SignatureInformationSettings,
        TextDocumentClientCapabilities,
    };
    use seal_ide::{AnalysisStamp, Origin, Parameter, Signature};
    use seal_vfs::FileId;

    use super::{
        SignatureClient, SignatureDocCache, parameter_utf16_offsets, response, utf16_offset,
    };
    use crate::freshness::{DocumentStamp, FreshnessStamp};

    fn signature(label: &str, parameters: &[(&str, (u32, u32))], docs: Option<&str>) -> Signature {
        Signature {
            label: label.to_owned(),
            parameters: parameters
                .iter()
                .map(|(text, (start, end))| Parameter {
                    label: (*text).to_owned(),
                    range: seal_vfs::TextRange::new(*start, *end),
                })
                .collect(),
            documentation: docs.map(str::to_owned),
            active_parameter: None,
            partial: false,
            origin: Origin::Workspace,
        }
    }

    fn client(capabilities: ClientCapabilities) -> SignatureClient {
        SignatureClient::from_capabilities(&capabilities)
    }

    fn capable(offsets: bool, markdown: bool, active: bool) -> ClientCapabilities {
        let information = SignatureInformationSettings {
            documentation_format: Some(vec![if markdown {
                MarkupKind::Markdown
            } else {
                MarkupKind::PlainText
            }]),
            parameter_information: Some(ParameterInformationSettings {
                label_offset_support: Some(offsets),
            }),
            active_parameter_support: Some(active),
        };
        ClientCapabilities {
            text_document: Some(TextDocumentClientCapabilities {
                signature_help: Some(SignatureHelpClientCapabilities {
                    signature_information: Some(information),
                    context_support: Some(true),
                    ..SignatureHelpClientCapabilities::default()
                }),
                ..TextDocumentClientCapabilities::default()
            }),
            ..ClientCapabilities::default()
        }
    }

    #[test]
    fn label_offsets_are_utf16_code_units() {
        // The astral character before the parameter is two UTF-16 units but
        // four bytes, which is the whole point of the conversion.
        let label = "func f(😀a: i32)";
        let start = label.find('😀').expect("the parameter is written") as u32;
        let end = label.len() as u32 - 1;
        let help = seal_ide::SignatureHelp {
            signatures: vec![signature(label, &[("😀a: i32", (start, end))], None)],
            active_signature: Some(0),
            active_parameter: Some(0),
        };
        let converted = response(&help, client(capable(true, true, true)));
        let ParameterLabel::LabelOffsets([offset_start, offset_end]) = converted.signatures[0]
            .parameters
            .as_ref()
            .expect("parameters")[0]
            .label
        else {
            panic!("offsets are sent");
        };
        assert_eq!(utf16_offset(label, start), 7);
        assert_eq!(utf16_offset(label, end), 15);
        // The byte range is 7..17, but the protocol receives 7..15: the astral
        // character counts as two units, never four bytes.
        assert_eq!((start, end), (7, 17));
        assert_eq!((offset_start, offset_end), (7, 15));
    }

    #[test]
    fn a_client_without_offset_support_gets_parameter_text() {
        let help = seal_ide::SignatureHelp {
            signatures: vec![signature(
                "func f(a: i32) -> i32",
                &[("a: i32", (7, 13))],
                None,
            )],
            active_signature: Some(0),
            active_parameter: Some(0),
        };
        let converted = response(&help, client(capable(false, true, false)));
        let ParameterLabel::Simple(text) = &converted.signatures[0]
            .parameters
            .as_ref()
            .expect("parameters")[0]
            .label
        else {
            panic!("plain text is sent");
        };
        assert_eq!(text.as_str(), "a: i32");
        assert_eq!(converted.signatures[0].active_parameter, None);
        assert!(
            converted.signatures[0]
                .parameters
                .as_ref()
                .expect("parameters")
                .iter()
                .all(|parameter| parameter.documentation.is_none())
        );
        assert_eq!(
            converted.active_parameter,
            Some(0),
            "the top-level index is always sent"
        );
    }

    #[test]
    fn markdown_documentation_follows_the_client_capability() {
        let help = seal_ide::SignatureHelp {
            signatures: vec![signature("func f()", &[], Some("Adds `x` to `y`.\n"))],
            active_signature: Some(0),
            active_parameter: None,
        };
        let markdown = response(&help, client(capable(true, true, true)));
        let Some(lsp_types::Documentation::MarkupContent(content)) =
            markdown.signatures[0].documentation.clone()
        else {
            panic!("markdown documentation is sent");
        };
        assert_eq!(content.kind, MarkupKind::Markdown);
        assert!(
            content.value.contains("Adds `x` to `y`."),
            "{}",
            content.value
        );

        let plaintext = response(&help, client(capable(true, false, true)));
        let Some(lsp_types::Documentation::MarkupContent(content)) =
            plaintext.signatures[0].documentation.clone()
        else {
            panic!("plaintext documentation is sent");
        };
        assert_eq!(content.kind, MarkupKind::PlainText);
        assert!(content.value.contains("Adds x to y."), "{}", content.value);
    }

    #[test]
    fn oversized_signature_lists_and_docs_are_bounded() {
        let docs = "d".repeat(30_000);
        let help = seal_ide::SignatureHelp {
            signatures: (0..100)
                .map(|index| {
                    signature(
                        &format!("func f{index}(a: i32) -> i32"),
                        &[("a: i32", (10, 16))],
                        Some(&docs),
                    )
                })
                .collect(),
            active_signature: Some(0),
            active_parameter: Some(0),
        };
        let converted = response(&help, client(capable(true, true, true)));
        assert!(converted.signatures.len() <= super::SIGNATURE_MAX_COUNT);
        for signature in &converted.signatures {
            let Some(lsp_types::Documentation::MarkupContent(content)) = &signature.documentation
            else {
                panic!("markdown documentation is sent");
            };
            assert!(content.value.len() <= super::SIGNATURE_DOCS_MAX_BYTES);
        }
        let encoded = serde_json::to_string(&converted).expect("the response serializes");
        assert!(encoded.len() <= super::SIGNATURE_TOTAL_MAX_BYTES);
    }

    #[test]
    fn documentation_is_sanitized() {
        let help = seal_ide::SignatureHelp {
            signatures: vec![signature(
                "func f()",
                &[],
                Some("<script>bad()</script>\n\n[link](command:seal.bad)"),
            )],
            active_signature: Some(0),
            active_parameter: None,
        };
        let converted = response(&help, client(capable(true, true, true)));
        let Some(lsp_types::Documentation::MarkupContent(content)) =
            converted.signatures[0].documentation.clone()
        else {
            panic!("documentation is sent");
        };
        assert!(!content.value.contains("command:"), "{}", content.value);
        assert!(!content.value.contains("<script>"), "{}", content.value);
    }

    #[test]
    fn parameter_offsets_address_the_parameter_text() {
        let help = seal_ide::SignatureHelp {
            signatures: vec![signature(
                "func scale(value: i32, factor: i32)",
                &[("value: i32", (11, 21)), ("factor: i32", (23, 34))],
                None,
            )],
            active_signature: Some(0),
            active_parameter: Some(1),
        };
        let converted = response(&help, client(capable(true, false, true)));
        let label = &converted.signatures[0].label;
        let parameters = converted.signatures[0]
            .parameters
            .as_ref()
            .expect("parameters");
        for parameter in parameters {
            let ParameterLabel::LabelOffsets([start, end]) = parameter.label else {
                panic!("offsets are sent");
            };
            // Every offset range must address the exact parameter text in the
            // UTF-16 view of the label.
            let units: Vec<u16> = label.encode_utf16().collect();
            let text = String::from_utf16(&units[start as usize..end as usize])
                .expect("the range is valid UTF-16");
            assert!(label.contains(&text), "{text}");
        }
        assert_eq!(converted.signatures[0].active_parameter, Some(1));
    }

    #[test]
    fn one_pass_offsets_match_every_utf16_boundary_and_emoji() {
        let label = "func f(😀a: i32, b: é😀, c: i32)";
        let ranges = ["😀a: i32", "b: é😀", "c: i32"];
        let parameters: Vec<Parameter> = ranges
            .iter()
            .map(|text| {
                let start = label.find(text).expect("the parameter is in the label") as u32;
                Parameter {
                    label: (*text).to_owned(),
                    range: seal_vfs::TextRange::new(start, start + text.len() as u32),
                }
            })
            .collect();
        let converted = parameter_utf16_offsets(label, &parameters);
        for (index, parameter) in parameters.iter().enumerate() {
            assert_eq!(
                converted[index],
                [
                    utf16_offset(label, parameter.range.start),
                    utf16_offset(label, parameter.range.end)
                ],
                "parameter {index}"
            );
            let units: Vec<u16> = label.encode_utf16().collect();
            let text = String::from_utf16(
                &units[converted[index][0] as usize..converted[index][1] as usize],
            )
            .expect("the offsets slice valid UTF-16");
            assert_eq!(text, parameter.label);
        }
        let past_end = Parameter {
            label: "past".to_owned(),
            range: seal_vfs::TextRange::new(label.len() as u32 + 50, u32::MAX),
        };
        let clamped = parameter_utf16_offsets(label, &[past_end]);
        let total = label.encode_utf16().count() as u32;
        assert_eq!(clamped[0], [total, total]);
        let inside_char = Parameter {
            label: "inside".to_owned(),
            range: seal_vfs::TextRange::new(9, 10),
        };
        let mid = parameter_utf16_offsets(label, &[inside_char]);
        assert_eq!(mid[0][0], utf16_offset(label, 9));
        assert_eq!(mid[0][1], utf16_offset(label, 10));
    }

    #[test]
    fn sanitized_docs_are_cached_by_identity_format_and_stamp() {
        let cache = SignatureDocCache::default();
        let markdown = client(capable(true, true, true));
        let plaintext = client(capable(true, false, true));
        let stamp = FreshnessStamp {
            document: DocumentStamp {
                file: FileId::synthetic(0),
                version: Some(1),
                text: 42,
                open_generation: 0,
            },
            analysis: AnalysisStamp {
                revision: 3,
                project_generation: 0,
                view_generation: 0,
                view: 0,
            },
            checker_epoch: 0,
        };
        let docs = "Adds `x` to `y`.\n<script>alert(1)</script>\n".repeat(2);
        let (first, first_truncated) = cache.documentation(markdown, stamp, "func f()", &docs);
        let (second, second_truncated) = cache.documentation(markdown, stamp, "func f()", &docs);
        assert_eq!(first, second);
        assert_eq!(first_truncated, second_truncated);
        let (entries, bytes) = cache.stats();
        assert_eq!(entries, 1);
        assert!(bytes > 0);
        let lsp_types::Documentation::MarkupContent(content) = &first else {
            panic!("markdown is markup content");
        };
        assert!(content.value.contains("Adds `x` to `y`."));
        assert!(!content.value.contains("<script>"));
        let (plain, _) = cache.documentation(plaintext, stamp, "func f()", &docs);
        assert_ne!(plain, first);
        assert_eq!(cache.stats().0, 2, "format is part of the key");
        let mut other = stamp;
        other.analysis.revision += 1;
        let _ = cache.documentation(markdown, other, "func f()", &docs);
        assert_eq!(cache.stats().0, 3, "stamp is part of the key");
        let huge = "x".repeat(200_000);
        let (huge_doc, truncated) = cache.documentation(markdown, stamp, "func h()", &huge);
        assert!(truncated);
        let lsp_types::Documentation::MarkupContent(content) = huge_doc else {
            panic!("huge docs are markup content");
        };
        assert!(content.value.len() <= super::SIGNATURE_DOCS_MAX_BYTES);
        drop(cache);
    }
}
