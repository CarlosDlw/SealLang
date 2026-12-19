//! The macro expansions of a file, as protocol values.
//!
//! A generated document has no path, so the protocol cannot address it by name.
//! It can address it by the call that produced it: the call is written in a real
//! file, and the author acts on it. This module renders one lens per call, and
//! the lens carries the address of the document the call produced, which is the
//! same address every other request on that document uses.

use lsp_types::{CodeLens, Command};
use seal_ide::{ExpansionStep, ExpansionTarget};
use seal_vfs::{LineIndex, PositionEncoding, VfsPath};
use serde::{Deserialize, Serialize};

use crate::budget::{Budget, STRUCTURAL_MAX_ITEMS, STRUCTURAL_TOTAL_MAX_BYTES};
use crate::convert;
use crate::document;

/// The identifier of the client command that opens an expansion.
pub(crate) const SHOW_EXPANSION_COMMAND: &str = "seal.showExpansion";
/// The label of the lens the server renders.
pub(crate) const SHOW_EXPANSION_TITLE: &str = "Show expansion";

/// The address of one generated document, as the client passes it back.
///
/// The client never reads the address: it receives it from a lens or from a
/// navigation target and returns it unchanged. The server resolves it against
/// the revision it holds, so an edit that moves the call either finds the
/// document at its new place or answers that nothing is there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TargetArgument {
    /// The URI of the generated document.
    pub uri: String,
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

/// One rendered lens and the address of the document it opens.
///
/// The server records the address when it answers, so the pair travels
/// together: a lens whose address was dropped would open nothing.
pub(crate) struct RenderedLens {
    /// The lens the client shows.
    pub lens: CodeLens,
    /// The address of the document the lens opens.
    pub uri: String,
}

/// Selects the expansion targets that fit the structural protocol budget.
pub(crate) fn select_targets(targets: &[ExpansionTarget]) -> (Vec<ExpansionTarget>, bool) {
    let mut budget = Budget::new(STRUCTURAL_TOTAL_MAX_BYTES, STRUCTURAL_MAX_ITEMS);
    let mut selected = Vec::new();
    let mut truncated = false;
    for target in targets {
        seal_cancel::checkpoint();
        let bytes = target.name.len().saturating_mul(2).saturating_add(256);
        if !budget.take(bytes) {
            truncated = true;
            break;
        }
        selected.push(target.clone());
    }
    if budget.truncated() {
        truncated = true;
    }
    (selected, truncated)
}

/// Renders the lens of every expansion whose call lies in `path`.
///
/// `index` is the line index of the file the calls are in, and `encoding` is
/// the session's, so the lens covers the call as the client shows it. `base`
/// names the steps that reach the file of the calls, when that file is itself
/// a generated document; it is empty for a real file. The address of each
/// document is built here, once, so the client and the server agree on it
/// without a second request.
pub(crate) fn lenses(
    index: &LineIndex,
    encoding: PositionEncoding,
    path: &VfsPath,
    base: &[ExpansionStep],
    targets: &[ExpansionTarget],
) -> Vec<RenderedLens> {
    let mut lenses = Vec::with_capacity(targets.len());
    for (position, target) in targets.iter().enumerate() {
        seal_cancel::checkpoint();
        let order = targets[..position]
            .iter()
            .filter(|other| other.call_site == target.call_site)
            .count();
        let Ok(order) = u32::try_from(order) else {
            continue;
        };
        let mut steps = base.to_vec();
        steps.push(ExpansionStep {
            offset: target.call_site.start,
            index: order,
        });
        let Some(uri) = document::expansion_uri(path, &steps) else {
            continue;
        };
        let start = convert::position(index, target.call_site.start, encoding);
        let end = convert::position(index, target.call_site.end, encoding);
        lenses.push(RenderedLens {
            lens: CodeLens {
                range: lsp_types::Range { start, end },
                command: Some(Command {
                    title: SHOW_EXPANSION_TITLE.to_owned(),
                    command: SHOW_EXPANSION_COMMAND.to_owned(),
                    arguments: Some(vec![serde_json::json!(TargetArgument {
                        uri: uri.as_str().to_owned(),
                    })]),
                }),
                data: None,
            },
            uri: uri.as_str().to_owned(),
        });
    }
    lenses
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::Position;
    use seal_ide::{ExpansionStep, ExpansionTarget};
    use seal_vfs::{FileId, LineIndex, PositionEncoding, TextRange, VfsPath};

    use super::{
        Document, SHOW_EXPANSION_COMMAND, SHOW_EXPANSION_TITLE, TargetArgument, lenses,
        select_targets,
    };

    const SOURCE: &str =
        "use std::supermacro::ok;\n@derive(marker)\npublic struct User { id: i32 }\n";

    fn index() -> LineIndex {
        LineIndex::new(Arc::from(SOURCE)).expect("the source fits the offset space")
    }

    fn path() -> VfsPath {
        VfsPath::parse("/ws/src/lib.sl").expect("the path parses")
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
    fn a_call_gets_one_lens_that_carries_the_address_of_its_document() {
        let start = u32::try_from(SOURCE.find("@derive").expect("the attribute is there"))
            .expect("the source is small");
        let end = start + "@derive(marker)".len() as u32;
        let targets = vec![target(start, end, "expansion of src/lib.sl:2:1")];
        let rendered = lenses(&index(), PositionEncoding::Utf8, &path(), &[], &targets);
        assert_eq!(rendered.len(), 1);
        let lens = &rendered[0].lens;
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
            .expect("the command names a document");
        assert_eq!(arguments.len(), 1);
        let argument: TargetArgument =
            serde_json::from_value(arguments[0].clone()).expect("the argument decodes");
        assert_eq!(
            argument.uri,
            format!("seal-expansion:/ws/src/lib.sl?at={start}:0"),
            "the address is the call that produced the document"
        );
    }

    #[test]
    fn the_lenses_of_one_call_are_numbered() {
        let targets = vec![
            target(10, 20, "first"),
            target(10, 20, "second"),
            target(30, 40, "third"),
        ];
        let rendered = lenses(&index(), PositionEncoding::Utf8, &path(), &[], &targets);
        let uris: Vec<String> = rendered.iter().map(|lens| lens.uri.clone()).collect();
        assert_eq!(
            uris,
            vec![
                "seal-expansion:/ws/src/lib.sl?at=10:0".to_owned(),
                "seal-expansion:/ws/src/lib.sl?at=10:1".to_owned(),
                "seal-expansion:/ws/src/lib.sl?at=30:0".to_owned(),
            ],
            "each call numbers its own lenses"
        );
    }

    #[test]
    fn a_call_inside_a_generated_document_keeps_the_steps_before_it() {
        let base = [ExpansionStep {
            offset: 40,
            index: 1,
        }];
        let targets = vec![target(10, 20, "nested")];
        let rendered = lenses(&index(), PositionEncoding::Utf8, &path(), &base, &targets);
        assert_eq!(rendered.len(), 1);
        assert_eq!(
            rendered[0].uri, "seal-expansion:/ws/src/lib.sl?at=40:1;10:0",
            "the address names the outer call and then the nested one"
        );
    }

    #[test]
    fn oversized_target_lists_are_capped() {
        let targets = (0..5_000)
            .map(|position| target(position, position + 1, "expansion"))
            .collect::<Vec<_>>();
        let (selected, truncated) = select_targets(&targets);
        assert!(truncated);
        assert_eq!(selected.len(), crate::budget::STRUCTURAL_MAX_ITEMS);

        let bulky = (0..40)
            .map(|position| target(position, position + 1, &"n".repeat(40_000)))
            .collect::<Vec<_>>();
        let (selected, truncated) = select_targets(&bulky);
        assert!(truncated);
        assert!(selected.len() < bulky.len());
    }

    #[test]
    fn a_document_carries_the_name_and_the_text() {
        let document = Document {
            name: "expansion of src/lib.sl:2:1".to_owned(),
            text: "func marker_USER() {}".to_owned(),
        };
        let encoded = serde_json::to_value(&document).expect("the document encodes");
        assert_eq!(encoded["name"], "expansion of src/lib.sl:2:1");
        assert_eq!(encoded["text"], "func marker_USER() {}");
    }
}
