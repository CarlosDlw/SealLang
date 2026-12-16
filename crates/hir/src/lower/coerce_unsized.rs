//! Validation of `CoerceUnsized` implementation shapes.
//!
//! The marker only authorizes a conversion; it never proves one. This pass
//! enforces the representation contract before any body is checked: the source
//! and target instantiate the same struct, both are sized, exactly one field
//! changes, every sibling is identical, and the changed field is either a
//! pointer pair of one kind or a nested opt-in wrapper.

use seal_def::DefId;
use seal_error_codes as codes;
use seal_hash::{FxHashMap, FxHashSet};
use seal_span::Span;
use seal_ty::{AdtId, RawPtrKind, RefKind, TraitImplDef, TraitRef, TyCtxt, TyId, TyKind};

use super::Lowering;

impl Lowering<'_> {
    /// Validates every `impl CoerceUnsized<Target>` in declaration order.
    ///
    /// The pass runs after the ordinary trait contract and before `Copy`/`Drop`
    /// validation. A malformed implementation is reported once, at its impl
    /// block, and is not removed from the trait table: use-time checking must
    /// still see the opt-in so it can report a concrete `E3047` rather than
    /// pretending the implementation does not exist.
    pub(super) fn validate_coerce_unsized_impls(&mut self) {
        let trait_def = self.hir.coerce_unsized_trait();
        let implementations = self.hir.trait_impls();
        let mut seen: FxHashSet<TraitRef> = FxHashSet::default();
        for implementation in implementations {
            if implementation.trait_ref.trait_def != trait_def {
                continue;
            }
            if !seen.insert(implementation.trait_ref) {
                // Coherence already reported an exact duplicate.
                continue;
            }
            self.validate_coerce_unsized_impl(&implementation, trait_def);
        }
    }

    fn validate_coerce_unsized_impl(&mut self, implementation: &TraitImplDef, trait_def: DefId) {
        let span = self.hir.definitions().get(implementation.def).span;
        let source = implementation.trait_ref.self_ty;
        let targets = self
            .hir
            .ty_ctxt()
            .substs_args(implementation.trait_ref.args);
        let [seal_ty::GenericArg::Type(target)] = targets.as_slice() else {
            // The ordinary trait-arity diagnostic already covers this header.
            return;
        };
        let target = *target;
        let tcx = self.hir.ty_ctxt();
        if matches!(tcx.kind(source), TyKind::Error) || matches!(tcx.kind(target), TyKind::Error) {
            return;
        }

        let Some((source_adt, source_args)) = adt_parts(tcx, source) else {
            self.reject(
                span,
                "the source of a `CoerceUnsized` implementation must be a struct".to_owned(),
                "implement `CoerceUnsized` for an owning wrapper struct".to_owned(),
            );
            return;
        };
        let Some((target_adt, target_args)) = adt_parts(tcx, target) else {
            self.reject(
                span,
                "the target of a `CoerceUnsized` implementation must be a struct".to_owned(),
                "name another instantiation of the same owning wrapper struct as `Target`"
                    .to_owned(),
            );
            return;
        };
        if source_adt != target_adt {
            self.reject(
                span,
                "the source and target must instantiate the same struct definition".to_owned(),
                "use two instantiations of one owning wrapper, such as `Owner<T>` and `Owner<U>`"
                    .to_owned(),
            );
            return;
        }
        let definition = tcx.adt(source_adt);
        if !definition.is_struct() {
            self.reject(
                span,
                "only a struct can implement `CoerceUnsized`".to_owned(),
                "enums, unions, tuples, and arrays have no single owning pointer field".to_owned(),
            );
            return;
        }
        if !tcx.is_sized(source) {
            self.reject(
                span,
                "the source of a `CoerceUnsized` implementation must be sized".to_owned(),
                "an owning wrapper stores its pointer in a sized struct; a trailing unsized field is a different feature"
                    .to_owned(),
            );
            return;
        }
        if !tcx.is_sized(target) {
            self.reject(
                span,
                "the target of a `CoerceUnsized` implementation must be sized".to_owned(),
                "an owning wrapper stores its pointer in a sized struct; a trailing unsized field is a different feature"
                    .to_owned(),
            );
            return;
        }

        let mut changed: Option<(usize, TyId, TyId)> = None;
        for (index, field) in definition.fields.iter().enumerate() {
            let source_field = field_ty(tcx, field.ty, source_args);
            let target_field = field_ty(tcx, field.ty, target_args);
            if source_field == target_field {
                continue;
            }
            if changed.is_some() {
                self.reject(
                    span,
                    "a `CoerceUnsized` implementation may change exactly one field".to_owned(),
                    "keep every field except the owned pointer identical between the source and target"
                        .to_owned(),
                );
                return;
            }
            changed = Some((index, source_field, target_field));
        }

        let Some((index, source_field, target_field)) = changed else {
            self.reject(
                span,
                "a `CoerceUnsized` implementation must change exactly one field".to_owned(),
                "make the target instantiation differ only in the field that owns the pointer"
                    .to_owned(),
            );
            return;
        };

        match pointer_pair(tcx, source_field, target_field) {
            PointerPair::SameKind => return,
            PointerPair::KindMismatch => {
                let field = &definition.fields[index];
                let field_name = field
                    .name
                    .map(|name| self.interner.resolve(name).to_owned())
                    .unwrap_or_else(|| format!("field {index}"));
                self.reject(
                    span,
                    format!(
                        "`{field_name}` changes the pointer kind from `{}` to `{}`",
                        self.display_ty(source_field),
                        self.display_ty(target_field)
                    ),
                    "keep the same shared, exclusive, or raw pointer family and the same raw mutability"
                        .to_owned(),
                );
                return;
            }
            PointerPair::NotPointer => {}
        }
        if nested_wrapper_pair(tcx, trait_def, source_field, target_field) {
            return;
        }

        let field = &definition.fields[index];
        let field_name = field
            .name
            .map(|name| self.interner.resolve(name).to_owned())
            .unwrap_or_else(|| format!("field {index}"));
        let source_text = self.display_ty(source_field);
        let target_text = self.display_ty(target_field);
        self.reject(
            span,
            format!(
                "`{field_name}` changes from `{source_text}` to `{target_text}`, which is not an owned pointer conversion"
            ),
            "the changed field must be a pointer of one kind or another type with its own `CoerceUnsized` implementation"
                .to_owned(),
        );
    }

    fn reject(&self, span: Span, message: String, help: String) {
        self.error(codes::E3135, span, message).help(help).emit();
    }
}

/// Returns the aggregate and arguments of a struct instantiation.
fn adt_parts(tcx: &TyCtxt, ty: TyId) -> Option<(AdtId, seal_ty::SubstsId)> {
    match tcx.kind(ty) {
        TyKind::Adt { adt, args, .. } if tcx.adt(adt).is_struct() => Some((adt, args)),
        _ => None,
    }
}

/// Returns a field type after substituting the instantiation arguments.
fn field_ty(tcx: &TyCtxt, declared: TyId, args: seal_ty::SubstsId) -> TyId {
    let substituted = tcx.substitute(declared, args);
    tcx.concrete_definition(substituted).unwrap_or(substituted)
}

/// How a changed field relates to the pointer shapes the trait accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointerPair {
    /// Both fields are pointers of the same family and mutability.
    SameKind,
    /// Both fields are pointers, but their families or raw mutability differ.
    KindMismatch,
    /// At least one field is not a pointer.
    NotPointer,
}

/// Classifies the changed field as a valid pointer pair, a kind mismatch, or
/// a non-pointer pair that must be a nested wrapper.
fn pointer_pair(tcx: &TyCtxt, source: TyId, target: TyId) -> PointerPair {
    let Some(source_shape) = pointer_shape(tcx, source) else {
        return PointerPair::NotPointer;
    };
    let Some(target_shape) = pointer_shape(tcx, target) else {
        return PointerPair::NotPointer;
    };
    if source_shape == target_shape {
        PointerPair::SameKind
    } else {
        PointerPair::KindMismatch
    }
}

/// The pointer family and mutability shared by a valid field pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointerShape {
    Ref(RefKind),
    Raw(RawPtrKind),
}

fn pointer_shape(tcx: &TyCtxt, ty: TyId) -> Option<PointerShape> {
    match tcx.kind(ty) {
        TyKind::Ref { kind, .. } => Some(PointerShape::Ref(kind)),
        TyKind::RawPtr { kind, .. } => Some(PointerShape::Raw(kind)),
        _ => None,
    }
}

/// Returns whether a nested changed field is itself an opt-in wrapper pair.
fn nested_wrapper_pair(tcx: &TyCtxt, trait_def: DefId, source: TyId, target: TyId) -> bool {
    let (Some((source_adt, _)), Some((target_adt, _))) =
        (adt_parts(tcx, source), adt_parts(tcx, target))
    else {
        return false;
    };
    if source_adt != target_adt || !tcx.is_sized(source) || !tcx.is_sized(target) {
        return false;
    }
    tcx.trait_impls_for(trait_def, source)
        .into_iter()
        .any(|implementation| header_matches(tcx, &implementation.trait_ref, source, target))
}

/// Matches one impl header against a concrete field pair.
fn header_matches(tcx: &TyCtxt, header: &TraitRef, source: TyId, target: TyId) -> bool {
    let mut mapping = FxHashMap::default();
    if !seal_ty::match_template(tcx, header.self_ty, source, &mut mapping) {
        return false;
    }
    let arguments = tcx.substs_args(header.args);
    let [seal_ty::GenericArg::Type(target_pattern)] = arguments.as_slice() else {
        return false;
    };
    seal_ty::match_template(tcx, *target_pattern, target, &mut mapping)
}
