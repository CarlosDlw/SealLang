//! Signature help for a `@supermacro` invocation.
//!
//! The declaration states the shape of a call with `signature(...)`, so the
//! editor describes that shape instead of the implementation signature: the
//! caller writes `info!("db": "hi", value)`, never `input: Invocation`. The
//! caret's parameter comes from the same matcher the compiler validates with, so
//! the tooltip and the diagnostic cannot disagree about which entry the caller
//! is filling.

use seal_attributes::{
    Signature, SignatureKind, SignatureMarker, SignatureParameter, parameter_at,
};
use seal_ide_db::{MacroSignatureFacts, RootDatabase};
use seal_span::Span;
use seal_vfs::{FileId, TextRange};

use crate::hover::declaration;
use crate::macros;

use super::candidates::origin_of;
use super::render::{cap_documentation, cap_label};
use super::{Parameter, Signature as HelpSignature, SignatureHelp};

/// Returns the signature help for the invocation under the caret.
///
/// The call record already carries the path and the whole argument group; the
/// offset must be past the path so a hover on the name stays a hover.
pub(crate) fn help(db: &RootDatabase, file: FileId, offset: u32) -> Option<SignatureHelp> {
    let snapshot = db.semantic_snapshot(file)?;
    let call = snapshot
        .file
        .supermacro_calls()
        .iter()
        .find(|call| call.call_range.contains(offset) && offset > call.range.end)?;
    let facts = crate::facts::macro_facts(db, &call.target);
    let signature = facts.as_ref().and_then(|facts| facts.signature.as_ref());
    let (label, parameters, active) = match signature {
        Some(signature) => declared(db, &call.macro_name, signature, file, offset),
        // A macro that states no shape takes raw tokens, and the tooltip says
        // exactly that instead of inventing a parameter list.
        None => raw(&call.macro_name),
    };
    let (label, ranges) = cap_label(&label, &parameters);
    let parameters = ranges
        .into_iter()
        .map(|range| Parameter {
            label: label[range.start as usize..range.end as usize].to_owned(),
            range,
        })
        .collect();
    let documentation = declaration::item_docs(db, &call.target).map(cap_documentation);
    Some(SignatureHelp {
        signatures: vec![HelpSignature {
            label,
            parameters,
            documentation,
            active_parameter: active,
            partial: false,
            origin: origin_of(db, call.target),
        }],
        active_signature: Some(0),
        active_parameter: active,
    })
}

/// Renders the declared shape and selects the entry the caret fills.
fn declared(
    db: &RootDatabase,
    name: &str,
    signature: &MacroSignatureFacts,
    file: FileId,
    offset: u32,
) -> (String, Vec<TextRange>, Option<usize>) {
    let spec = spec(signature);
    let mut label = format!("{name}!(");
    let mut parameters = Vec::with_capacity(signature.parameters.len());
    for (index, parameter) in signature.parameters.iter().enumerate() {
        if index > 0 {
            label.push_str(", ");
        }
        let start = label.len() as u32;
        label.push_str(db.symbol_name(parameter.name));
        label.push_str(": ");
        label.push_str(parameter.kind.name());
        label.push_str(marker_text(parameter.marker));
        parameters.push(TextRange::new(start, label.len() as u32));
    }
    label.push(')');
    let active = active_parameter(db, file, offset, &spec);
    (label, parameters, active)
}

/// Renders the shape of a macro that declares none.
fn raw(name: &str) -> (String, Vec<TextRange>, Option<usize>) {
    let label = format!("{name}!(tokens)");
    let start = label.find("tokens").unwrap_or(0) as u32;
    let range = TextRange::new(start, start + "tokens".len() as u32);
    (label, vec![range], Some(0))
}

/// Returns the declared entries as the matcher reads them.
///
/// The facts carry names as text, so they are interned here; the spans belong to
/// the declaration and are only used to point at it in a diagnostic, which the
/// editor never emits.
fn spec(signature: &MacroSignatureFacts) -> Signature {
    Signature {
        parameters: signature
            .parameters
            .iter()
            .map(|parameter| SignatureParameter {
                name: parameter.name,
                name_span: Span::default(),
                kind: parameter.kind,
                kind_span: Span::default(),
                marker: parameter.marker,
                span: Span::default(),
            })
            .collect(),
    }
}

/// Returns the parameter the caret fills, read from the written arguments.
fn active_parameter(
    db: &RootDatabase,
    file: FileId,
    offset: u32,
    spec: &Signature,
) -> Option<usize> {
    let parse = db.parse(file)?;
    let call = macros::call_at(&parse.ast, offset)?;
    let seal_ast::TokenTree::Group { tokens, .. } = &call.args else {
        return None;
    };
    let arguments = seal_attributes::arguments(tokens);
    let index = seal_attributes::argument_index(tokens, offset);
    parameter_at(spec, &arguments, index)
}

/// Returns the cardinality marker as the declaration spells it.
fn marker_text(marker: SignatureMarker) -> &'static str {
    match marker {
        SignatureMarker::Required => "",
        SignatureMarker::Repetition => "*",
        SignatureMarker::Optional => "?",
    }
}

/// Returns the labels the call writes as `field` arguments.
///
/// A `format` literal's `{name}` holes select these labels, so the editor reads
/// them from the call itself: the declaration says which parameters are fields,
/// and the caller says which names it wrote.
pub(crate) fn field_labels(db: &RootDatabase, file: FileId, offset: u32) -> Vec<String> {
    let Some(snapshot) = db.semantic_snapshot(file) else {
        return Vec::new();
    };
    let Some(call) = snapshot
        .file
        .supermacro_calls()
        .iter()
        .find(|call| call.call_range.contains(offset) && offset > call.range.end)
    else {
        return Vec::new();
    };
    let Some(signature) =
        crate::facts::macro_facts(db, &call.target).and_then(|facts| facts.signature)
    else {
        return Vec::new();
    };
    let spec = spec(&signature);
    let Some(parse) = db.parse(file) else {
        return Vec::new();
    };
    let Some(written) = macros::call_at(&parse.ast, offset) else {
        return Vec::new();
    };
    let seal_ast::TokenTree::Group { tokens, .. } = &written.args else {
        return Vec::new();
    };
    let arguments = seal_attributes::arguments(tokens);
    let Some(assignment) = seal_attributes::assignment(&spec, &arguments) else {
        return Vec::new();
    };
    let mut labels = Vec::new();
    for (argument, parameter) in arguments.iter().zip(&assignment) {
        if signature.parameters[*parameter].kind != SignatureKind::Field {
            continue;
        }
        let Some(seal_ast::TokenTree::Token(name)) = argument.first() else {
            continue;
        };
        let seal_lexer::TokenKind::Ident(symbol) = name.kind else {
            continue;
        };
        labels.push(db.symbol_name(symbol).to_owned());
    }
    labels
}

/// Returns the kind a caret in this position writes, for completion.
pub(crate) fn kind_at(db: &RootDatabase, file: FileId, offset: u32) -> Option<SignatureKind> {
    let snapshot = db.semantic_snapshot(file)?;
    let call = snapshot
        .file
        .supermacro_calls()
        .iter()
        .find(|call| call.call_range.contains(offset) && offset > call.range.end)?;
    let signature = crate::facts::macro_facts(db, &call.target)?.signature?;
    let spec = spec(&signature);
    let parameter = active_parameter(db, file, offset, &spec)?;
    signature
        .parameters
        .get(parameter)
        .map(|parameter| parameter.kind)
}
