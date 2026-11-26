//! Generic parameter registration, scopes, and bound lowering.

use seal_ast::{BoundKind, GenericArgs, GenericParams, PrimitiveType, TraitPath, WhereClause};
use seal_def::{DefData, DefId, DefKind};
use seal_error_codes as codes;
use seal_hash::{FxHashMap, FxHashSet};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{
    Bound, GenericParamDef, Generics, ParamEnv, ParamTyId, Sizedness, TraitRef, TyId, TyKind,
};

use super::Lowering;

impl Lowering<'_> {
    /// Registers one owner's parameters before any of its types are lowered.
    ///
    /// Bounds are queued separately: a bound may name a type declared later in
    /// the file, so it cannot be lowered while the definition is collected.
    pub(super) fn register_generics(
        &mut self,
        owner: DefId,
        params: &GenericParams,
        parent: Option<DefId>,
        implicit_self: bool,
    ) {
        if self.hir.generics(owner).is_some() {
            return;
        }
        let flattened_parent = parent
            .map(|parent| self.hir.flattened_generics(parent))
            .unwrap_or_default();
        let base = flattened_parent.len() as u32;
        let mut names: FxHashSet<Symbol> = flattened_parent
            .iter()
            .map(|parameter| parameter.name)
            .collect();
        let mut declared = Vec::new();

        if implicit_self {
            let name = self.self_symbol;
            let span = self.hir.definitions().get(owner).name_span;
            names.insert(name);
            declared.push(self.define_generic_param(owner, name, span, base).as_self());
        }

        for declaration_id in &params.params {
            let declaration = self.ast.generic_param(*declaration_id);
            let name = declaration.name;
            let name_span = declaration.name_span;
            if !names.insert(name) {
                let first = self
                    .generic_param_names
                    .get(&name)
                    .copied()
                    .unwrap_or(name_span);
                self.error(
                    codes::E2051,
                    name_span,
                    format!(
                        "the generic parameter `{}` is declared twice in this scope",
                        self.interner.resolve(name)
                    ),
                )
                .secondary(first, "first declared here")
                .help("rename one of the parameters")
                .emit();
            }
            if PrimitiveType::from_name(self.interner.resolve(name)).is_some() {
                self.error(
                    codes::E2061,
                    name_span,
                    format!(
                        "the generic parameter `{}` shadows a built-in type",
                        self.interner.resolve(name)
                    ),
                )
                .help("rename the parameter")
                .emit();
            }
            self.generic_param_names.entry(name).or_insert(name_span);
            let index = base + declared.len() as u32;
            declared.push(self.define_generic_param(owner, name, name_span, index));
        }

        self.hir
            .ty_ctxt_mut()
            .insert_generics(Generics::new(owner, parent, declared));
        self.pending_defaults.push(super::PendingDefault {
            owner,
            file: self.current_file,
            params: params.clone(),
        });
    }

    fn define_generic_param(
        &mut self,
        owner: DefId,
        name: Symbol,
        name_span: Span,
        index: u32,
    ) -> GenericParamDef {
        let span = self.hir.definitions().get(owner).span;
        let definition = self.define(DefData::new(
            DefKind::GenericParam,
            name,
            name_span,
            span,
            Some(owner),
            false,
        ));
        let param = self
            .hir
            .ty_ctxt_mut()
            .push_param(definition, owner, index, name);
        GenericParamDef::new(definition, param, name, index)
    }

    /// Queues bounds until every type declaration and impl header is known.
    pub(super) fn queue_bounds(
        &mut self,
        owner: DefId,
        params: &GenericParams,
        supertraits: &[TraitPath],
        where_clause: &WhereClause,
        self_ty: Option<TyId>,
    ) {
        self.pending_bounds.push(super::PendingBounds {
            owner,
            file: self.current_file,
            params: params.clone(),
            supertraits: supertraits.to_vec(),
            where_clause: where_clause.clone(),
            self_ty,
        });
    }

    /// Lowers inline and where-clause bounds for every owner.
    pub(super) fn lower_pending_bounds(&mut self) {
        let pending = std::mem::take(&mut self.pending_bounds);
        for bounds in pending {
            self.lower_owner_bounds(&bounds);
        }
    }

    /// Lowers every declared default type argument.
    ///
    /// Defaults are lowered after all declarations are collected, so a default
    /// may name a type declared later in the file. Each default is lowered in
    /// the declaration's generic scope with the file that owns its syntax. A
    /// default that expands another default resolves it on demand, so the order
    /// between declarations does not matter and cycles stay detectable.
    pub(super) fn lower_pending_defaults(&mut self) {
        let pending = std::mem::take(&mut self.pending_defaults);
        self.default_decls.clear();
        for entry in &pending {
            let ast = &self.files[entry.file].ast;
            for (position, declaration_id) in entry.params.params.iter().enumerate() {
                let declaration = ast.generic_param(*declaration_id);
                let Some(default) = declaration.default else {
                    continue;
                };
                self.default_decls.insert(
                    (entry.owner, position),
                    super::DefaultDecl {
                        file: entry.file,
                        ty: default,
                    },
                );
            }
        }

        for entry in &pending {
            let kind = self.hir.definitions().kind(entry.owner);
            if !matches!(
                kind,
                DefKind::Struct
                    | DefKind::Enum
                    | DefKind::Union
                    | DefKind::Trait
                    | DefKind::TypeAlias
            ) {
                self.report_unsupported_defaults(entry, kind);
                continue;
            }
            self.report_default_order(entry);
            for position in 0..entry.params.params.len() {
                let _ = self.ensure_generic_default(entry.owner, position);
            }
        }

        self.default_decls.clear();
        self.default_stack.clear();
    }

    /// Reports a default on a declaration form that cannot have one.
    fn report_unsupported_defaults(&mut self, entry: &super::PendingDefault, kind: DefKind) {
        let noun = match kind {
            DefKind::Function => "function",
            DefKind::Impl => "implementation",
            _ => "declaration",
        };
        let owner_name = self.hir.definitions().name(entry.owner);
        let ast = &self.files[entry.file].ast;
        for declaration_id in &entry.params.params {
            let declaration = ast.generic_param(*declaration_id);
            let Some(default) = declaration.default else {
                continue;
            };
            let span = ast.ty(default).span;
            self.error(
                codes::E3119,
                span,
                format!(
                    "the {noun} `{}` cannot declare a default type argument",
                    self.interner.resolve(owner_name)
                ),
            )
            .help(
                "defaults are allowed only on struct, enum, union, trait, and type alias \
                 declarations; remove `= Type`",
            )
            .emit();
        }
    }

    /// Reports a parameter without a default that follows a defaulted one.
    ///
    /// Defaults must form a suffix, so every parameter after the first default
    /// also needs a default. `T, U = i32` is legal; `T = i32, U` is not.
    fn report_default_order(&mut self, entry: &super::PendingDefault) {
        let ast = &self.files[entry.file].ast;
        let mut first_default = None;
        for (position, declaration_id) in entry.params.params.iter().enumerate() {
            if ast.generic_param(*declaration_id).default.is_some() {
                first_default = Some(position);
                break;
            }
        }
        let Some(first_default) = first_default else {
            return;
        };
        let defaulted = ast.generic_param(entry.params.params[first_default]);
        let Some(default) = defaulted.default else {
            return;
        };
        let default_span = ast.ty(default).span;
        let default_name = self.interner.resolve(defaulted.name);
        for declaration_id in &entry.params.params[first_default + 1..] {
            let declaration = ast.generic_param(*declaration_id);
            if declaration.default.is_some() {
                continue;
            }
            let later_name = self.interner.resolve(declaration.name);
            let later_span = declaration.name_span;
            self.error(
                codes::E3119,
                default_span,
                format!(
                    "the parameter `{default_name}` has a default, but `{later_name}` does not"
                ),
            )
            .secondary(later_span, "this parameter has no default")
            .help(format!(
                "defaults must be trailing: give every parameter after `{default_name}` a \
                 default, or move `{later_name}` before it"
            ))
            .emit();
            return;
        }
    }

    /// Resolves one declared default, lowering it on first use.
    ///
    /// Returns `None` when the declaration has no default at this position.
    /// An invalid default is stored as the error type, so uses stop cascading
    /// while the declaration keeps a complete argument list.
    pub(super) fn ensure_generic_default(&mut self, owner: DefId, position: usize) -> Option<TyId> {
        let generics = self.hir.generics(owner)?;
        let offset = usize::from(generics.params.first().is_some_and(|param| param.is_self));
        let index = offset + position;
        if let Some(default) = generics.params.get(index)?.default {
            return Some(default);
        }
        let declaration = self.default_decls.get(&(owner, position)).copied()?;
        let key = (owner, position);
        let span = self.files[declaration.file].ast.ty(declaration.ty).span;

        if let Some(start) = self.default_stack.iter().position(|entry| *entry == key) {
            let current = self.describe_default(key);
            let mut path: Vec<String> = self.default_stack[start..]
                .iter()
                .map(|entry| self.describe_default(*entry))
                .collect();
            path.push(current.clone());
            self.error(
                codes::E3119,
                span,
                format!("the default type argument for {current} expands recursively"),
            )
            .help(format!("the expansion cycle is {}", path.join(" -> ")))
            .emit();
            let error = self.hir.ty_ctxt_mut().error_ty();
            self.hir
                .ty_ctxt_mut()
                .set_generic_default(owner, index, error);
            return Some(error);
        }

        self.default_stack.push(key);
        let previous_file = self.current_file;
        self.enter_file(declaration.file);
        let levels = self.push_generic_scope(owner);
        let lowered = self.lower_type(declaration.ty);
        self.pop_generic_scope(levels);
        self.enter_file(previous_file);
        self.default_stack.pop();

        if let Some(offender) = self.default_forward_reference(owner, index, lowered) {
            let current = self.interner.resolve(generics.params[index].name);
            self.error(
                codes::E3119,
                span,
                format!(
                    "the default for `{current}` mentions `{offender}`, which is not declared \
                     before it"
                ),
            )
            .help(
                "use a parameter declared earlier in the same declaration; a trait default may \
                 also use `Self`",
            )
            .emit();
            let error = self.hir.ty_ctxt_mut().error_ty();
            self.hir
                .ty_ctxt_mut()
                .set_generic_default(owner, index, error);
            return Some(error);
        }

        self.hir
            .ty_ctxt_mut()
            .set_generic_default(owner, index, lowered);
        Some(lowered)
    }

    /// Returns the first parameter in `ty` that the default may not mention.
    ///
    /// A default may mention earlier parameters of the same declaration and,
    /// in a trait, the implicit `Self` parameter.
    fn default_forward_reference(&self, owner: DefId, index: usize, ty: TyId) -> Option<String> {
        let generics = self.hir.generics(owner)?;
        let current = generics.params.get(index)?.index;
        let self_param = generics
            .params
            .iter()
            .find(|param| param.is_self)
            .map(|param| param.param);
        for param in self.hir.ty_ctxt().free_params(ty) {
            if Some(param) == self_param {
                continue;
            }
            let data = self.hir.ty_ctxt().param_data(param);
            if data.owner == owner && data.index < current {
                continue;
            }
            return Some(self.interner.resolve(data.name).to_owned());
        }
        None
    }

    /// Describes one declaration and parameter for a cycle path.
    fn describe_default(&self, (owner, position): (DefId, usize)) -> String {
        let owner_name = self.hir.definitions().name(owner);
        let parameter = self.hir.generics(owner).and_then(|generics| {
            let offset = usize::from(generics.params.first().is_some_and(|param| param.is_self));
            generics
                .params
                .get(offset + position)
                .map(|param| param.name)
        });
        match parameter {
            Some(name) => format!(
                "`{}::{}`",
                self.interner.resolve(owner_name),
                self.interner.resolve(name)
            ),
            None => format!("`{}`", self.interner.resolve(owner_name)),
        }
    }

    fn lower_owner_bounds(&mut self, pending: &super::PendingBounds) {
        let owner = pending.owner;
        let previous_file = self.current_file;
        self.enter_file(pending.file);
        let levels = self.push_generic_scope(owner);
        let saved = self.self_ty;

        let Some(mut generics) = self.hir.generics(owner) else {
            self.pop_generic_scope(levels);
            self.enter_file(previous_file);
            return;
        };
        if let Some(self_ty) = pending.self_ty {
            self.self_ty = Some(self_ty);
        }

        let offset = usize::from(generics.params.first().is_some_and(|param| param.is_self));
        let mut relaxed_spans: FxHashMap<ParamTyId, Span> = FxHashMap::default();
        for (position, declaration_id) in pending.params.params.iter().enumerate() {
            let bounds = self.ast.generic_param(*declaration_id).bounds.clone();
            let parameter = &generics.params[offset + position];
            let target = self.hir.ty_ctxt().param_ty(parameter.param);
            self.record_relaxed_bounds(target, &bounds, &mut relaxed_spans);
            let lowered = self.lower_bound_ids(target, &bounds, true);
            merge_bounds(&mut generics.params[offset + position].bounds, lowered);
        }

        // Supertraits are bounds on the implicit `Self` parameter, so they go
        // through the same environment as inline and where-clause bounds.
        if let Some(position) = generics.params.iter().position(|param| param.is_self) {
            let target = self.hir.ty_ctxt().param_ty(generics.params[position].param);
            let mut lowered = Vec::with_capacity(pending.supertraits.len());
            for path in &pending.supertraits {
                if let Some(bound) = self.lower_trait_bound(target, path)
                    && !lowered.contains(&bound)
                {
                    lowered.push(bound);
                }
            }
            merge_bounds(&mut generics.params[position].bounds, lowered);
        }

        let mut extra: FxHashMap<ParamTyId, Vec<Bound>> = FxHashMap::default();
        let mut env = ParamEnv::new();
        for predicate in &pending.where_clause.predicates {
            let target = self.lower_type(predicate.ty);
            let TyKind::Param(param) = self.hir.ty_ctxt().kind(target) else {
                if !matches!(self.hir.ty_ctxt().kind(target), TyKind::Error) {
                    if self.has_relaxed_bound(&predicate.bounds) {
                        self.error(
                            codes::E2099,
                            predicate.span,
                            "`?Sized` is only allowed on a generic type parameter",
                        )
                        .help("move the relaxation to the parameter declaration, such as `<T: ?Sized>`")
                        .emit();
                    } else {
                        self.error(
                            codes::E2062,
                            predicate.span,
                            "a where clause may only constrain a type parameter",
                        )
                        .help("move the bound to a type parameter, or remove the predicate")
                        .emit();
                    }
                    let _ = self.lower_bound_ids(target, &predicate.bounds, false);
                }
                continue;
            };
            let is_self = generics
                .params
                .iter()
                .any(|parameter| parameter.is_self && parameter.param == param);
            if is_self && self.has_relaxed_bound(&predicate.bounds) {
                self.error(
                    codes::E2099,
                    predicate.span,
                    "`?Sized` on `Self` is not supported in this item",
                )
                .help("relax the generic parameter that stores the value, or keep `Self` sized")
                .emit();
            }
            self.record_relaxed_bounds(target, &predicate.bounds, &mut relaxed_spans);
            let lowered = self.lower_bound_ids(target, &predicate.bounds, !is_self);
            merge_bounds(extra.entry(param).or_default(), lowered);
        }

        for parameter in &mut generics.params {
            if let Some(bounds) = extra.remove(&parameter.param) {
                merge_bounds(&mut parameter.bounds, bounds);
            }
        }
        if !extra.is_empty() {
            for parameter in &generics.params {
                if let Some(bounds) = extra.remove(&parameter.param) {
                    env.insert(parameter.param, bounds);
                }
            }
        }
        for parameter in &generics.params {
            let sizedness = if parameter.is_self {
                Sizedness::Sized
            } else {
                final_sizedness(&parameter.bounds)
            };
            self.hir
                .ty_ctxt_mut()
                .set_param_sizedness(parameter.param, sizedness);
        }
        self.validate_function_trait_results(owner, &generics);
        self.hir.ty_ctxt_mut().insert_generics(generics);

        for parameter in self.hir.ty_ctxt().flattened_generics(owner) {
            let mut merged = Vec::new();
            merge_bounds(&mut merged, parameter.bounds.clone());
            if let Some(bounds) = extra.remove(&parameter.param) {
                merge_bounds(&mut merged, bounds);
            }
            let mut local = Vec::new();
            merge_bounds(&mut local, env.bounds(parameter.param).to_vec());
            merge_bounds(&mut merged, local);
            if !merged.is_empty() {
                env.insert(parameter.param, merged);
            }
        }
        self.hir.ty_ctxt_mut().set_param_env(owner, env);

        self.self_ty = saved;
        self.pop_generic_scope(levels);
        self.enter_file(previous_file);
    }

    fn lower_bound_ids(
        &mut self,
        target: TyId,
        ids: &[seal_ast::BoundId],
        allow_relaxed: bool,
    ) -> Vec<Bound> {
        let mut bounds = Vec::new();
        let mut seen = FxHashSet::default();
        for &id in ids {
            if let Some(bound) = self.lower_bound(target, id, allow_relaxed) {
                if seen.insert(bound) {
                    bounds.push(bound);
                }
            }
        }
        bounds
    }

    fn lower_bound(
        &mut self,
        target: TyId,
        id: seal_ast::BoundId,
        allow_relaxed: bool,
    ) -> Option<Bound> {
        match self.ast.bound(id).kind.clone() {
            BoundKind::Copy => Some(Bound::Copy),
            BoundKind::Sized { relaxed } => {
                if relaxed && !allow_relaxed {
                    return None;
                }
                Some(Bound::Sized { relaxed })
            }
            BoundKind::Trait(path) => self.lower_trait_bound(target, &path),
        }
    }

    /// Reports duplicate `?Sized` bounds across inline and `where` positions.
    ///
    /// The parser catches duplicates inside one bound list. This pass catches a
    /// relaxation written once inline and again in a `where` predicate, which is
    /// the case that reaches lowering as two independent lists.
    fn record_relaxed_bounds(
        &mut self,
        target: TyId,
        bounds: &[seal_ast::BoundId],
        seen: &mut FxHashMap<ParamTyId, Span>,
    ) {
        let TyKind::Param(param) = self.hir.ty_ctxt().kind(target) else {
            return;
        };
        for &id in bounds {
            let bound = self.ast.bound(id);
            if !matches!(bound.kind, BoundKind::Sized { relaxed: true }) {
                continue;
            }
            if let Some(first) = seen.insert(param, bound.span) {
                self.error(
                    codes::E2098,
                    bound.span,
                    "the `?Sized` relaxation is written more than once",
                )
                .secondary(first, "first written here")
                .help("keep one `?Sized` bound")
                .emit();
            }
        }
    }

    fn has_relaxed_bound(&self, bounds: &[seal_ast::BoundId]) -> bool {
        bounds
            .iter()
            .any(|id| matches!(self.ast.bound(*id).kind, BoundKind::Sized { relaxed: true }))
    }

    /// Rechecks function-trait results after every parameter has its final
    /// sizedness. The result type is returned by value, so a relaxed parameter
    /// is not a valid result even though it is valid behind a pointer.
    fn validate_function_trait_results(&mut self, owner: DefId, generics: &Generics) {
        let span = self.hir.definitions().get(owner).span;
        for parameter in &generics.params {
            for bound in &parameter.bounds {
                let Bound::Trait(trait_ref) = bound else {
                    continue;
                };
                if self.hir.fn_trait_kind(trait_ref.trait_def).is_none() {
                    continue;
                }
                let args = self.hir.ty_ctxt().substs_args(trait_ref.args);
                let Some(output) = args.get(1).copied() else {
                    continue;
                };
                if self.hir.ty_ctxt().is_sized(output)
                    || matches!(self.hir.ty_ctxt().kind(output), TyKind::Error)
                {
                    continue;
                }
                let name = self.hir.fn_trait_kind(trait_ref.trait_def);
                let name = name.map_or("function trait", |kind| kind.as_str());
                let display = self.display_ty(output);
                self.error(
                    codes::E3096,
                    span,
                    format!("the result `{display}` of `{name}` must be sized"),
                )
                .help("return the value behind a pointer, or use a sized result type")
                .emit();
            }
        }
    }

    fn lower_trait_bound(&mut self, target: TyId, path: &TraitPath) -> Option<Bound> {
        let (trait_def, args) = self.lower_bound_trait_path(path, Some(target))?;
        if self.hir.is_drop_trait(trait_def) {
            let name = self.interner.resolve(path.name);
            self.error(
                codes::E3064,
                path.name_span,
                format!("`{name}` cannot be used as a trait bound"),
            )
            .help(
                "implement `Drop` for the concrete type instead; the destructor runs automatically when a value goes out of scope",
            )
            .emit();
            return None;
        }
        Some(Bound::Trait(TraitRef::new(trait_def, target, args)))
    }

    /// Lowers a trait path used in a bound, supertrait, impl header, or object.
    ///
    /// `self_ty` is the concrete self type for a bound or impl header. `None`
    /// means a trait object is being built, where the implicit `Self` has no
    /// concrete value: a default that mentions `Self` cannot be expanded and is
    /// rejected, asking for the argument explicitly.
    pub(super) fn lower_bound_trait_path(
        &mut self,
        path: &TraitPath,
        self_ty: Option<TyId>,
    ) -> Option<(DefId, seal_ty::SubstsId)> {
        let Some(trait_def) = self.trait_def(path.name, path.name_span) else {
            let name = self.interner.resolve(path.name);
            if self.type_exists(path.name) || self.value_exists(path.name) {
                self.error(
                    codes::E2060,
                    path.name_span,
                    format!("`{name}` is not a trait"),
                )
                .help("declare the requirement as a trait, then implement it")
                .emit();
            } else {
                self.error(
                    codes::E2057,
                    path.name_span,
                    format!("cannot find trait `{name}` in this scope"),
                )
                .help("declare the trait, or check its spelling")
                .emit();
            }
            if let Some(args) = &path.args {
                for argument in &args.args {
                    let _ = self.lower_type_inner(*argument, true, false);
                }
            }
            return None;
        };
        self.warn_deprecated(trait_def, path.name_span);
        if let Some(kind) = self.hir.fn_trait_kind(trait_def) {
            return self
                .lower_fn_trait_arguments(kind, path)
                .map(|args| (trait_def, args));
        }
        let generics = self.hir.generics(trait_def);
        let self_param = generics.as_ref().and_then(|generics| {
            generics
                .params
                .first()
                .filter(|param| param.is_self)
                .map(|param| param.param)
        });
        let Some(self_param) = self_param else {
            let expected = generics.as_ref().map_or(0, |generics| generics.len());
            let args =
                self.lower_type_arguments(path.args.as_ref(), expected, true, path.name_span)?;
            return Some((trait_def, args));
        };
        let (prefix, placeholder) = match self_ty {
            Some(self_ty) => (vec![self_ty], false),
            None => (vec![self.hir.ty_ctxt().param_ty(self_param)], true),
        };
        let args = self.complete_type_arguments(
            trait_def,
            &prefix,
            path.args.as_ref(),
            true,
            path.name_span,
        )?;

        if placeholder {
            let explicit = path.args.as_ref().map_or(0, |args| args.args.len());
            let arguments = self.hir.ty_ctxt().substs_args(args);
            for argument in arguments.iter().skip(explicit) {
                if self
                    .hir
                    .ty_ctxt()
                    .free_params(*argument)
                    .contains(&self_param)
                {
                    let name = self.interner.resolve(path.name);
                    self.error(
                        codes::E3119,
                        path.name_span,
                        format!(
                            "the trait object `dyn {name}` needs every defaulted argument \
                             explicitly when its default mentions `Self`"
                        ),
                    )
                    .help("write the trait argument explicitly, as in `dyn Trait<Type>`")
                    .emit();
                    return None;
                }
            }
        }
        Some((trait_def, args))
    }

    /// Lowers and validates the two arguments of a function trait.
    ///
    /// The sugar always supplies a tuple of parameter types and a result type.
    /// The explicit spelling has to follow the same shape: the first argument
    /// must be a tuple (or `()`), and the result must be `Sized`.
    fn lower_fn_trait_arguments(
        &mut self,
        kind: seal_ty::ClosureKind,
        path: &TraitPath,
    ) -> Option<seal_ty::SubstsId> {
        let name = kind.as_str();
        let Some(args) = &path.args else {
            self.error(
                codes::E3096,
                path.name_span,
                format!("the function trait `{name}` needs argument and result types"),
            )
            .help(format!("write the bound as `{name}(A, B) -> R`"))
            .emit();
            return None;
        };
        if args.args.len() != 2 {
            self.error(
                codes::E3096,
                args.span,
                format!(
                    "the function trait `{name}` takes two type arguments, a tuple of parameters and a result, but {} were supplied",
                    args.args.len()
                ),
            )
            .help(format!("write the bound as `{name}(A, B) -> R`"))
            .emit();
            for argument in &args.args {
                let _ = self.lower_type_inner(*argument, true, false);
            }
            return None;
        }
        let lowered: Vec<TyId> = args
            .args
            .iter()
            .map(|argument| self.lower_type_inner(*argument, true, false))
            .collect();
        let parameters = lowered[0];
        if !matches!(
            self.hir.ty_ctxt().kind(parameters),
            TyKind::Tuple(_) | TyKind::Unit
        ) {
            let display = self.display_ty(parameters);
            self.error(
                codes::E3096,
                args.span,
                format!(
                    "the first argument of `{name}` must be a tuple of parameter types, found `{display}`"
                ),
            )
            .help(format!("write the bound as `{name}(A, B) -> R`, or remove the bound"))
            .emit();
            return None;
        }
        Some(self.hir.ty_ctxt().substs(&lowered))
    }

    /// Builds the semantic declaration of every trait from its lowered bounds
    /// and method signatures.
    ///
    /// Trait signatures keep `Self` as the trait's first parameter. A concrete
    /// type is substituted only when an implementation is validated.
    pub(super) fn build_trait_definitions(&mut self) {
        let traits = self.trait_items.clone();
        for (item, trait_def) in traits {
            self.enter_file(item.file);
            let Some(generics) = self.hir.generics(trait_def) else {
                continue;
            };
            let Some(order) = self.trait_method_order.get(&trait_def).cloned() else {
                continue;
            };
            let name = self.hir.definitions().name(trait_def);
            let mut methods = Vec::new();
            for method_name in order {
                let Some(raw) = self.trait_methods.get(&(trait_def, method_name)).cloned() else {
                    continue;
                };
                let levels = self.push_generic_scope(raw.def);
                let params = raw
                    .params
                    .iter()
                    .map(|(ty, _)| self.lower_type(*ty))
                    .collect();
                let ret = match raw.ret {
                    Some(ty) => self.lower_type(ty),
                    None => self.hir.ty_ctxt().unit_ty(),
                };
                self.pop_generic_scope(levels);
                let method_generics = self
                    .hir
                    .generics(raw.def)
                    .unwrap_or_else(|| Generics::new(raw.def, Some(trait_def), Vec::new()));
                let receiver = raw.receiver.map(|receiver| seal_ty::TraitMethodReceiver {
                    reference: match receiver {
                        crate::ReceiverKind::Value => None,
                        crate::ReceiverKind::Shared => Some(seal_ty::RefKind::Shared),
                        crate::ReceiverKind::Exclusive => Some(seal_ty::RefKind::Exclusive),
                    },
                });
                methods.push(
                    seal_ty::TraitMethodDef::new(
                        raw.def,
                        raw.name,
                        seal_ty::GenericSignature::new(params, ret),
                        method_generics,
                        receiver,
                    )
                    .with_body(raw.body.is_some())
                    .with_unsafe(raw.is_unsafe),
                );
            }

            let self_param = generics
                .params
                .iter()
                .find(|parameter| parameter.is_self)
                .map(|parameter| parameter.param);
            let method_defs: Vec<seal_def::DefId> = methods
                .iter()
                .filter(|method| {
                    self.trait_methods
                        .get(&(trait_def, method.name))
                        .is_some_and(|raw| raw.body.is_some())
                })
                .map(|method| method.def)
                .collect();
            let trait_arguments: Vec<seal_ty::TyId> = generics
                .params
                .iter()
                .filter(|parameter| !parameter.is_self)
                .map(|parameter| self.hir.ty_ctxt().param_ty(parameter.param))
                .collect();
            let mut supertraits = Vec::new();
            if let Some(self_param) = self_param {
                for bound in self.hir.param_env(trait_def).bounds(self_param) {
                    if let Bound::Trait(trait_ref) = bound {
                        if !supertraits.contains(trait_ref) {
                            supertraits.push(*trait_ref);
                        }
                    }
                }
            }
            self.hir
                .ty_ctxt_mut()
                .insert_trait_def(seal_ty::TraitDef::new(
                    trait_def,
                    name,
                    generics,
                    supertraits,
                    methods,
                ));

            // A default body may call any method of its own trait through
            // `self`. The implicit `Self: Trait` bound is visible while
            // checking that body, but it is not a declared bound: keeping it
            // out of `Generics` leaves coherence, object safety, and the
            // trait's own supertrait list unchanged.
            if let Some(self_param) = self_param {
                let self_ty = self.hir.ty_ctxt().param_ty(self_param);
                let trait_ref = seal_ty::TraitRef::new(
                    trait_def,
                    self_ty,
                    self.hir.ty_ctxt().substs(&trait_arguments),
                );
                for method in method_defs {
                    let mut env = self.hir.param_env(method);
                    let already = env.bounds(self_param).iter().any(|bound| {
                        matches!(bound, Bound::Trait(existing) if existing.trait_def == trait_def && existing.self_ty == self_ty)
                    });
                    if !already {
                        env.insert(self_param, vec![Bound::Trait(trait_ref)]);
                        self.hir.ty_ctxt_mut().set_param_env(method, env);
                    }
                }
            }
        }
    }

    /// Enters the generic scopes of `owner` and every parent.
    ///
    /// Returns the number of ribs pushed so the caller can pop the same count.
    pub(super) fn push_generic_scope(&mut self, owner: DefId) -> usize {
        let mut chain = Vec::new();
        let mut current = Some(owner);
        while let Some(def) = current {
            let Some(generics) = self.hir.generics(def) else {
                break;
            };
            current = generics.parent;
            chain.push(generics);
        }
        chain.reverse();
        let count = chain.len();
        for generics in chain {
            self.generic_scopes.push(&generics.params);
        }
        count
    }

    pub(super) fn pop_generic_scope(&mut self, levels: usize) {
        for _ in 0..levels {
            self.generic_scopes.pop();
        }
    }

    pub(super) fn generic_scope_param(&self, name: Symbol) -> Option<ParamTyId> {
        self.generic_scopes.lookup(name)
    }

    pub(super) fn generic_parameter_declared_somewhere(&self, name: Symbol) -> Option<Span> {
        self.generic_param_names.get(&name).copied()
    }

    /// Lowers an explicit type-argument list.
    ///
    /// Returns `None` when the list is omitted or malformed; type annotations
    /// require a complete list because there is no expression to infer from.
    pub(super) fn lower_type_arguments(
        &mut self,
        args: Option<&GenericArgs>,
        expected: usize,
        unknown_parameter: bool,
        span: Span,
    ) -> Option<seal_ty::SubstsId> {
        let Some(args) = args else {
            if expected == 0 {
                return Some(self.hir.ty_ctxt().empty_substs());
            }
            self.error(
                codes::E2052,
                span,
                format!("expected {expected} type argument(s), but none were supplied"),
            )
            .help("supply exactly one argument per declared parameter")
            .emit();
            return None;
        };
        if args.args.len() != expected {
            self.report_argument_count(args, expected);
            for argument in &args.args {
                let _ = self.lower_type_inner(*argument, unknown_parameter, true);
            }
            return None;
        }
        // A type argument is not laid out where it is named: the declaration
        // decides whether the argument is stored, and a relaxed parameter keeps
        // it behind a pointer. An opaque type or C signature is therefore
        // allowed here, and monomorphization rejects a safe reference to it.
        let lowered: Vec<TyId> = args
            .args
            .iter()
            .map(|argument| self.lower_type_inner(*argument, unknown_parameter, true))
            .collect();
        Some(self.hir.ty_ctxt().substs(&lowered))
    }

    /// Lowers a type-position argument list, filling trailing defaults.
    ///
    /// `prefix` holds the arguments that precede the owner's written parameters:
    /// one self type for a trait reference, empty for an aggregate, union, or
    /// type alias. The returned substitution covers only the written parameters,
    /// so a caller can keep the existing complete-`Substs` invariant.
    pub(super) fn complete_type_arguments(
        &mut self,
        owner: DefId,
        prefix: &[TyId],
        args: Option<&GenericArgs>,
        unknown_parameter: bool,
        span: Span,
    ) -> Option<seal_ty::SubstsId> {
        let Some(generics) = self.hir.generics(owner) else {
            if let Some(args) = args {
                self.report_argument_count(args, 0);
                for argument in &args.args {
                    let _ = self.lower_type_inner(*argument, unknown_parameter, true);
                }
            }
            return Some(self.hir.ty_ctxt().empty_substs());
        };

        // A default may name a type whose own defaults have not been lowered
        // yet. Resolve them before reading the parameter list.
        for position in 0..generics.explicit_params().len() {
            let _ = self.ensure_generic_default(owner, position);
        }
        let generics = self.hir.generics(owner)?;
        let own = generics.explicit_params();
        let explicit = args.map_or(&[][..], |args| args.args.as_slice());

        if explicit.len() > own.len() {
            if let Some(args) = args {
                if own.is_empty() {
                    self.report_argument_count(args, 0);
                } else {
                    self.report_too_many_arguments(args, own.len());
                }
                for argument in explicit {
                    let _ = self.lower_type_inner(*argument, unknown_parameter, true);
                }
            }
            return None;
        }

        let mut resolved: Vec<TyId> = prefix.to_vec();
        for (position, parameter) in own.iter().enumerate() {
            if let Some(argument) = explicit.get(position) {
                resolved.push(self.lower_type_inner(*argument, unknown_parameter, true));
                continue;
            }
            let Some(default) = parameter.default else {
                let name = self.interner.resolve(parameter.name);
                self.error(
                    codes::E2052,
                    span,
                    format!(
                        "expected {} type argument(s), but {} were supplied",
                        own.len(),
                        explicit.len()
                    ),
                )
                .help(format!(
                    "`{name}` has no default; supply its type argument, or give it a default in \
                     the declaration"
                ))
                .emit();
                return None;
            };
            let previous = self.hir.ty_ctxt().substs(&resolved);
            let filled = self.hir.ty_ctxt().substitute(default, previous);
            resolved.push(filled);
        }
        Some(self.hir.ty_ctxt().substs(&resolved[prefix.len()..]))
    }

    /// Reports more type arguments than a declaration accepts.
    fn report_too_many_arguments(&mut self, args: &GenericArgs, expected: usize) {
        self.error(
            codes::E2052,
            args.span,
            format!(
                "expected {expected} type argument(s), but {} were supplied",
                args.args.len()
            ),
        )
        .help("trailing parameters with a default may be omitted; remove the extra arguments")
        .emit();
    }

    /// Lowers an expression turbofish, filling trailing defaults.
    ///
    /// `None` means the expression wrote no turbofish: omitted arguments stay
    /// available for inference, exactly as before. A written partial list is
    /// completed here, so inference never receives a partial substitution.
    pub(super) fn complete_expr_arguments(
        &mut self,
        owner: DefId,
        args: Option<&GenericArgs>,
        span: Span,
    ) -> Option<seal_ty::SubstsId> {
        let args = args?;
        self.complete_type_arguments(owner, &[], Some(args), false, span)
    }

    /// Lowers an expression's explicit type-argument list.
    ///
    /// Omitted arguments remain `None` so type checking can infer them.
    pub(super) fn lower_expr_arguments(
        &mut self,
        args: Option<&GenericArgs>,
        expected: usize,
    ) -> Option<seal_ty::SubstsId> {
        let args = args?;
        let valid = args.args.len() == expected;
        if !valid {
            self.report_argument_count(args, expected);
        }
        let lowered: Vec<TyId> = args
            .args
            .iter()
            .map(|argument| self.lower_type_inner(*argument, false, true))
            .collect();
        valid.then(|| self.hir.ty_ctxt().substs(&lowered))
    }

    fn report_argument_count(&mut self, args: &GenericArgs, expected: usize) {
        if expected == 0 {
            self.error(
                codes::E2053,
                args.span,
                format!(
                    "this declaration is not generic, but {} type argument(s) were supplied",
                    args.args.len()
                ),
            )
            .help("remove the type argument list")
            .emit();
        } else {
            self.error(
                codes::E2052,
                args.span,
                format!(
                    "expected {expected} type argument(s), but {} were supplied",
                    args.args.len()
                ),
            )
            .help("supply exactly one argument per declared parameter")
            .emit();
        }
    }
}

fn merge_bounds(existing: &mut Vec<Bound>, additional: Vec<Bound>) {
    for bound in additional {
        if !existing.contains(&bound) {
            existing.push(bound);
        }
    }
}

/// Computes the single sizedness answer after every bound is known.
///
/// Explicit `Sized` and `Copy` are stronger than `?Sized`, independent of the
/// order they were written in. A parameter with no sizedness bound keeps the
/// implicit `Sized` default.
fn final_sizedness(bounds: &[Bound]) -> Sizedness {
    let mut relaxed = false;
    for bound in bounds {
        match bound {
            Bound::Copy | Bound::Sized { relaxed: false } => return Sizedness::Sized,
            Bound::Sized { relaxed: true } => relaxed = true,
            Bound::Trait(_) => {}
        }
    }
    if relaxed {
        Sizedness::MaybeUnsized
    } else {
        Sizedness::Sized
    }
}
