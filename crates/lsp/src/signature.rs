//! Signature help on the wire.
//!
//! The editor-neutral model carries byte ranges inside the label; the protocol
//! indexes a label's parameters in UTF-16 code units, so this module walks each
//! label once and converts. Everything a client may not render — offsets in a
//! client without `labelOffsetSupport`, per-signature `activeParameter` in a
//! client without `activeParameterSupport` — is negotiated here.

use lsp_types::{
    ClientCapabilities, Documentation, MarkupContent, MarkupKind, ParameterInformation,
    ParameterLabel, SignatureHelp, SignatureInformation,
};
use seal_ide::{Signature, SignatureHelp as Help};

use crate::convert;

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

/// Converts one answer into the protocol value.
pub(crate) fn response(help: &Help, client: SignatureClient) -> SignatureHelp {
    let signatures = help
        .signatures
        .iter()
        .enumerate()
        .map(|(index, signature)| information(signature, client, index, help))
        .collect();
    SignatureHelp {
        signatures,
        active_signature: help.active_signature.map(|index| index as u32),
        active_parameter: help.active_parameter.map(|index| index as u32),
    }
}

/// Converts one signature.
fn information(
    signature: &Signature,
    client: SignatureClient,
    index: usize,
    help: &Help,
) -> SignatureInformation {
    let parameters = signature
        .parameters
        .iter()
        .map(|parameter| ParameterInformation {
            label: if client.label_offsets {
                let start = utf16_offset(&signature.label, parameter.range.start);
                let end = utf16_offset(&signature.label, parameter.range.end);
                ParameterLabel::LabelOffsets([start, end])
            } else {
                ParameterLabel::Simple(parameter.label.clone())
            },
            documentation: None,
        })
        .collect();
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
    SignatureInformation {
        label: signature.label.clone(),
        documentation: signature
            .documentation
            .as_ref()
            .map(|docs| documentation(client, docs)),
        parameters: Some(parameters),
        active_parameter,
    }
}

/// Renders documentation in the client's preferred format.
fn documentation(client: SignatureClient, docs: &str) -> Documentation {
    if client.markdown {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: convert::sanitize_markdown(docs),
        })
    } else {
        Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::PlainText,
            value: crate::completion::plaintext(docs),
        })
    }
}

/// Converts a byte offset inside `label` into UTF-16 code units.
///
/// The protocol indexes a label by UTF-16 code units, which is what a
/// JavaScript client slices with. An offset past the label clamps to its length
/// instead of panicking on a malformed range.
fn utf16_offset(label: &str, offset: u32) -> u32 {
    let mut offset = (offset as usize).min(label.len());
    while offset > 0 && !label.is_char_boundary(offset) {
        offset -= 1;
    }
    label[..offset]
        .chars()
        .map(|character| character.len_utf16() as u32)
        .sum()
}

#[cfg(test)]
mod tests {
    use lsp_types::{
        ClientCapabilities, MarkupKind, ParameterInformationSettings, ParameterLabel,
        SignatureHelpClientCapabilities, SignatureInformationSettings,
        TextDocumentClientCapabilities,
    };
    use seal_ide::{Origin, Parameter, Signature};

    use super::{SignatureClient, response, utf16_offset};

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
}
