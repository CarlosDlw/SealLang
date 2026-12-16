//! Stable names and fingerprints for instances.
//!
//! Code generation names one symbol per instance. The name must be identical
//! across runs and builds of the same source, so the fingerprint walks the type
//! structure instead of hashing arena handles or pointer-sized values.

use seal_hash::{Fingerprint, StableHasher};
use seal_hir::Hir;
use seal_symbol::Interner;
use seal_ty::{BindingsId, ConstArg, ConstScalar, GenericArg, Instance, TyCtxt, TyId, TyKind};

use crate::vtable::VtableKey;

/// Returns the stable fingerprint of `instance`.
pub fn instance_hash(hir: &Hir, instance: Instance) -> Fingerprint {
    let tcx = hir.ty_ctxt();
    let mut hasher = StableHasher::new();
    let data = hir.definitions().get(instance.def);
    hasher.write_usize(data.package.as_usize());
    hasher.write_usize(data.instance.as_usize());
    hasher.write_usize(data.module.as_usize());
    hasher.write_usize(data.name.index());
    // Closures lifted from one function share the declared name `closure` and
    // often share their type arguments, so the semantic fields alone do not
    // identify them. Their definition IDs follow creation order, which is
    // deterministic for a compilation, and keep sibling closures distinct.
    if hir.is_closure(instance.def) {
        hasher.write_u8(1);
        hasher.write_usize(instance.def.index() as usize);
    } else {
        hasher.write_u8(0);
    }
    let arguments = tcx.substs_args(instance.args);
    hasher.write_length(arguments.len());
    for argument in arguments {
        hash_generic_arg(tcx, argument, &mut hasher);
    }
    hasher.finish()
}

/// Returns the stable fingerprint of `ty`.
///
/// Drop glue symbols are derived from this fingerprint, so it walks the type
/// structure the same way an instance fingerprint does: two distinct types
/// never collide, and the same type always produces the same value.
pub fn type_hash(hir: &Hir, ty: TyId) -> Fingerprint {
    let mut hasher = StableHasher::new();
    hash_type(hir.ty_ctxt(), ty, &mut hasher);
    hasher.finish()
}

/// Returns a readable name such as `identity<i32>` for diagnostics.
pub fn instance_name(hir: &Hir, interner: &Interner, instance: Instance) -> String {
    let base = interner.resolve(hir.definitions().name(instance.def));
    let arguments = hir.ty_ctxt().substs_args(instance.args);
    if arguments.is_empty() {
        return base.to_owned();
    }
    let rendered: Vec<String> = arguments
        .iter()
        .map(|argument| hir.ty_ctxt().display_generic_arg_with(*argument, interner))
        .collect();
    format!("{base}<{}>", rendered.join(", "))
}

/// Returns the stable fingerprint of a vtable key.
///
/// The fingerprint covers the concrete pointee, the principal trait, and its
/// instantiated arguments. It excludes pointer sharedness, so shared and
/// exclusive coercions of the same implementor share one fingerprint.
pub fn vtable_hash(hir: &Hir, key: &VtableKey) -> Fingerprint {
    let tcx = hir.ty_ctxt();
    let mut hasher = StableHasher::new();
    let data = hir.definitions().get(key.trait_ref.trait_def);
    hasher.write_usize(data.package.as_usize());
    hasher.write_usize(data.instance.as_usize());
    hasher.write_usize(data.module.as_usize());
    hasher.write_usize(data.name.index());
    hash_type(tcx, key.concrete, &mut hasher);
    let arguments = tcx.substs_args(key.trait_ref.args);
    hasher.write_length(arguments.len());
    for argument in arguments {
        hash_generic_arg(tcx, argument, &mut hasher);
    }
    hash_bindings(tcx, key.trait_ref.bindings, &mut hasher);
    hasher.finish()
}

/// Hashes a canonical binding list, key and type together.
///
/// Two trait objects that select different associated types must not share a
/// symbol, so the pair order and the keys are part of the fingerprint.
fn hash_bindings(tcx: &TyCtxt, bindings: BindingsId, hasher: &mut StableHasher) {
    let entries = tcx.bindings_entries(bindings);
    hasher.write_length(entries.len());
    for (assoc, ty) in entries {
        hasher.write_usize(assoc.index() as usize);
        hash_type(tcx, ty, hasher);
    }
}

/// Returns a readable, non-user-visible name for a vtable key.
pub fn vtable_name(hir: &Hir, interner: &Interner, key: &VtableKey) -> String {
    let tcx = hir.ty_ctxt();
    let trait_name = interner.resolve(hir.definitions().name(key.trait_ref.trait_def));
    let mut arguments: Vec<String> = tcx
        .substs_args(key.trait_ref.args)
        .iter()
        .map(|argument| tcx.display_generic_arg_with(*argument, interner))
        .collect();
    for (assoc, ty) in tcx.bindings_entries(key.trait_ref.bindings) {
        let name = match tcx.assoc_type_def(assoc) {
            Some(declaration) => interner.resolve(declaration.name).to_owned(),
            None => format!("<assoc#{}>", assoc.index()),
        };
        arguments.push(format!("{name} = {}", tcx.display_with(ty, interner)));
    }
    let suffix = if arguments.is_empty() {
        String::new()
    } else {
        format!("<{}>", arguments.join(", "))
    };
    format!(
        "{} as {trait_name}{suffix}",
        tcx.display_with(key.concrete, interner)
    )
}

/// Hashes one type by structure.
///
/// Regions are deliberately not hashed: they name a contract about loans and
/// never change the layout, the ABI, or the address of an instance, so two types
/// that differ only in a region must share one symbol. Monomorphization erases
/// them before a body arrives here; ignoring the field as well keeps the
/// fingerprint stable even if a region-bearing type reaches this function.
fn hash_type(tcx: &TyCtxt, ty: TyId, hasher: &mut StableHasher) {
    match tcx.kind(ty) {
        TyKind::Bool => hasher.write_u8(0),
        TyKind::Char => hasher.write_u8(1),
        TyKind::Str => hasher.write_u8(2),
        TyKind::Unit => hasher.write_u8(3),
        TyKind::Never => hasher.write_u8(4),
        TyKind::Error => hasher.write_u8(5),
        TyKind::Int(int) => {
            hasher.write_u8(6);
            hasher.write_u8(int as u8);
        }
        TyKind::Uint(uint) => {
            hasher.write_u8(7);
            hasher.write_u8(uint as u8);
        }
        TyKind::Float(float) => {
            hasher.write_u8(8);
            hasher.write_u8(float as u8);
        }
        TyKind::Ref { kind, pointee, .. } => {
            hasher.write_u8(9);
            hasher.write_u8(u8::from(kind.is_exclusive()));
            hash_type(tcx, pointee, hasher);
        }
        TyKind::RawPtr { kind, pointee } => {
            hasher.write_u8(17);
            hasher.write_u8(u8::from(kind.is_mut()));
            hash_type(tcx, pointee, hasher);
        }
        TyKind::Slice { element } => {
            hasher.write_u8(10);
            hash_type(tcx, element, hasher);
        }
        TyKind::Array { element, length } => {
            hasher.write_u8(11);
            hash_const(tcx, length, hasher);
            hash_type(tcx, element, hasher);
        }
        TyKind::Tuple(tuple) => {
            hasher.write_u8(12);
            let elements = tcx.tuple_elements(tuple);
            hasher.write_length(elements.len());
            for element in elements {
                hash_type(tcx, element, hasher);
            }
        }
        TyKind::Adt { adt, args, .. } => {
            hasher.write_u8(13);
            hasher.write_usize(adt.index() as usize);
            let arguments = tcx.substs_args(args);
            hasher.write_length(arguments.len());
            for argument in arguments {
                hash_generic_arg(tcx, argument, hasher);
            }
        }
        TyKind::Dyn {
            trait_def,
            args,
            bindings,
            ..
        } => {
            hasher.write_u8(16);
            hasher.write_usize(trait_def.index() as usize);
            let arguments = tcx.substs_args(args);
            hasher.write_length(arguments.len());
            for argument in arguments {
                hash_generic_arg(tcx, argument, hasher);
            }
            hash_bindings(tcx, bindings, hasher);
        }
        TyKind::Projection {
            assoc,
            self_ty,
            args,
        } => {
            hasher.write_u8(21);
            hasher.write_usize(assoc.index() as usize);
            hash_type(tcx, self_ty, hasher);
            let arguments = tcx.substs_args(args);
            hasher.write_length(arguments.len());
            for argument in arguments {
                hash_generic_arg(tcx, argument, hasher);
            }
        }
        TyKind::Opaque { def, .. } => {
            hasher.write_u8(18);
            hasher.write_usize(def.index() as usize);
        }
        TyKind::FnSig(id) => {
            hasher.write_u8(19);
            let signature = tcx.fn_sig(id);
            hasher.write_u8(signature.abi as u8);
            hasher.write_u8(u8::from(signature.variadic));
            hasher.write_length(signature.params.len());
            for parameter in signature.params {
                hash_type(tcx, parameter, hasher);
            }
            hash_type(tcx, signature.ret, hasher);
        }
        TyKind::FnPtr(id) => {
            hasher.write_u8(20);
            let definition = tcx.fn_ptr_def(id);
            hasher.write_u8(u8::from(definition.is_unsafe));
            hasher.write_length(definition.params.len());
            for parameter in definition.params {
                hash_type(tcx, parameter, hasher);
            }
            hash_type(tcx, definition.ret, hasher);
        }
        TyKind::Param(param) => {
            hasher.write_u8(14);
            hasher.write_usize(param.index() as usize);
        }
        TyKind::Infer(variable) => {
            hasher.write_u8(15);
            hasher.write_usize(variable.index() as usize);
        }
    }
}

/// Hashes one generic argument, preserving the type-only encoding.
fn hash_generic_arg(tcx: &TyCtxt, argument: GenericArg, hasher: &mut StableHasher) {
    match argument {
        GenericArg::Type(ty) => hash_type(tcx, ty, hasher),
        GenericArg::Const(value) => {
            hasher.write_u8(22);
            hash_const(tcx, value, hasher);
        }
    }
}

/// Hashes one const generic argument by its structure.
fn hash_const(tcx: &TyCtxt, argument: ConstArg, hasher: &mut StableHasher) {
    match argument {
        ConstArg::Param(param) => {
            let data = tcx.const_param_data(param);
            hasher.write_u8(0);
            hasher.write_usize(data.index as usize);
            hash_type(tcx, data.ty, hasher);
        }
        ConstArg::Value { ty, value } => {
            hasher.write_u8(1);
            hash_type(tcx, ty, hasher);
            match value {
                ConstScalar::Bool(value) => {
                    hasher.write_u8(0);
                    hasher.write_u8(u8::from(value));
                }
                ConstScalar::Char(value) => {
                    hasher.write_u8(1);
                    hasher.write_u32(value as u32);
                }
                ConstScalar::Int(value) => {
                    hasher.write_u8(2);
                    hasher.write_u128(value);
                }
            }
        }
        ConstArg::Infer(variable) => {
            hasher.write_u8(2);
            hasher.write_usize(variable.index() as usize);
        }
        ConstArg::Error => hasher.write_u8(3),
        ConstArg::Unevaluated { def, args } => {
            hasher.write_u8(4);
            hasher.write_usize(def.index() as usize);
            let arguments = tcx.substs_args(args);
            hasher.write_usize(arguments.len());
            for argument in arguments {
                hash_generic_arg(tcx, argument, hasher);
            }
        }
        ConstArg::Hole { ty } => {
            hasher.write_u8(5);
            hash_type(tcx, ty, hasher);
        }
    }
}

#[cfg(test)]
mod tests {
    use seal_def::DefId;
    use seal_ty::{IntTy, RefKind, RegionKind, RegionParamId};

    use crate::tests::support::collect_clean;

    #[test]
    fn a_region_never_changes_a_type_fingerprint() {
        let (fixture, hir, _mir, _program) = collect_clean("func main() -> i32 { 0 }");
        let tcx = hir.ty_ctxt();
        let int = tcx.int_ty(IntTy::I32);
        let region = RegionKind::Param(RegionParamId::new(
            DefId::from_u32(0).expect("zero is a test definition"),
            0,
            fixture.interner().intern("a"),
        ));
        let annotated = tcx.ref_ty_with_region(RefKind::Shared, region, int);
        let plain = tcx.ref_ty(int);
        assert_ne!(annotated, plain);
        assert_eq!(
            super::type_hash(&hir, annotated),
            super::type_hash(&hir, plain)
        );
    }
}
