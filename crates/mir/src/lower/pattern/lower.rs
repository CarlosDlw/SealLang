//! Lowering of one flat pattern alternative into MIR tests and binding places.

use seal_ast::PatternLiteral;
use seal_def::DefId;
use seal_span::Span;
use seal_ty::{TyId, TyKind};

use super::super::BodyLowering;
use super::{ArrayParts, FlatPattern, FlatPatternKind};
use crate::id::BasicBlockId;
use crate::operand::{Constant, Operand};
use crate::place::Place;
use crate::rvalue::{BinOp, Rvalue};
use crate::terminator::{SwitchTarget, TerminatorKind};

impl BodyLowering<'_> {
    /// Emits the tests for one flat alternative.
    ///
    /// On success the current block is open and every binding path has been
    /// recorded; on failure control jumps to `fail`.
    pub(in crate::lower) fn lower_flat_pattern(
        &mut self,
        pattern: &FlatPattern,
        place: Place,
        ty: TyId,
        fail: BasicBlockId,
        bindings: &mut Vec<(DefId, Place)>,
    ) {
        match &pattern.kind {
            FlatPatternKind::Wildcard => {}
            FlatPatternKind::Binding { def, pattern } => {
                bindings.push((*def, place.clone()));
                if let Some(pattern) = pattern {
                    self.lower_flat_pattern(pattern, place, ty, fail, bindings);
                }
            }
            FlatPatternKind::Reference { pattern: inner } => match self.hir.ty_ctxt().kind(ty) {
                TyKind::Ref { pointee, .. } => {
                    self.lower_flat_pattern(inner, place.deref(), pointee, fail, bindings);
                }
                _ => self.current = Some(fail),
            },
            FlatPatternKind::Literal(literal) => {
                let (place, ty) = self.deref_pattern_value(place, ty);
                self.emit_comparison(place, BinOp::Eq, *literal, ty, fail, pattern.span);
            }
            FlatPatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                let (place, ty) = self.deref_pattern_value(place, ty);
                self.emit_comparison(place.clone(), BinOp::Ge, *start, ty, fail, pattern.span);
                let op = if *inclusive { BinOp::Le } else { BinOp::Lt };
                self.emit_comparison(place, op, *end, ty, fail, pattern.span);
            }
            FlatPatternKind::Variant {
                adt,
                variant,
                fields,
            } => {
                let place = self.deref_pattern_place(place, ty);
                let Some(definition) = self.hir.ty_ctxt().variant(*adt, *variant) else {
                    self.current = Some(fail);
                    return;
                };
                let tag_ty = self
                    .hir
                    .ty_ctxt()
                    .lookup(TyKind::Uint(seal_ty::UintTy::U32))
                    .expect("HIR lowering interns every primitive type");
                let tag = self.new_temp(tag_ty, pattern.span);
                self.assign_rvalue(
                    tag.clone(),
                    Rvalue::Discriminant(place.clone()),
                    pattern.span,
                );
                let success = self.new_block();
                self.terminate(
                    TerminatorKind::SwitchInt {
                        discriminant: Operand::Copy(tag),
                        targets: vec![SwitchTarget {
                            value: u128::from(variant.index()),
                            target: success,
                        }],
                        otherwise: fail,
                    },
                    pattern.span,
                );
                self.current = Some(success);

                for (field, child) in fields {
                    let Some(field_def) = definition.field(*field) else {
                        self.current = Some(fail);
                        return;
                    };
                    let field_ty = self.instantiated_field_ty(ty, field_def.ty);
                    let field_place = place.clone().variant_field(*variant, *field);
                    self.lower_flat_pattern(child, field_place, field_ty, fail, bindings);
                }
            }
            FlatPatternKind::Struct { adt, fields } => {
                let place = self.deref_pattern_place(place, ty);
                let definition = self.hir.ty_ctxt().adt(*adt);
                let is_union = definition.is_union();
                for (field, child) in fields {
                    let Some(field_def) = definition.field(*field) else {
                        self.current = Some(fail);
                        return;
                    };
                    let field_ty = self.instantiated_field_ty(ty, field_def.ty);
                    // A union field lives at offset zero and has no tag, so the
                    // pattern reads it through the union base.
                    let field_place = if is_union {
                        place.clone().union_field(*field)
                    } else {
                        place.clone().field(*field)
                    };
                    self.lower_flat_pattern(child, field_place, field_ty, fail, bindings);
                }
            }
            FlatPatternKind::Tuple(fields) => {
                let mut place = place;
                let mut ty = ty;
                while let TyKind::Ref { pointee, .. } = self.hir.ty_ctxt().kind(ty) {
                    place = place.deref();
                    ty = pointee;
                }
                let elements = match self.hir.ty_ctxt().kind(ty) {
                    TyKind::Tuple(tuple) => self.hir.ty_ctxt().tuple_elements(tuple),
                    TyKind::Unit => Vec::new(),
                    _ => {
                        self.current = Some(fail);
                        return;
                    }
                };
                if elements.len() != fields.len() {
                    self.current = Some(fail);
                    return;
                }
                for (index, (child, element_ty)) in fields.iter().zip(elements).enumerate() {
                    let field_place = place.clone().tuple_field(index as u32);
                    self.lower_flat_pattern(child, field_place, element_ty, fail, bindings);
                }
            }
            FlatPatternKind::Array {
                prefix,
                suffix,
                has_rest,
            } => {
                let parts = ArrayParts {
                    prefix,
                    suffix,
                    has_rest: *has_rest,
                    span: pattern.span,
                };
                match self.hir.ty_ctxt().kind(ty) {
                    TyKind::Array { .. } => {
                        self.lower_array_pattern(&parts, place, ty, fail, bindings);
                    }
                    TyKind::Ref { pointee, .. } => match self.hir.ty_ctxt().kind(pointee) {
                        TyKind::Slice { element } => {
                            self.lower_slice_pattern(&parts, place, element, fail, bindings);
                        }
                        TyKind::Array { .. } => {
                            let place = place.deref();
                            self.lower_array_pattern(&parts, place, pointee, fail, bindings);
                        }
                        _ => {
                            self.current = Some(fail);
                        }
                    },
                    _ => {
                        self.current = Some(fail);
                    }
                }
            }
        }
    }

    /// Removes the references a struct, variant, literal, range, or
    /// structural-const pattern matches through, returning the place and its
    /// pointee type.
    fn deref_pattern_value(&self, mut place: Place, mut ty: TyId) -> (Place, TyId) {
        while let TyKind::Ref { pointee, .. } = self.hir.ty_ctxt().kind(ty) {
            place = place.deref();
            ty = pointee;
        }
        (place, ty)
    }

    /// Removes the references a struct or variant pattern matches through.
    fn deref_pattern_place(&self, place: Place, ty: TyId) -> Place {
        self.deref_pattern_value(place, ty).0
    }

    /// The type a variant or struct field has once the matched aggregate's type
    /// arguments are applied.
    ///
    /// The pattern's scrutinee type is fully instantiated, while a field
    /// declaration names its type in terms of the aggregate's parameters.
    /// Projecting `Result<(), E>::Ok` therefore substitutes `T := ()` before the
    /// nested pattern is lowered: leaving the declared `T` in place would type a
    /// unit pattern by a rigid parameter that no test can decide, and the
    /// pattern would fail instead of matching.
    fn instantiated_field_ty(&self, aggregate: TyId, field: TyId) -> TyId {
        let tcx = self.hir.ty_ctxt();
        let mut aggregate = aggregate;
        while let TyKind::Ref { pointee, .. } = tcx.kind(aggregate) {
            aggregate = pointee;
        }
        match tcx.kind(aggregate) {
            TyKind::Adt { args, .. } => tcx.substitute(field, args),
            _ => field,
        }
    }

    /// Lowers an array pattern over a fixed-size array value.
    fn lower_array_pattern(
        &mut self,
        parts: &ArrayParts<'_>,
        place: Place,
        ty: TyId,
        fail: BasicBlockId,
        bindings: &mut Vec<(DefId, Place)>,
    ) {
        let TyKind::Array { element, length } = self.hir.ty_ctxt().kind(ty) else {
            self.current = Some(fail);
            return;
        };
        for (index, child) in parts.prefix.iter().enumerate() {
            self.lower_array_element(child, place.clone(), element, index as u64, fail, bindings);
        }
        let Some(length) = self.hir.ty_ctxt().const_to_u64(length) else {
            self.current = Some(fail);
            return;
        };
        let offset = length.saturating_sub(parts.suffix.len() as u64);
        for (position, child) in parts.suffix.iter().enumerate() {
            self.lower_array_element(
                child,
                place.clone(),
                element,
                offset + position as u64,
                fail,
                bindings,
            );
        }
    }

    /// Lowers an array pattern over a slice reference.
    ///
    /// The pattern tests the runtime length first, then reads the fixed prefix
    /// from the start and the fixed suffix from the end. The test guarantees
    /// every index is in bounds, so the element projections need no further
    /// check.
    fn lower_slice_pattern(
        &mut self,
        parts: &ArrayParts<'_>,
        place: Place,
        element: TyId,
        fail: BasicBlockId,
        bindings: &mut Vec<(DefId, Place)>,
    ) {
        let usize_ty = self.usize_ty();
        let length = self.new_temp(usize_ty, parts.span);
        self.assign_rvalue(
            length.clone(),
            Rvalue::Len {
                slice: Operand::Copy(place.clone()),
            },
            parts.span,
        );
        let fixed = parts.prefix.len() + parts.suffix.len();
        if !parts.has_rest {
            let success = self.new_block();
            self.terminate(
                TerminatorKind::SwitchInt {
                    discriminant: Operand::Copy(length.clone()),
                    targets: vec![SwitchTarget {
                        value: fixed as u128,
                        target: success,
                    }],
                    otherwise: fail,
                },
                parts.span,
            );
            self.current = Some(success);
        } else if fixed > 0 {
            let bool_ty = self
                .hir
                .ty_ctxt()
                .lookup(TyKind::Bool)
                .expect("HIR lowering interns every primitive type");
            let enough = self.new_temp(bool_ty, parts.span);
            self.assign_rvalue(
                enough.clone(),
                Rvalue::Binary {
                    op: BinOp::Ge,
                    lhs: Operand::Copy(length.clone()),
                    rhs: Operand::Constant(Constant::Int {
                        value: fixed as u128,
                        ty: usize_ty,
                    }),
                    span: parts.span,
                },
                parts.span,
            );
            let success = self.new_block();
            self.terminate(
                TerminatorKind::SwitchInt {
                    discriminant: Operand::Copy(enough),
                    targets: vec![SwitchTarget {
                        value: 1,
                        target: success,
                    }],
                    otherwise: fail,
                },
                parts.span,
            );
            self.current = Some(success);
        }

        let slice = place.deref();
        for (index, child) in parts.prefix.iter().enumerate() {
            self.lower_array_element(child, slice.clone(), element, index as u64, fail, bindings);
        }
        for (position, child) in parts.suffix.iter().enumerate() {
            let back = (parts.suffix.len() - position) as u64;
            let index = self.new_temp(usize_ty, parts.span);
            self.assign_rvalue(
                index.clone(),
                Rvalue::Binary {
                    op: BinOp::Sub,
                    lhs: Operand::Copy(length.clone()),
                    rhs: Operand::Constant(Constant::Int {
                        value: back as u128,
                        ty: usize_ty,
                    }),
                    span: parts.span,
                },
                parts.span,
            );
            let element_place = slice.clone().index(index.expect_local(), None);
            self.lower_flat_pattern(child, element_place, element, fail, bindings);
        }
    }

    /// Projects one fixed element of an array pattern and lowers its pattern.
    fn lower_array_element(
        &mut self,
        child: &FlatPattern,
        place: Place,
        element: TyId,
        index: u64,
        fail: BasicBlockId,
        bindings: &mut Vec<(DefId, Place)>,
    ) {
        let span = child.span;
        let usize_ty = self
            .hir
            .ty_ctxt()
            .lookup(TyKind::Uint(seal_ty::UintTy::Usize))
            .expect("HIR lowering interns every primitive type");
        let index_place = self.new_temp(usize_ty, span);
        self.assign_rvalue(
            index_place.clone(),
            Rvalue::Use(Operand::Constant(Constant::Int {
                value: index as u128,
                ty: usize_ty,
            })),
            span,
        );
        let element_place = place.index(index_place.expect_local(), Some(index));
        self.lower_flat_pattern(child, element_place, element, fail, bindings);
    }

    /// Compares the value at `place` with a pattern literal and continues only
    /// when the comparison holds.
    fn emit_comparison(
        &mut self,
        place: Place,
        op: BinOp,
        literal: PatternLiteral,
        ty: TyId,
        fail: BasicBlockId,
        span: Span,
    ) {
        let lhs = self.place_operand(place, ty);
        let rhs = Operand::Constant(self.pattern_constant(literal, ty));
        let bool_ty = self
            .hir
            .ty_ctxt()
            .lookup(TyKind::Bool)
            .expect("HIR lowering interns every primitive type");
        let matched = self.new_temp(bool_ty, span);
        self.assign_rvalue(matched.clone(), Rvalue::Binary { op, lhs, rhs, span }, span);
        let success = self.new_block();
        self.terminate(
            TerminatorKind::SwitchInt {
                discriminant: Operand::Copy(matched),
                targets: vec![SwitchTarget {
                    value: 1,
                    target: success,
                }],
                otherwise: fail,
            },
            span,
        );
        self.current = Some(success);
    }

    fn pattern_constant(&self, literal: PatternLiteral, ty: TyId) -> Constant {
        match literal {
            PatternLiteral::Int {
                value, negative, ..
            } => {
                let value = if negative {
                    value.wrapping_neg()
                } else {
                    value
                };
                Constant::Int { value, ty }
            }
            PatternLiteral::Float { value, .. } => Constant::Float { value, ty },
            PatternLiteral::Char(value) => Constant::Char(value),
            PatternLiteral::Bool(value) => Constant::Bool(value),
        }
    }
}
