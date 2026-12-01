//! The compiler's expression builtins in completion.
//!
//! The catalog itself lives in [`crate::builtins`], because signature help
//! renders the same entries; this module only decides where completion offers
//! them and what an item looks like.

use crate::{CompletionKind, CompletionOrigin};

use super::CompletionOptions;
use super::context::{Cursor, CursorContext};
use super::ranking::{Bucket, Candidate};

/// Adds the builtin catalog in expression position.
pub(crate) fn collect(
    cursor: &Cursor<'_>,
    _options: CompletionOptions,
    push: &mut impl FnMut(Candidate),
) {
    if !matches!(cursor.context, CursorContext::Expression(_)) {
        return;
    }
    for builtin in crate::builtins::BUILTINS {
        // The central call pass adds the argument snippet; a client without
        // snippet support keeps the bare name.
        push(
            Candidate::new(
                builtin.name,
                CompletionKind::Builtin,
                Bucket::Builtin,
                CompletionOrigin::Intrinsic,
            )
            .with_detail(builtin.signature)
            .with_scope("builtin"),
        );
    }
}
