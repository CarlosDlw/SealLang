//! Per-family intrinsic method catalog slices.

use crate::op::IntrinsicOp;
use crate::signature::{MethodDef, MethodDomain, MethodOwner, ParamKind, ReceiverMode, ReturnKind};

pub(crate) mod ascii;
pub(crate) mod float;
pub(crate) mod integer;
pub(crate) mod pointer;
pub(crate) mod scalar;
pub(crate) mod sequence;
pub(crate) mod string;

pub(super) const NONE: &[ParamKind] = &[];
pub(super) const SELF_ONE: &[ParamKind] = &[ParamKind::SelfValue];
pub(super) const SELF_TWO: &[ParamKind] = &[ParamKind::SelfValue, ParamKind::SelfValue];
pub(super) const SELF_THREE: &[ParamKind] = &[
    ParamKind::SelfValue,
    ParamKind::SelfValue,
    ParamKind::SelfValue,
];
pub(super) const SELF_BOOL: &[ParamKind] = &[ParamKind::SelfValue, ParamKind::Bool];
pub(super) const USIZE_TWO: &[ParamKind] = &[ParamKind::Usize, ParamKind::Usize];
pub(super) const U32_ONE: &[ParamKind] = &[ParamKind::U32];
pub(super) const ELEMENT_ONE: &[ParamKind] = &[ParamKind::Element];
pub(super) const ISIZE_ONE: &[ParamKind] = &[ParamKind::Isize];
pub(super) const POINTER_USIZE: &[ParamKind] = &[ParamKind::Pointer, ParamKind::Usize];
pub(super) const BYTE_ARRAY_ONE: &[ParamKind] = &[ParamKind::ByteArray];

pub(super) const fn method(
    owner: MethodOwner,
    name: &'static str,
    receiver: ReceiverMode,
    params: &'static [ParamKind],
    ret: ReturnKind,
    intrinsic: IntrinsicOp,
) -> MethodDef {
    MethodDef {
        owner,
        name,
        receiver,
        params,
        ret,
        intrinsic,
        requires_copy_element: false,
        unsafe_op: false,
        domain: MethodDomain::Any,
    }
}

pub(super) const fn unsafe_method(
    owner: MethodOwner,
    name: &'static str,
    receiver: ReceiverMode,
    params: &'static [ParamKind],
    ret: ReturnKind,
    intrinsic: IntrinsicOp,
) -> MethodDef {
    let mut definition = method(owner, name, receiver, params, ret, intrinsic);
    definition.unsafe_op = true;
    definition
}

pub(super) const fn with_domain(mut definition: MethodDef, domain: MethodDomain) -> MethodDef {
    definition.domain = domain;
    definition
}

pub(super) const fn fill(owner: MethodOwner) -> MethodDef {
    let mut definition = method(
        owner,
        "fill",
        ReceiverMode::Exclusive,
        ELEMENT_ONE,
        ReturnKind::Unit,
        IntrinsicOp::Fill,
    );
    definition.requires_copy_element = true;
    definition
}
