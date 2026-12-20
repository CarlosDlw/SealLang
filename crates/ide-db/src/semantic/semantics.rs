//! Compact semantic snapshots built from package header states and owner
//! body results.
//!
//! The package semantics answers declaration hovers from one header state and
//! one declaration check. The file semantics merges the header-owned facts of
//! the file with every owner's compact body facts, rebased to current positions.
//! A synthetic file merges the facts that the owning owner results produced for
//! that generated document.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
#![allow(clippy::incompatible_msrv)]

use std::sync::Arc;

use seal_vfs::FileId;

use super::bodies::candidate_packages;
use super::owner::{OwnerBodyResult, body_parse_query, declaration_check_query, owner_body_query};
use super::package::{
    PackageHeaderLowering, current_anchor_table, decode_body_scope, header_expansions_query,
    package_header_lowering_query,
};
use super::snapshot::{
    FileSemantics, PackageSemantics, SemanticSnapshot, build_file, build_package,
};
use crate::db::Db;
use crate::workspace::WorkspaceInput;

/// Returns the compact package facts for a cross-package target.
#[salsa::tracked(returns(clone))]
pub(crate) fn package_semantics_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
) -> Arc<PackageSemantics> {
    salsa::Database::unwind_if_revision_cancelled(db);
    seal_cancel::checkpoint();
    let Some(model) = workspace.project(db).as_deref() else {
        return Arc::new(PackageSemantics::default());
    };
    let package = package as usize;
    if package >= model.packages.len() {
        return Arc::new(PackageSemantics::default());
    }
    let Some(state) = package_header_lowering_query(db, workspace, package as u32) else {
        return Arc::new(PackageSemantics::default());
    };
    let Some(snapshot) = state.snapshot.as_ref() else {
        return Arc::new(PackageSemantics::default());
    };
    let Some(declarations) = declaration_check_query(db, workspace, package as u32) else {
        return Arc::new(PackageSemantics::default());
    };
    let guard = snapshot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut semantics = build_package(
        guard.hir(),
        declarations.results.as_ref(),
        package,
        &state.keys,
        &state.span_files,
        db.symbols().as_ref(),
    );
    semantics.mark_bodies(&state.body_keys);
    Arc::new(semantics)
}

fn real_file_facts(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &crate::Project,
    package: usize,
    file: FileId,
    state: &PackageHeaderLowering,
) -> Option<FileSemantics> {
    let snapshot = state.snapshot.as_ref()?;
    let declarations = declaration_check_query(db, workspace, package as u32)?;
    let mut facts = {
        let guard = snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        build_file(
            guard.hir(),
            None,
            &state.span_files,
            declarations.results.as_ref(),
            file,
            &state.keys,
            model,
            db.symbols().as_ref(),
            0,
            0,
        )
    };
    let outside_table = current_anchor_table(db, workspace, [file], &state.lengths);
    for slot in state.owners.for_file(file) {
        seal_cancel::checkpoint();
        let Some(result) = owner_body_query(db, workspace, package as u32, slot.file, slot.item)
        else {
            continue;
        };
        let start = body_parse_query(db, workspace, slot.file, slot.item)
            .map(|parse| parse.item_span.start)
            .unwrap_or(0);
        if let Some(local) = result.facts.get(&file) {
            let mut local = local.clone();
            local.map_ranges(
                |range| {
                    *range = seal_vfs::TextRange::new(
                        range.start.saturating_add(start),
                        range.end.saturating_add(start),
                    );
                },
                |point| *point = point.saturating_add(start),
            );
            facts.merge(local);
        }
        if let Some(outside) = result.outside.get(&file) {
            if outside.rest != FileSemantics::default() {
                facts.merge(outside.rest.clone());
            }
            let mut resolved = FileSemantics::default();
            for anchored in &outside.expansions {
                let Some((_, range)) = outside_table.resolve(&anchored.range) else {
                    continue;
                };
                let Some((_, call_range)) = outside_table.resolve(&anchored.call_range) else {
                    continue;
                };
                let mut fact = anchored.fact.clone();
                fact.range = range;
                fact.call_range = call_range;
                resolved.push_expansion(fact);
            }
            for anchored in &outside.supermacro_calls {
                let Some((_, range)) = outside_table.resolve(&anchored.range) else {
                    continue;
                };
                let Some((_, call_range)) = outside_table.resolve(&anchored.call_range) else {
                    continue;
                };
                let mut fact = anchored.fact.clone();
                fact.range = range;
                fact.call_range = call_range;
                resolved.push_supermacro_call(fact);
            }
            facts.merge(resolved);
        }
    }
    if facts.supermacro_calls().is_empty()
        && let Some(parse) = crate::db::parse_workspace_file(db, workspace, file)
    {
        let guard = snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let expansions = guard.hir().expansions().len();
        let supermacros = guard.hir().supermacro_expansions().len();
        let fallback = build_file(
            guard.hir(),
            Some(parse.ast.as_ref()),
            &state.span_files,
            declarations.results.as_ref(),
            file,
            &state.keys,
            model,
            db.symbols().as_ref(),
            expansions,
            supermacros,
        );
        facts.merge(fallback);
    }
    facts.sort();
    Some(facts)
}

/// Finds the owners whose body result produced facts for one generated file.
///
/// A scoped generated id names its package and owner directly, so the search
/// never lowers unrelated owners. A header-generated document is owned by the
/// owners whose source item already lives in that document. A producer hint
/// narrows the remaining lookup to the owners of the producer file.
type MatchedOwners = Vec<(usize, Arc<PackageHeaderLowering>, Arc<OwnerBodyResult>)>;

pub(crate) fn synthetic_matches(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &crate::Project,
    requested: FileId,
) -> (Option<usize>, MatchedOwners) {
    let (header_package, candidates) = candidate_packages(db, workspace, model, requested);
    let scope = requested.synthetic_scope();
    let body_owner = decode_body_scope(scope.unwrap_or(0));
    let producer = db.generated_producer(requested);
    let mut matched = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for package in &candidates {
        let Some(state) = package_header_lowering_query(db, workspace, *package as u32) else {
            continue;
        };
        let mut slots = state.owners.for_file(requested);
        if let Some((owner_package, ordinal)) = body_owner
            && owner_package == *package
        {
            slots.extend(
                state
                    .owners
                    .slots()
                    .iter()
                    .filter(|slot| slot.ordinal == ordinal)
                    .copied(),
            );
        }
        if let Some(producer) = producer {
            slots.extend(state.owners.for_file(producer));
        }
        for slot in slots {
            if !seen.insert((*package, slot.file, slot.item)) {
                continue;
            }
            let Some(result) =
                owner_body_query(db, workspace, *package as u32, slot.file, slot.item)
            else {
                continue;
            };
            if result.touched_files.contains(&requested) {
                matched.push((*package, Arc::clone(&state), result));
            }
        }
    }
    (header_package, matched)
}

/// Returns the package that produced one synthetic document.
pub(crate) fn synthetic_package(
    db: &dyn Db,
    workspace: WorkspaceInput,
    file: FileId,
) -> Option<usize> {
    let model = workspace.project(db).as_deref()?;
    if !file.is_synthetic() {
        return None;
    }
    let (header_package, matched) = synthetic_matches(db, workspace, model, file);
    header_package.or_else(|| matched.first().map(|(package, _, _)| *package))
}

fn synthetic_file_facts(
    db: &dyn Db,
    workspace: WorkspaceInput,
    model: &crate::Project,
    requested: FileId,
) -> (Option<usize>, FileSemantics) {
    let (header_package, matched) = synthetic_matches(db, workspace, model, requested);
    let package = header_package.or_else(|| matched.first().map(|(package, _, _)| *package));
    let mut facts = FileSemantics::default();
    if let Some(package) = package
        && header_package == Some(package)
        && let Some(state) = package_header_lowering_query(db, workspace, package as u32)
        && let Some(snapshot) = state.snapshot.as_ref()
        && let Some(declarations) = declaration_check_query(db, workspace, package as u32)
    {
        let guard = snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let header_facts = build_file(
            guard.hir(),
            None,
            &state.span_files,
            declarations.results.as_ref(),
            requested,
            &state.keys,
            model,
            db.symbols().as_ref(),
            0,
            0,
        );
        facts.merge(header_facts);
    }
    for (_, _, result) in &matched {
        if let Some(local) = result.facts.get(&requested) {
            facts.merge(local.clone());
        }
    }
    facts.sort();
    (package, facts)
}

/// Returns the compact semantic snapshot for one file, memoized per revision.
#[salsa::tracked(returns(clone))]
pub(crate) fn file_semantics_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    requested: FileId,
) -> Arc<SemanticSnapshot> {
    salsa::Database::unwind_if_revision_cancelled(db);
    seal_cancel::checkpoint();
    let Some(model) = workspace.project(db).as_deref() else {
        return Arc::new(SemanticSnapshot::empty());
    };
    if !requested.is_synthetic() {
        let Some(package) = model.package_of_file(requested) else {
            return Arc::new(SemanticSnapshot::empty());
        };
        let Some(state) = package_header_lowering_query(db, workspace, package as u32) else {
            return Arc::new(SemanticSnapshot::empty());
        };
        let package_facts = package_semantics_query(db, workspace, package as u32);
        let Some(file_facts) = real_file_facts(db, workspace, model, package, requested, &state)
        else {
            return Arc::new(SemanticSnapshot::empty());
        };
        return Arc::new(SemanticSnapshot {
            package: package_facts,
            file: Arc::new(file_facts),
        });
    }
    // A synthetic file must be resolvable through the header or body expansion
    // tables before it gets facts; an unknown synthetic id stays empty.
    let header = header_expansions_query(db, workspace);
    let (package, file_facts) = synthetic_file_facts(db, workspace, model, requested);
    let Some(package) = package else {
        return Arc::new(SemanticSnapshot::empty());
    };
    if header.for_file(requested).is_none() && file_facts == FileSemantics::default() {
        return Arc::new(SemanticSnapshot::empty());
    }
    let package_facts = package_semantics_query(db, workspace, package as u32);
    Arc::new(SemanticSnapshot {
        package: package_facts,
        file: Arc::new(file_facts),
    })
}
