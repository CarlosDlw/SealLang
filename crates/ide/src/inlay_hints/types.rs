//! Inferred binding and closure-parameter type hints.

use seal_ide_db::{FileSemantics, LocalKind};

use crate::CancellationToken;

use super::{InlayHint, InlayHintCategory, InlayHintKind, clean_label, max_label, push};

/// Builds type hints from file semantic facts.
pub(super) fn hints(
    file: &FileSemantics,
    cancel: &CancellationToken,
) -> crate::Cancellable<Vec<InlayHint>> {
    let mut hints = Vec::new();
    for local in file.locals() {
        cancel.check()?;
        if !matches!(local.kind, LocalKind::Binding | LocalKind::Parameter)
            || local.generated
            || local.declared_ty.is_some()
            || local.parameter_pattern
            || local.name == "_"
        {
            continue;
        }
        let Some(ty) = local.ty.as_deref() else {
            continue;
        };
        add_type_hint(&mut hints, local.range.end, ty);
    }
    for pattern in file.pattern_hints() {
        cancel.check()?;
        add_type_hint(&mut hints, pattern.range.end, &pattern.ty);
    }
    Ok(hints)
}

/// Pushes one inferred type label when it fits the protocol cap.
fn add_type_hint(hints: &mut Vec<InlayHint>, offset: u32, ty: &str) {
    let Some(label) = clean_label(format!(": {ty}"), max_label(InlayHintCategory::Type)) else {
        return;
    };
    push(
        hints,
        offset,
        label,
        InlayHintCategory::Type,
        InlayHintKind::Type,
        false,
        false,
    );
}
