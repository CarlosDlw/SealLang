//! The macro expansions of a file, as protocol values.
//!
//! A generated document has no path, so the protocol cannot address it. What it
//! can address is the call that produced it: the call is written in a real
//! file, and the author acts on it. This module renders one lens per call, and
//! turns the answer back into the document request: the lens carries the
//! call-site position it was rendered for, the client returns it unchanged, and
//! the server resolves it against the revision it now holds.

use lsp_types::{CodeLens, Command};
use seal_ide::ExpansionTarget;
use seal_vfs::{LineIndex, PositionEncoding};
use serde::{Deserialize, Serialize};

use crate::convert;

/// The identifier of the client command that opens an expansion.
pub(crate) const SHOW_EXPANSION_COMMAND: &str = "seal.showExpansion";
/// The label of the lens the server renders.
pub(crate) const SHOW_EXPANSION_TITLE: &str = "Show expansion";

/// One expansion call site, as the client passes it back.
///
/// The position is the start of the call in the file the client named, in the
/// encoding the session negotiated, and `index` orders the expansions of that
/// one call. The server resolves the three fields against its current revision,
/// so an edit that moves the call either finds the document at its new place
/// (the client re-requests the lenses) or answers that nothing is there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TargetArgument {
    /// The URI of the file that holds the call.
    pub uri: String,
    /// The zero-based line of the call.
    pub line: u32,
    /// The zero-based column of the call, in the negotiated encoding.
    pub character: u32,
    /// Which expansion of that call to open.
    #[serde(default)]
    pub index: u32,
}

/// One expansion document, as the client renders it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Document {
    /// The displayed name of the document.
    pub name: String,
    /// The text of the document: the printed expansion.
    pub text: String,
}

impl Document {
    /// Renders the answer to a document request.
    pub(crate) fn new(target: &ExpansionTarget) -> Self {
        Self {
            name: target.name.clone(),
            text: target.text.to_string(),
        }
    }
}

/// Renders the lens of every expansion whose call lies in `uri`.
///
/// `index` is the line index of the file the calls are in, and `encoding` is
/// the session's, so the position the lens carries is the position the client
/// computes for that call.
pub(crate) fn lenses(
    index: &LineIndex,
    encoding: PositionEncoding,
    uri: &str,
    targets: &[ExpansionTarget],
) -> Vec<CodeLens> {
    let mut lenses = Vec::with_capacity(targets.len());
    for (position, target) in targets.iter().enumerate() {
        let order = targets[..position]
            .iter()
            .filter(|other| other.call_site == target.call_site)
            .count();
        let start = convert::position(index, target.call_site.start, encoding);
        let end = convert::position(index, target.call_site.end, encoding);
        let argument = TargetArgument {
            uri: uri.to_owned(),
            line: start.line,
            character: start.character,
            index: u32::try_from(order).expect("a call has fewer than 2^32 expansions"),
        };
        lenses.push(CodeLens {
            range: lsp_types::Range { start, end },
            command: Some(Command {
                title: SHOW_EXPANSION_TITLE.to_owned(),
                command: SHOW_EXPANSION_COMMAND.to_owned(),
                arguments: Some(vec![serde_json::json!(argument)]),
            }),
            data: None,
        });
    }
    lenses
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::Position;
    use seal_ide::ExpansionTarget;
    use seal_vfs::{FileId, LineIndex, PositionEncoding, TextRange};

    use super::{Document, SHOW_EXPANSION_COMMAND, SHOW_EXPANSION_TITLE, TargetArgument, lenses};

    const SOURCE: &str =
        "use std::supermacro::ok;\n@derive(marker)\npublic struct User { id: i32 }\n";

    fn index() -> LineIndex {
        LineIndex::new(Arc::from(SOURCE)).expect("the source fits the offset space")
    }

    fn target(start: u32, end: u32, name: &str) -> ExpansionTarget {
        ExpansionTarget {
            file: FileId::synthetic(start),
            name: name.to_owned(),
            text: Arc::from("func marker_USER() {}"),
            call_site: TextRange::new(start, end),
        }
    }

    #[test]
    fn a_call_gets_one_lens_that_carries_its_position() {
        let start = u32::try_from(SOURCE.find("@derive").expect("the attribute is there"))
            .expect("the source is small");
        let end = start + "@derive(marker)".len() as u32;
        let targets = vec![target(start, end, "expansion of src/lib.sl:2:1")];
        let rendered = lenses(
            &index(),
            PositionEncoding::Utf8,
            "file:///ws/src/lib.sl",
            &targets,
        );
        assert_eq!(rendered.len(), 1);
        let lens = &rendered[0];
        assert_eq!(
            lens.range.start,
            Position::new(1, 0),
            "the lens starts where the call starts"
        );
        assert_eq!(
            lens.range.end,
            Position::new(1, "@derive(marker)".len() as u32),
            "the lens covers the call"
        );
        let command = lens.command.as_ref().expect("the lens carries a command");
        assert_eq!(command.title, SHOW_EXPANSION_TITLE);
        assert_eq!(command.command, SHOW_EXPANSION_COMMAND);
        let arguments = command
            .arguments
            .as_ref()
            .expect("the command names a target");
        assert_eq!(arguments.len(), 1);
        let argument: TargetArgument =
            serde_json::from_value(arguments[0].clone()).expect("the argument decodes");
        assert_eq!(
            argument,
            TargetArgument {
                uri: "file:///ws/src/lib.sl".to_owned(),
                line: 1,
                character: 0,
                index: 0,
            }
        );
    }

    #[test]
    fn the_lenses_of_one_call_are_numbered() {
        let targets = vec![
            target(10, 20, "first"),
            target(10, 20, "second"),
            target(30, 40, "third"),
        ];
        let rendered = lenses(
            &index(),
            PositionEncoding::Utf8,
            "file:///ws/src/lib.sl",
            &targets,
        );
        let indexes: Vec<u32> = rendered
            .iter()
            .map(|lens| {
                let arguments = lens
                    .command
                    .as_ref()
                    .and_then(|command| command.arguments.as_ref())
                    .expect("every lens carries a target");
                serde_json::from_value::<TargetArgument>(arguments[0].clone())
                    .expect("the argument decodes")
                    .index
            })
            .collect();
        assert_eq!(indexes, vec![0, 1, 0], "each call numbers its own lenses");
    }

    #[test]
    fn a_document_carries_the_name_and_the_text() {
        let target = target(10, 20, "expansion of src/lib.sl:2:1");
        let document = Document::new(&target);
        assert_eq!(document.name, "expansion of src/lib.sl:2:1");
        assert_eq!(document.text, "func marker_USER() {}");
    }

    #[test]
    fn an_argument_without_an_index_names_the_first_expansion() {
        let argument: TargetArgument =
            serde_json::from_str(r#"{"uri":"file:///ws/a.sl","line":0,"character":3}"#)
                .expect("the argument decodes");
        assert_eq!(argument.index, 0);
    }
}
