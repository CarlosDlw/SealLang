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

use seal_def::{DefId, DefKind};
use seal_hir::{Hir, Res};
use seal_mir::{Body, Rvalue, StatementKind};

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
                    Res::Function(definition) => found.push(*definition),
                    Res::TraitFunction { function, .. } => found.push(*function),
                    _ => {}
                },
                seal_hir::ExprKind::Closure { closure, .. } => found.push(*closure),
                _ => {}
            }
        }
    }
    expand_trait_dispatch(hir, &mut found);
    finish(hir, found)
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
        _ => false,
    });
    found.sort_unstable_by_key(|definition| definition.index());
    found.dedup();
    found
}
