//! Parameter-name hints for resolved calls and methods.

use seal_ide_db::{CallFacts, Dispatch, MethodFacts, Origin, SemanticSnapshot};
use seal_vfs::TextRange;

use crate::CancellationToken;

use super::{InlayHint, InlayHintCategory, InlayHintKind, clean_label, max_label, push};

/// Builds parameter hints for every eligible call in the snapshot.
pub(super) fn hints(
    snapshot: &SemanticSnapshot,
    text: &str,
    cancel: &CancellationToken,
) -> crate::Cancellable<Vec<InlayHint>> {
    let mut hints = Vec::new();
    for call in snapshot.file.calls() {
        cancel.check()?;
        if call.generated || call.origin == Origin::Intrinsic {
            continue;
        }
        add_call(&mut hints, call, text);
    }
    for method in snapshot.file.methods() {
        cancel.check()?;
        if method.generated
            || method.intrinsic
            || matches!(method.dispatch, Dispatch::TraitBound | Dispatch::Dynamic)
            || method.target.is_none()
        {
            continue;
        }
        add_method(&mut hints, method, text);
    }
    Ok(hints)
}

fn add_call(hints: &mut Vec<InlayHint>, call: &CallFacts, text: &str) {
    if call.parameter_names.len() != call.argument_ranges.len() {
        return;
    }
    for (name, range) in call.parameter_names.iter().zip(&call.argument_ranges) {
        add_parameter(hints, &call.name, name, *range, text);
    }
}

fn add_method(hints: &mut Vec<InlayHint>, method: &MethodFacts, text: &str) {
    if method.parameter_names.len() != method.argument_ranges.len() {
        return;
    }
    for (name, range) in method.parameter_names.iter().zip(&method.argument_ranges) {
        add_parameter(hints, &method.name, name, *range, text);
    }
}

fn add_parameter(
    hints: &mut Vec<InlayHint>,
    callee: &str,
    parameter: &str,
    range: TextRange,
    text: &str,
) {
    if !useful_name(callee, parameter) {
        return;
    }
    let Some(argument) = text
        .get(range.start as usize..range.end as usize)
        .map(str::trim)
    else {
        return;
    };
    if argument.is_empty() || (bare_identifier(argument) && same_name(argument, parameter)) {
        return;
    }
    let Some(label) = clean_label(
        format!("{parameter}:"),
        max_label(InlayHintCategory::Parameter),
    ) else {
        return;
    };
    push(
        hints,
        range.start,
        label,
        InlayHintCategory::Parameter,
        InlayHintKind::Parameter,
        false,
        true,
    );
}

/// Returns whether a parameter name is informative next to its callee.
fn useful_name(callee: &str, parameter: &str) -> bool {
    !parameter.is_empty()
        && parameter != "self"
        && parameter.chars().count() > 1
        && !callee.split('_').any(|part| part == parameter)
        && callee != parameter
}

/// Returns whether `argument` is one identifier, not an expression.
fn bare_identifier(argument: &str) -> bool {
    !argument.is_empty()
        && argument
            .chars()
            .all(|character| character == '_' || character.is_alphanumeric())
}

/// Compares a binding name and its parameter, ignoring one leading underscore.
fn same_name(argument: &str, parameter: &str) -> bool {
    let parameter = parameter.strip_prefix('_').unwrap_or(parameter);
    argument == parameter
        || argument
            .strip_prefix('_')
            .is_some_and(|argument| argument == parameter)
}

#[cfg(test)]
mod tests {
    use super::{bare_identifier, same_name, useful_name};

    #[test]
    fn redundant_arguments_are_recognized() {
        assert!(same_name("value", "value"));
        assert!(same_name("_value", "value"));
        assert!(same_name("value", "_value"));
        assert!(!same_name("other", "value"));
    }

    #[test]
    fn callee_tokens_and_short_names_are_not_useful() {
        assert!(!useful_name("set_value", "value"));
        assert!(!useful_name("f", "x"));
        assert!(!useful_name("call", "self"));
        assert!(useful_name("call", "value"));
    }

    #[test]
    fn only_bare_identifiers_are_redundant_candidates() {
        assert!(bare_identifier("value"));
        assert!(bare_identifier("_value"));
        assert!(!bare_identifier("value + 1"));
        assert!(!bare_identifier("object.value"));
    }
}
