//! The compiler-provided iteration and indexing protocol definitions.

use seal_def::DefKind;
use seal_ty::{
    Bound, ClosureKind, RefKind, Sizedness, TraitDef, TraitMethodDef, TraitMethodReceiver, TyId,
    TyKind, UintTy,
};

use crate::{Hir, Protocol, ProtocolMethod, TraitMethodLookup};

use super::support::{Fixture, PackageSpec, function, lower_clean};

fn trait_def(hir: &Hir, protocol: Protocol) -> TraitDef {
    hir.trait_definition(hir.protocol_trait(protocol))
        .expect("protocol trait has a semantic definition")
}

fn method<'a>(fixture: &Fixture, definition: &'a TraitDef, name: &str) -> &'a TraitMethodDef {
    definition
        .method(fixture.interner.intern(name))
        .unwrap_or_else(|| panic!("trait is missing `{name}`"))
}

fn assert_param(hir: &Hir, definition: &TraitDef, ty: seal_ty::TyId, index: usize) {
    let expected = definition.generics.params[index]
        .ty_param()
        .expect("type parameter");
    match hir.ty_ctxt().kind(ty) {
        TyKind::Param(param) => assert_eq!(param, expected),
        other => panic!("expected parameter at index {index}, got {other:?}"),
    }
}

#[test]
fn installs_every_protocol_with_its_methods() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let expected = [
        (Protocol::Try, &["branch"][..]),
        (Protocol::FromResidual, &["from_residual"][..]),
        (
            Protocol::Iterator,
            &[
                "has_next", "next", "all", "any", "count", "fold", "for_each",
            ][..],
        ),
        (Protocol::IntoIterator, &["iter"][..]),
        (Protocol::Index, &["index"][..]),
        (Protocol::IndexMut, &["index_mut"][..]),
        (Protocol::Deref, &["deref"][..]),
        (Protocol::DerefMut, &["deref_mut"][..]),
        (Protocol::EntryReturn, &["into_exit_code"][..]),
    ];
    for (protocol, names) in expected {
        let definition = trait_def(&hir, protocol);
        assert_eq!(definition.name, fixture.interner.intern(protocol.name()));
        assert_eq!(definition.methods.len(), names.len());
        assert_eq!(
            definition
                .methods
                .iter()
                .map(|method| method.name)
                .collect::<Vec<_>>(),
            names
                .iter()
                .map(|name| fixture.interner.intern(name))
                .collect::<Vec<_>>()
        );
        if protocol == Protocol::DerefMut {
            assert_eq!(definition.supertraits.len(), 1);
            assert_eq!(
                definition.supertraits[0].trait_def,
                hir.protocol_trait(Protocol::Deref)
            );
        } else if protocol == Protocol::IndexMut {
            assert_eq!(definition.supertraits.len(), 1);
            assert_eq!(
                definition.supertraits[0].trait_def,
                hir.protocol_trait(Protocol::Index)
            );
            assert!(definition.assoc_types.is_empty());
        } else {
            assert!(definition.supertraits.is_empty());
        }
        assert!(definition.generics.params[0].is_self);
        assert_eq!(
            definition.generics.params.len(),
            match protocol {
                Protocol::Try => 3,
                Protocol::FromResidual => 2,
                Protocol::Iterator | Protocol::IntoIterator => 1,
                Protocol::Index | Protocol::IndexMut => 2,
                Protocol::Deref | Protocol::DerefMut | Protocol::EntryReturn => 1,
            }
        );
        assert_eq!(
            hir.trait_def(fixture.interner.intern(protocol.name())),
            Some(definition.def)
        );
        assert!(hir.is_builtin_def(definition.def));
        assert!(hir.is_builtin_def(definition.generics.params[0].def));

        for name in names {
            let method = method(&fixture, &definition, name);
            assert_eq!(method.name, fixture.interner.intern(name));
            let default_method = protocol == Protocol::Iterator
                && matches!(*name, "all" | "any" | "count" | "fold" | "for_each");
            assert_eq!(method.has_body, default_method);
            assert!(hir.is_builtin_def(method.def));
            assert_eq!(
                hir.protocol_method_of(method.def),
                Some((protocol, protocol_method(protocol, name)))
            );
        }
    }
}

fn protocol_method(protocol: Protocol, name: &str) -> ProtocolMethod {
    match (protocol, name) {
        (Protocol::Try, "branch") => ProtocolMethod::Branch,
        (Protocol::FromResidual, "from_residual") => ProtocolMethod::FromResidual,
        (Protocol::Iterator, "has_next") => ProtocolMethod::HasNext,
        (Protocol::Iterator, "next") => ProtocolMethod::Next,
        (Protocol::Iterator, "all") => ProtocolMethod::All,
        (Protocol::Iterator, "any") => ProtocolMethod::Any,
        (Protocol::Iterator, "count") => ProtocolMethod::Count,
        (Protocol::Iterator, "fold") => ProtocolMethod::Fold,
        (Protocol::Iterator, "for_each") => ProtocolMethod::ForEach,
        (Protocol::IntoIterator, "iter") => ProtocolMethod::Iter,
        (Protocol::Index, "index") => ProtocolMethod::Index,
        (Protocol::IndexMut, "index_mut") => ProtocolMethod::IndexMut,
        (Protocol::Deref, "deref") => ProtocolMethod::Deref,
        (Protocol::DerefMut, "deref_mut") => ProtocolMethod::DerefMut,
        (Protocol::EntryReturn, "into_exit_code") => ProtocolMethod::IntoExitCode,
        _ => panic!("unexpected protocol method `{name}`"),
    }
}

#[test]
fn iterator_signatures_use_references_and_the_item_projection() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let definition = trait_def(&hir, Protocol::Iterator);
    assert_eq!(definition.assoc_types.len(), 1);
    let item = &definition.assoc_types[0];
    assert_eq!(item.name, fixture.interner.intern("Item"));
    assert_eq!(item.sizedness(), Sizedness::Sized);
    assert_eq!(item.def, hir.protocol_defs().iterator_item());
    assert_eq!(hir.definitions().kind(item.def), DefKind::AssocType);
    assert!(hir.is_builtin_def(item.def));

    let has_next = method(&fixture, &definition, "has_next");
    let next = method(&fixture, &definition, "next");

    assert_eq!(
        has_next.receiver,
        Some(seal_ty::TraitMethodReceiver {
            reference: Some(RefKind::Shared)
        })
    );
    assert!(has_next.signature.params.is_empty());
    assert!(matches!(
        hir.ty_ctxt().kind(has_next.signature.ret),
        TyKind::Bool
    ));

    assert_eq!(
        next.receiver,
        Some(seal_ty::TraitMethodReceiver {
            reference: Some(RefKind::Exclusive)
        })
    );
    assert!(next.signature.params.is_empty());
    let TyKind::Projection {
        assoc,
        self_ty,
        args,
    } = hir.ty_ctxt().kind(next.signature.ret)
    else {
        panic!("Iterator::next must return the Item projection");
    };
    assert_eq!(assoc, item.def);
    assert_param(&hir, &definition, self_ty, 0);
    assert!(hir.ty_ctxt().substs_args(args).is_empty());
}

#[test]
fn iterator_default_methods_declare_receivers_bounds_and_bodies() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let definition = trait_def(&hir, Protocol::Iterator);
    let self_param = definition.generics.params[0]
        .ty_param()
        .expect("Iterator has an implicit Self parameter");
    let item = &definition.assoc_types[0];
    let item_ty = hir.ty_ctxt().projection_ty(
        item.def,
        hir.ty_ctxt().param_ty(self_param),
        hir.ty_ctxt().empty_substs(),
    );
    let bool_ty = hir.ty_ctxt().bool_ty();
    let unit_ty = hir.ty_ctxt().unit_ty();
    let usize_ty = hir.ty_ctxt().uint_ty(UintTy::Usize);

    for name in ["all", "any", "count", "fold", "for_each"] {
        let method = method(&fixture, &definition, name);
        assert_eq!(
            method.receiver,
            Some(TraitMethodReceiver {
                reference: Some(RefKind::Exclusive),
            }),
            "{name} advances the cursor"
        );
        assert!(method.has_body, "{name} has a default body");
        assert!(hir.body_of(method.def).is_some(), "{name} has HIR body");
        let env = hir.param_env(method.def);
        let self_bounds = env.bounds(self_param);
        assert!(
            self_bounds.iter().any(|bound| matches!(
                bound,
                Bound::Trait(trait_ref) if trait_ref.trait_def == definition.def
            )),
            "{name} sees Self: Iterator"
        );
        let gated = name != "count";
        assert_eq!(
            self_bounds
                .iter()
                .any(|bound| matches!(bound, Bound::Sized { relaxed: false })),
            gated,
            "{name} carries the Self: Sized gate exactly when generic"
        );
    }

    let count = method(&fixture, &definition, "count");
    assert!(count.generics.params.is_empty());
    assert!(count.signature.params.is_empty());
    assert_eq!(count.signature.ret, usize_ty);

    let all = method(&fixture, &definition, "all");
    assert_eq!(all.generics.params.len(), 1);
    assert_eq!(all.signature.params.len(), 1);
    assert_eq!(all.signature.ret, bool_ty);
    let all_p = all.generics.params[0].ty_param().expect("P");
    assert_eq!(all.signature.params[0], hir.ty_ctxt().param_ty(all_p));
    assert_fn_mut_bound(&fixture, &hir, all, 0, all_p, &[item_ty], bool_ty);

    let any = method(&fixture, &definition, "any");
    assert_eq!(any.generics.params.len(), 1);
    assert_eq!(any.signature.params.len(), 1);
    assert_eq!(any.signature.ret, bool_ty);
    let any_p = any.generics.params[0].ty_param().expect("P");
    assert_eq!(any.signature.params[0], hir.ty_ctxt().param_ty(any_p));
    assert_fn_mut_bound(&fixture, &hir, any, 0, any_p, &[item_ty], bool_ty);

    let fold = method(&fixture, &definition, "fold");
    assert_eq!(fold.generics.params.len(), 2);
    assert_eq!(fold.signature.params.len(), 2);
    let fold_b = fold.generics.params[0].ty_param().expect("B");
    let fold_p = fold.generics.params[1].ty_param().expect("P");
    let fold_b_ty = hir.ty_ctxt().param_ty(fold_b);
    assert_eq!(fold.signature.params[0], fold_b_ty);
    assert_eq!(fold.signature.params[1], hir.ty_ctxt().param_ty(fold_p));
    assert_eq!(fold.signature.ret, fold_b_ty);
    assert_fn_mut_bound(
        &fixture,
        &hir,
        fold,
        1,
        fold_p,
        &[fold_b_ty, item_ty],
        fold_b_ty,
    );

    let for_each = method(&fixture, &definition, "for_each");
    assert_eq!(for_each.generics.params.len(), 1);
    assert_eq!(for_each.signature.params.len(), 1);
    assert_eq!(for_each.signature.ret, unit_ty);
    let for_each_p = for_each.generics.params[0].ty_param().expect("P");
    assert_eq!(
        for_each.signature.params[0],
        hir.ty_ctxt().param_ty(for_each_p)
    );
    assert_fn_mut_bound(&fixture, &hir, for_each, 0, for_each_p, &[item_ty], unit_ty);
}

#[test]
fn iterator_option_methods_are_absent_without_core_option() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let definition = trait_def(&hir, Protocol::Iterator);
    for name in ["find", "find_map", "position", "last", "nth", "reduce"] {
        assert!(
            definition.method(fixture.interner.intern(name)).is_none(),
            "{name} must not be declared without core Option"
        );
    }
}

#[test]
fn iterator_option_methods_declare_option_returns_and_gates() {
    let fixture = Fixture::from_packages(&[PackageSpec {
        name: "core",
        files: &[("core.sl", "public enum Option<T> { Some(T), None }")],
        exposed: &[],
        dependencies: &[],
    }])
    .stdlib(0);
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let definition = trait_def(&hir, Protocol::Iterator);
    let self_param = definition.generics.params[0]
        .ty_param()
        .expect("Iterator has an implicit Self parameter");
    let item = &definition.assoc_types[0];
    let item_ty = hir.ty_ctxt().projection_ty(
        item.def,
        hir.ty_ctxt().param_ty(self_param),
        hir.ty_ctxt().empty_substs(),
    );
    let usize_ty = hir.ty_ctxt().uint_ty(UintTy::Usize);
    let bool_ty = hir.ty_ctxt().bool_ty();
    let shared_item = hir.ty_ctxt().ref_ty(item_ty);

    let last = method(&fixture, &definition, "last");
    let TyKind::Adt {
        adt: option_adt,
        args: option_args,
        ..
    } = hir.ty_ctxt().kind(last.signature.ret)
    else {
        panic!("last must return Option<Item>");
    };
    assert_eq!(hir.ty_ctxt().type_args(option_args), vec![item_ty]);
    let option_item = last.signature.ret;
    let args = hir.ty_ctxt().substs(&[usize_ty]);
    let option_usize = hir.ty_ctxt().adt_ty_with(option_adt, args);

    for name in ["find", "find_map", "position", "last", "nth", "reduce"] {
        let declared = method(&fixture, &definition, name);
        assert!(declared.has_body, "{name} has a default body");
        assert!(hir.body_of(declared.def).is_some(), "{name} has HIR body");
        assert_eq!(
            declared.receiver,
            Some(TraitMethodReceiver {
                reference: Some(RefKind::Exclusive),
            })
        );
        let env = hir.param_env(declared.def);
        let self_bounds = env.bounds(self_param);
        assert!(self_bounds.iter().any(|bound| matches!(
            bound,
            Bound::Trait(trait_ref) if trait_ref.trait_def == definition.def
        )));
        let gated = matches!(name, "find" | "find_map" | "position" | "reduce");
        assert_eq!(
            self_bounds
                .iter()
                .any(|bound| matches!(bound, Bound::Sized { relaxed: false })),
            gated,
            "{name} carries the Self: Sized gate exactly when generic"
        );
    }

    let find = method(&fixture, &definition, "find");
    assert_eq!(find.signature.ret, option_item);
    let find_p = find.generics.params[0].ty_param().expect("P");
    assert_fn_mut_bound(&fixture, &hir, find, 0, find_p, &[shared_item], bool_ty);

    let find_map = method(&fixture, &definition, "find_map");
    let find_map_b = find_map.generics.params[0].ty_param().expect("B");
    let find_map_b_ty = hir.ty_ctxt().param_ty(find_map_b);
    let option_b = hir
        .ty_ctxt()
        .adt_ty_with(option_adt, hir.ty_ctxt().substs(&[find_map_b_ty]));
    assert_eq!(find_map.signature.ret, option_b);
    let find_map_p = find_map.generics.params[1].ty_param().expect("P");
    assert_fn_mut_bound(
        &fixture,
        &hir,
        find_map,
        1,
        find_map_p,
        &[item_ty],
        option_b,
    );

    let position = method(&fixture, &definition, "position");
    assert_eq!(position.signature.ret, option_usize);
    let position_p = position.generics.params[0].ty_param().expect("P");
    assert_fn_mut_bound(
        &fixture,
        &hir,
        position,
        0,
        position_p,
        &[shared_item],
        bool_ty,
    );

    assert!(last.generics.params.is_empty());
    assert!(last.signature.params.is_empty());

    let nth = method(&fixture, &definition, "nth");
    assert!(nth.generics.params.is_empty());
    assert_eq!(nth.signature.params, vec![usize_ty]);
    assert_eq!(nth.signature.ret, option_item);

    let reduce = method(&fixture, &definition, "reduce");
    assert_eq!(reduce.signature.ret, option_item);
    let reduce_p = reduce.generics.params[0].ty_param().expect("P");
    assert_fn_mut_bound(
        &fixture,
        &hir,
        reduce,
        0,
        reduce_p,
        &[item_ty, item_ty],
        item_ty,
    );
}

fn assert_fn_mut_bound(
    fixture: &Fixture,
    hir: &Hir,
    method: &TraitMethodDef,
    generic_index: usize,
    parameter: seal_ty::ParamTyId,
    argument_tys: &[TyId],
    output_ty: TyId,
) {
    let bounds = hir.param_env(method.def);
    let bound = bounds
        .bounds(parameter)
        .iter()
        .find_map(|bound| match bound {
            Bound::Trait(trait_ref)
                if hir.fn_trait_kind(trait_ref.trait_def) == Some(ClosureKind::FnMut) =>
            {
                Some(*trait_ref)
            }
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!(
                "{} has an FnMut bound",
                fixture.interner.resolve(method.name)
            )
        });
    let args = hir.ty_ctxt().type_args(bound.args);
    assert_eq!(args.len(), 2);
    let parameters = match hir.ty_ctxt().kind(args[0]) {
        TyKind::Tuple(tuple) => hir.ty_ctxt().tuple_elements(tuple),
        TyKind::Unit => Vec::new(),
        other => panic!("FnMut arguments must be a tuple, got {other:?}"),
    };
    assert_eq!(parameters, argument_tys);
    assert_eq!(args[1], output_ty);
    assert!(
        method.generics.params[generic_index]
            .bounds
            .iter()
            .any(|candidate| matches!(candidate, Bound::Trait(trait_ref) if *trait_ref == bound)),
        "the declaration carries the FnMut bound for call-site inference"
    );
}

#[test]
fn into_iterator_signatures_take_self_by_value_and_name_their_associated_types() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let definition = trait_def(&hir, Protocol::IntoIterator);
    assert_eq!(definition.assoc_types.len(), 2);
    let item = &definition.assoc_types[0];
    let into_iter = &definition.assoc_types[1];
    assert_eq!(item.name, fixture.interner.intern("Item"));
    assert_eq!(into_iter.name, fixture.interner.intern("IntoIter"));
    assert_eq!(item.def, hir.protocol_defs().into_iterator_item());
    assert_eq!(into_iter.def, hir.protocol_defs().into_iterator_into_iter());
    assert_eq!(item.sizedness(), Sizedness::Sized);
    assert_eq!(into_iter.sizedness(), Sizedness::Sized);
    assert_eq!(into_iter.bounds.len(), 1);
    let seal_ty::Bound::Trait(bound) = &into_iter.bounds[0] else {
        panic!("IntoIter must be bounded by Iterator");
    };
    assert_eq!(bound.trait_def, hir.protocol_trait(Protocol::Iterator));
    let item_projection = hir.ty_ctxt().projection_ty(
        item.def,
        hir.ty_ctxt().param_ty(
            definition.generics.params[0]
                .ty_param()
                .expect("type parameter"),
        ),
        hir.ty_ctxt().empty_substs(),
    );
    assert_eq!(
        bound.bindings,
        hir.ty_ctxt()
            .bindings(&[(hir.protocol_defs().iterator_item(), item_projection)])
    );

    let iter = method(&fixture, &definition, "iter");
    assert_eq!(
        iter.receiver,
        Some(seal_ty::TraitMethodReceiver { reference: None })
    );
    assert!(iter.signature.params.is_empty());
    let TyKind::Projection {
        assoc,
        self_ty,
        args,
    } = hir.ty_ctxt().kind(iter.signature.ret)
    else {
        panic!("IntoIterator::iter must return the IntoIter projection");
    };
    assert_eq!(assoc, into_iter.def);
    assert_param(&hir, &definition, self_ty, 0);
    assert!(hir.ty_ctxt().substs_args(args).is_empty());
}

#[test]
fn index_signatures_return_references_to_the_output_projection() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let index = trait_def(&hir, Protocol::Index);
    assert_eq!(index.assoc_types.len(), 1);
    let output = &index.assoc_types[0];
    assert_eq!(output.name, fixture.interner.intern("Output"));
    assert_eq!(output.sizedness(), Sizedness::MaybeUnsized);
    assert_eq!(output.def, hir.protocol_defs().index_output());
    assert_eq!(hir.definitions().kind(output.def), DefKind::AssocType);
    assert!(hir.is_builtin_def(output.def));

    for (protocol, method_name, kind) in [
        (Protocol::Index, "index", RefKind::Shared),
        (Protocol::IndexMut, "index_mut", RefKind::Exclusive),
    ] {
        let definition = trait_def(&hir, protocol);
        let method = method(&fixture, &definition, method_name);
        assert_eq!(
            method.receiver,
            Some(seal_ty::TraitMethodReceiver {
                reference: Some(kind)
            })
        );
        assert_eq!(method.signature.params.len(), 1);
        assert_param(&hir, &definition, method.signature.params[0], 1);
        let TyKind::Ref {
            kind: return_kind,
            pointee,
            ..
        } = hir.ty_ctxt().kind(method.signature.ret)
        else {
            panic!("expected a pointer return");
        };
        assert_eq!(return_kind, kind);
        let TyKind::Projection {
            assoc,
            self_ty,
            args,
        } = hir.ty_ctxt().kind(pointee)
        else {
            panic!("expected the Output projection");
        };
        assert_eq!(assoc, output.def);
        assert_param(&hir, &definition, self_ty, 0);
        let arguments = hir.ty_ctxt().type_args(args);
        assert_eq!(arguments.len(), 1);
        assert_param(&hir, &definition, arguments[0], 1);
    }
}

#[test]
fn deref_declares_an_unsized_target_and_pointer_receivers() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let deref = trait_def(&hir, Protocol::Deref);
    assert_eq!(deref.assoc_types.len(), 1);
    let target = &deref.assoc_types[0];
    assert_eq!(target.name, fixture.interner.intern("Target"));
    assert_eq!(target.sizedness(), Sizedness::MaybeUnsized);
    assert_eq!(target.def, hir.protocol_defs().target());
    assert_eq!(hir.definitions().kind(target.def), DefKind::AssocType);
    assert!(hir.is_builtin_def(target.def));

    let method = method(&fixture, &deref, "deref");
    assert_eq!(
        method.receiver,
        Some(seal_ty::TraitMethodReceiver {
            reference: Some(RefKind::Shared)
        })
    );
    assert!(method.signature.params.is_empty());
    let TyKind::Ref { kind, pointee, .. } = hir.ty_ctxt().kind(method.signature.ret) else {
        panic!("Deref::deref must return a pointer");
    };
    assert_eq!(kind, RefKind::Shared);
    let TyKind::Projection { assoc, self_ty, .. } = hir.ty_ctxt().kind(pointee) else {
        panic!("Deref::deref must return the Target projection");
    };
    assert_eq!(assoc, target.def);
    assert_param(&hir, &deref, self_ty, 0);
}

#[test]
fn deref_mut_inherits_the_deref_target() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let deref_mut = trait_def(&hir, Protocol::DerefMut);
    assert_eq!(deref_mut.supertraits.len(), 1);
    assert_eq!(
        deref_mut.supertraits[0].trait_def,
        hir.protocol_trait(Protocol::Deref)
    );
    assert!(deref_mut.assoc_types.is_empty());

    let method = method(&fixture, &deref_mut, "deref_mut");
    assert_eq!(
        method.receiver,
        Some(seal_ty::TraitMethodReceiver {
            reference: Some(RefKind::Exclusive)
        })
    );
    let TyKind::Ref { kind, pointee, .. } = hir.ty_ctxt().kind(method.signature.ret) else {
        panic!("DerefMut::deref_mut must return a pointer");
    };
    assert_eq!(kind, RefKind::Exclusive);
    let TyKind::Projection { assoc, self_ty, .. } = hir.ty_ctxt().kind(pointee) else {
        panic!("DerefMut::deref_mut must return the inherited Target projection");
    };
    assert_eq!(assoc, hir.protocol_defs().target());
    assert_param(&hir, &deref_mut, self_ty, 0);
}

#[test]
fn entry_return_declares_one_value_receiver_returning_i32() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let definition = trait_def(&hir, Protocol::EntryReturn);
    assert_eq!(
        definition.name,
        fixture.interner.intern(Protocol::EntryReturn.name())
    );
    assert_eq!(definition.def, hir.protocol_defs().entry_return());
    assert!(definition.supertraits.is_empty());
    assert!(definition.assoc_types.is_empty());
    assert_eq!(definition.generics.params.len(), 1);
    assert!(definition.generics.params[0].is_self);
    assert_eq!(definition.methods.len(), 1);

    let method = &definition.methods[0];
    assert_eq!(method.def, hir.protocol_defs().into_exit_code());
    assert_eq!(
        method.name,
        fixture.interner.intern(ProtocolMethod::IntoExitCode.name())
    );
    assert_eq!(
        method.receiver,
        Some(seal_ty::TraitMethodReceiver { reference: None })
    );
    assert!(method.signature.params.is_empty());
    assert!(matches!(
        hir.ty_ctxt().kind(method.signature.ret),
        TyKind::Int(seal_ty::IntTy::I32)
    ));
    assert!(!method.has_body);
    assert!(hir.is_builtin_def(method.def));
    assert_eq!(
        hir.protocol_method_of(method.def),
        Some((Protocol::EntryReturn, ProtocolMethod::IntoExitCode))
    );
    assert_eq!(
        hir.protocol_of_trait(definition.def),
        Some(Protocol::EntryReturn)
    );
}

#[test]
fn entry_return_accepts_a_conforming_implementation() {
    let (fixture, hir) = lower_clean(
        "enum Outcome { Failure, Success } \
         impl EntryReturn for Outcome { \
             func into_exit_code(self: Outcome) -> i32 { 1 } \
         }",
    );
    assert_eq!(hir.trait_impls().len(), 1);
    assert_eq!(
        hir.trait_impls()[0].trait_ref.trait_def,
        hir.protocol_trait(Protocol::EntryReturn)
    );
    let outcome = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Enum && fixture.interner.resolve(data.name) == "Outcome"
        })
        .map(|(definition, _)| definition)
        .expect("Outcome is registered");
    let TraitMethodLookup::Found { trait_def, .. } =
        hir.trait_method(outcome, fixture.interner.intern("into_exit_code"))
    else {
        panic!("EntryReturn::into_exit_code is available through the implementation");
    };
    assert_eq!(trait_def, hir.protocol_trait(Protocol::EntryReturn));
}

#[test]
fn entry_return_implementations_are_shape_checked() {
    let fixture = Fixture::new(
        "enum Outcome { Failure } \
         impl EntryReturn for Outcome { \
             func into_exit_code(self: *Outcome) -> i32 { 1 } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "receiver does not match");

    let fixture = Fixture::new(
        "enum Outcome { Failure } \
         impl EntryReturn for Outcome { \
             func into_exit_code(self: Outcome) -> i64 { 1 } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "the return type is `i64`");

    let fixture = Fixture::new("enum Outcome { Failure } impl EntryReturn for Outcome { }");
    let _ = fixture.lower();
    fixture.expect("E2022", "requires `into_exit_code`");
}

#[test]
fn entry_return_cannot_be_a_trait_object() {
    let fixture = Fixture::new("func object(value: *dyn EntryReturn) -> i32 { 0 }");
    let _ = fixture.lower();
    fixture.expect("E2065", "cannot be used as a trait object");
}

#[test]
fn deref_impls_are_validated_and_object_bindings_are_required() {
    let (fixture, hir) = lower_clean(
        "struct Wrapper { value: i32 } \
         impl Deref for Wrapper { \
             type Target = i32; \
             func deref(self: *Wrapper) -> *i32 { &(*self).value } \
         } \
         impl DerefMut for Wrapper { \
             func deref_mut(self: *mut Wrapper) -> *mut i32 { &mut (*self).value } \
         } \
         func read<W: Deref<Target = i32>>(value: W) -> i32 { 0 } \
         func object(value: *dyn Deref<Target = i32>) -> i32 { 0 }",
    );
    assert_eq!(hir.trait_impls().len(), 2);
    for implementation in hir.trait_impls() {
        assert!(matches!(
            implementation.trait_ref.trait_def,
            trait_def if trait_def == hir.protocol_trait(Protocol::Deref)
                || trait_def == hir.protocol_trait(Protocol::DerefMut)
        ));
    }
    let wrapper = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Struct && fixture.interner.resolve(data.name) == "Wrapper"
        })
        .map(|(definition, _)| definition)
        .expect("Wrapper is registered");
    let TraitMethodLookup::Found {
        trait_def,
        function,
        ..
    } = hir.trait_method(wrapper, fixture.interner.intern("deref"))
    else {
        panic!("Deref::deref is available through the implementation");
    };
    assert_eq!(trait_def, hir.protocol_trait(Protocol::Deref));
    assert_eq!(hir.definitions().get(function).parent, Some(wrapper));

    let fixture = Fixture::new("func object(value: *dyn Deref) -> i32 { 0 }");
    let _ = fixture.lower();
    fixture.expect("E3130", "does not determine `Deref::Target`");
}

#[test]
fn deref_impl_requires_its_target_binding() {
    let fixture = Fixture::new(
        "struct Wrapper { value: i32 } \
         impl Deref for Wrapper { \
             func deref(self: *Wrapper) -> *i32 { &(*self).value } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E3126", "requires the associated type `Target`");
}

#[test]
fn protocol_traits_are_available_to_impls_and_bounds() {
    let (fixture, hir) = lower_clean(
        "struct Cursor { value: i32 } \
         impl Iterator for Cursor { \
             type Item = i32; \
             func has_next(self: *Cursor) -> bool { true } \
             func next(self: *mut Cursor) -> i32 { (*self).value } \
         } \
         func consume<X>(cursor: X) -> i32 where X: Iterator<Item = i32> { 0 }",
    );
    let iterator = hir.protocol_trait(Protocol::Iterator);
    assert_eq!(hir.definitions().kind(iterator), DefKind::Trait);
    let implementations = hir.trait_impls();
    assert_eq!(implementations.len(), 1);
    assert_eq!(implementations[0].trait_ref.trait_def, iterator);

    let cursor = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Struct && fixture.interner.resolve(data.name) == "Cursor"
        })
        .map(|(def, _)| def)
        .expect("Cursor is registered");
    let TraitMethodLookup::Found {
        trait_def,
        function,
        ..
    } = hir.trait_method(cursor, fixture.interner.intern("next"))
    else {
        panic!("the protocol method is available through the impl");
    };
    assert_eq!(trait_def, iterator);
    assert_eq!(hir.definitions().get(function).parent, Some(cursor));
}

#[test]
fn every_protocol_accepts_a_conforming_custom_implementation() {
    let (_fixture, hir) = lower_clean(
        "struct Holder { value: i32 } \
         impl Iterator for Holder { \
             type Item = i32; \
             func has_next(self: *Holder) -> bool { true } \
             func next(self: *mut Holder) -> i32 { (*self).value } \
         } \
         impl IntoIterator for Holder { \
             type Item = i32; \
             type IntoIter = Holder; \
             func iter(self: Holder) -> Holder { self } \
         } \
         impl Index<usize> for Holder { \
             type Output = i32; \
             func index(self: *Holder, index: usize) -> *i32 { &(*self).value } \
         } \
         impl IndexMut<usize> for Holder { \
             func index_mut(self: *mut Holder, index: usize) -> *mut i32 { &mut (*self).value } \
         } \
         impl Deref for Holder { \
             type Target = Holder; \
             func deref(self: *Holder) -> *Holder { self } \
         } \
         impl DerefMut for Holder { \
             func deref_mut(self: *mut Holder) -> *mut Holder { self } \
         }",
    );
    assert_eq!(hir.trait_impls().len(), 6);
}

#[test]
fn protocol_impls_with_different_trait_arguments_are_distinct() {
    let (_fixture, hir) = lower_clean(
        "struct Holder { value: i32 } \
         impl Index<usize> for Holder { \
             type Output = i32; \
             func index(self: *Holder, index: usize) -> *i32 { &(*self).value } \
         } \
         impl Index<bool> for Holder { \
             type Output = i32; \
             func index(self: *Holder, index: bool) -> *i32 { &(*self).value } \
         }",
    );
    assert_eq!(hir.trait_impls().len(), 2);
}

#[test]
fn protocol_impls_for_custom_references_and_generic_targets_are_valid() {
    let (_fixture, hir) = lower_clean(
        "struct Holder<T> { value: T } \
         impl<T> Index<usize> for Holder<T> { \
             type Output = T; \
             func index(self: *Holder<T>, index: usize) -> *T { 0 } \
         } \
         struct Cell { value: i32 } \
         impl Index<usize> for *Cell { \
             type Output = i32; \
             func index(self: **Cell, index: usize) -> *i32 { 0 } \
         }",
    );
    assert_eq!(hir.trait_impls().len(), 2);
}

#[test]
fn a_protocol_impl_must_supply_every_method() {
    let fixture = Fixture::new(
        "struct Holder { value: i32 } \
         impl Iterator for Holder { \
             type Item = i32; \
             func has_next(self: *Holder) -> bool { false } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2022", "requires `next`");
}

#[test]
fn a_protocol_impl_may_not_add_methods() {
    let fixture = Fixture::new(
        "struct Holder { value: i32 } \
         impl Iterator for Holder { \
             type Item = i32; \
             func has_next(self: *Holder) -> bool { false } \
             func next(self: *mut Holder) -> i32 { 0 } \
             func extra(self: *Holder) -> i32 { 0 } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2023", "does not declare `extra`");
}

#[test]
fn protocol_receivers_must_match_the_built_in_declaration() {
    let fixture = Fixture::new(
        "struct Holder { value: i32 } \
         impl Iterator for Holder { \
             type Item = i32; \
             func has_next(self: *mut Holder) -> bool { false } \
             func next(self: *Holder) -> i32 { 0 } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "receiver does not match");
}

#[test]
fn protocol_parameters_and_returns_are_checked_against_the_built_in() {
    let fixture = Fixture::new(
        "struct Holder { value: i32 } \
         impl Index<usize> for Holder { \
             type Output = i32; \
             func index(self: *Holder, index: i64) -> *i32 { 0 } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "parameter 1 has type `i64`");

    let fixture = Fixture::new(
        "struct Holder { value: i32 } \
         impl Iterator for Holder { \
             type Item = i32; \
             func has_next(self: *Holder) -> i32 { 0 } \
             func next(self: *mut Holder) -> i32 { 0 } \
         }",
    );
    let _ = fixture.lower();
    fixture.expect("E2024", "return type is `i32`");
}

#[test]
fn protocol_impls_for_compiler_owned_sequences_are_rejected() {
    for protocol in Protocol::ALL
        .into_iter()
        .filter(|protocol| protocol.is_sequence())
    {
        let arguments = match protocol {
            Protocol::Try => "<i32, i32>",
            Protocol::FromResidual => "<i32>",
            Protocol::Iterator | Protocol::IntoIterator => "",
            Protocol::Index | Protocol::IndexMut => "<usize>",
            Protocol::Deref | Protocol::DerefMut | Protocol::EntryReturn => {
                unreachable!("dereference and entry-return protocols are not sequence protocols")
            }
        };
        for target in ["[i32; 2]", "[i32]", "*[i32]", "*mut [i32]", "*mut [i32; 2]"] {
            let body = if protocol == Protocol::Index {
                "{ type Output = i32; }"
            } else {
                "{}"
            };
            let source = format!("impl {}{arguments} for {target} {body}", protocol.name());
            let fixture = Fixture::new(&source);
            let _ = fixture.lower();
            fixture.expect("E2067", "compiler-owned type");
            assert_eq!(fixture.codes(), ["E2067"], "source: {source}");
        }
    }
}

#[test]
fn a_source_trait_cannot_reuse_a_protocol_name() {
    for protocol in Protocol::ALL {
        let source = format!("trait {} {{ }}", protocol.name());
        let fixture = Fixture::new(&source);
        let _ = fixture.lower();
        fixture.expect("E2066", "reserved");
        assert_eq!(fixture.codes(), ["E2066"]);
    }
}

#[test]
fn source_definitions_are_not_marked_as_builtins() {
    let (fixture, hir) = lower_clean("func main() -> i32 { 0 }");
    let (main_def, _) = function(&fixture, &hir, "main");
    assert!(!hir.is_builtin_def(main_def));
}
