//! Exact scalar domains and ordering keys for pattern coverage.
//!
//! Integer keys use the two's-complement bit pattern of the full 128-bit value
//! with the sign bit flipped, so unsigned-key order matches signed-value order.
//! The key of a narrower signed type occupies the subrange centered on
//! `SIGN_BIT`; no conversion passes through `i128::MAX`, so `i128::MIN` keeps
//! its exact key. Character keys are Unicode scalar values, and the surrogate
//! gap `0xD800..=0xDFFF` is excluded from every constructor and witness.

use seal_ty::{TyCtxt, TyId, TyKind};

/// The bit that separates negative and non-negative signed keys.
pub(crate) const SIGN_BIT: u128 = 1 << 127;

/// The two valid Unicode scalar-value segments.
pub(crate) const CHAR_SEGMENTS: [(u32, u32); 2] = [(0, 0xD7FF), (0xE000, 0x10FFFF)];

/// Converts an integer pattern literal into its exact ordering key.
///
/// Returns `None` for a literal that does not belong to `ty`, including one
/// outside its width. The type checker has already reported the mismatch.
pub(crate) fn int_key(
    tcx: &TyCtxt,
    ty: TyId,
    negative: bool,
    magnitude: u128,
    pointer_width: u8,
) -> Option<u128> {
    match tcx.kind(ty) {
        TyKind::Int(_) => {
            if magnitude > SIGN_BIT || (!negative && magnitude > i128::MAX as u128) {
                return None;
            }
            let raw = if negative {
                0u128.wrapping_sub(magnitude)
            } else {
                magnitude
            };
            let key = raw ^ SIGN_BIT;
            let (low, high) = scalar_domain(ty, tcx, pointer_width)?;
            (low <= key && key <= high).then_some(key)
        }
        TyKind::Uint(_) if !negative => {
            let (low, high) = scalar_domain(ty, tcx, pointer_width)?;
            (low <= magnitude && magnitude <= high).then_some(magnitude)
        }
        _ => None,
    }
}

/// Returns whether an integer range pattern is empty.
///
/// Both endpoints have already been checked against `ty`; a failed endpoint
/// returns `false` here so the earlier literal diagnostic is not repeated.
pub(crate) fn int_range_is_empty(
    tcx: &TyCtxt,
    ty: TyId,
    start: (bool, u128),
    end: (bool, u128),
    inclusive: bool,
    pointer_width: u8,
) -> bool {
    let (Some(start), Some(end)) = (
        int_key(tcx, ty, start.0, start.1, pointer_width),
        int_key(tcx, ty, end.0, end.1, pointer_width),
    ) else {
        return false;
    };
    if inclusive { start > end } else { start >= end }
}

/// Returns the closed ordering-key range of an integer scalar type.
///
/// `char` has two valid segments and is handled with [`char_intersections`]
/// instead.
pub(crate) fn scalar_domain(ty: TyId, tcx: &TyCtxt, pointer_width: u8) -> Option<(u128, u128)> {
    let bits = |kind_bits: Option<u16>| -> Option<u32> {
        let bits = kind_bits.map(u32::from).unwrap_or(u32::from(pointer_width));
        (bits > 0 && bits <= 128).then_some(bits)
    };
    match tcx.kind(ty) {
        TyKind::Int(kind) => {
            let bits = bits(kind.bits())?;
            let span = 1u128 << (bits - 1);
            Some((SIGN_BIT - span, (SIGN_BIT - 1) + span))
        }
        TyKind::Uint(kind) => {
            let bits = bits(kind.bits())?;
            let high = if bits == 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            };
            Some((0, high))
        }
        _ => None,
    }
}

/// Renders an integer key as a source literal of `ty`.
pub(crate) fn render_int(ty: TyId, key: u128, tcx: &TyCtxt) -> String {
    match tcx.kind(ty) {
        TyKind::Int(_) => ((key ^ SIGN_BIT) as i128).to_string(),
        _ => key.to_string(),
    }
}

/// Intersects a source character range with the valid Unicode scalar segments.
pub(crate) fn char_intersections(start: u32, end: u32) -> Vec<(u32, u32)> {
    let mut intersections = Vec::with_capacity(CHAR_SEGMENTS.len());
    if start > end {
        return intersections;
    }
    for (segment_start, segment_end) in CHAR_SEGMENTS {
        let low = start.max(segment_start);
        let high = end.min(segment_end);
        if low <= high {
            intersections.push((low, high));
        }
    }
    intersections
}

/// Returns `true` when the range covers every valid Unicode scalar value.
pub(crate) fn char_range_is_total(intervals: &[(u32, u32)]) -> bool {
    intervals == CHAR_SEGMENTS
}

/// Renders a valid Unicode scalar value as a character literal.
///
/// # Panics
///
/// Panics if `value` is a surrogate or beyond `0x10FFFF`; coverage only
/// constructs character ranges from validated scalar values.
pub(crate) fn char_text(value: u32) -> String {
    let character = char::from_u32(value)
        .expect("character covers only valid Unicode scalar values; this is a compiler bug");
    format!("{character:?}")
}
