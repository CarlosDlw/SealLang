//! Editor-neutral signature help.
//!
//! A request finds the call whose argument list contains the caret by scanning
//! tokens, resolves the callee through the semantic facts and then the module
//! scope, and returns the call-site form of each candidate: the label, one
//! range per parameter, and the declaration's documentation. The protocol layer
//! converts the result; nothing here knows `lsp_types`.

mod candidates;
mod fallback;
mod names;
mod render;
mod scan;
mod text;

use seal_ide_db::RootDatabase;
use seal_vfs::{FileId, TextRange};

use crate::{Cancellable, CancellationToken, Origin};

/// The largest number of signatures one response may carry.
pub(crate) const MAX_SIGNATURES: usize = 16;
/// The largest accepted label in bytes.
pub(crate) const MAX_LABEL_BYTES: usize = 1024;
/// The largest attached documentation in bytes.
pub(crate) const MAX_DOCUMENTATION_BYTES: usize = 64 * 1024;

/// The signature help for one call site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureHelp {
    /// The signatures of the callables the callee can name.
    pub signatures: Vec<Signature>,
    /// The index of the signature the editor should select.
    pub active_signature: Option<usize>,
    /// The index of the parameter the caret is filling.
    pub active_parameter: Option<usize>,
}

/// One callable's call-site signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    /// The rendered signature, one line.
    pub label: String,
    /// The parameters, in call-site order.
    pub parameters: Vec<Parameter>,
    /// The declaration's documentation, sanitized and capped.
    pub documentation: Option<String>,
    /// The parameter this signature makes active.
    pub active_parameter: Option<usize>,
    /// Whether the declaration was still being typed.
    pub partial: bool,
    /// The package the declaration comes from.
    pub origin: Origin,
}

/// One parameter of a signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    /// The parameter's label text.
    pub label: String,
    /// The byte range of `label` inside the signature's label.
    pub range: TextRange,
}

/// Returns the signature help at `offset`, or `None` outside a call.
///
/// `previous` is the label of the signature the client had selected; a
/// retrigger keeps that selection when the new answer still carries it.
pub(crate) fn signature_help(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    offset: u32,
    previous: Option<&str>,
    cancel: &CancellationToken,
) -> Cancellable<Option<SignatureHelp>> {
    cancel.check()?;
    if let Some(help) = supermacro_signature(db, file, offset) {
        return Ok(Some(help));
    }
    let Some(lexed) = crate::lex::lex(db, file, text) else {
        return Ok(None);
    };
    let offset = offset.min(text.len() as u32);
    let parse = db.parse(file);
    let ast = parse.as_ref().map(|parse| &parse.ast);
    let Some(site) = scan::scan(&lexed, ast, offset) else {
        return Ok(None);
    };
    cancel.check()?;
    let candidates = candidates::collect(db, file, text, &site, offset, cancel)?;
    if candidates.is_empty() {
        return Ok(None);
    }
    cancel.check()?;
    render::help(db, &lexed, &site, offset, &candidates, previous, cancel).map(Some)
}

/// Returns signature help for a supermacro invocation under the caret.
///
/// A supermacro receives one token-stream parameter, so the editor describes
/// that parameter no matter how many tokens the caller wrote. The call record
/// already carries the path and the whole argument group; the offset must be
/// past the path so a hover on the name stays a hover.
fn supermacro_signature(db: &RootDatabase, file: FileId, offset: u32) -> Option<SignatureHelp> {
    let snapshot = db.semantic_snapshot(file)?;
    let call = snapshot
        .file
        .supermacro_calls()
        .iter()
        .find(|call| call.call_range.contains(offset) && offset > call.range.end)?;
    let label = format!("{}!(input: Invocation)", call.macro_name);
    let parameter = "input: Invocation".to_owned();
    let parameter_range = TextRange::new(
        label.find(&parameter)? as u32,
        (label.find(&parameter)? + parameter.len()) as u32,
    );
    Some(SignatureHelp {
        signatures: vec![Signature {
            label,
            parameters: vec![Parameter {
                label: parameter,
                range: parameter_range,
            }],
            documentation: None,
            active_parameter: Some(0),
            partial: false,
            origin: Origin::Workspace,
        }],
        active_signature: Some(0),
        active_parameter: Some(0),
    })
}
