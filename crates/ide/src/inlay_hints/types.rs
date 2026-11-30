//! Inferred binding and closure-parameter type hints.

use seal_ide_db::{LocalFacts, LocalKind};

use crate::CancellationToken;

use super::{InlayHint, InlayHintCategory, InlayHintKind, clean_label, max_label, push};

/// Builds type hints from local facts.
pub(super) fn hints(
    locals: &[LocalFacts],
    cancel: &CancellationToken,
) -> crate::Cancellable<Vec<InlayHint>> {
    let mut hints = Vec::new();
    for local in locals {
        cancel.check()?;
        if !matches!(local.kind, LocalKind::Binding | LocalKind::Parameter)
            || local.generated
            || local.declared_ty.is_some()
            || local.name == "_"
        {
            continue;
        }
        let Some(ty) = local.ty.as_deref() else {
            continue;
        };
        let Some(label) = clean_label(format!(": {ty}"), max_label(InlayHintCategory::Type)) else {
            continue;
        };
        push(
            &mut hints,
            local.range.end,
            label,
            InlayHintCategory::Type,
            InlayHintKind::Type,
            false,
            false,
        );
    }
    Ok(hints)
}
