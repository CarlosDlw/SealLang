//! What a macro definition's code can call.
//!
//! A definition is compiled together with the bodies it reaches, because the
//! interpreter that runs it can only execute code present in its table. The
//! discovery here is what makes that unit complete: it reads the MIR calls the
//! compiled body makes and the function values its HIR names, and it expands a
//! symbolic trait-method call into the implementations that can answer it.
//!
//! The result is deterministic: names are deduplicated and ordered by definition
//! id, so the front end lowers the same bodies in the same order on every run.

use std::collections::HashSet;

use seal_def::{DefId, DefKind};
use seal_hir::{Hir, Res};
use seal_mir::{Body, Rvalue, StatementKind};
use seal_ty::{AdtId, SubstsId, TyCtxt, TyId, TyKind};

/// Returns every definition whose body the unit of `body` needs.
///
/// `body` itself is not included. Host operations and external functions are not
/// included either: neither has a Seal body to compile. A trait-method call is
/// replaced by the implementations that can answer it plus the trait's default
/// bodies, because the interpreter resolves the dispatch when the call runs.
pub(crate) fn callees(hir: &Hir, body: &Body) -> Vec<DefId> {
    let mut found: Vec<DefId> = Vec::new();
    for block in &body.blocks {
        for statement in &block.statements {
            if let StatementKind::Assign { rvalue, .. } = &statement.kind
                && let Rvalue::Call { target, .. } = rvalue
                && let Some(instance) = target.try_instance()
            {
                found.push(instance.def);
            }
        }
    }
    // A function address is a value, not a call, and a closure is created as a
    // value before it is called: the body names both in its HIR. The body's
    // arenas hold every expression it owns, so one pass is exhaustive.
    if let Some(hir_body) = hir.body_of(body.owner) {
        for expression in hir_body.exprs().iter() {
            match &expression.kind {
                seal_hir::ExprKind::Path { res, .. } => match res {
                    Res::Function(definition)
                    | Res::AssociatedFunction {
                        function: definition,
                        ..
                    } => found.push(*definition),
                    Res::TraitFunction { function, .. }
                    | Res::InferredTraitFunction { function, .. } => found.push(*function),
                    Res::Const(definition) => found.push(*definition),
                    Res::AssocConst {
                        constant,
                        trait_ref,
                        ..
                    } => {
                        // A trait constant names its declaration until an
                        // implementation is selected. The selected implementation
                        // owns the body that produces the value; an inherited
                        // default keeps the declaration's own body.
                        let selected = trait_ref.and_then(|trait_ref| {
                            let (implementation, _) = hir.ty_ctxt().select_trait_impl(trait_ref)?;
                            implementation
                                .assoc_consts
                                .iter()
                                .find(|(declaration, _)| declaration == constant)
                                .map(|(_, definition)| *definition)
                        });
                        found.push(selected.unwrap_or(*constant));
                    }
                    _ => {}
                },
                seal_hir::ExprKind::Closure { closure, .. } => found.push(*closure),
                _ => {}
            }
        }
    }
    expand_trait_dispatch(hir, &mut found);
    // A destructor runs from the drop glue, which walks the value when it leaves
    // scope; no MIR call names it, so the unit reads it from the types it drops.
    found.extend(drop_callees(hir, body));
    finish(hir, found)
}

/// Returns every destructor the drop glue of `body` can reach.
///
/// The glue calls the aggregate's destructor first and then every field that has
/// one, so the answer is the destructor of each type nested anywhere in a value
/// the body drops. Skipping the tail would leave the run asking for a body the
/// unit never compiled.
fn drop_callees(hir: &Hir, body: &Body) -> Vec<DefId> {
    let tcx = hir.ty_ctxt();
    let mut found: Vec<DefId> = Vec::new();
    let mut visiting: HashSet<(AdtId, SubstsId)> = HashSet::new();
    for block in &body.blocks {
        for statement in &block.statements {
            match &statement.kind {
                StatementKind::Drop { place, .. } | StatementKind::DropRemaining { place, .. } => {
                    let Some(local) = place.local_id() else {
                        continue;
                    };
                    let Some(local) = body.locals.get(local) else {
                        continue;
                    };
                    collect_destructors(tcx, local.ty, &mut found, &mut visiting);
                }
                StatementKind::DropInPlace { ty, .. } => {
                    collect_destructors(tcx, *ty, &mut found, &mut visiting);
                }
                _ => {}
            }
        }
    }
    found.sort_unstable_by_key(|definition| definition.index());
    found.dedup();
    found
}

/// Collects the destructors of `ty` and of everything it holds.
fn collect_destructors(
    tcx: &TyCtxt,
    ty: TyId,
    found: &mut Vec<DefId>,
    visiting: &mut HashSet<(AdtId, SubstsId)>,
) {
    match tcx.kind(ty) {
        TyKind::Adt { adt, args, .. } => {
            if !visiting.insert((adt, args)) {
                return;
            }
            if let Some(method) = tcx.drop_method(adt) {
                found.push(method);
            }
            // The fields are read into a list first: a destructor is collected
            // while the aggregate's own declaration is still borrowed, and a
            // nested type reads the same table.
            let declaration = tcx.adt(adt);
            let mut fields: Vec<TyId> = Vec::with_capacity(declaration.fields.len());
            for field in &declaration.fields {
                fields.push(tcx.substitute(field.ty, args));
            }
            for variant in &declaration.variants {
                for field in &variant.fields {
                    fields.push(tcx.substitute(field.ty, args));
                }
            }
            for field in fields {
                collect_destructors(tcx, field, found, visiting);
            }
        }
        TyKind::Array { element, .. } | TyKind::Slice { element } => {
            collect_destructors(tcx, element, found, visiting);
        }
        TyKind::Tuple(tuple) => {
            for index in 0..tcx.tuple_len(tuple) {
                if let Some(element) = tcx.tuple_element(tuple, index) {
                    collect_destructors(tcx, element, found, visiting);
                }
            }
        }
        _ => {}
    }
}

/// Returns whether the trait method `method` declares a default body.
fn trait_method_has_body(hir: &Hir, method: DefId) -> bool {
    let Some(trait_def) = hir.definitions().get(method).parent else {
        return false;
    };
    hir.trait_definition(trait_def).is_some_and(|definition| {
        definition
            .methods
            .iter()
            .any(|declared| declared.def == method && declared.has_body)
    })
}

/// Replaces a symbolic trait-method call with the bodies that can answer it.
fn expand_trait_dispatch(hir: &Hir, found: &mut Vec<DefId>) {
    let methods: Vec<DefId> = found
        .iter()
        .copied()
        .filter(|definition| hir.definitions().kind(*definition) == DefKind::TraitMethod)
        .collect();
    for method in methods {
        let Some(trait_def) = hir.definitions().get(method).parent else {
            continue;
        };
        // Every implementation of the trait may be the one the call reaches: the
        // dispatch is resolved from the receiver's type while the macro runs.
        for implementation in hir.trait_impls() {
            if implementation.trait_ref.trait_def != trait_def {
                continue;
            }
            found.extend(implementation.methods.iter().map(|(_, function)| *function));
        }
        // An implementation may omit a method the trait itself defines.
        if let Some(definition) = hir.trait_definition(trait_def) {
            for declared in &definition.methods {
                if declared.has_body {
                    found.push(declared.def);
                }
            }
        }
    }
}

/// Drops what has no body and orders the rest by definition id.
fn finish(hir: &Hir, mut found: Vec<DefId>) -> Vec<DefId> {
    found.retain(|definition| match hir.definitions().kind(*definition) {
        // A macro definition is compile-time code; calling one is `E2314`, and
        // its body is not part of a unit.
        DefKind::Function | DefKind::Closure => {
            !hir.is_supermacro(*definition) && !hir.is_host_function(*definition)
        }
        // A trait method is part of the unit only when it has a default body;
        // the implementations are added separately, and a declaration alone has
        // nothing to compile.
        DefKind::TraitMethod => trait_method_has_body(hir, *definition),
        // A value item is a body too: a constant initializer can call a helper
        // and run when the macro reads it. An associated constant of a trait
        // declaration is present only when it declares a default value; one an
        // implementation defines always has a body.
        DefKind::Const | DefKind::Static => true,
        DefKind::AssocConst => {
            hir.definitions()
                .get(*definition)
                .parent
                .is_some_and(|parent| hir.definitions().kind(parent) == DefKind::Impl)
                || hir.trait_const_has_default(*definition)
        }
        _ => false,
    });
    found.sort_unstable_by_key(|definition| definition.index());
    found.dedup();
    found
}
