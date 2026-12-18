//! Pattern-to-cover conversion with instantiated types and structured `or`.
//!
//! A cover mirrors the pattern shape. Or-patterns stay structured at the node
//! that wrote them instead of being expanded into a Cartesian product, and
//! every field type comes from substituting the concrete scrutinee type's
//! generic arguments into the declaration's field templates.

use seal_ast::PatternLiteral;
use seal_hir::{HirPatternId, PatternKind};
use seal_ty::{AdtId, TyCtxt, TyId, TyKind, VariantIdx};

use super::super::Checker;
use super::domains;

/// A pattern shape used by the usefulness algorithm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cover {
    Wildcard,
    /// A pattern whose coverage cannot be represented in this lattice. It
    /// matches no constructor when it appears in a matrix, and behaves like a
    /// wildcard when it is the candidate being tested for reachability.
    Opaque,
    /// A pattern with a reported error. Reachability is not checked for an arm
    /// containing it, and it contributes no coverage.
    Error,
    /// Alternatives kept together. Usefulness explores them lazily.
    Or(Vec<Cover>),
    /// A slice pattern inside a larger pattern: a length plus prefix and suffix
    /// element constraints.
    Slice {
        prefix: Vec<Cover>,
        suffix: Vec<Cover>,
        min_length: u64,
        exact: Option<u64>,
        wildcard: bool,
        matches_nothing: bool,
    },
    Bool(bool),
    IntRange {
        ty: TyId,
        start: u128,
        end: u128,
    },
    CharRange {
        start: u32,
        end: u32,
    },
    Float(u64),
    Variant {
        adt: AdtId,
        variant: VariantIdx,
        fields: Vec<Cover>,
    },
    Struct {
        adt: AdtId,
        fields: Vec<Cover>,
    },
    Tuple {
        fields: Vec<Cover>,
    },
    Array {
        fields: Vec<Cover>,
    },
}

/// A constructor of a type, used to expand wildcards.
///
/// Aggregate constructors carry their instantiated field types, so usefulness
/// and witnesses never consult declaration-time generic field types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ctor {
    Bool(bool),
    IntRange {
        ty: TyId,
        start: u128,
        end: u128,
    },
    CharRange {
        start: u32,
        end: u32,
    },
    Float(u64),
    Variant {
        adt: AdtId,
        variant: VariantIdx,
        fields: Vec<TyId>,
    },
    Struct {
        adt: AdtId,
        fields: Vec<TyId>,
    },
    Tuple {
        fields: Vec<TyId>,
    },
    Array {
        element: TyId,
        length: u64,
    },
    SliceLength {
        element: TyId,
        length: u64,
    },
}

/// Returns the instantiated field types of one constructor.
pub(crate) fn ctor_field_types(ctor: &Ctor) -> Vec<TyId> {
    match ctor {
        Ctor::Bool(_) | Ctor::IntRange { .. } | Ctor::CharRange { .. } | Ctor::Float(_) => {
            Vec::new()
        }
        Ctor::Variant { fields, .. } | Ctor::Struct { fields, .. } | Ctor::Tuple { fields } => {
            fields.clone()
        }
        Ctor::Array { element, length } | Ctor::SliceLength { element, length } => {
            let length = usize::try_from(*length).expect("array length fits in usize");
            vec![*element; length]
        }
    }
}

/// Follows references to the type the pattern actually inspects.
pub(crate) fn strip_refs(tcx: &TyCtxt, mut ty: TyId) -> TyId {
    while let TyKind::Ref { pointee, .. } = tcx.kind(ty) {
        ty = pointee;
    }
    ty
}

/// Returns `true` when an arm's cover contains an error-recovery node.
pub(crate) fn cover_has_error(cover: &Cover) -> bool {
    match cover {
        Cover::Error => true,
        Cover::Wildcard
        | Cover::Opaque
        | Cover::Bool(_)
        | Cover::IntRange { .. }
        | Cover::CharRange { .. }
        | Cover::Float(_) => false,
        Cover::Or(alternatives) => alternatives.iter().any(cover_has_error),
        Cover::Slice { prefix, suffix, .. } => {
            prefix.iter().any(cover_has_error) || suffix.iter().any(cover_has_error)
        }
        Cover::Variant { fields, .. }
        | Cover::Struct { fields, .. }
        | Cover::Tuple { fields }
        | Cover::Array { fields } => fields.iter().any(cover_has_error),
    }
}

/// Flattens top-level alternatives without expanding anything inside fields.
pub(crate) fn top_alternatives<'a>(cover: &'a Cover, out: &mut Vec<&'a Cover>) {
    match cover {
        Cover::Or(alternatives) => {
            for alternative in alternatives {
                top_alternatives(alternative, out);
            }
        }
        other => out.push(other),
    }
}

/// Returns the child covers of a concrete constructor cover.
///
/// # Panics
///
/// Panics if `cover` is `Or`; every caller splits top-level alternatives before
/// extracting constructor fields.
pub(crate) fn cover_fields(cover: &Cover) -> &[Cover] {
    match cover {
        Cover::Variant { fields, .. }
        | Cover::Struct { fields, .. }
        | Cover::Tuple { fields }
        | Cover::Array { fields } => fields,
        Cover::Or(_) => {
            panic!("top-level or-pattern alternatives are split before field extraction")
        }
        _ => &[],
    }
}

impl Checker<'_> {
    /// Expands a pattern into its structured cover shape.
    pub(crate) fn cover_pattern(&self, pattern: HirPatternId, ty: TyId) -> Cover {
        match &self.body().pattern(pattern).kind {
            PatternKind::Wildcard => Cover::Wildcard,
            PatternKind::Error => Cover::Error,
            PatternKind::Binding { pattern, .. } => match pattern {
                Some(pattern) => self.cover_pattern(*pattern, ty),
                None => Cover::Wildcard,
            },
            PatternKind::Reference { pattern, .. } => {
                let tcx = self.hir.ty_ctxt();
                let pointee = match tcx.kind(ty) {
                    TyKind::Ref { pointee, .. } => pointee,
                    _ => ty,
                };
                self.cover_pattern(*pattern, pointee)
            }
            PatternKind::Literal(literal) => {
                let base = strip_refs(self.hir.ty_ctxt(), ty);
                self.cover_literal(*literal, base).unwrap_or(Cover::Error)
            }
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                let base = strip_refs(self.hir.ty_ctxt(), ty);
                self.cover_range(*start, *end, *inclusive, base)
                    .unwrap_or(Cover::Error)
            }
            PatternKind::Variant {
                adt,
                variant,
                fields,
            } => self.cover_variant(*adt, *variant, fields, ty),
            PatternKind::Struct { adt, fields } => self.cover_struct(*adt, fields, ty),
            PatternKind::Tuple(elements) => self.cover_tuple(elements, ty),
            PatternKind::Array {
                prefix,
                has_rest,
                suffix,
            } => self.cover_array(prefix, *has_rest, suffix, ty),
            PatternKind::Or(alternatives) => {
                let covers = alternatives
                    .iter()
                    .map(|alternative| self.cover_pattern(*alternative, ty))
                    .collect();
                self.make_or(ty, covers)
            }
        }
    }

    fn cover_variant(
        &self,
        adt: seal_def::DefId,
        variant: VariantIdx,
        fields: &[(seal_def::DefId, HirPatternId)],
        ty: TyId,
    ) -> Cover {
        let Some(adt_id) = self.hir.adt(adt) else {
            return Cover::Error;
        };
        let tcx = self.hir.ty_ctxt();
        let base = strip_refs(tcx, ty);
        let TyKind::Adt {
            adt: expected,
            args,
            ..
        } = tcx.kind(base)
        else {
            return Cover::Error;
        };
        if expected != adt_id {
            return Cover::Error;
        }
        let definition = tcx.adt(adt_id);
        let Some(variant_def) = definition.variant(variant) else {
            return Cover::Error;
        };
        if fields.iter().any(|(field, _)| {
            !variant_def
                .fields
                .iter()
                .any(|declared| declared.def == *field)
        }) {
            return Cover::Error;
        }
        let mut covers = Vec::with_capacity(variant_def.fields.len());
        for field in &variant_def.fields {
            let field_ty = tcx.substitute(field.ty, args);
            let cover = match fields.iter().find(|(matched, _)| *matched == field.def) {
                Some((_, pattern)) => self.cover_pattern(*pattern, field_ty),
                None => Cover::Wildcard,
            };
            covers.push(cover);
        }
        Cover::Variant {
            adt: adt_id,
            variant,
            fields: covers,
        }
    }

    fn cover_struct(
        &self,
        adt: seal_def::DefId,
        fields: &[(seal_def::DefId, HirPatternId)],
        ty: TyId,
    ) -> Cover {
        let Some(adt_id) = self.hir.adt(adt) else {
            return Cover::Error;
        };
        let tcx = self.hir.ty_ctxt();
        let base = strip_refs(tcx, ty);
        let TyKind::Adt {
            adt: expected,
            args,
            ..
        } = tcx.kind(base)
        else {
            return Cover::Error;
        };
        if expected != adt_id {
            return Cover::Error;
        }
        let definition = tcx.adt(adt_id);
        if fields.iter().any(|(field, _)| {
            !definition
                .fields
                .iter()
                .any(|declared| declared.def == *field)
        }) {
            return Cover::Error;
        }
        if definition.is_union() {
            // A union has no tag, so a field pattern never partitions the
            // values: it either ignores the field and covers the whole type, or
            // it is a refutable test that the coverage lattice cannot represent.
            return match fields.first() {
                Some((field, pattern)) => {
                    let Some(field) = definition.field(*field) else {
                        return Cover::Error;
                    };
                    let field_ty = tcx.substitute(field.ty, args);
                    let cover = self.cover_pattern(*pattern, field_ty);
                    if cover_has_error(&cover) {
                        Cover::Error
                    } else if matches!(cover, Cover::Wildcard) {
                        Cover::Wildcard
                    } else {
                        Cover::Opaque
                    }
                }
                None => Cover::Error,
            };
        }
        let mut covers = Vec::with_capacity(definition.fields.len());
        for field in &definition.fields {
            let field_ty = tcx.substitute(field.ty, args);
            let cover = match fields.iter().find(|(matched, _)| *matched == field.def) {
                Some((_, pattern)) => self.cover_pattern(*pattern, field_ty),
                None => Cover::Wildcard,
            };
            covers.push(cover);
        }
        Cover::Struct {
            adt: adt_id,
            fields: covers,
        }
    }

    fn cover_tuple(&self, elements: &[HirPatternId], ty: TyId) -> Cover {
        let tcx = self.hir.ty_ctxt();
        let base = strip_refs(tcx, ty);
        let declared = match tcx.kind(base) {
            TyKind::Tuple(tuple) => tcx.tuple_elements(tuple),
            TyKind::Unit => Vec::new(),
            _ => return Cover::Error,
        };
        if declared.len() != elements.len() {
            return Cover::Error;
        }
        let fields = elements
            .iter()
            .zip(declared)
            .map(|(element, element_ty)| self.cover_pattern(*element, element_ty))
            .collect();
        Cover::Tuple { fields }
    }

    fn cover_array(
        &self,
        prefix: &[HirPatternId],
        has_rest: bool,
        suffix: &[HirPatternId],
        ty: TyId,
    ) -> Cover {
        let tcx = self.hir.ty_ctxt();
        let base = strip_refs(tcx, ty);
        let fixed = prefix.len() + suffix.len();
        match tcx.kind(base) {
            TyKind::Slice { element } => {
                if has_rest && fixed == 0 {
                    return Cover::Wildcard;
                }
                let prefix = prefix
                    .iter()
                    .map(|pattern| self.cover_pattern(*pattern, element))
                    .collect();
                let suffix = suffix
                    .iter()
                    .map(|pattern| self.cover_pattern(*pattern, element))
                    .collect();
                Cover::Slice {
                    prefix,
                    suffix,
                    min_length: fixed as u64,
                    exact: if has_rest { None } else { Some(fixed as u64) },
                    wildcard: false,
                    matches_nothing: false,
                }
            }
            TyKind::Array { element, length } => {
                if has_rest && fixed == 0 {
                    return Cover::Wildcard;
                }
                let Some(length) = tcx.const_to_u64(length) else {
                    // A symbolic array length cannot be checked against one
                    // concrete value. The arm stays refutable instead of
                    // widening to a wildcard that would fabricate coverage.
                    return Cover::Opaque;
                };
                if fixed as u64 > length || (!has_rest && fixed as u64 != length) {
                    // Type checking already reported the length mismatch; a
                    // guessed arity would make the usefulness check unsound.
                    return Cover::Error;
                }
                let prefix_covers: Vec<Cover> = prefix
                    .iter()
                    .map(|pattern| self.cover_pattern(*pattern, element))
                    .collect();
                let suffix_covers: Vec<Cover> = suffix
                    .iter()
                    .map(|pattern| self.cover_pattern(*pattern, element))
                    .collect();
                if prefix_covers
                    .iter()
                    .chain(suffix_covers.iter())
                    .all(|cover| matches!(cover, Cover::Wildcard))
                {
                    return Cover::Wildcard;
                }
                let rest = if has_rest { length - fixed as u64 } else { 0 };
                let mut fields = Vec::with_capacity(length as usize);
                fields.extend(prefix_covers);
                fields.extend((0..rest).map(|_| Cover::Wildcard));
                fields.extend(suffix_covers);
                Cover::Array { fields }
            }
            _ => Cover::Error,
        }
    }

    fn cover_literal(&self, literal: PatternLiteral, ty: TyId) -> Option<Cover> {
        let tcx = self.hir.ty_ctxt();
        match literal {
            PatternLiteral::Int {
                value, negative, ..
            } => {
                let key = domains::int_key(tcx, ty, negative, value, self.pointer_width)?;
                Some(Cover::IntRange {
                    ty,
                    start: key,
                    end: key,
                })
            }
            PatternLiteral::Char(value) => {
                if !matches!(tcx.kind(ty), TyKind::Char) {
                    return None;
                }
                Some(Cover::CharRange {
                    start: value as u32,
                    end: value as u32,
                })
            }
            PatternLiteral::Bool(value) => {
                if !matches!(tcx.kind(ty), TyKind::Bool) {
                    return None;
                }
                Some(Cover::Bool(value))
            }
            PatternLiteral::Float { value, .. } => {
                if !matches!(tcx.kind(ty), TyKind::Float(_)) {
                    return None;
                }
                Some(Cover::Float(value.to_bits()))
            }
        }
    }

    fn cover_range(
        &self,
        start: PatternLiteral,
        end: PatternLiteral,
        inclusive: bool,
        ty: TyId,
    ) -> Option<Cover> {
        let tcx = self.hir.ty_ctxt();
        match (start, end) {
            (
                PatternLiteral::Int {
                    value: start_value,
                    negative: start_negative,
                    ..
                },
                PatternLiteral::Int {
                    value: end_value,
                    negative: end_negative,
                    ..
                },
            ) => {
                if !matches!(tcx.kind(ty), TyKind::Int(_) | TyKind::Uint(_)) {
                    return None;
                }
                let mut start =
                    domains::int_key(tcx, ty, start_negative, start_value, self.pointer_width)?;
                let mut end =
                    domains::int_key(tcx, ty, end_negative, end_value, self.pointer_width)?;
                let (low, high) = domains::scalar_domain(ty, tcx, self.pointer_width)?;
                if !inclusive {
                    end = end.checked_sub(1)?;
                }
                start = start.max(low);
                end = end.min(high);
                (start <= end).then_some(Cover::IntRange { ty, start, end })
            }
            (PatternLiteral::Char(start), PatternLiteral::Char(end)) => {
                if !matches!(tcx.kind(ty), TyKind::Char) {
                    return None;
                }
                let start = start as u32;
                let mut end = end as u32;
                if !inclusive {
                    end = end.checked_sub(1)?;
                }
                (start <= end).then_some(Cover::CharRange { start, end })
            }
            _ => None,
        }
    }

    /// Simplifies an or-pattern and keeps it structured.
    fn make_or(&self, ty: TyId, covers: Vec<Cover>) -> Cover {
        let tcx = self.hir.ty_ctxt();
        let base = strip_refs(tcx, ty);
        let mut flat = Vec::new();
        let mut stack: Vec<Cover> = covers.into_iter().rev().collect();
        while let Some(cover) = stack.pop() {
            match cover {
                Cover::Or(alternatives) => {
                    for alternative in alternatives.into_iter().rev() {
                        stack.push(alternative);
                    }
                }
                other => flat.push(other),
            }
        }
        if flat.iter().any(|cover| matches!(cover, Cover::Error)) {
            return Cover::Error;
        }
        if flat.iter().any(|cover| matches!(cover, Cover::Wildcard)) {
            return Cover::Wildcard;
        }
        if flat.len() <= 32 {
            let mut deduped: Vec<Cover> = Vec::with_capacity(flat.len());
            for cover in flat {
                if !deduped.contains(&cover) {
                    deduped.push(cover);
                }
            }
            flat = deduped;
        }
        if flat.len() == 1 {
            return flat.pop().expect("one alternative remains");
        }

        match tcx.kind(base) {
            TyKind::Bool => {
                if flat.iter().any(|cover| matches!(cover, Cover::Bool(true)))
                    && flat.iter().any(|cover| matches!(cover, Cover::Bool(false)))
                {
                    return Cover::Wildcard;
                }
            }
            TyKind::Int(_) | TyKind::Uint(_) => {
                if let Some((low, high)) = domains::scalar_domain(base, tcx, self.pointer_width)
                    && flat.iter().all(|cover| {
                        matches!(cover, Cover::IntRange { ty: cover_ty, .. } if *cover_ty == base)
                    })
                {
                    let mut intervals: Vec<(u128, u128)> = flat
                        .iter()
                        .filter_map(|cover| match cover {
                            Cover::IntRange { start, end, .. } => {
                                let start = (*start).max(low);
                                let end = (*end).min(high);
                                (start <= end).then_some((start, end))
                            }
                            _ => None,
                        })
                        .collect();
                    let merged = merge_intervals(&mut intervals);
                    if merged.len() == 1 && merged[0] == (low, high) {
                        return Cover::Wildcard;
                    }
                    return Cover::Or(
                        merged
                            .into_iter()
                            .map(|(start, end)| Cover::IntRange {
                                ty: base,
                                start,
                                end,
                            })
                            .collect(),
                    );
                }
            }
            TyKind::Char => {
                if flat.iter().all(|cover| matches!(cover, Cover::CharRange { .. })) {
                    let mut intervals = Vec::new();
                    for cover in &flat {
                        if let Cover::CharRange { start, end } = cover {
                            intervals.extend(domains::char_intersections(*start, *end));
                        }
                    }
                    let merged = merge_char_intervals(&mut intervals);
                    if domains::char_range_is_total(&merged) {
                        return Cover::Wildcard;
                    }
                    return Cover::Or(
                        merged
                            .into_iter()
                            .map(|(start, end)| Cover::CharRange { start, end })
                            .collect(),
                    );
                }
            }
            TyKind::Adt { .. } if enum_or_is_total(tcx, base, &flat) => {
                return Cover::Wildcard;
            }
            _ => {}
        }

        Cover::Or(flat)
    }

    /// Renders one cover value for the diagnostic.
    pub(crate) fn cover_text(&self, cover: &Cover) -> String {
        match cover {
            Cover::Wildcard | Cover::Opaque | Cover::Error => "_".to_owned(),
            Cover::Or(alternatives) => alternatives
                .iter()
                .map(|alternative| self.cover_text(alternative))
                .collect::<Vec<_>>()
                .join(" | "),
            Cover::Bool(value) => value.to_string(),
            Cover::IntRange { ty, start, end } => {
                if start == end {
                    domains::render_int(*ty, *start, self.hir.ty_ctxt())
                } else {
                    format!(
                        "{}..={}",
                        domains::render_int(*ty, *start, self.hir.ty_ctxt()),
                        domains::render_int(*ty, *end, self.hir.ty_ctxt())
                    )
                }
            }
            Cover::CharRange { start, end } => {
                if start == end {
                    domains::char_text(*start)
                } else {
                    format!(
                        "{}..={}",
                        domains::char_text(*start),
                        domains::char_text(*end)
                    )
                }
            }
            Cover::Float(bits) => format!("{}", f64::from_bits(*bits)),
            Cover::Slice { .. } => "[..]".to_owned(),
            Cover::Variant {
                adt,
                variant,
                fields,
            } => {
                let definition = self.hir.ty_ctxt().adt(*adt);
                let enum_name = self.interner.resolve(definition.name);
                let Some(variant_def) = definition.variant(*variant) else {
                    return format!("{enum_name}::_");
                };
                let variant_name = self.interner.resolve(variant_def.name);
                if fields.is_empty() {
                    return format!("{enum_name}::{variant_name}");
                }
                let rendered: Vec<String> =
                    fields.iter().map(|field| self.cover_text(field)).collect();
                if variant_def.is_tuple() {
                    format!("{enum_name}::{variant_name}({})", rendered.join(", "))
                } else {
                    let fields: Vec<String> = variant_def
                        .fields
                        .iter()
                        .zip(rendered)
                        .map(|(field, value)| {
                            let name = field
                                .name
                                .map(|name| self.interner.resolve(name))
                                .unwrap_or("_");
                            format!("{name}: {value}")
                        })
                        .collect();
                    format!("{enum_name}::{variant_name} {{ {} }}", fields.join(", "))
                }
            }
            Cover::Struct { adt, fields } => {
                let definition = self.hir.ty_ctxt().adt(*adt);
                let name = self.interner.resolve(definition.name);
                let fields: Vec<String> = definition
                    .fields
                    .iter()
                    .zip(fields)
                    .map(|(field, value)| {
                        let field_name = field
                            .name
                            .map(|name| self.interner.resolve(name))
                            .unwrap_or("_");
                        format!("{field_name}: {}", self.cover_text(value))
                    })
                    .collect();
                format!("{name} {{ {} }}", fields.join(", "))
            }
            Cover::Tuple { fields } => {
                let rendered: Vec<String> =
                    fields.iter().map(|field| self.cover_text(field)).collect();
                if rendered.is_empty() {
                    "()".to_owned()
                } else if rendered.len() == 1 {
                    format!("({},)", rendered[0])
                } else {
                    format!("({})", rendered.join(", "))
                }
            }
            Cover::Array { fields } => {
                let rendered: Vec<String> =
                    fields.iter().map(|field| self.cover_text(field)).collect();
                format!("[{}]", rendered.join(", "))
            }
        }
    }
}

fn merge_intervals(intervals: &mut [(u128, u128)]) -> Vec<(u128, u128)> {
    intervals.sort_unstable();
    let mut merged: Vec<(u128, u128)> = Vec::with_capacity(intervals.len());
    for &(start, end) in intervals.iter() {
        if let Some(last) = merged.last_mut()
            && start <= last.1.saturating_add(1)
        {
            last.1 = last.1.max(end);
            continue;
        }
        merged.push((start, end));
    }
    merged
}

fn merge_char_intervals(intervals: &mut [(u32, u32)]) -> Vec<(u32, u32)> {
    intervals.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(intervals.len());
    for &(start, end) in intervals.iter() {
        if let Some(last) = merged.last_mut()
            && start <= last.1.saturating_add(1)
        {
            last.1 = last.1.max(end);
            continue;
        }
        merged.push((start, end));
    }
    merged
}

fn cover_is_total(cover: &Cover) -> bool {
    match cover {
        Cover::Wildcard => true,
        Cover::Or(alternatives) => alternatives.iter().any(cover_is_total),
        Cover::Variant { fields, .. }
        | Cover::Struct { fields, .. }
        | Cover::Tuple { fields }
        | Cover::Array { fields } => fields.iter().all(cover_is_total),
        Cover::Opaque
        | Cover::Error
        | Cover::Slice { .. }
        | Cover::Bool(_)
        | Cover::IntRange { .. }
        | Cover::CharRange { .. }
        | Cover::Float(_) => false,
    }
}

fn enum_or_is_total(tcx: &TyCtxt, ty: TyId, covers: &[Cover]) -> bool {
    let TyKind::Adt { adt, .. } = tcx.kind(ty) else {
        return false;
    };
    let definition = tcx.adt(adt);
    if !definition.is_enum() {
        return false;
    }
    let mut covered = vec![false; definition.variants.len()];
    for cover in covers {
        if let Cover::Variant {
            adt: cover_adt,
            variant,
            fields,
        } = cover
            && *cover_adt == adt
            && fields.iter().all(cover_is_total)
        {
            let index = variant.index() as usize;
            if let Some(entry) = covered.get_mut(index) {
                *entry = true;
            }
        }
    }
    covered.iter().all(|entry| *entry)
}
