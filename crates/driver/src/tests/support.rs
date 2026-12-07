//! Lowering one program in-process for tests.
//!
//! A test that inspects the compiler's own structures — the HIR records, the
//! query database, the `expand.v1` document — lowers a source through the same
//! package pipeline the command uses, instead of spawning a compiler process.
//!
//! The plan carries the standard library, because a macro definition's parameter
//! is one of its types: without the surface the definition has no input to
//! receive and no invocation to run.

use std::sync::Arc;

use seal_hir::PackagePlan;
use seal_index::Idx;
use seal_session::Session;
use seal_span::FileName;

use crate::frontend::{Lowered, ast_dependency, lex, lower_package, parse};

/// Lowers one virtual source file through the package pipeline.
pub(crate) fn lower_source(
    session: &Session,
    name: &str,
    unit_key: &str,
    text: &str,
    generation: u32,
) -> Option<(seal_span::FileId, Lowered)> {
    let name = FileName::virtual_name(name);
    let file_id = if generation == 1 {
        session.add_file(name, text.to_owned())
    } else {
        session.add_file_distinct(name, text.to_owned())
    }
    .expect("source");
    let file = session.source_map().file(file_id).expect("source file");
    let tokens = lex(session, file_id, &file).expect("lex");
    let ast = parse(session, file_id, &file, &tokens).expect("parse");
    let dependency = ast_dependency(session, file_id, &file).expect("parse dependency");
    let injection = crate::pipeline::inject_single(session, seal_plan::PlanStdlibMode::Std, false)
        .expect("the standard library loads");
    let mut packages = PackagePlan::single(session.interner().intern("main"), file_id).packages;
    let entry = &mut packages[0];
    entry.dependencies = injection.package_dependencies;
    entry.prelude = injection.prelude;
    let mut all_packages = injection.entries;
    all_packages.append(&mut packages);
    let primary = seal_def::PackageId::from_usize(all_packages.len() - 1);
    let plan = PackagePlan {
        packages: all_packages,
        primary,
    };
    let mut loaded = injection.loaded;
    loaded.push((file_id, Arc::unwrap_or_clone(ast)));
    let mut dependencies = injection.parse_dependencies;
    dependencies.push(dependency);
    let lowered = lower_package(session, unit_key, &plan, &loaded, dependencies)?;
    Some((file_id, lowered))
}

/// Lowers the fixed test file, discarding its identity.
pub(crate) fn lower_one(session: &Session, text: &str, generation: u32) -> Option<Lowered> {
    lower_source(session, "macro-budget.sl", "macro-budget", text, generation)
        .map(|(_, lowered)| lowered)
}
