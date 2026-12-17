//! Structural identity of a lowered body.
//!
//! A body's identity is the program it runs, not where it was written. The walker
//! below covers every field that decides behaviour and deliberately skips source
//! ranges: adding a comment moves the spans of everything after it, and the body
//! still executes the same statements.
//!
//! Structure is expressed with [`Hash`], and the fingerprint is produced by
//! [`seal_hash::StableHasher`], so the value is independent of the host: two runs
//! of the same compilation agree on it, and nothing depends on pointer addresses
//! or on the stdlib's hasher.
//!
//! Every hand-written implementation binds all the fields of its pattern. Adding
//! a field to the MIR therefore breaks this file instead of silently weakening
//! the identity, and a type that derives [`Hash`] cannot forget one either.

use std::hash::{Hash, Hasher};

use seal_hash::{Fingerprint, StableHasher};

use crate::body::Body;
use crate::body::LocalDecl;
use crate::operand::Constant;
use crate::rvalue::Rvalue;
use crate::statement::Statement;
use crate::terminator::Terminator;

/// Returns the structural fingerprint of `body`.
pub(crate) fn structure_hash(body: &Body) -> Fingerprint {
    let mut hasher = Structural(StableHasher::new());
    body.hash(&mut hasher);
    hasher.fingerprint()
}

/// Turns [`Hash`] writes into a stable fingerprint.
///
/// Every fixed-width write is routed to its own encoder, so the bytes a value
/// feeds never depend on the host's endianness. `Hash` never reads the value; the
/// fingerprint is read with [`Structural::fingerprint`], and `finish` answers the
/// low half for a caller that does use this hasher as a map key.
struct Structural(StableHasher);

impl Structural {
    /// Returns the fingerprint of everything written so far.
    fn fingerprint(self) -> Fingerprint {
        self.0.finish()
    }
}

impl Hasher for Structural {
    fn finish(&self) -> u64 {
        self.0.clone().finish().low()
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0.write_bytes(bytes);
    }

    fn write_u8(&mut self, value: u8) {
        self.0.write_u8(value);
    }

    fn write_u16(&mut self, value: u16) {
        self.0.write_u16(value);
    }

    fn write_u32(&mut self, value: u32) {
        self.0.write_u32(value);
    }

    fn write_u64(&mut self, value: u64) {
        self.0.write_u64(value);
    }

    fn write_u128(&mut self, value: u128) {
        self.0.write_u128(value);
    }

    fn write_usize(&mut self, value: usize) {
        // The fingerprint does not depend on the host's pointer width, so a
        // length or an index is always fed as 64 bits.
        self.0.write_u64(value as u64);
    }

    fn write_isize(&mut self, value: isize) {
        self.0.write_u64(value as i64 as u64);
    }
}

impl Hash for Body {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let Body {
            owner,
            kind,
            is_const,
            arg_count,
            locals,
            blocks,
            entry,
            guard_regions: _,
        } = self;
        owner.index().hash(state);
        kind.hash(state);
        is_const.hash(state);
        arg_count.hash(state);
        locals.hash(state);
        blocks.hash(state);
        entry.index().hash(state);
    }
}

impl Hash for LocalDecl {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let LocalDecl {
            ty,
            name,
            kind,
            // The local's source range moves with any edit above it and decides
            // nothing about what the body runs.
            span: _,
        } = self;
        ty.hash(state);
        name.hash(state);
        kind.hash(state);
    }
}

impl Hash for Statement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let Statement { kind, span: _ } = self;
        kind.hash(state);
    }
}

impl Hash for Terminator {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let Terminator { kind, span: _ } = self;
        kind.hash(state);
    }
}

impl Hash for Constant {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Each variant feeds its own tag, so two constants of different shapes
        // cannot collide by writing the same words.
        match self {
            Constant::Int { value, ty } => {
                0u8.hash(state);
                value.hash(state);
                ty.hash(state);
            }
            Constant::Float { value, ty } => {
                1u8.hash(state);
                // A float's identity is its bits: the value is part of what the
                // body computes, and two spellings of the same number hash alike.
                value.to_bits().hash(state);
                ty.hash(state);
            }
            Constant::Bool(value) => {
                2u8.hash(state);
                value.hash(state);
            }
            Constant::Char(value) => {
                3u8.hash(state);
                value.hash(state);
            }
            Constant::Str { value, ty } => {
                4u8.hash(state);
                value.hash(state);
                ty.hash(state);
            }
            Constant::CStr { value, ty } => {
                5u8.hash(state);
                value.hash(state);
                ty.hash(state);
            }
            Constant::FunctionAddr { instance, ty } => {
                6u8.hash(state);
                instance.hash(state);
                ty.hash(state);
            }
            Constant::ClosureFnPtr { instance, ty } => {
                7u8.hash(state);
                instance.hash(state);
                ty.hash(state);
            }
            Constant::Unit => 8u8.hash(state),
            Constant::ConstParam { param, ty } => {
                9u8.hash(state);
                param.hash(state);
                ty.hash(state);
            }
            Constant::ConstArg(argument) => {
                10u8.hash(state);
                argument.hash(state);
            }
        }
    }
}

impl Hash for Rvalue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Rvalue::Use(operand) => {
                0u8.hash(state);
                operand.hash(state);
            }
            Rvalue::Cast {
                kind,
                operand,
                from,
                to,
            } => {
                1u8.hash(state);
                kind.hash(state);
                operand.hash(state);
                from.hash(state);
                to.hash(state);
            }
            Rvalue::MakeTraitObject {
                source,
                source_ty,
                target_ty,
            } => {
                2u8.hash(state);
                source.hash(state);
                source_ty.hash(state);
                target_ty.hash(state);
            }
            Rvalue::MakeUnsized {
                source,
                source_ty,
                target_ty,
            } => {
                3u8.hash(state);
                source.hash(state);
                source_ty.hash(state);
                target_ty.hash(state);
            }
            Rvalue::CoerceUnsized {
                source,
                source_ty,
                target_ty,
            } => {
                4u8.hash(state);
                source.hash(state);
                source_ty.hash(state);
                target_ty.hash(state);
            }
            Rvalue::Ref { place, kind } => {
                5u8.hash(state);
                place.hash(state);
                kind.hash(state);
            }
            Rvalue::OwnedView {
                owner,
                source,
                kind,
                ty,
            } => {
                6u8.hash(state);
                owner.hash(state);
                source.hash(state);
                kind.hash(state);
                ty.hash(state);
            }
            Rvalue::RawView {
                source,
                place,
                kind,
                ty,
            } => {
                7u8.hash(state);
                source.hash(state);
                place.hash(state);
                kind.hash(state);
                ty.hash(state);
            }
            Rvalue::SliceRef {
                base,
                start,
                end,
                kind,
                ty,
            } => {
                8u8.hash(state);
                base.hash(state);
                start.hash(state);
                end.hash(state);
                kind.hash(state);
                ty.hash(state);
            }
            Rvalue::StrView {
                kind,
                base,
                start,
                end,
                ty,
            } => {
                9u8.hash(state);
                kind.hash(state);
                base.hash(state);
                start.hash(state);
                end.hash(state);
                ty.hash(state);
            }
            Rvalue::HostCall {
                def,
                args,
                // The argument ranges are diagnostics, not part of the call.
                arg_spans: _,
                span: _,
            } => {
                10u8.hash(state);
                def.index().hash(state);
                args.hash(state);
            }
            Rvalue::Discriminant(place) => {
                11u8.hash(state);
                place.hash(state);
            }
            Rvalue::Len { slice } => {
                12u8.hash(state);
                slice.hash(state);
            }
            Rvalue::CallerLocation {
                file,
                line,
                column,
                result_ty,
            } => {
                13u8.hash(state);
                file.hash(state);
                line.hash(state);
                column.hash(state);
                result_ty.hash(state);
            }
            Rvalue::ModulePath { path, result_ty } => {
                14u8.hash(state);
                path.hash(state);
                result_ty.hash(state);
            }
            Rvalue::TypeInfo {
                query,
                ty,
                path,
                arg,
                result_ty,
            } => {
                15u8.hash(state);
                query.hash(state);
                ty.hash(state);
                path.hash(state);
                arg.hash(state);
                result_ty.hash(state);
            }
            Rvalue::Binary {
                op,
                lhs,
                rhs,
                span: _,
            } => {
                16u8.hash(state);
                op.hash(state);
                lhs.hash(state);
                rhs.hash(state);
            }
            Rvalue::Unary { op, operand } => {
                17u8.hash(state);
                op.hash(state);
                operand.hash(state);
            }
            Rvalue::Intrinsic {
                method,
                receiver,
                args,
                span: _,
            } => {
                18u8.hash(state);
                method.hash(state);
                receiver.hash(state);
                args.hash(state);
            }
            Rvalue::DynamicCall {
                object_trait_ref,
                method,
                slot,
                receiver,
                args,
                arg_spans: _,
                arg_tys,
                ret_ty,
            } => {
                19u8.hash(state);
                object_trait_ref.hash(state);
                method.index().hash(state);
                slot.index().hash(state);
                receiver.hash(state);
                args.hash(state);
                arg_tys.hash(state);
                ret_ty.hash(state);
            }
            Rvalue::IndirectCall {
                callee,
                args,
                arg_spans: _,
            } => {
                20u8.hash(state);
                callee.hash(state);
                args.hash(state);
            }
            Rvalue::Call {
                target,
                span: _,
                args,
                arg_spans: _,
            } => {
                21u8.hash(state);
                target.hash(state);
                args.hash(state);
            }
            Rvalue::Aggregate { kind, fields } => {
                22u8.hash(state);
                kind.hash(state);
                fields.hash(state);
            }
            Rvalue::Tuple { elements, ty } => {
                23u8.hash(state);
                elements.hash(state);
                ty.hash(state);
            }
            Rvalue::Array { elements, ty } => {
                24u8.hash(state);
                elements.hash(state);
                ty.hash(state);
            }
            Rvalue::Repeat { value, count, ty } => {
                25u8.hash(state);
                value.hash(state);
                count.hash(state);
                ty.hash(state);
            }
        }
    }
}
