//! Positions that survive body edits and line shifts.
//!
//! A [`SpanAnchor`] names a range by a stable base and two byte offsets from
//! that base. Header tokens are addressed by ordinal in the file's
//! [`HeaderItemTree`], owner-relative spans by the item that owns them, and
//! generated-document spans by their offset in the expansion text. Resolution
//! reads the current [`HeaderLayout`] or expansion text and clamps the result
//! to the current file length.

use std::collections::BTreeMap;
use std::sync::Arc;

use seal_vfs::{FileId, TextRange};

use super::header_tree::HeaderLayout;
use crate::{
    Applicability, Diagnostic, DiagnosticTag, Expansion, RelatedDiagnostic, Severity, Suggestion,
    SuggestionEdit,
};

/// The stable base one anchored endpoint is measured from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AnchorBase {
    /// The `ordinal`th header lexeme of the file.
    HeaderToken(u32),
    /// The start of the current item with raw AST id `item`.
    Item(u32),
    /// Offset zero of a generated expansion document.
    Document,
}

/// One endpoint of an anchored range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AnchorPoint {
    /// What the offset is measured from.
    pub(crate) base: AnchorBase,
    /// Signed byte offset from the base start.
    pub(crate) offset: i64,
}

impl AnchorPoint {
    fn new(base: AnchorBase, offset: i64) -> Self {
        Self { base, offset }
    }
}

/// A range addressed in position-independent terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SpanAnchor {
    /// The file the anchored range resolves in.
    pub(crate) file: FileId,
    /// The stable start endpoint.
    pub(crate) start: AnchorPoint,
    /// The stable end endpoint.
    pub(crate) end: AnchorPoint,
}

impl SpanAnchor {
    /// Anchors both endpoints against the same base.
    pub(crate) fn relative(
        file: FileId,
        base: AnchorBase,
        start: u32,
        end: u32,
        origin: u32,
    ) -> Self {
        Self {
            file,
            start: AnchorPoint::new(base, i64::from(start) - i64::from(origin)),
            end: AnchorPoint::new(base, i64::from(end) - i64::from(origin)),
        }
    }

    /// Returns every real file whose current layout is needed to resolve this
    /// anchor.
    pub(crate) fn layout_files(&self, files: &mut Vec<FileId>) {
        if self.file.is_synthetic() {
            return;
        }
        match self.start.base {
            AnchorBase::HeaderToken(_) | AnchorBase::Item(_) => files.push(self.file),
            AnchorBase::Document => {}
        }
    }
}

/// The current layouts and lengths used to resolve anchors.
#[derive(Clone, Default)]
pub(crate) struct AnchorTable {
    layouts: BTreeMap<FileId, Arc<HeaderLayout>>,
    lengths: BTreeMap<FileId, u32>,
    synthetic_lengths: BTreeMap<FileId, u32>,
}

impl AnchorTable {
    /// Inserts the current layout of a real file.
    pub(crate) fn insert_layout(&mut self, file: FileId, layout: Arc<HeaderLayout>) {
        self.lengths.insert(file, layout.text_len());
        self.layouts.insert(file, layout);
    }

    /// Inserts the current length of a file without a header layout.
    pub(crate) fn insert_length(&mut self, file: FileId, len: u32) {
        if file.is_synthetic() {
            self.synthetic_lengths.insert(file, len);
        } else {
            self.lengths.insert(file, len);
        }
    }

    /// Returns the length of `file` when known.
    pub(crate) fn length(&self, file: FileId) -> u32 {
        self.lengths
            .get(&file)
            .or_else(|| self.synthetic_lengths.get(&file))
            .copied()
            .unwrap_or(0)
    }

    /// Resolves one anchor against the current layouts.
    ///
    /// Returns `None` when a base (the item or the header token) no longer
    /// exists in the current layout. A caller discards the anchored value
    /// instead of showing it at offset zero.
    pub(crate) fn resolve(&self, anchor: &SpanAnchor) -> Option<(FileId, TextRange)> {
        let len = self.length(anchor.file);
        let start = self.resolve_point(anchor.file, anchor.start, len)?;
        let end = self.resolve_point(anchor.file, anchor.end, len)?;
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        Some((anchor.file, TextRange::new(start, end).clamp(len)))
    }

    fn resolve_point(&self, file: FileId, point: AnchorPoint, len: u32) -> Option<u32> {
        let origin = match point.base {
            AnchorBase::Document => 0,
            AnchorBase::Item(item) => self.layouts.get(&file)?.item(item)?.start,
            AnchorBase::HeaderToken(ordinal) => self.layouts.get(&file)?.lexeme(ordinal)?.start,
        };
        let resolved = i64::from(origin).saturating_add(point.offset);
        Some(resolved.clamp(0, i64::from(len)) as u32)
    }
}

/// The template of an anchored diagnostic: every field except its ranges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiagnosticTemplate {
    /// Severity.
    pub(crate) severity: Severity,
    /// Compiler code.
    pub(crate) code: Option<String>,
    /// Lint name.
    pub(crate) lint: Option<String>,
    /// Primary message.
    pub(crate) message: String,
    /// Primary label text.
    pub(crate) label: String,
    /// Notes.
    pub(crate) notes: Vec<String>,
    /// Helps.
    pub(crate) helps: Vec<String>,
    /// Tags.
    pub(crate) tags: Vec<DiagnosticTag>,
    /// Expansion trace without its call-site range.
    pub(crate) expansion: Option<AnchoredExpansionTrace>,
}

/// An expansion trace whose call site is anchored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredExpansionTrace {
    /// Matched rule index.
    pub(crate) rule: usize,
    /// Allocated mark.
    pub(crate) mark: u32,
    /// Parent expansion.
    pub(crate) parent: Option<u32>,
    /// Anchored call site.
    pub(crate) call_site: SpanAnchor,
}

/// One related label with its anchored range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredRelated {
    /// Anchored range.
    pub(crate) anchor: SpanAnchor,
    /// Label text.
    pub(crate) message: String,
}

/// One anchored suggestion edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredSuggestionEdit {
    /// Anchored range.
    pub(crate) anchor: SpanAnchor,
    /// Replacement text.
    pub(crate) text: String,
}

/// One anchored suggestion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredSuggestion {
    /// Explanation.
    pub(crate) message: String,
    /// Applicability.
    pub(crate) applicability: Applicability,
    /// Anchored edits.
    pub(crate) edits: Vec<AnchoredSuggestionEdit>,
}

/// An editor diagnostic whose ranges are position-independent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredDiagnostic {
    /// The file the primary range resolves in.
    pub(crate) file: FileId,
    /// The anchored primary range.
    pub(crate) anchor: SpanAnchor,
    /// The diagnostic fields that do not carry positions.
    pub(crate) template: DiagnosticTemplate,
    /// Anchored related labels.
    pub(crate) related: Vec<AnchoredRelated>,
    /// Anchored suggestions.
    pub(crate) suggestions: Vec<AnchoredSuggestion>,
}

impl AnchoredDiagnostic {
    /// Resolves the diagnostic into an editor value at current positions.
    ///
    /// Returns `None` when the primary anchor no longer resolves; a related
    /// label, suggestion edit, or expansion call site whose anchor no longer
    /// resolves is dropped instead of being placed at offset zero.
    pub(crate) fn resolve(
        &self,
        table: &AnchorTable,
    ) -> Option<crate::semantic::diagnostics::LocatedDiagnostic> {
        let (file, range) = table.resolve(&self.anchor)?;
        let related = self
            .related
            .iter()
            .filter_map(|related| {
                let (file, range) = table.resolve(&related.anchor)?;
                Some(RelatedDiagnostic {
                    file,
                    range,
                    message: related.message.clone(),
                })
            })
            .collect();
        let suggestions = self
            .suggestions
            .iter()
            .filter_map(|suggestion| {
                let edits: Vec<SuggestionEdit> = suggestion
                    .edits
                    .iter()
                    .filter_map(|edit| {
                        let (file, range) = table.resolve(&edit.anchor)?;
                        Some(SuggestionEdit {
                            file,
                            range,
                            text: edit.text.clone(),
                        })
                    })
                    .collect();
                (!edits.is_empty()).then(|| Suggestion {
                    message: suggestion.message.clone(),
                    applicability: suggestion.applicability,
                    edits,
                })
            })
            .collect();
        let expansion = self.template.expansion.as_ref().and_then(|trace| {
            let (file, range) = table.resolve(&trace.call_site)?;
            Some(Expansion {
                rule: trace.rule,
                mark: trace.mark,
                parent: trace.parent,
                call_site: RelatedDiagnostic {
                    file,
                    range,
                    message: "the expansion starts here".to_owned(),
                },
            })
        });
        Some(crate::semantic::diagnostics::LocatedDiagnostic {
            file,
            diagnostic: Diagnostic {
                severity: self.template.severity,
                code: self.template.code.clone(),
                lint: self.template.lint.clone(),
                message: self.template.message.clone(),
                label: self.template.label.clone(),
                range,
                related,
                notes: self.template.notes.clone(),
                helps: self.template.helps.clone(),
                suggestions,
                tags: self.template.tags.clone(),
                expansion,
            },
        })
    }

    /// Collects the real files whose layouts are needed to resolve this
    /// diagnostic.
    pub(crate) fn layout_files(&self, files: &mut Vec<FileId>) {
        self.anchor.layout_files(files);
        for related in &self.related {
            related.anchor.layout_files(files);
        }
        for suggestion in &self.suggestions {
            for edit in &suggestion.edits {
                edit.anchor.layout_files(files);
            }
        }
        if let Some(expansion) = &self.template.expansion {
            expansion.call_site.layout_files(files);
        }
    }
}

/// Anchors an absolute editor range in a real file or generated document.
///
/// `header` is the layout of the revision that produced `range`. For a body
/// span, the caller passes the body owner and its current item range so both
/// endpoints stay relative to that owner.
pub(crate) fn anchor_range(
    file: FileId,
    range: TextRange,
    header: Option<&HeaderLayout>,
    owner: Option<(u32, TextRange)>,
) -> SpanAnchor {
    if file.is_synthetic() {
        return SpanAnchor {
            file,
            start: AnchorPoint::new(AnchorBase::Document, i64::from(range.start)),
            end: AnchorPoint::new(AnchorBase::Document, i64::from(range.end)),
        };
    }
    if let Some((item, item_range)) = owner
        && range.start >= item_range.start
        && range.end <= item_range.end
    {
        return SpanAnchor::relative(
            file,
            AnchorBase::Item(item),
            range.start,
            range.end,
            item_range.start,
        );
    }
    let Some(header) = header else {
        return SpanAnchor::relative(file, AnchorBase::Document, range.start, range.end, 0);
    };
    let start = anchor_header_point(header, range.start);
    let end = anchor_header_point(header, range.end);
    SpanAnchor { file, start, end }
}

/// Anchors one endpoint to a header token of `layout`.
///
/// The token that starts at `offset` owns a boundary there; otherwise the
/// token that strictly contains `offset`, then the token that ends at it, is
/// used. An offset in whitespace between tokens anchors to the following token
/// with a negative offset, and an offset past the last token anchors to the
/// last token. Anchoring an end at the token end keeps a range that stops at a
/// token stable when the following whitespace or token changes.
fn anchor_header_point(layout: &HeaderLayout, offset: u32) -> AnchorPoint {
    if layout.len() == 0 {
        return AnchorPoint::new(AnchorBase::Document, i64::from(offset));
    }
    let mut starting = None;
    let mut inside = None;
    let mut ending = None;
    let mut following = None;
    let mut last = None;
    for index in 0..layout.len() {
        let Some(candidate) = layout.lexeme(index as u32) else {
            continue;
        };
        last = Some((index as u32, candidate.start));
        if candidate.start == offset {
            starting = Some((index as u32, candidate.start));
            break;
        }
        if candidate.start < offset && offset < candidate.end {
            inside = Some((index as u32, candidate.start));
            break;
        }
        if candidate.end == offset {
            ending = Some((index as u32, candidate.start));
        }
        if candidate.start > offset && following.is_none() {
            following = Some((index as u32, candidate.start));
        }
    }
    let (ordinal, origin) = starting
        .or(inside)
        .or(ending)
        .or(following)
        .or(last)
        .expect("a non-empty layout has at least one lexeme");
    AnchorPoint::new(
        AnchorBase::HeaderToken(ordinal),
        i64::from(offset) - i64::from(origin),
    )
}

/// Anchors an already converted editor diagnostic.
pub(crate) fn anchor_diagnostic<'a>(
    diagnostic: crate::semantic::diagnostics::LocatedDiagnostic,
    header_for: impl Fn(FileId) -> Option<&'a HeaderLayout>,
    owner: Option<(FileId, u32, TextRange)>,
) -> AnchoredDiagnostic {
    let primary_owner = owner.filter(|(file, _, _)| *file == diagnostic.file);
    let anchor = anchor_range(
        diagnostic.file,
        diagnostic.diagnostic.range,
        header_for(diagnostic.file),
        primary_owner.map(|(_, item, range)| (item, range)),
    );
    let related = diagnostic
        .diagnostic
        .related
        .iter()
        .map(|related| AnchoredRelated {
            anchor: anchor_range(
                related.file,
                related.range,
                header_for(related.file),
                owner
                    .filter(|(file, _, _)| *file == related.file)
                    .map(|(_, item, range)| (item, range)),
            ),
            message: related.message.clone(),
        })
        .collect();
    let suggestions = diagnostic
        .diagnostic
        .suggestions
        .iter()
        .map(|suggestion| AnchoredSuggestion {
            message: suggestion.message.clone(),
            applicability: suggestion.applicability,
            edits: suggestion
                .edits
                .iter()
                .map(|edit| AnchoredSuggestionEdit {
                    anchor: anchor_range(
                        edit.file,
                        edit.range,
                        header_for(edit.file),
                        owner
                            .filter(|(file, _, _)| *file == edit.file)
                            .map(|(_, item, range)| (item, range)),
                    ),
                    text: edit.text.clone(),
                })
                .collect(),
        })
        .collect();
    let expansion = diagnostic
        .diagnostic
        .expansion
        .map(|expansion| AnchoredExpansionTrace {
            rule: expansion.rule,
            mark: expansion.mark,
            parent: expansion.parent,
            call_site: anchor_range(
                expansion.call_site.file,
                expansion.call_site.range,
                header_for(expansion.call_site.file),
                owner
                    .filter(|(file, _, _)| *file == expansion.call_site.file)
                    .map(|(_, item, range)| (item, range)),
            ),
        });
    AnchoredDiagnostic {
        file: diagnostic.file,
        anchor,
        template: DiagnosticTemplate {
            severity: diagnostic.diagnostic.severity,
            code: diagnostic.diagnostic.code,
            lint: diagnostic.diagnostic.lint,
            message: diagnostic.diagnostic.message,
            label: diagnostic.diagnostic.label,
            notes: diagnostic.diagnostic.notes,
            helps: diagnostic.diagnostic.helps,
            tags: diagnostic.diagnostic.tags,
            expansion,
        },
        related,
        suggestions,
    }
}
