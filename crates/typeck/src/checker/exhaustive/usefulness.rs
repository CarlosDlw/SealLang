//! Matrix usefulness, reachability, and witnesses for structured covers.

use seal_ty::{AdtId, FloatTy, TyCtxt, TyId, TyKind, VariantIdx};

use super::cover::{Cover, Ctor, cover_fields, ctor_field_types, strip_refs, top_alternatives};
use super::domains;

/// Returns every constructor of `ty`, or `None` when the type needs a wildcard
/// to be exhaustive.
fn constructors(tcx: &TyCtxt, ty: TyId, covers: &[&Cover], pointer_width: u8) -> Option<Vec<Ctor>> {
    match tcx.kind(ty) {
        TyKind::Bool => Some(vec![Ctor::Bool(false), Ctor::Bool(true)]),
        TyKind::Adt { adt, args, .. } => {
            let definition = tcx.adt(adt);
            if definition.is_union() {
                None
            } else if definition.is_enum() {
                Some(
                    definition
                        .variants
                        .iter()
                        .enumerate()
                        .map(|(index, variant)| Ctor::Variant {
                            adt,
                            variant: VariantIdx::from_u32(
                                u32::try_from(index).expect("variant count fits in u32"),
                            )
                            .expect("enum variant index is in range"),
                            fields: variant
                                .fields
                                .iter()
                                .map(|field| tcx.substitute(field.ty, args))
                                .collect(),
                        })
                        .collect(),
                )
            } else {
                Some(vec![Ctor::Struct {
                    adt,
                    fields: definition
                        .fields
                        .iter()
                        .map(|field| tcx.substitute(field.ty, args))
                        .collect(),
                }])
            }
        }
        TyKind::Tuple(tuple) => Some(vec![Ctor::Tuple {
            fields: tcx.tuple_elements(tuple),
        }]),
        TyKind::Unit => Some(vec![Ctor::Tuple { fields: Vec::new() }]),
        TyKind::Array { element, length } => tcx
            .const_to_u64(length)
            .map(|length| vec![Ctor::Array { element, length }]),
        TyKind::Ref { pointee, .. } => {
            // Patterns match through references, but a bare wildcard already
            // covers every pointer. Expanding the pointee there would recurse
            // forever on self-referential types such as `enum List<T>` with a
            // `*List<T>` field, because every pointer column would enumerate
            // the pointee's constructors again.
            let traversed = covers.iter().any(|cover| {
                let mut alternatives = Vec::new();
                top_alternatives(cover, &mut alternatives);
                alternatives.iter().any(|alternative| {
                    !matches!(alternative, Cover::Wildcard | Cover::Opaque | Cover::Error)
                })
            });
            if !traversed {
                return None;
            }
            constructors(tcx, pointee, covers, pointer_width)
        }
        TyKind::Slice { element } => Some(slice_constructors(element, covers)),
        TyKind::Int(_) | TyKind::Uint(_) => Some(interval_ctors(ty, covers, tcx, pointer_width)),
        TyKind::Char => Some(char_ctors(covers)),
        TyKind::Never | TyKind::Error => Some(Vec::new()),
        _ => None,
    }
}

/// Partitions an integer domain at the endpoints of every observed range.
fn interval_ctors(ty: TyId, covers: &[&Cover], tcx: &TyCtxt, pointer_width: u8) -> Vec<Ctor> {
    let Some((low, high)) = domains::scalar_domain(ty, tcx, pointer_width) else {
        return Vec::new();
    };
    let mut starts = vec![low];
    for cover in covers {
        let mut alternatives = Vec::new();
        top_alternatives(cover, &mut alternatives);
        for alternative in alternatives {
            if let Cover::IntRange {
                ty: cover_ty,
                start,
                end,
            } = alternative
                && *cover_ty == ty
            {
                let start = (*start).max(low);
                let end = (*end).min(high);
                if start <= end {
                    starts.push(start);
                    if end < high {
                        starts.push(end + 1);
                    }
                }
            }
        }
    }
    starts.sort_unstable();
    starts.dedup();
    let mut ctors = Vec::with_capacity(starts.len());
    for (index, start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).map(|next| next - 1).unwrap_or(high);
        if *start <= end {
            ctors.push(Ctor::IntRange {
                ty,
                start: *start,
                end,
            });
        }
    }
    ctors
}

/// Partitions the valid character segments at every observed range endpoint.
fn char_ctors(covers: &[&Cover]) -> Vec<Ctor> {
    let mut ctors = Vec::new();
    for (segment_start, segment_end) in domains::CHAR_SEGMENTS {
        let mut starts = vec![segment_start];
        for cover in covers {
            let mut alternatives = Vec::new();
            top_alternatives(cover, &mut alternatives);
            for alternative in alternatives {
                let Cover::CharRange { start, end } = alternative else {
                    continue;
                };
                for (low, high) in domains::char_intersections(*start, *end) {
                    if low < segment_start || high > segment_end {
                        continue;
                    }
                    starts.push(low);
                    if high < segment_end {
                        starts.push(high + 1);
                    }
                }
            }
        }
        starts.sort_unstable();
        starts.dedup();
        for (index, start) in starts.iter().enumerate() {
            let end = starts
                .get(index + 1)
                .map(|next| next - 1)
                .unwrap_or(segment_end);
            if *start <= end {
                ctors.push(Ctor::CharRange { start: *start, end });
            }
        }
    }
    ctors
}

/// Returns the length constructors for a slice pattern column.
fn slice_constructors(element: TyId, covers: &[&Cover]) -> Vec<Ctor> {
    let mut lengths = vec![0u64, 1];
    let mut max_total = 0u64;
    for cover in covers {
        let mut alternatives = Vec::new();
        top_alternatives(cover, &mut alternatives);
        for alternative in alternatives {
            let Cover::Slice {
                prefix,
                suffix,
                min_length,
                exact,
                wildcard,
                matches_nothing,
            } = alternative
            else {
                continue;
            };
            if *wildcard || *matches_nothing {
                continue;
            }
            let fixed = prefix.len() as u64 + suffix.len() as u64;
            max_total = max_total.max(fixed);
            lengths.push(fixed);
            lengths.push(fixed.saturating_add(1));
            match exact {
                Some(exact) => {
                    max_total = max_total.max(*exact);
                    lengths.push(*exact);
                }
                None => {
                    max_total = max_total.max(*min_length);
                    lengths.push(*min_length);
                }
            }
        }
    }
    lengths.push(max_total.saturating_add(1));
    lengths.retain(|length| *length <= max_total.saturating_add(1));
    lengths.sort_unstable();
    lengths.dedup();
    lengths
        .into_iter()
        .map(|length| Ctor::SliceLength { element, length })
        .collect()
}

fn variant_ctor(tcx: &TyCtxt, base: TyId, adt_id: AdtId, variant: VariantIdx) -> Option<Ctor> {
    let TyKind::Adt { adt, args, .. } = tcx.kind(base) else {
        return None;
    };
    if adt != adt_id {
        return None;
    }
    let definition = tcx.adt(adt);
    let variant_def = definition.variant(variant)?;
    Some(Ctor::Variant {
        adt,
        variant,
        fields: variant_def
            .fields
            .iter()
            .map(|field| tcx.substitute(field.ty, args))
            .collect(),
    })
}

fn struct_ctor(tcx: &TyCtxt, base: TyId, adt_id: AdtId) -> Option<Ctor> {
    let TyKind::Adt { adt, args, .. } = tcx.kind(base) else {
        return None;
    };
    if adt != adt_id {
        return None;
    }
    let definition = tcx.adt(adt);
    if definition.is_union() || definition.is_enum() {
        return None;
    }
    Some(Ctor::Struct {
        adt,
        fields: definition
            .fields
            .iter()
            .map(|field| tcx.substitute(field.ty, args))
            .collect(),
    })
}

fn ctor_matches(cover: &Cover, ctor: &Ctor) -> bool {
    match (cover, ctor) {
        (Cover::Bool(left), Ctor::Bool(right)) => *left == *right,
        (
            Cover::IntRange {
                start: left_start,
                end: left_end,
                ..
            },
            Ctor::IntRange { start, end, .. },
        ) => *left_start <= *start && *end <= *left_end,
        (
            Cover::CharRange {
                start: left_start,
                end: left_end,
            },
            Ctor::CharRange { start, end },
        ) => *left_start <= *start && *end <= *left_end,
        (Cover::Float(left), Ctor::Float(right)) => *left == *right,
        (
            Cover::Variant {
                adt: left_adt,
                variant: left_variant,
                ..
            },
            Ctor::Variant {
                adt: right_adt,
                variant: right_variant,
                ..
            },
        ) => *left_adt == *right_adt && *left_variant == *right_variant,
        (Cover::Struct { adt: left, .. }, Ctor::Struct { adt: right, .. }) => *left == *right,
        (Cover::Tuple { .. }, Ctor::Tuple { .. }) => true,
        (Cover::Array { .. }, Ctor::Array { .. }) => true,
        (
            Cover::Slice {
                min_length,
                exact,
                wildcard,
                matches_nothing,
                ..
            },
            Ctor::SliceLength { length, .. },
        ) => {
            if *matches_nothing {
                false
            } else if *wildcard {
                true
            } else if let Some(exact) = exact {
                *exact == *length
            } else {
                *length >= *min_length
            }
        }
        (Cover::Or(_), _) => {
            panic!("top-level or-pattern alternatives are split before matching a constructor")
        }
        _ => false,
    }
}

fn cover_from_ctor(ctor: &Ctor, fields: Vec<Cover>) -> Cover {
    match ctor {
        Ctor::Bool(value) => Cover::Bool(*value),
        Ctor::IntRange { ty, start, end } => Cover::IntRange {
            ty: *ty,
            start: *start,
            end: *end,
        },
        Ctor::CharRange { start, end } => Cover::CharRange {
            start: *start,
            end: *end,
        },
        Ctor::Float(value) => Cover::Float(*value),
        Ctor::Variant { adt, variant, .. } => Cover::Variant {
            adt: *adt,
            variant: *variant,
            fields,
        },
        Ctor::Struct { adt, .. } => Cover::Struct { adt: *adt, fields },
        Ctor::Tuple { .. } => Cover::Tuple { fields },
        Ctor::Array { .. } | Ctor::SliceLength { .. } => Cover::Array { fields },
    }
}

/// Expands a slice cover at the length selected by `ctor`, or returns its
/// ordinary constructor fields.
fn expanded_fields(cover: &Cover, ctor: &Ctor) -> Vec<Cover> {
    if let Cover::Slice { prefix, suffix, .. } = cover
        && let Ctor::SliceLength { length, .. } = ctor
    {
        let fixed = prefix.len() as u64 + suffix.len() as u64;
        let middle = length.saturating_sub(fixed);
        let mut fields = prefix.clone();
        fields.extend((0..middle).map(|_| Cover::Wildcard));
        fields.extend(suffix.iter().cloned());
        return fields;
    }
    cover_fields(cover).to_vec()
}

/// Keeps rows that can match `ctor`, splitting top-level alternatives lazily
/// and expanding wildcards into its fields.
fn specialize(matrix: &[Vec<Cover>], ctor: &Ctor, arity: usize) -> Vec<Vec<Cover>> {
    let mut specialized = Vec::new();
    for row in matrix {
        let Some(first) = row.first() else {
            continue;
        };
        let mut alternatives = Vec::new();
        top_alternatives(first, &mut alternatives);
        for alternative in alternatives {
            if matches!(alternative, Cover::Wildcard) {
                let mut expanded = vec![Cover::Wildcard; arity];
                expanded.extend_from_slice(&row[1..]);
                specialized.push(expanded);
            } else if ctor_matches(alternative, ctor) {
                let mut expanded = expanded_fields(alternative, ctor);
                expanded.extend_from_slice(&row[1..]);
                specialized.push(expanded);
            }
        }
    }
    specialized
}

/// Keeps rows whose first pattern is a wildcard, dropping that column.
fn default_matrix(matrix: &[Vec<Cover>]) -> Vec<Vec<Cover>> {
    matrix
        .iter()
        .filter_map(|row| {
            let first = row.first()?;
            let mut alternatives = Vec::new();
            top_alternatives(first, &mut alternatives);
            alternatives
                .iter()
                .any(|alternative| matches!(alternative, Cover::Wildcard))
                .then(|| row[1..].to_vec())
        })
        .collect()
}

fn specific_alternative_matches(alternative: &Cover, candidate: &Cover) -> bool {
    match alternative {
        Cover::Wildcard => true,
        Cover::Float(left) => matches!(candidate, Cover::Float(right) if left == right),
        Cover::Bool(left) => matches!(candidate, Cover::Bool(right) if left == right),
        Cover::IntRange { start, end, .. } => match candidate {
            Cover::IntRange {
                start: candidate_start,
                end: candidate_end,
                ..
            } => start <= candidate_start && candidate_end <= end,
            _ => false,
        },
        Cover::CharRange { start, end } => match candidate {
            Cover::CharRange {
                start: candidate_start,
                end: candidate_end,
            } => start <= candidate_start && candidate_end <= end,
            _ => false,
        },
        Cover::Opaque
        | Cover::Error
        | Cover::Or(_)
        | Cover::Slice { .. }
        | Cover::Variant { .. }
        | Cover::Struct { .. }
        | Cover::Tuple { .. }
        | Cover::Array { .. } => false,
    }
}

fn cover_matches_specific(matrix_cover: &Cover, candidate: &Cover) -> bool {
    let mut alternatives = Vec::new();
    top_alternatives(matrix_cover, &mut alternatives);
    alternatives
        .iter()
        .any(|alternative| specific_alternative_matches(alternative, candidate))
}

fn filter_specific(matrix: &[Vec<Cover>], candidate: &Cover) -> Vec<Vec<Cover>> {
    matrix
        .iter()
        .filter_map(|row| {
            let first = row.first()?;
            cover_matches_specific(first, candidate).then(|| row[1..].to_vec())
        })
        .collect()
}

/// Returns whether `cover` matches every value of its column.
///
/// Only a wildcard shell matches every value; a structured cover or an opaque
/// cover still constrains the value it matches. An or-pattern matches every
/// value when one of its alternatives does.
fn cover_matches_every_value(cover: &Cover) -> bool {
    match cover {
        Cover::Wildcard => true,
        Cover::Or(alternatives) => alternatives.iter().any(cover_matches_every_value),
        Cover::Opaque
        | Cover::Error
        | Cover::Bool(_)
        | Cover::IntRange { .. }
        | Cover::CharRange { .. }
        | Cover::Float(_)
        | Cover::Slice { .. }
        | Cover::Variant { .. }
        | Cover::Struct { .. }
        | Cover::Tuple { .. }
        | Cover::Array { .. } => false,
    }
}

/// Returns whether one row covers every combination of `types`.
///
/// Such a row makes usefulness false and leaves no witness. Detecting it up
/// front avoids expanding every field of a large or nested instantiated type,
/// which can be exponential when the row's fields are all unconstrained.
fn matrix_covers_everything(matrix: &[Vec<Cover>], types: &[TyId]) -> bool {
    matrix
        .iter()
        .any(|row| row.len() == types.len() && row.iter().all(cover_matches_every_value))
}

/// Returns `true` when `candidate` matches a value that no matrix row matches.
pub(super) fn is_useful(
    matrix: &[Vec<Cover>],
    candidate: &[Cover],
    types: &[TyId],
    tcx: &TyCtxt,
    pointer_width: u8,
) -> bool {
    let Some(first) = candidate.first() else {
        return matrix.is_empty();
    };
    let Some(ty) = types.first().copied() else {
        return false;
    };
    if matrix_covers_everything(matrix, types) {
        return false;
    }

    if let Cover::Or(alternatives) = first {
        return alternatives.iter().any(|alternative| {
            let mut expanded_candidate = Vec::with_capacity(candidate.len());
            expanded_candidate.push(alternative.clone());
            expanded_candidate.extend_from_slice(&candidate[1..]);
            is_useful(matrix, &expanded_candidate, types, tcx, pointer_width)
        });
    }

    let mut covers: Vec<&Cover> = matrix.iter().filter_map(|row| row.first()).collect();
    covers.push(first);
    let Some(constructors) = constructors(tcx, ty, &covers, pointer_width) else {
        if matches!(first, Cover::Wildcard | Cover::Opaque | Cover::Error) {
            let specialized = default_matrix(matrix);
            return is_useful(
                &specialized,
                &candidate[1..],
                &types[1..],
                tcx,
                pointer_width,
            );
        }
        let specialized = filter_specific(matrix, first);
        return is_useful(
            &specialized,
            &candidate[1..],
            &types[1..],
            tcx,
            pointer_width,
        );
    };

    if matches!(first, Cover::Slice { .. }) {
        for ctor in &constructors {
            if !ctor_matches(first, ctor) {
                continue;
            }
            let field_types = ctor_field_types(ctor);
            let fields = expanded_fields(first, ctor);
            let specialized = specialize(matrix, ctor, field_types.len());
            let mut nested = fields;
            nested.extend_from_slice(&candidate[1..]);
            let mut nested_types = field_types;
            nested_types.extend_from_slice(&types[1..]);
            if is_useful(&specialized, &nested, &nested_types, tcx, pointer_width) {
                return true;
            }
        }
        return false;
    }

    if matches!(first, Cover::Wildcard | Cover::Opaque | Cover::Error) {
        for ctor in &constructors {
            let field_types = ctor_field_types(ctor);
            let specialized = specialize(matrix, ctor, field_types.len());
            let mut nested = vec![Cover::Wildcard; field_types.len()];
            nested.extend_from_slice(&candidate[1..]);
            let mut nested_types = field_types;
            nested_types.extend_from_slice(&types[1..]);
            if is_useful(&specialized, &nested, &nested_types, tcx, pointer_width) {
                return true;
            }
        }
        return false;
    }

    let Some(first_ctor) = cover_ctor(first, ty, tcx) else {
        return false;
    };
    let field_types = ctor_field_types(&first_ctor);
    let specialized = specialize(matrix, &first_ctor, field_types.len());
    let mut nested = cover_fields(first).to_vec();
    nested.extend_from_slice(&candidate[1..]);
    let mut nested_types = field_types;
    nested_types.extend_from_slice(&types[1..]);
    is_useful(&specialized, &nested, &nested_types, tcx, pointer_width)
}

fn cover_ctor(cover: &Cover, ty: TyId, tcx: &TyCtxt) -> Option<Ctor> {
    let base = strip_refs(tcx, ty);
    match cover {
        Cover::Bool(value) => Some(Ctor::Bool(*value)),
        Cover::IntRange { start, end, .. } => {
            if !matches!(tcx.kind(base), TyKind::Int(_) | TyKind::Uint(_)) {
                return None;
            }
            Some(Ctor::IntRange {
                ty: base,
                start: *start,
                end: *end,
            })
        }
        Cover::CharRange { start, end } => Some(Ctor::CharRange {
            start: *start,
            end: *end,
        }),
        Cover::Float(value) => Some(Ctor::Float(*value)),
        Cover::Slice { .. } => None,
        Cover::Variant { adt, variant, .. } => variant_ctor(tcx, base, *adt, *variant),
        Cover::Struct { adt, .. } => struct_ctor(tcx, base, *adt),
        Cover::Tuple { .. } => match tcx.kind(base) {
            TyKind::Tuple(tuple) => Some(Ctor::Tuple {
                fields: tcx.tuple_elements(tuple),
            }),
            TyKind::Unit => Some(Ctor::Tuple { fields: Vec::new() }),
            _ => None,
        },
        Cover::Array { .. } => match tcx.kind(base) {
            TyKind::Array { element, length } => tcx
                .const_to_u64(length)
                .map(|length| Ctor::Array { element, length }),
            _ => None,
        },
        Cover::Opaque | Cover::Error | Cover::Or(_) | Cover::Wildcard => None,
    }
}

/// Returns a value that the matrix does not cover, or `None` when it covers
/// every value of `types`.
pub(super) fn witness(
    matrix: &[Vec<Cover>],
    types: &[TyId],
    tcx: &TyCtxt,
    pointer_width: u8,
) -> Option<Vec<Cover>> {
    let Some(ty) = types.first().copied() else {
        return matrix.is_empty().then(Vec::new);
    };
    if matrix_covers_everything(matrix, types) {
        return None;
    }

    let covers: Vec<&Cover> = matrix.iter().filter_map(|row| row.first()).collect();
    if let Some(constructors) = constructors(tcx, ty, &covers, pointer_width) {
        for ctor in &constructors {
            let field_types = ctor_field_types(ctor);
            let specialized = specialize(matrix, ctor, field_types.len());
            let mut nested_types = field_types.clone();
            nested_types.extend_from_slice(&types[1..]);
            if let Some(nested) = witness(&specialized, &nested_types, tcx, pointer_width) {
                let (field_witnesses, rest) = nested.split_at(field_types.len());
                let mut result = vec![cover_from_ctor(ctor, field_witnesses.to_vec())];
                result.extend_from_slice(rest);
                return Some(result);
            }
        }
        return None;
    }

    let specialized = default_matrix(matrix);
    let nested = witness(&specialized, &types[1..], tcx, pointer_width)?;
    let mut result = vec![fresh_cover(tcx, ty, matrix)];
    result.extend(nested);
    Some(result)
}

fn collect_used_floats(cover: &Cover, used: &mut Vec<u64>) {
    let mut alternatives = Vec::new();
    top_alternatives(cover, &mut alternatives);
    for alternative in alternatives {
        if let Cover::Float(bits) = alternative {
            used.push(*bits);
        }
    }
}

/// Chooses a representative value for a type without a finite constructor set.
fn fresh_cover(tcx: &TyCtxt, ty: TyId, matrix: &[Vec<Cover>]) -> Cover {
    match tcx.kind(ty) {
        TyKind::Float(kind) => {
            let mut used = Vec::new();
            for row in matrix {
                if let Some(first) = row.first() {
                    collect_used_floats(first, &mut used);
                }
            }
            let mut index = 0u64;
            loop {
                let candidate = match index {
                    0 => 0.0,
                    1 => 1.0,
                    2 => -1.0,
                    _ => (index - 1) as f64,
                };
                let bits = match kind {
                    FloatTy::F32 => f64::from(candidate as f32).to_bits(),
                    FloatTy::F64 => candidate.to_bits(),
                };
                if !used.contains(&bits) {
                    return Cover::Float(bits);
                }
                index += 1;
            }
        }
        _ => Cover::Wildcard,
    }
}
