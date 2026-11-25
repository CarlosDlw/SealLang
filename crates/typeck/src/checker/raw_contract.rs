//! Contract checks for raw-pointer intrinsics.
//!
//! A raw pointer to a relaxed type parameter may be thin or fat once the
//! concrete argument is known. This module owns the single table that decides
//! whether an intrinsic can run on such a pointer, so the checker reports one
//! precise diagnostic per call and no later stage sees an operation whose
//! metadata kind is unknown.

use seal_error_codes as codes;
use seal_methods::IntrinsicOp;
use seal_span::Span;
use seal_ty::{PointerMetadata, RawPtrKind, TyCtxt, TyId, TyKind};

use super::Checker;

/// The first unmet requirement of a raw-pointer intrinsic call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RawPointeeIssue {
    /// The pointee is a relaxed parameter, so the pointer's kind is unknown.
    Dependent(TyId),
    /// The intrinsic writes, but the receiver is `*raw T`.
    NotMutable,
    /// The intrinsic reads or writes whole `T` values, but `T` is unsized.
    Unsized(TyId),
    /// `len` needs length metadata.
    MissingLength,
    /// `with_len` needs a thin pointer to a sized pointee.
    MissingThinSize(TyId),
    /// `as_str` needs a byte-slice pointee.
    MissingByteSlice,
}

impl Checker<'_> {
    /// Reports the unmet requirement of a raw-pointer intrinsic call.
    ///
    /// This is the only diagnostic for the call: the caller stops resolving
    /// the method, so argument and result typing do not cascade from an
    /// operation that cannot be performed.
    pub(super) fn report_raw_contract(&self, name: &str, issue: RawPointeeIssue, span: Span) {
        match issue {
            RawPointeeIssue::Dependent(pointee) => {
                self.report_dependent_metadata(span, pointee, &format!("`{name}`"));
            }
            RawPointeeIssue::NotMutable => {
                self.error(
                    codes::E3075,
                    span,
                    format!("`{name}` writes through a `*raw T` pointer"),
                )
                .help("declare the pointer as `*raw mut T` to allow writes")
                .emit();
            }
            RawPointeeIssue::Unsized(pointee) => {
                self.error(
                    codes::E3075,
                    span,
                    format!(
                        "`{name}` requires a sized pointee, but `{}` is unsized",
                        self.ty_text(pointee)
                    ),
                )
                .help("call `data()` first to discard the metadata")
                .emit();
            }
            RawPointeeIssue::MissingLength => {
                self.error(
                    codes::E3075,
                    span,
                    "`len` requires a raw pointer with length metadata",
                )
                .help("a thin pointer and a vtable pointer have no length metadata")
                .emit();
            }
            RawPointeeIssue::MissingThinSize(pointee) => {
                self.error(
                    codes::E3075,
                    span,
                    format!(
                        "`with_len` requires a thin pointer to a sized pointee, but `{}` is unsized",
                        self.ty_text(pointee)
                    ),
                )
                .help("call `data()` first to discard the existing metadata")
                .emit();
            }
            RawPointeeIssue::MissingByteSlice => {
                self.error(
                    codes::E3075,
                    span,
                    "`as_str` requires a raw pointer to `[u8]`",
                )
                .help("only a byte slice pointer can become a raw string pointer")
                .emit();
            }
        }
    }
}

/// Returns the first requirement the call does not meet.
///
/// A dependent receiver is checked before every other rule because no
/// concrete contract applies to it: the pointer may be thin or fat, so the
/// generic body cannot know whether a write is possible, whether the pointee
/// has a size, or which metadata word the pointer carries. Only operations
/// that touch the data address and preserve the metadata are allowed.
///
/// `byte` is the `u8` type, used by the `as_str` contract.
pub(super) fn check(
    intrinsic: IntrinsicOp,
    pointer_kind: RawPtrKind,
    element: TyId,
    tcx: &TyCtxt,
    byte: TyId,
) -> Option<RawPointeeIssue> {
    if matches!(tcx.pointer_metadata(element), PointerMetadata::Dependent(_)) {
        return match intrinsic {
            IntrinsicOp::PtrIsNull
            | IntrinsicOp::PtrAddr
            | IntrinsicOp::PtrExposeAddr
            | IntrinsicOp::PtrWithAddr => None,
            _ => Some(RawPointeeIssue::Dependent(element)),
        };
    }
    if requires_mut(intrinsic) && pointer_kind == RawPtrKind::Const {
        return Some(RawPointeeIssue::NotMutable);
    }
    if requires_sized(intrinsic) && !tcx.is_sized(element) {
        return Some(RawPointeeIssue::Unsized(element));
    }
    match intrinsic {
        IntrinsicOp::PtrLen if tcx.pointer_metadata(element) != PointerMetadata::Length => {
            Some(RawPointeeIssue::MissingLength)
        }
        IntrinsicOp::PtrWithLen if !tcx.is_sized(element) => {
            Some(RawPointeeIssue::MissingThinSize(element))
        }
        IntrinsicOp::PtrAsStr
            if !matches!(
                tcx.kind(element),
                TyKind::Slice { element } if element == byte
            ) =>
        {
            Some(RawPointeeIssue::MissingByteSlice)
        }
        _ => None,
    }
}

/// Returns whether an intrinsic reads or writes whole `T` values and therefore
/// requires a sized pointee.
fn requires_sized(intrinsic: IntrinsicOp) -> bool {
    matches!(
        intrinsic,
        IntrinsicOp::PtrAdd
            | IntrinsicOp::PtrSub
            | IntrinsicOp::PtrOffset
            | IntrinsicOp::PtrByteAdd
            | IntrinsicOp::PtrByteOffset
            | IntrinsicOp::PtrOffsetFrom
            | IntrinsicOp::PtrWrappingAdd
            | IntrinsicOp::PtrWrappingSub
            | IntrinsicOp::PtrWrappingOffset
            | IntrinsicOp::PtrRead
            | IntrinsicOp::PtrWrite
            | IntrinsicOp::PtrReadUnaligned
            | IntrinsicOp::PtrWriteUnaligned
            | IntrinsicOp::PtrCopy
            | IntrinsicOp::PtrCopyNonOverlapping
    )
}

/// Returns whether an intrinsic writes through its receiver and therefore
/// requires a `*raw mut T`.
fn requires_mut(intrinsic: IntrinsicOp) -> bool {
    matches!(
        intrinsic,
        IntrinsicOp::PtrWrite
            | IntrinsicOp::PtrWriteUnaligned
            | IntrinsicOp::PtrCopy
            | IntrinsicOp::PtrCopyNonOverlapping
    )
}
