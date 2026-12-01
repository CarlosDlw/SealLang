//! Detail, label details, deprecation, origin, and resolve targets.
//!
//! A candidate that names a declaration is enriched only after it matches the
//! typed prefix, so a large prelude does not pay for signatures the user never
//! sees. The declaration summary comes from the syntax tree of the declaring
//! file; the package semantics are not lowered here.

use seal_ide_db::RootDatabase;
use seal_vfs::{FileId, Vfs};

use crate::cache::AnalysisCache;
use crate::{CompletionKind, CompletionLabelDetail, CompletionTarget};

use super::ranking::Candidate;
use super::scope;

/// The maximum number of bytes one detail line carries.
pub(crate) const DETAIL_LIMIT: usize = 200;

/// The maximum number of bytes of docs embedded when resolve is unavailable.
pub(crate) const INLINE_DOCS_LIMIT: usize = 64 * 1024;

/// Adds the declaration metadata an item carries.
///
/// The declaration index is the host's per-revision cache: without it every
/// candidate would scan its file's item arena and enrichment would be
/// quadratic on a large module.
pub(crate) fn enrich(
    db: &RootDatabase,
    cache: &AnalysisCache,
    vfs: &Vfs,
    file: FileId,
    inline_docs: bool,
    candidate: &mut Candidate,
) {
    default_description(candidate);
    let Some(key) = candidate.decl_key else {
        return;
    };
    let Some(summary) = cache
        .declarations(db, key.file)
        .and_then(|index| index.summary(db, key.file, &key))
    else {
        return;
    };
    let Some(path) = vfs.path(key.file) else {
        return;
    };
    candidate.target = Some(CompletionTarget {
        path: path.as_str().to_owned(),
        range: summary.name_range,
    });
    let signature = summary
        .signature
        .as_deref()
        .map(signature_line)
        .filter(|signature| !signature.is_empty());
    if let Some(signature) = signature.clone() {
        if candidate.detail.is_none() {
            candidate.detail = Some(signature.clone());
        }
        match &mut candidate.label_detail {
            Some(detail) if detail.detail.is_some() => {}
            Some(detail) => detail.detail = Some(signature),
            None => {
                candidate.label_detail = Some(CompletionLabelDetail {
                    detail: Some(signature),
                    description: None,
                });
            }
        }
    }
    if let Some(deprecated) = summary
        .deprecated
        .filter(|deprecated| !deprecated.since.is_empty())
    {
        candidate.deprecated = true;
        let prefix = format!("deprecated since {}", deprecated.since);
        candidate.detail = Some(match candidate.detail.take() {
            Some(detail) if !detail.starts_with(&prefix) => format!("{prefix} — {detail}"),
            Some(detail) => detail,
            None => prefix,
        });
    }
    if candidate
        .label_detail
        .as_ref()
        .and_then(|detail| detail.description.as_deref())
        .is_none()
    {
        let description = declaration_description(db, candidate.kind, key.file);
        match &mut candidate.label_detail {
            Some(detail) => detail.description = Some(description),
            None => {
                candidate.label_detail = Some(CompletionLabelDetail {
                    detail: None,
                    description: Some(description),
                });
            }
        }
    }
    if inline_docs && key.file == file && candidate.documentation.is_none() {
        candidate.documentation =
            crate::hover::item_docs(db, &key).map(|docs| truncate_bytes(&docs, INLINE_DOCS_LIMIT));
    }
}

/// Gives a non-declaration candidate its kind description.
fn default_description(candidate: &mut Candidate) {
    let description = match candidate.kind {
        CompletionKind::Keyword => "keyword",
        CompletionKind::Snippet => "snippet",
        CompletionKind::Builtin => "builtin",
        CompletionKind::Macro => "macro",
        _ => return,
    };
    if candidate
        .label_detail
        .as_ref()
        .and_then(|detail| detail.description.as_deref())
        .is_some()
    {
        return;
    }
    match &mut candidate.label_detail {
        Some(detail) => detail.description = Some(description.to_owned()),
        None => {
            candidate.label_detail = Some(CompletionLabelDetail {
                detail: None,
                description: Some(description.to_owned()),
            });
        }
    }
}

/// Renders the description that separates same-named declarations.
fn declaration_description(db: &RootDatabase, kind: CompletionKind, file: FileId) -> String {
    let module = scope::file_scope(db, file).unwrap_or_else(|| "workspace".to_owned());
    format!("{} · {module}", kind_word(kind))
}

/// Returns the human-readable kind of a candidate.
fn kind_word(kind: CompletionKind) -> &'static str {
    match kind {
        CompletionKind::Function => "function",
        CompletionKind::Method => "method",
        CompletionKind::Field => "field",
        CompletionKind::Variable => "variable",
        CompletionKind::Struct => "struct",
        CompletionKind::Union => "union",
        CompletionKind::Enum => "enum",
        CompletionKind::Variant => "variant",
        CompletionKind::Trait => "trait",
        CompletionKind::Module => "module",
        CompletionKind::Constant => "constant",
        CompletionKind::Static => "static",
        CompletionKind::TypeAlias => "type alias",
        CompletionKind::OpaqueType => "opaque type",
        CompletionKind::TypeParameter => "type parameter",
        CompletionKind::Macro => "macro",
        CompletionKind::Keyword => "keyword",
        CompletionKind::Snippet => "snippet",
        CompletionKind::Builtin => "builtin",
    }
}

/// Returns the first non-empty line of a signature, capped on a UTF-8 boundary.
pub(crate) fn signature_line(signature: &str) -> String {
    let line = signature
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    truncate_bytes(line, DETAIL_LIMIT)
}

/// Cuts a string at a UTF-8 boundary no longer than `limit` bytes.
pub(crate) fn truncate_bytes(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::{DETAIL_LIMIT, signature_line, truncate_bytes};

    #[test]
    fn a_signature_keeps_only_its_first_line() {
        assert_eq!(signature_line("func main() {\n  body\n}"), "func main() {");
        assert_eq!(signature_line("  func value()  \n"), "func value()");
    }

    #[test]
    fn truncation_respects_scalar_boundaries() {
        let text = "áááá";
        let cut = truncate_bytes(text, 3);
        assert_eq!(cut, "á");
        assert_eq!(truncate_bytes("short", DETAIL_LIMIT), "short");
    }
}
