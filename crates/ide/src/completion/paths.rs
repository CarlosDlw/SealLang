//! Module paths, `use` paths, and macro names.
//!
//! A path is resolved from its first segment: `root` names the current
//! package, a dependency alias names another package, an imported module alias
//! names the module it binds, and any other name is a module of the current
//! package. The remaining segments walk child modules. Names come from
//! [`HeaderFacts::exports`], which merges declarations and visible re-exports.

use seal_ide_db::{Db, Imported, ModulePath, Namespace, RootDatabase, Visibility};
use seal_vfs::FileId;

use crate::scopes::{self, FileImportTarget};
use crate::{
    Cancellable, CancellationToken, CompletionInsert, CompletionKind, CompletionLabelDetail,
    CompletionOrigin,
};

use super::context::{Cursor, CursorContext, PathContext, PathWanted, UseContext};
use super::ranking::{Bucket, Candidate};
use super::scope::{kind_of, module_display, module_path, origin_of};

/// Adds the names a module path, a `use` path, or a macro name offers.
pub(crate) fn collect(
    db: &RootDatabase,
    file: FileId,
    cursor: &Cursor<'_>,
    _options: super::CompletionOptions,
    cancel: &CancellationToken,
    push: &mut impl FnMut(Candidate),
) -> Cancellable<()> {
    cancel.check()?;
    match &cursor.context {
        CursorContext::Path(PathContext::Module { segments, wanted }) => {
            module_path_names(db, file, segments, *wanted, push);
        }
        CursorContext::UsePath(context) => {
            use_path_names(db, file, context, push);
        }
        CursorContext::MacroName => {
            macro_names(db, file, push);
        }
        _ => {}
    }
    cancel.check()?;
    Ok(())
}

/// A module named by a path: the package that declares it and its path.
struct Resolved {
    package: usize,
    path: ModulePath,
}

/// Resolves the written segments to a module, when every segment names one.
fn resolve(db: &RootDatabase, file: FileId, segments: &[String]) -> Option<Resolved> {
    let project = db.project()?;
    let current = project.package_of_file(file)?;
    let mut index = 0;
    let mut resolved = None;
    match segments.first().map(String::as_str) {
        None => return None,
        Some("root") => {
            index = 1;
            resolved = Some((current, ModulePath::root()));
        }
        Some(first) => {
            if let Some(dependency) = project.packages[current]
                .dependencies
                .iter()
                .find(|dependency| dependency.alias == first)
            {
                index = 1;
                resolved = Some((dependency.package, ModulePath::root()));
            } else if let Some(import) = scopes::file_imports(db, file)
                .and_then(|imports| imports.into_iter().find(|import| import.name == first))
            {
                if let FileImportTarget::Module { package, path } = import.target {
                    index = 1;
                    resolved = Some((package, module_path(db, &path)));
                }
            }
        }
    }
    let (package, mut path) = resolved.unwrap_or((current, ModulePath::root()));
    let facts = db.package_facts(package)?;
    for segment in &segments[index..] {
        let candidate = path.child(db.symbols().intern(segment));
        let module = facts
            .modules()
            .iter()
            .find(|module| module.path == candidate)?;
        if package != current && !module.exposed {
            return None;
        }
        path = candidate;
    }
    Some(Resolved { package, path })
}

/// Adds the children and exported names of the path's module.
fn module_path_names(
    db: &RootDatabase,
    file: FileId,
    segments: &[String],
    wanted: PathWanted,
    push: &mut impl FnMut(Candidate),
) {
    let Some(resolved) = resolve(db, file, segments) else {
        return;
    };
    let Some(project) = db.project() else {
        return;
    };
    let Some(current) = project.package_of_file(file) else {
        return;
    };
    add_children(db, current, &resolved, push);
    add_exports(db, file, current, &resolved, wanted, push);
}

/// Adds the `use` names for the current component.
fn use_path_names(
    db: &RootDatabase,
    file: FileId,
    context: &UseContext,
    push: &mut impl FnMut(Candidate),
) {
    let Some(project) = db.project() else {
        return;
    };
    let Some(current) = project.package_of_file(file) else {
        return;
    };
    match context {
        UseContext::Start => {
            for dependency in &project.packages[current].dependencies {
                push(module_candidate(
                    db,
                    current,
                    dependency.package,
                    &ModulePath::root(),
                    dependency.alias.clone(),
                ));
            }
            let root = ModulePath::root();
            push(module_candidate(
                db,
                current,
                current,
                &root,
                "root".to_owned(),
            ));
            let resolved = Resolved {
                package: current,
                path: root,
            };
            add_children(db, current, &resolved, push);
        }
        UseContext::Segments { prefix } | UseContext::Group { prefix } => {
            let Some(resolved) = resolve(db, file, prefix) else {
                return;
            };
            add_children(db, current, &resolved, push);
            add_exports(db, file, current, &resolved, PathWanted::ALL, push);
            if matches!(context, UseContext::Group { .. }) {
                push(
                    Candidate::new(
                        "*",
                        CompletionKind::Module,
                        Bucket::Import,
                        origin_of(db, current, resolved.package),
                    )
                    .with_detail("glob import")
                    .with_insert(CompletionInsert::Text("*".to_owned()))
                    .with_scope("use"),
                );
            }
        }
    }
}

/// Adds the child modules of `resolved`.
fn add_children(
    db: &RootDatabase,
    current: usize,
    resolved: &Resolved,
    push: &mut impl FnMut(Candidate),
) {
    let Some(facts) = db.package_facts(resolved.package) else {
        return;
    };
    for child in facts.children(&resolved.path) {
        if resolved.package != current && !child.exposed {
            continue;
        }
        let Some(name) = child.path.name() else {
            continue;
        };
        push(module_candidate(
            db,
            current,
            resolved.package,
            &child.path,
            db.symbol_name(name).to_owned(),
        ));
    }
}

/// Adds the exported names of `resolved` that `wanted` accepts.
fn add_exports(
    db: &RootDatabase,
    file: FileId,
    current: usize,
    resolved: &Resolved,
    wanted: PathWanted,
    push: &mut impl FnMut(Candidate),
) {
    let Some(facts) = db.package_facts(resolved.package) else {
        return;
    };
    let current_module = db
        .package_facts(current)
        .and_then(|facts| facts.file_module(file).cloned());
    let description = module_display(db, &resolved.path);
    let origin = origin_of(db, current, resolved.package);
    let bucket = if resolved.package == current {
        Bucket::Module
    } else {
        Bucket::Import
    };
    for export in facts.exports(&resolved.path) {
        if !visible(
            export.visibility,
            resolved.package == current,
            current_module.as_ref() == Some(&resolved.path),
        ) {
            continue;
        }
        let label = db.symbol_name(export.name).to_owned();
        match &export.target {
            Imported::Module(module) => {
                push(module_candidate(
                    db,
                    current,
                    module.package,
                    &module.path,
                    label,
                ));
            }
            Imported::Item { namespace, key } => {
                if !accepts(wanted, *namespace, false) {
                    continue;
                }
                let Some(declaration) = facts.declaration(*key) else {
                    continue;
                };
                push(
                    Candidate::new(label, kind_of(declaration.kind), bucket, origin)
                        .with_label_detail(CompletionLabelDetail {
                            detail: None,
                            description: Some(description.clone()),
                        })
                        .with_scope(format!("path:{description}")),
                );
            }
            Imported::Variant { enum_key, variant } => {
                if !accepts(wanted, Namespace::Value, true) {
                    continue;
                }
                push(
                    Candidate::new(label, CompletionKind::Variant, Bucket::Variant, origin)
                        .with_detail(format!(
                            "{}::{}",
                            db.symbol_name(enum_key.name),
                            db.symbol_name(*variant)
                        ))
                        .with_label_detail(CompletionLabelDetail {
                            detail: None,
                            description: Some(description.clone()),
                        })
                        .with_scope(format!("path:{description}")),
                );
            }
        }
    }
}

/// Returns whether a name declared with `visibility` is reachable here.
///
/// A private declaration is only reachable from its own module, an internal one
/// from its own package, and a public one from anywhere.
fn visible(visibility: Visibility, same_package: bool, same_module: bool) -> bool {
    match visibility {
        Visibility::Public => true,
        Visibility::Internal => same_package,
        Visibility::Private => same_package && same_module,
    }
}

/// Returns whether `wanted` accepts a name in `namespace`.
fn accepts(wanted: PathWanted, namespace: Namespace, variant: bool) -> bool {
    if wanted.variants_only {
        return variant;
    }
    match namespace {
        Namespace::Value => wanted.values,
        Namespace::Type | Namespace::Trait => wanted.types,
        Namespace::Macro => wanted.macros,
    }
}

/// Adds the macros visible at the cursor.
fn macro_names(db: &RootDatabase, file: FileId, push: &mut impl FnMut(Candidate)) {
    let Some(project) = db.project() else {
        return;
    };
    let Some(current) = project.package_of_file(file) else {
        return;
    };
    let Some(facts) = db.package_facts(current) else {
        return;
    };
    let Some(module) = facts.file_module(file) else {
        return;
    };
    let description = module_display(db, module);
    if let Some(scope) = facts.scope(module) {
        for (namespace, name, declaration) in scope.declarations() {
            if namespace != Namespace::Macro {
                continue;
            }
            push(
                Candidate::new(
                    db.symbol_name(name).to_owned(),
                    kind_of(declaration.kind),
                    Bucket::Module,
                    CompletionOrigin::CurrentFile,
                )
                .with_label_detail(CompletionLabelDetail {
                    detail: None,
                    description: Some(description.clone()),
                })
                .with_scope("macro"),
            );
        }
    }
    if let Some(imports) = scopes::file_imports(db, file) {
        for import in imports {
            if let FileImportTarget::Item {
                namespace: Namespace::Macro,
                ..
            } = import.target
            {
                push(
                    Candidate::new(
                        import.name,
                        CompletionKind::Macro,
                        Bucket::Import,
                        CompletionOrigin::CurrentFile,
                    )
                    .with_scope("macro"),
                );
            }
        }
    }
    let Some(prelude) = &project.packages[current].prelude else {
        return;
    };
    let Some(prelude_facts) = db.package_facts(prelude.package) else {
        return;
    };
    let prelude_module = module_path(db, &prelude.module);
    for export in prelude_facts.exports(&prelude_module) {
        if !export.visibility.is_public() {
            continue;
        }
        if let Imported::Item {
            namespace: Namespace::Macro,
            ..
        } = export.target
        {
            push(
                Candidate::new(
                    db.symbol_name(export.name).to_owned(),
                    CompletionKind::Macro,
                    Bucket::Prelude,
                    origin_of(db, current, prelude.package),
                )
                .with_detail("macro")
                .with_scope("macro"),
            );
        }
    }
}

/// Builds the candidate for a module.
fn module_candidate(
    db: &RootDatabase,
    current: usize,
    package: usize,
    path: &ModulePath,
    label: String,
) -> Candidate {
    let description = module_display(db, path);
    Candidate::new(
        label,
        CompletionKind::Module,
        if package == current {
            Bucket::Module
        } else {
            Bucket::Import
        },
        origin_of(db, current, package),
    )
    .with_detail(description.clone())
    .with_label_detail(CompletionLabelDetail {
        detail: None,
        description: Some(description.clone()),
    })
    .with_scope(format!("module:{description}"))
}
