//! Turns candidates into the editor-neutral signature-help model.
//!
//! The label is built once here: a checked signature supplies its call-site
//! form, a recovered declaration supplies its source spelling, the
//! declaration's syntax supplies the written names, and this module applies the
//! single-line and byte-cap rules. Nothing parses the label back.

use seal_ide_db::{RenderedSignature, RootDatabase};
use seal_lexer::Lexed;
use seal_vfs::TextRange;

use crate::hover::declaration;
use crate::{Cancellable, CancellationToken};

use super::SignatureHelp;
use super::candidates::{Body, Candidate, slice};
use super::names;
use super::scan::{self, CallSite};
use super::text::{floor_char_boundary, single_line};
use super::{MAX_DOCUMENTATION_BYTES, MAX_LABEL_BYTES, MAX_SIGNATURES, Parameter, Signature};

/// Builds the help model for the candidates of one call site.
///
/// `previous` is the label of the signature the client had selected, which a
/// retrigger keeps so the tooltip does not jump while the user types.
pub(crate) fn help(
    db: &RootDatabase,
    lexed: &Lexed,
    site: &CallSite,
    offset: u32,
    candidates: &[Candidate],
    previous: Option<&str>,
    cancel: &CancellationToken,
) -> Cancellable<SignatureHelp> {
    cancel.check()?;
    let index = scan::argument_index(lexed, site, offset);
    let ordered = order(candidates, index);
    let mut signatures = Vec::with_capacity(ordered.len().min(MAX_SIGNATURES));
    let mut arities = Vec::with_capacity(signatures.capacity());
    for candidate in ordered.iter().take(MAX_SIGNATURES) {
        cancel.check()?;
        arities.push(candidate.arity);
        signatures.push(signature(db, candidate));
    }
    let active_signature = previous
        .and_then(|label| {
            signatures
                .iter()
                .position(|signature| signature.label == label)
        })
        .or_else(|| arities.iter().position(|arity| *arity > index))
        .unwrap_or(0)
        .min(signatures.len().saturating_sub(1));
    let declared = signatures
        .get(active_signature)
        .map_or(0, |signature| signature.parameters.len());
    let active_parameter = scan::active_parameter(lexed, site, offset, declared);
    Ok(SignatureHelp {
        signatures,
        active_signature: Some(active_signature),
        active_parameter,
    })
}

/// Orders candidates: exact first, then those that can take the caret's
/// argument, then the remainder, keeping declaration order inside each group.
fn order(candidates: &[Candidate], index: usize) -> Vec<&Candidate> {
    let mut ordered: Vec<&Candidate> = candidates.iter().collect();
    ordered.sort_by_key(
        |candidate| match (candidate.exact, candidate.arity > index) {
            (true, _) => 0,
            (false, true) => 1,
            (false, false) => 2,
        },
    );
    ordered
}

/// Renders one candidate into its protocol-independent form.
fn signature(db: &RootDatabase, candidate: &Candidate) -> Signature {
    let (rendered, partial) = match &candidate.body {
        Body::Semantic(facts) => {
            let names = candidate
                .key
                .map(|key| names::parameter_names(db, &key))
                .unwrap_or_default();
            (facts.call_site(&names), false)
        }
        Body::Syntactic(signature) => (
            RenderedSignature {
                text: signature.text.clone(),
                parameters: signature.parameters.clone(),
            },
            signature.partial,
        ),
    };
    // A control character never survives either renderer, but if one did, the
    // byte ranges would no longer describe the sanitized text, so they are
    // dropped.
    let (text, parameters) = if rendered.text.chars().any(char::is_control) {
        (single_line(&rendered.text), Vec::new())
    } else {
        (rendered.text, rendered.parameters)
    };
    let (label, ranges) = cap_label(&text, &parameters);
    let parameters = ranges
        .into_iter()
        .map(|range| Parameter {
            label: slice(&label, range).to_owned(),
            range,
        })
        .collect();
    let documentation = candidate
        .documentation_key
        .and_then(|key| declaration::item_docs(db, &key))
        .map(cap_documentation);
    Signature {
        label,
        parameters,
        documentation,
        active_parameter: None,
        partial,
        origin: candidate.origin,
    }
}

/// Caps a label and keeps only the parameter ranges that survive the cut.
///
/// The cut never lands inside a parameter label: it moves to that parameter's
/// start instead, so a client that highlights a range still highlights a whole
/// parameter.
pub(super) fn cap_label(text: &str, parameters: &[TextRange]) -> (String, Vec<TextRange>) {
    if text.len() <= MAX_LABEL_BYTES {
        return (text.to_owned(), parameters.to_vec());
    }
    let mut cut = floor_char_boundary(text, MAX_LABEL_BYTES.saturating_sub(1));
    if let Some(partial) = parameters
        .iter()
        .find(|range| range.start < cut as u32 && range.end > cut as u32)
    {
        cut = partial.start as usize;
    }
    let kept: Vec<TextRange> = parameters
        .iter()
        .copied()
        .filter(|range| range.end as usize <= cut)
        .collect();
    let mut label = text[..cut].trim_end_matches([' ', ',']).to_owned();
    let closed = text.ends_with(')');
    label.push('…');
    if closed {
        label.push(')');
    }
    (label, kept)
}

/// Caps the documentation at a char boundary.
pub(super) fn cap_documentation(docs: String) -> String {
    if docs.len() <= MAX_DOCUMENTATION_BYTES {
        return docs;
    }
    let cut = floor_char_boundary(&docs, MAX_DOCUMENTATION_BYTES);
    docs[..cut].to_owned()
}

#[cfg(test)]
mod tests {
    use seal_vfs::TextRange;

    use super::{cap_label, single_line};

    #[test]
    fn a_label_is_single_line_and_capped() {
        assert_eq!(
            single_line("func add(\n  a: i32,\n  b: i32\n)"),
            "func add( a: i32, b: i32 )"
        );
        assert_eq!(single_line("  func\tadd  "), "func add");
        let long = format!("func f({})", "a: i32, ".repeat(400));
        let (label, _) = cap_label(&long, &[]);
        assert!(label.len() <= 1026, "{}", label.len());
        assert!(label.ends_with("…)"), "{label}");
    }

    #[test]
    fn parameter_ranges_are_ordered_and_inside_the_label() {
        let label = "func add(a: i32, b: i32)";
        let parameters = [TextRange::new(9, 15), TextRange::new(17, 23)];
        let (text, ranges) = cap_label(label, &parameters);
        assert_eq!(text, label);
        let mut previous = 0;
        for range in ranges {
            assert!(range.start >= previous);
            previous = range.end;
            assert!(range.end as usize <= text.len());
            assert!(!text[range.start as usize..range.end as usize].is_empty());
        }
    }

    #[test]
    fn the_cap_drops_whole_parameter_labels() {
        let mut label = String::from("func many(");
        let mut parameters = Vec::new();
        for index in 0..200 {
            if index > 0 {
                label.push_str(", ");
            }
            let start = label.len();
            label.push_str(&format!("value{index}: i32"));
            parameters.push(TextRange::new(start as u32, label.len() as u32));
        }
        label.push(')');
        let (capped, kept) = cap_label(&label, &parameters);
        assert!(capped.len() <= 1026, "{}", capped.len());
        assert!(capped.ends_with("…)"), "{capped}");
        assert!(kept.len() < parameters.len());
        assert!(!kept.is_empty());
        for range in kept {
            assert!(range.end as usize <= capped.len());
            let text = &capped[range.start as usize..range.end as usize];
            assert!(text.starts_with("value"), "{text}");
            assert!(text.ends_with(": i32"), "{text}");
        }
    }
}
