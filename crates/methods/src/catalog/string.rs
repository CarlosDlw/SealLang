//! String catalog entries.

use super::{NONE, USIZE_TWO, method};
use crate::op::IntrinsicOp;
use crate::signature::{MethodDef, MethodOwner, ReceiverMode, ReturnKind};

pub(crate) const ENTRIES: &[MethodDef] = &[
    method(
        MethodOwner::Str,
        "len",
        ReceiverMode::Shared,
        NONE,
        ReturnKind::Usize,
        IntrinsicOp::StrLen,
    ),
    method(
        MethodOwner::Str,
        "is_char_boundary",
        ReceiverMode::Shared,
        &[crate::signature::ParamKind::Usize],
        ReturnKind::Bool,
        IntrinsicOp::StrIsCharBoundary,
    ),
    method(
        MethodOwner::Str,
        "char_at",
        ReceiverMode::Shared,
        &[crate::signature::ParamKind::Usize],
        ReturnKind::Char,
        IntrinsicOp::StrCharAt,
    ),
    method(
        MethodOwner::Str,
        "slice",
        ReceiverMode::Shared,
        USIZE_TWO,
        ReturnKind::StrReference,
        IntrinsicOp::StrSlice,
    ),
    method(
        MethodOwner::Str,
        "as_bytes",
        ReceiverMode::Shared,
        NONE,
        ReturnKind::SliceReference,
        IntrinsicOp::StrAsBytes,
    ),
];
