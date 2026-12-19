//! Path resolution shared by impl headers, types, and expressions.

use seal_ast::{PathSegment, TraitPath};
use seal_def::{DefId, ModuleId};
use seal_error_codes as codes;
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{TraitRef, TyId};

use super::Lowering;

/// One associated-type binding written in an implementation header.
///
/// The name has already been resolved against the trait declaration; the type is
/// still syntax, because the header is lowered before every type declaration is
/// known.
#[derive(Clone, Copy, Debug)]
pub(super) struct HeaderAssocBinding {
    /// The associated-type declaration the binding defines.
    pub(super) assoc: DefId,
    /// The name the binding wrote, before any semantic declaration exists.
    pub(super) name: Symbol,
    /// The span of the name.
    pub(super) name_span: Span,
    /// The definition type, still syntax.
    pub(super) ty: seal_ast::TypeId,
    /// The span from the name through the type.
    pub(super) span: Span,
}

/// The last segment of a resolved module path.
#[derive(Clone, PartialEq)]
pub(super) struct ResolvedSegment {
    pub(super) name: Symbol,
    pub(super) name_span: Span,
    pub(super) args: Option<seal_ast::GenericArgs>,
}

/// Why a path with a module prefix did not name a trait.
///
/// A prefix that does not resolve has already been reported, because only the
/// written path can be wrong. The other two carry the name for the caller, which
/// words the refusal in the vocabulary of what it was lowering.
pub(super) enum TraitPathMiss {
    /// The module prefix does not resolve.
    Path,
    /// The last name belongs to a type.
    Type(Symbol, Span),
    /// The last name is not declared in the module.
    Unknown(Symbol, Span),
}

impl Lowering<'_> {
    /// Lowers the trait path of an `impl Trait for Type` header.
    ///
    /// Existing name-resolution diagnostics are preserved: an unknown trait is
    /// `E2020`, and a type used where a trait belongs has its own help text.
    pub(super) fn lower_impl_trait_ref(
        &mut self,
        path: &TraitPath,
        self_ty: TyId,
    ) -> Option<(TraitRef, Vec<HeaderAssocBinding>)> {
        let resolved = if path.segments.is_empty() {
            self.trait_def(path.name, path.name_span, path.ctx)
        } else {
            match self.qualified_trait_def(path) {
                Ok(definition) => Some(definition),
                Err(TraitPathMiss::Path) => return None,
                Err(TraitPathMiss::Type(name, span)) => {
                    let name = self.interner.resolve(name);
                    self.error(
                        codes::E2020,
                        span,
                        format!("`{name}` is a type, not a trait"),
                    )
                    .help("write `impl Type { ... }` for an inherent implementation")
                    .emit();
                    return None;
                }
                Err(TraitPathMiss::Unknown(name, span)) => {
                    let name = self.interner.resolve(name);
                    self.error(
                        codes::E2020,
                        span,
                        format!("cannot find trait `{name}` for this impl"),
                    )
                    .help("declare the trait with `trait`, then implement it")
                    .emit();
                    return None;
                }
            }
        };
        let Some(trait_def) = resolved else {
            let name = self.interner.resolve(path.name);
            if self.type_exists(path.name) {
                self.error(
                    codes::E2020,
                    path.name_span,
                    format!("`{name}` is a type, not a trait"),
                )
                .help("write `impl Type { ... }` for an inherent implementation")
                .emit();
            } else {
                self.error(
                    codes::E2020,
                    path.name_span,
                    format!("cannot find trait `{name}` for this impl"),
                )
                .help("declare the trait with `trait`, then implement it")
                .emit();
            }
            if let Some(args) = &path.args {
                for argument in &args.args {
                    if let seal_ast::GenericArg::Type(ty) = argument {
                        let _ = self.lower_type_inner(*ty, true, false);
                    }
                }
            }
            return None;
        };

        self.warn_deprecated(trait_def, path.name_span);
        // An implementation is matched structurally against every other one, so a
        // projection among its arguments could never name a concrete argument.
        // The header is lowered before any bound is in scope, so this is checked in
        // the syntax: resolution would report the ordering problem instead of the
        // placement error the author has to fix.
        let mut reported = false;
        if let Some(args) = &path.args {
            for argument in &args.args {
                let seal_ast::GenericArg::Type(argument) = argument else {
                    continue;
                };
                if !self.syntax_contains_projection(*argument) {
                    continue;
                }
                if !reported {
                    reported = true;
                    let trait_name = self.interner.resolve(path.name).to_owned();
                    self.error(
                        codes::E3127,
                        self.ast.ty(*argument).span,
                        format!(
                            "an associated type cannot be used in the arguments of `{trait_name}` in an impl header"
                        ),
                    )
                    .help("write the concrete type the projection resolves to")
                    .emit();
                }
            }
        }
        // The rejected argument is lowered as the error type, so the ordering
        // problem it would hit does not become a second diagnostic.
        let saved_suppression = std::mem::replace(&mut self.suppress_projection_errors, reported);
        let args = self.complete_type_arguments(
            trait_def,
            &[self_ty],
            path.args.as_ref(),
            false,
            path.name_span,
        );
        self.suppress_projection_errors = saved_suppression;
        let args = args?;
        let bindings = self.lower_impl_header_bindings(trait_def, path)?;
        // The header writes the regions the implementation binds the trait's
        // parameters to, so every method signature is validated against them.
        let regions = self.instance_region_arguments(trait_def, path.args.as_ref(), path.name_span);
        Some((
            TraitRef::new(trait_def, self_ty, args).with_regions(regions),
            bindings,
        ))
    }

    /// Resolves the `Name = Type` bindings of an impl header.
    ///
    /// The names are validated here, while the trait declaration is available and
    /// the error still points at the header. The right-hand sides are collected
    /// for the deferred pass, because they may name a type whose semantic form is
    /// not lowered yet.
    fn lower_impl_header_bindings(
        &mut self,
        trait_def: DefId,
        path: &TraitPath,
    ) -> Option<Vec<HeaderAssocBinding>> {
        let Some(args) = &path.args else {
            return Some(Vec::new());
        };
        if args.bindings.is_empty() {
            return Some(Vec::new());
        }
        let trait_name = self
            .interner
            .resolve(self.hir.definitions().name(trait_def))
            .to_owned();
        let mut bindings = Vec::with_capacity(args.bindings.len());
        for binding in &args.bindings {
            let Some(assoc) = self.assoc_def_of(trait_def, binding.name) else {
                let name = self.interner.resolve(binding.name);
                if let Some(owner) = self.supertrait_declaring(trait_def, binding.name) {
                    let owner = self
                        .interner
                        .resolve(self.hir.definitions().name(owner))
                        .to_owned();
                    self.error(
                        codes::E3125,
                        binding.name_span,
                        format!(
                            "the trait `{trait_name}` does not declare the associated type `{name}`"
                        ),
                    )
                    .help(format!(
                        "`{name}` belongs to the supertrait `{owner}`; implement that trait to \
                         define it"
                    ))
                    .emit();
                } else {
                    self.error(
                        codes::E3125,
                        binding.name_span,
                        format!(
                            "the trait `{trait_name}` does not declare the associated type `{name}`"
                        ),
                    )
                    .help("check the spelling against the trait declaration")
                    .emit();
                }
                continue;
            };
            if let Some(first) = bindings
                .iter()
                .find(|existing: &&HeaderAssocBinding| existing.assoc == assoc)
            {
                let first = first.name_span;
                self.error(
                    codes::E3124,
                    binding.name_span,
                    format!(
                        "the associated type `{name}` is bound twice in this impl header",
                        name = self.interner.resolve(binding.name)
                    ),
                )
                .secondary(first, "first bound here")
                .help("keep one binding for each associated type")
                .emit();
                continue;
            }
            bindings.push(HeaderAssocBinding {
                assoc,
                name: binding.name,
                name_span: binding.name_span,
                ty: binding.ty,
                span: binding.span,
            });
        }
        Some(bindings)
    }

    /// Resolves the trait a qualified path names.
    ///
    /// The segments before the last name are modules, so the name is looked up in
    /// the module they reach rather than in the enclosing scope. A path without a
    /// prefix is not handled here: it resolves in the scope the author can see,
    /// and the caller keeps that lookup's diagnostics.
    pub(super) fn qualified_trait_def(&mut self, path: &TraitPath) -> Result<DefId, TraitPathMiss> {
        let Some((root, prefix)) = path.segments.split_first() else {
            return Err(TraitPathMiss::Unknown(path.name, path.name_span));
        };
        let Some(mut current) = self.resolve_root_module(root.name, root.name_span, root.ctx)
        else {
            return Err(TraitPathMiss::Path);
        };
        for segment in prefix {
            let Some(child) = self.hir.child_module(current, segment.name) else {
                self.error(
                    codes::E2070,
                    segment.name_span,
                    format!(
                        "cannot find the module `{}`",
                        self.interner.resolve(segment.name)
                    ),
                )
                .help("check the path, or declare the module with `module ...;`")
                .emit();
                return Err(TraitPathMiss::Path);
            };
            let export = self.hir.module_export(current, segment.name).copied();
            if !self.export_reachable(export, segment.name_span) {
                return Err(TraitPathMiss::Path);
            }
            if !self.module_reachable(child, segment.name_span) {
                return Err(TraitPathMiss::Path);
            }
            current = child;
        }
        if let Some((definition, export)) =
            self.module_item(current, path.name, crate::module::Namespace::Trait)
        {
            if !self.export_reachable(export, path.name_span) {
                return Err(TraitPathMiss::Path);
            }
            if !self.require_visible(definition, path.name_span) {
                return Err(TraitPathMiss::Path);
            }
            return Ok(definition);
        }
        if self
            .module_item(current, path.name, crate::module::Namespace::Type)
            .is_some()
        {
            return Err(TraitPathMiss::Type(path.name, path.name_span));
        }
        Err(TraitPathMiss::Unknown(path.name, path.name_span))
    }

    /// Returns the number of own type parameters declared by `owner`.
    pub(super) fn own_generic_count(&self, owner: seal_def::DefId) -> usize {
        self.hir
            .generics(owner)
            .map(|generics| generics.params.len())
            .unwrap_or(0)
    }

    /// Resolves the module part of a multi-segment path.
    ///
    /// The first segment is the package root (`root`), a top-level module of
    /// the current package, a dependency alias, or a module imported by the
    /// current file. Each following segment must name a child module; the last
    /// segment is returned for the caller to resolve in its namespace.
    ///
    /// Returns `None` after reporting why the path does not resolve.
    pub(super) fn resolve_module_path(
        &mut self,
        root: Symbol,
        root_span: Span,
        segments: &[PathSegment],
        ctx: seal_symbol::SyntaxContextId,
    ) -> Option<(ModuleId, Option<ResolvedSegment>)> {
        let mut current = self.resolve_root_module(root, root_span, ctx)?;
        let Some((last, prefix)) = segments.split_last() else {
            return Some((current, None));
        };
        for segment in prefix {
            let Some(child) = self.hir.child_module(current, segment.name) else {
                self.error(
                    codes::E2070,
                    segment.name_span,
                    format!(
                        "cannot find the module `{}`",
                        self.interner.resolve(segment.name)
                    ),
                )
                .help("check the path, or declare the module with `module ...;`")
                .emit();
                return None;
            };
            let export = self.hir.module_export(current, segment.name).copied();
            if !self.export_reachable(export, segment.name_span) {
                return None;
            }
            if !self.module_reachable(child, segment.name_span) {
                return None;
            }
            current = child;
        }
        Some((
            current,
            Some(ResolvedSegment {
                name: last.name,
                name_span: last.name_span,
                args: last.args.clone(),
            }),
        ))
    }

    /// Returns the module named by `name` in the current file, without
    /// reporting an error or marking an import used.
    pub(super) fn module_named(
        &self,
        name: Symbol,
        span: Span,
        ctx: seal_symbol::SyntaxContextId,
    ) -> Option<ModuleId> {
        let package = self.hir.package(self.current_package);
        if let Some(module) = self.hir.child_module(package.root, name) {
            return Some(module);
        }
        if let Some(module) = self.imported_module(name, span, ctx) {
            return Some(module);
        }
        if self.glob_ambiguous(name, ctx) {
            return None;
        }
        if let Some(module) = package
            .dependencies
            .iter()
            .find(|dependency| dependency.alias == name)
            .map(|dependency| self.hir.package(dependency.package).root)
        {
            return Some(module);
        }
        self.macro_prelude_module(name)
    }

    /// Returns a module re-exported by the macro prelude under `name`.
    ///
    /// The macro prelude is a scope, not an import: its module aliases are
    /// visible only while a `@supermacro` declaration is lowered. Local modules,
    /// file imports, and dependency aliases are resolved before this fallback,
    /// so an explicit name keeps shadowing the authoring surface.
    fn macro_prelude_module(&self, name: Symbol) -> Option<ModuleId> {
        self.macro_prelude
            .and_then(|prelude| self.hir.child_module(prelude, name))
    }

    /// Resolves the first segment of a path to a module.
    pub(super) fn resolve_root_module(
        &mut self,
        root: Symbol,
        span: Span,
        ctx: seal_symbol::SyntaxContextId,
    ) -> Option<ModuleId> {
        let package = self.current_package;
        let root_module = self.hir.package(package).root;
        if self.interner.resolve(root) == "root" {
            return Some(root_module);
        }
        if let Some(module) = self.hir.child_module(root_module, root) {
            let export = self.hir.module_export(root_module, root).copied();
            if !self.export_reachable(export, span) {
                return None;
            }
            return self.module_if_reachable(module, span);
        }
        if let Some(module) = self.imported_module(root, span, ctx) {
            return Some(module);
        }
        if self.import_failed(root, ctx) {
            return None;
        }
        let dependency = self
            .hir
            .package(package)
            .dependencies
            .iter()
            .find(|dependency| dependency.alias == root)
            .map(|dependency| dependency.package);
        if let Some(dependency) = dependency {
            let module = self.hir.package(dependency).root;
            return self.module_if_reachable(module, span);
        }
        if let Some(module) = self.macro_prelude_module(root) {
            return Some(module);
        }
        self.error(
            codes::E2070,
            span,
            format!(
                "cannot find the module `{}` in this package",
                self.interner.resolve(root)
            ),
        )
        .help("name a top-level module, a dependency alias, or `root`")
        .emit();
        None
    }

    /// Resolves a module prefix without reporting a failure.
    ///
    /// Item expansion retries a call whose prefix does not exist yet, because a
    /// later round may generate the module binding. Only modules count here; a
    /// glob ambiguity and a visibility failure are left to the reporting
    /// resolution, which runs once the fixed point has settled.
    pub(super) fn quiet_root_module(
        &mut self,
        root: Symbol,
        ctx: seal_symbol::SyntaxContextId,
    ) -> Option<ModuleId> {
        let package = self.current_package;
        let root_module = self.hir.package(package).root;
        if self.interner.resolve(root) == "root" {
            return Some(root_module);
        }
        if let Some(module) = self.hir.child_module(root_module, root) {
            return Some(module);
        }
        for (_, table, _) in self.import_tables(ctx) {
            if let Some(crate::module::ImportTarget::Module { module }) =
                table.get(root).map(|binding| binding.target)
            {
                return Some(module);
            }
        }
        self.hir
            .package(package)
            .dependencies
            .iter()
            .find(|dependency| dependency.alias == root)
            .map(|dependency| self.hir.package(dependency.package).root)
    }

    fn module_if_reachable(&mut self, module: ModuleId, span: Span) -> Option<ModuleId> {
        self.module_reachable(module, span).then_some(module)
    }

    pub(super) fn module_reachable(&mut self, module: ModuleId, span: Span) -> bool {
        if self.hir.module(module).package == self.current_package
            || self.hir.module(module).exposed
        {
            return true;
        }
        self.error(
            codes::E2071,
            span,
            format!(
                "the module `{}` is private to its package",
                self.hir.module(module).path.display(&self.interner)
            ),
        )
        .help("expose the module in `[package.api]`, or keep the path inside its package")
        .emit();
        false
    }

    /// Reports an item that is not visible from the current module.
    pub(super) fn require_visible(&mut self, def: seal_def::DefId, span: Span) -> bool {
        if self.hir.is_visible_from(def, self.current_module) {
            return true;
        }
        let visibility = self.hir.definitions().visibility(def);
        let help = if visibility == seal_def::Visibility::Public {
            "make the module part of the package API, or use the item inside the package"
        } else {
            "make the item `internal` or `public`, or keep the use in a module that can see it"
        };
        self.error(
            codes::E2072,
            span,
            format!(
                "the item is `{}` and is not visible here",
                visibility.as_str()
            ),
        )
        .help(help)
        .emit();
        false
    }
}
