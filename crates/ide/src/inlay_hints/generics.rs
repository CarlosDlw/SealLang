//! Inferred generic-argument hints for call sites.

use seal_ide_db::{Dispatch, Origin, SemanticSnapshot};

use crate::CancellationToken;

use super::{InlayHint, InlayHintCategory, InlayHintKind, clean_label, max_label, push};

/// Builds a hint for every call whose own generic arguments were inferred.
pub(super) fn hints(
    snapshot: &SemanticSnapshot,
    cancel: &CancellationToken,
) -> crate::Cancellable<Vec<InlayHint>> {
    let mut hints = Vec::new();
    for call in snapshot.file.calls() {
        cancel.check()?;
        if call.generated || call.explicit_generics || call.origin == Origin::Intrinsic {
            continue;
        }
        add(
            &mut hints,
            call.range.end,
            call.generic_arguments
                .iter()
                .map(|argument| argument.ty.as_str()),
        );
    }
    for method in snapshot.file.methods() {
        cancel.check()?;
        if method.generated
            || method.explicit_generics
            || method.intrinsic
            || matches!(method.dispatch, Dispatch::TraitBound | Dispatch::Dynamic)
            || method.target.is_none()
        {
            continue;
        }
        add(
            &mut hints,
            method.range.end,
            method
                .generic_arguments
                .iter()
                .map(|argument| argument.ty.as_str()),
        );
    }
    Ok(hints)
}

fn add<'a>(hints: &mut Vec<InlayHint>, offset: u32, arguments: impl Iterator<Item = &'a str>) {
    let arguments: Vec<&str> = arguments.collect();
    if arguments.is_empty() {
        return;
    }
    let Some(label) = clean_label(
        format!("::<{}>", arguments.join(", ")),
        max_label(InlayHintCategory::Generic),
    ) else {
        return;
    };
    push(
        hints,
        offset,
        label,
        InlayHintCategory::Generic,
        InlayHintKind::Type,
        false,
        false,
    );
}
