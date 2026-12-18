//! ASCII byte catalog entries.

use super::{NONE, method, unsafe_method, with_domain};
use crate::op::IntrinsicOp;
use crate::signature::{MethodDef, MethodDomain, MethodOwner, ReceiverMode, ReturnKind};

pub(crate) const ENTRIES: &[MethodDef] = &[
    with_domain(
        method(
            MethodOwner::Uint,
            "is_ascii_uppercase",
            ReceiverMode::Value,
            NONE,
            ReturnKind::Bool,
            IntrinsicOp::IntIsAsciiUppercase,
        ),
        MethodDomain::U8Only,
    ),
    with_domain(
        method(
            MethodOwner::Uint,
            "make_ascii_uppercase",
            ReceiverMode::Exclusive,
            NONE,
            ReturnKind::Unit,
            IntrinsicOp::IntMakeAsciiUppercase,
        ),
        MethodDomain::U8Only,
    ),
    with_domain(
        unsafe_method(
            MethodOwner::Uint,
            "as_ascii_unchecked",
            ReceiverMode::Value,
            NONE,
            ReturnKind::Char,
            IntrinsicOp::IntAsAsciiUnchecked,
        ),
        MethodDomain::U8Only,
    ),
];
