//! Inferred non-unit return type hints.

use seal_ide_db::ReturnFacts;

use crate::CancellationToken;

use super::{InlayHint, InlayHintCategory, InlayHintKind, clean_label, max_label, push};

/// Builds return hints for callables whose source omitted a concrete return.
pub(super) fn hints(
    returns: &[ReturnFacts],
    cancel: &CancellationToken,
) -> crate::Cancellable<Vec<InlayHint>> {
    let mut hints = Vec::new();
    for fact in returns {
        cancel.check()?;
        if fact.generated || fact.declared {
            continue;
        }
        let Some(ty) = fact.ty.as_deref() else {
            continue;
        };
        if ty == "()" {
            continue;
        }
        let Some(label) = clean_label(format!("-> {ty}"), max_label(InlayHintCategory::Return))
        else {
            continue;
        };
        push(
            &mut hints,
            fact.position,
            label,
            InlayHintCategory::Return,
            InlayHintKind::Type,
            false,
            true,
        );
    }
    Ok(hints)
}
