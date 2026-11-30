//! The compiler's expression builtins.

use crate::{CompletionInsert, CompletionKind, CompletionOrigin};

use super::CompletionOptions;
use super::context::{Cursor, CursorContext};
use super::ranking::{Bucket, Candidate};

/// One builtin and its documentation-shaped signature.
struct Builtin {
    name: &'static str,
    signature: &'static str,
}

/// Every builtin offered in expression position.
const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "len",
        signature: "len(value: T) -> usize",
    },
    Builtin {
        name: "drop",
        signature: "drop(value: T)",
    },
    Builtin {
        name: "assert",
        signature: "assert(condition: bool)",
    },
    Builtin {
        name: "assert_eq",
        signature: "assert_eq(left: T, right: T)",
    },
    Builtin {
        name: "assert_ne",
        signature: "assert_ne(left: T, right: T)",
    },
    Builtin {
        name: "panic",
        signature: "panic(message: *raw u8)",
    },
    Builtin {
        name: "exit",
        signature: "exit(code: i32)",
    },
    Builtin {
        name: "type_name",
        signature: "type_name<T>() -> *raw u8",
    },
    Builtin {
        name: "type_of",
        signature: "type_of(value: T) -> TypeId",
    },
    Builtin {
        name: "size_of",
        signature: "size_of<T>() -> usize",
    },
    Builtin {
        name: "align_of",
        signature: "align_of<T>() -> usize",
    },
    Builtin {
        name: "size_of_val",
        signature: "size_of_val(value: T) -> usize",
    },
    Builtin {
        name: "align_of_val",
        signature: "align_of_val(value: T) -> usize",
    },
    Builtin {
        name: "needs_drop",
        signature: "needs_drop<T>() -> bool",
    },
    Builtin {
        name: "offset_of",
        signature: "offset_of<T>(field: *raw u8) -> usize",
    },
];

/// Adds the builtin catalog in expression position.
pub(crate) fn collect(
    cursor: &Cursor<'_>,
    options: CompletionOptions,
    push: &mut impl FnMut(Candidate),
) {
    if !matches!(cursor.context, CursorContext::Expression(_)) {
        return;
    }
    for builtin in BUILTINS {
        let insert = if options.snippets {
            CompletionInsert::Snippet(format!("{}($0)", builtin.name))
        } else {
            CompletionInsert::Text(builtin.name.to_owned())
        };
        push(
            Candidate::new(
                builtin.name,
                CompletionKind::Builtin,
                Bucket::Builtin,
                CompletionOrigin::Intrinsic,
            )
            .with_insert(insert)
            .with_detail(builtin.signature)
            .with_scope("builtin"),
        );
    }
}
