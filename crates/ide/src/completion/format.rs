//! Completion inside a `format` literal's holes.
//!
//! The declaration says which parameters are `field`s and the caller writes
//! their names, so a `{name}` hole offers exactly the labels the macro body will
//! look up. The compiler never validates a hole: the standard library's macro
//! owns that grammar, and this module only reads what the call already wrote.

use crate::{CompletionInsert, CompletionKind, CompletionLabelDetail, CompletionOrigin};

use super::context::{CursorContext, FormatHoleContext};
use super::ranking::{Bucket, Candidate};

/// Adds the call's `field` labels for the hole the caret is in.
pub(crate) fn collect(context: &CursorContext, push: &mut impl FnMut(Candidate)) {
    let CursorContext::FormatHole(FormatHoleContext { fields }) = context else {
        return;
    };
    for field in fields {
        push(
            Candidate::new(
                field.clone(),
                CompletionKind::Field,
                Bucket::Local,
                CompletionOrigin::Workspace,
            )
            .with_insert(CompletionInsert::Text(field.clone()))
            .with_detail("format field")
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some("a `field` argument of this call".to_owned()),
            })
            .with_scope("format-field"),
        );
    }
}
