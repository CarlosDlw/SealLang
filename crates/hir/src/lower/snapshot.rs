//! Owned header snapshots and body lowering against a frozen header.
//!
//! A [`HeaderSnapshot`] is the header phase of one package plan with every
//! source tree and compiler context shared behind an [`Arc`], the HIR owned by
//! value, and no live host or query sink. It outlives the call that built it and
//! can be cached; each [`HeaderSnapshot::lower_body_from_header`] call clones
//! the image into a local pass, installs the caller's host and diagnostics, and
//! lowers one owner without repeating the header.

use std::rc::Rc;
use std::sync::Arc;

use seal_diagnostics::DiagCtxt;
use seal_span::FileId;

use super::headers::BodyRequest;
use super::*;
use crate::MacroHost;

/// One body lowered against a frozen header.
pub struct LoweredBody {
    /// The header image with the requested body present.
    pub hir: Hir,
    /// The lowered body's id in `hir`.
    pub body: crate::BodyId,
    /// The definition that owns the body.
    pub owner: DefId,
}

/// The header phase of one package plan, without any live borrows.
///
/// The snapshot is not shared across threads because the HIR's type arenas use
/// single-threaded interior mutability; a cache stores it behind a mutex and
/// clones the image into each body-lowering call.
#[derive(Clone)]
pub struct HeaderSnapshot {
    state: SnapshotState,
    requests: Vec<BodyRequest>,
    request_index: FxHashMap<DefId, usize>,
}

/// Every field of a lowering pass that survives the header phase.
///
/// The diagnostics context, the query sink, the expansion host, and the HIR
/// handle are either caller-scoped or shared pointers; the snapshot stores the
/// HIR by value so the value is [`Send`] and owns its declarations.
#[derive(Clone)]
struct SnapshotState {
    files: Vec<AstUnit<'static>>,
    expanded_item_calls: FxHashSet<(usize, ItemId)>,
    has_item_calls: bool,
    has_extern_items: bool,
    has_impls: bool,
    item_call_expansions: FxHashMap<(usize, ItemId), ItemExpansion>,
    generated_item_tokens: FxHashMap<(usize, ItemId), Vec<seal_lexer::Token>>,
    graph: crate::module::ModuleGraph,
    lowered_types: FxHashSet<DefId>,
    collected_impls: FxHashSet<(usize, ItemId)>,
    validated_copy_impls: FxHashSet<DefId>,
    validated_drop_impls: FxHashSet<DefId>,
    collected_externs: FxHashSet<(usize, ItemId)>,
    deferred_item_calls: bool,
    defer_host_item_calls: bool,
    expanding_item_calls: bool,
    deferred_header_calls: FxHashSet<(usize, ItemId)>,
    supermacro_ctx: SyntaxContextId,
    ast: ast_ref::AstRef<'static>,
    current_unit: usize,
    current_file: usize,
    current_module: ModuleId,
    current_package: PackageId,
    current_instance: PackageInstanceId,
    interner: ContextRef<'static, Interner>,
    hir: Hir,
    imports: Vec<ImportTable>,
    used_imports: RefCell<Vec<FxHashSet<Symbol>>>,
    const_expr_used_params: RefCell<Option<FxHashSet<DefId>>>,
    marked_imports: FxHashMap<SyntaxContextId, ImportTable>,
    marked_used_imports: RefCell<FxHashMap<SyntaxContextId, FxHashSet<Symbol>>>,
    macro_group: FxHashMap<(usize, Symbol), DefId>,
    self_macro: Option<DefId>,
    fragment_scope: Option<FragmentScope>,
    macro_definitions: Vec<(crate::MacroDefId, ItemRef, DefId)>,
    compiling_definitions: Vec<DefId>,
    generated_reexports: Vec<reexports::Pending>,
    used_globs: RefCell<Vec<FxHashSet<usize>>>,
    marked_used_globs: RefCell<FxHashMap<SyntaxContextId, FxHashSet<usize>>>,
    marked_glob_ambiguous: RefCell<FxHashMap<SyntaxContextId, FxHashSet<Symbol>>>,
    reported_marked_glob_ambiguities: RefCell<FxHashSet<(SyntaxContextId, Symbol, Span)>>,
    glob_ambiguous: RefCell<Vec<FxHashSet<Symbol>>>,
    reported_glob_ambiguities: RefCell<FxHashSet<(usize, Symbol, Span)>>,
    scopes: scope::Scopes,
    expander: seal_expand::Expander<'static>,
    expansion_traces: Vec<seal_expand::TraceId>,
    expansion_callers: Vec<ModuleId>,
    expansion_call_sites: Vec<Span>,
    expansion_stack: Vec<(DefId, seal_hash::Fingerprint)>,
    expansion_budget: Option<seal_expand::Budget>,
    body_frames: Vec<Body>,
    deferred_bodies: Vec<Body>,
    module_scopes: FxHashMap<ModuleId, ModuleScope>,
    marked_names: FxHashMap<(ModuleId, Symbol, Namespace), Vec<(SyntaxContextId, DefId)>>,
    builtin_types: FxHashMap<Symbol, DefId>,
    builtin_traits: FxHashMap<Symbol, DefId>,
    function_item_of: FxHashMap<DefId, ItemRef>,
    function_items: Vec<(ItemRef, DefId)>,
    type_alias_items: Vec<(ItemRef, DefId)>,
    type_alias_decl: FxHashMap<DefId, ItemRef>,
    type_alias_stack: Vec<DefId>,
    value_items: Vec<(ItemRef, DefId)>,
    extern_function_items: Vec<(ItemRef, DefId)>,
    extern_static_items: Vec<(ItemRef, DefId)>,
    struct_items: Vec<(ItemRef, DefId)>,
    union_items: Vec<(ItemRef, DefId)>,
    opaque_items: Vec<(ItemRef, DefId)>,
    enum_items: Vec<(ItemRef, DefId)>,
    trait_methods: FxHashMap<(DefId, Symbol), items::TraitMethodSig>,
    trait_method_order: FxHashMap<DefId, Vec<Symbol>>,
    trait_assoc_types: FxHashMap<DefId, Vec<Symbol>>,
    trait_assoc_defs: FxHashMap<(DefId, Symbol), DefId>,
    trait_assoc_items: FxHashMap<(DefId, Symbol), ItemRef>,
    assoc_const_items: Vec<(ItemRef, DefId)>,
    pending_assoc_defs: Vec<items::PendingImplAssoc>,
    current_impl_trait: Option<TraitRef>,
    suppress_projection_errors: bool,
    trait_items: Vec<(ItemRef, DefId)>,
    trait_method_items: Vec<(ItemRef, DefId)>,
    impl_items: Vec<(ItemRef, DefId)>,
    impl_self_tys: FxHashMap<DefId, TyId>,
    impl_self_ty_of_member: FxHashMap<DefId, TyId>,
    impl_trait_of_member: FxHashMap<DefId, TraitRef>,
    pending_trait_impls: Vec<items::PendingTraitImpl>,
    pending_bounds: Vec<PendingBounds>,
    pending_const_param_types: Vec<PendingConstParamType>,
    pending_defaults: Vec<PendingDefault>,
    default_decls: FxHashMap<(DefId, usize), DefaultDecl>,
    default_stack: Vec<(DefId, usize)>,
    generic_param_names: FxHashMap<Symbol, Span>,
    generic_scopes: GenericScopes,
    generic_owner_stack: Vec<DefId>,
    const_expr_cache: FxHashMap<(DefId, u32, String), DefId>,
    self_symbol: Symbol,
    self_ty: Option<TyId>,
    function: Option<DefId>,
    loop_depth: usize,
    item_attributes: FxHashMap<(usize, ItemId), Vec<Attribute>>,
    field_attributes: FxHashMap<(usize, FieldDeclId), Vec<Attribute>>,
    variant_attributes: FxHashMap<(usize, VariantDeclId), Vec<Attribute>>,
    pending_attributes: Vec<PendingAttribute>,
    attribute_passes: FxHashSet<(usize, ItemId)>,
    replaced_items: FxHashSet<(usize, ItemId)>,
    kept_items: FxHashSet<(usize, ItemId)>,
    has_attribute_candidates: bool,
    derive_groups: Vec<DeriveGroup>,
    derive_registered: FxHashSet<(usize, ItemId)>,
    used_helpers: FxHashSet<(DefId, Symbol)>,
    host_items: Vec<(ItemRef, DefId)>,
    invalid_supermacro_items: FxHashSet<(usize, ItemId)>,
    invalid_supermacros: FxHashSet<DefId>,
    macro_prelude: Option<ModuleId>,
    macro_chain: Vec<DefId>,
    closure_env: Vec<ClosureEnv>,
    capture: Option<CaptureContext>,
    ptr_regions: Vec<(Symbol, SyntaxContextId)>,
}

impl Lowering<'_> {
    /// Freezes this finished header pass into an owned snapshot.
    ///
    /// Returns `None` when the pass still borrows a tree, intern table, or
    /// expansion engine, or still holds a live host or query sink. The
    /// snapshot constructor always builds the pass from shared values, so a
    /// whole-plan facade is the only caller that can hit those refusals.
    pub(super) fn into_snapshot(
        mut self,
        requests: Vec<BodyRequest>,
        request_index: FxHashMap<DefId, usize>,
    ) -> Option<HeaderSnapshot> {
        if self.queue.has_host() || self.query_dcx.is_some() {
            return None;
        }
        self.clear_host();
        let Lowering {
            files,
            expanded_item_calls,
            has_item_calls,
            has_extern_items,
            has_impls,
            item_call_expansions,
            generated_item_tokens,
            graph,
            lowered_types,
            collected_impls,
            validated_copy_impls,
            validated_drop_impls,
            collected_externs,
            deferred_item_calls,
            defer_host_item_calls,
            expanding_item_calls,
            deferred_header_calls,
            supermacro_ctx,
            ast,
            current_unit,
            current_file,
            current_module,
            current_package,
            current_instance,
            dcx: _,
            interner,
            hir,
            query_dcx: _,
            imports,
            used_imports,
            const_expr_used_params,
            marked_imports,
            marked_used_imports,
            macro_group,
            self_macro,
            fragment_scope,
            queue: _,
            macro_definitions,
            compiling_definitions,
            generated_reexports,
            used_globs,
            marked_used_globs,
            marked_glob_ambiguous,
            reported_marked_glob_ambiguities,
            glob_ambiguous,
            reported_glob_ambiguities,
            scopes,
            expander,
            expansion_traces,
            expansion_callers,
            expansion_call_sites,
            expansion_stack,
            expansion_budget,
            body_frames,
            deferred_bodies,
            module_scopes,
            marked_names,
            builtin_types,
            builtin_traits,
            function_item_of,
            function_items,
            type_alias_items,
            type_alias_decl,
            type_alias_stack,
            value_items,
            extern_function_items,
            extern_static_items,
            struct_items,
            union_items,
            opaque_items,
            enum_items,
            trait_methods,
            trait_method_order,
            trait_assoc_types,
            trait_assoc_defs,
            trait_assoc_items,
            assoc_const_items,
            pending_assoc_defs,
            current_impl_trait,
            suppress_projection_errors,
            trait_items,
            trait_method_items,
            impl_items,
            impl_self_tys,
            impl_self_ty_of_member,
            impl_trait_of_member,
            pending_trait_impls,
            pending_bounds,
            pending_const_param_types,
            pending_defaults,
            default_decls,
            default_stack,
            generic_param_names,
            generic_scopes,
            generic_owner_stack,
            const_expr_cache,
            self_symbol,
            self_ty,
            function,
            loop_depth,
            item_attributes,
            field_attributes,
            variant_attributes,
            pending_attributes,
            attribute_passes,
            replaced_items,
            kept_items,
            has_attribute_candidates,
            derive_groups,
            derive_registered,
            used_helpers,
            host_items,
            invalid_supermacro_items,
            invalid_supermacros,
            macro_prelude,
            macro_chain,
            plan_compiled: _,
            plan_pending: _,
            closure_env,
            capture,
            ptr_regions,
        } = self;
        let files = files
            .into_iter()
            .map(AstUnit::into_owned)
            .collect::<Option<Vec<_>>>()?;
        let ast = ast.into_owned()?;
        let interner = interner.into_owned()?;
        let expander = expander.into_owned()?;
        let hir = Rc::try_unwrap(hir).ok()?;
        Some(HeaderSnapshot {
            state: SnapshotState {
                files,
                expanded_item_calls,
                has_item_calls,
                has_extern_items,
                has_impls,
                item_call_expansions,
                generated_item_tokens,
                graph,
                lowered_types,
                collected_impls,
                validated_copy_impls,
                validated_drop_impls,
                collected_externs,
                deferred_item_calls,
                defer_host_item_calls,
                expanding_item_calls,
                deferred_header_calls,
                supermacro_ctx,
                ast,
                current_unit,
                current_file,
                current_module,
                current_package,
                current_instance,
                interner,
                hir,
                imports,
                used_imports,
                const_expr_used_params,
                marked_imports,
                marked_used_imports,
                macro_group,
                self_macro,
                fragment_scope,
                macro_definitions,
                compiling_definitions,
                generated_reexports,
                used_globs,
                marked_used_globs,
                marked_glob_ambiguous,
                reported_marked_glob_ambiguities,
                glob_ambiguous,
                reported_glob_ambiguities,
                scopes,
                expander,
                expansion_traces,
                expansion_callers,
                expansion_call_sites,
                expansion_stack,
                expansion_budget,
                body_frames,
                deferred_bodies,
                module_scopes,
                marked_names,
                builtin_types,
                builtin_traits,
                function_item_of,
                function_items,
                type_alias_items,
                type_alias_decl,
                type_alias_stack,
                value_items,
                extern_function_items,
                extern_static_items,
                struct_items,
                union_items,
                opaque_items,
                enum_items,
                trait_methods,
                trait_method_order,
                trait_assoc_types,
                trait_assoc_defs,
                trait_assoc_items,
                assoc_const_items,
                pending_assoc_defs,
                current_impl_trait,
                suppress_projection_errors,
                trait_items,
                trait_method_items,
                impl_items,
                impl_self_tys,
                impl_self_ty_of_member,
                impl_trait_of_member,
                pending_trait_impls,
                pending_bounds,
                pending_const_param_types,
                pending_defaults,
                default_decls,
                default_stack,
                generic_param_names,
                generic_scopes,
                generic_owner_stack,
                const_expr_cache,
                self_symbol,
                self_ty,
                function,
                loop_depth,
                item_attributes,
                field_attributes,
                variant_attributes,
                pending_attributes,
                attribute_passes,
                replaced_items,
                kept_items,
                has_attribute_candidates,
                derive_groups,
                derive_registered,
                used_helpers,
                host_items,
                invalid_supermacro_items,
                invalid_supermacros,
                macro_prelude,
                macro_chain,
                closure_env,
                capture,
                ptr_regions,
            },
            requests,
            request_index,
        })
    }
}

impl SnapshotState {
    /// Rebuilds a local lowering pass from this frozen image.
    fn begin<'a>(&self, dcx: &'a DiagCtxt) -> Lowering<'a> {
        let SnapshotState {
            files,
            expanded_item_calls,
            has_item_calls,
            has_extern_items,
            has_impls,
            item_call_expansions,
            generated_item_tokens,
            graph,
            lowered_types,
            collected_impls,
            validated_copy_impls,
            validated_drop_impls,
            collected_externs,
            deferred_item_calls,
            defer_host_item_calls,
            expanding_item_calls,
            deferred_header_calls,
            supermacro_ctx,
            ast,
            current_unit,
            current_file,
            current_module,
            current_package,
            current_instance,
            interner,
            mut hir,
            imports,
            used_imports,
            const_expr_used_params,
            marked_imports,
            marked_used_imports,
            macro_group,
            self_macro,
            fragment_scope,
            macro_definitions,
            compiling_definitions,
            generated_reexports,
            used_globs,
            marked_used_globs,
            marked_glob_ambiguous,
            reported_marked_glob_ambiguities,
            glob_ambiguous,
            reported_glob_ambiguities,
            scopes,
            expander,
            expansion_traces,
            expansion_callers,
            expansion_call_sites,
            expansion_stack,
            expansion_budget,
            body_frames,
            deferred_bodies,
            module_scopes,
            marked_names,
            builtin_types,
            builtin_traits,
            function_item_of,
            function_items,
            type_alias_items,
            type_alias_decl,
            type_alias_stack,
            value_items,
            extern_function_items,
            extern_static_items,
            struct_items,
            union_items,
            opaque_items,
            enum_items,
            trait_methods,
            trait_method_order,
            trait_assoc_types,
            trait_assoc_defs,
            trait_assoc_items,
            assoc_const_items,
            pending_assoc_defs,
            current_impl_trait,
            suppress_projection_errors,
            trait_items,
            trait_method_items,
            impl_items,
            impl_self_tys,
            impl_self_ty_of_member,
            impl_trait_of_member,
            pending_trait_impls,
            pending_bounds,
            pending_const_param_types,
            pending_defaults,
            default_decls,
            default_stack,
            generic_param_names,
            generic_scopes,
            generic_owner_stack,
            const_expr_cache,
            self_symbol,
            self_ty,
            function,
            loop_depth,
            item_attributes,
            field_attributes,
            variant_attributes,
            pending_attributes,
            attribute_passes,
            replaced_items,
            kept_items,
            has_attribute_candidates,
            derive_groups,
            derive_registered,
            used_helpers,
            host_items,
            invalid_supermacro_items,
            invalid_supermacros,
            macro_prelude,
            macro_chain,
            closure_env,
            capture,
            ptr_regions,
        } = self.clone();
        hir.clear_supermacro_defs();
        let plan_compiled = false;
        let plan_pending = false;
        Lowering {
            files,
            expanded_item_calls,
            has_item_calls,
            has_extern_items,
            has_impls,
            item_call_expansions,
            generated_item_tokens,
            graph,
            lowered_types,
            collected_impls,
            validated_copy_impls,
            validated_drop_impls,
            collected_externs,
            deferred_item_calls,
            defer_host_item_calls,
            expanding_item_calls,
            deferred_header_calls,
            supermacro_ctx,
            ast,
            current_unit,
            current_file,
            current_module,
            current_package,
            current_instance,
            dcx: ContextRef::Borrowed(dcx),
            interner,
            hir: Rc::new(hir),
            query_dcx: None,
            imports,
            used_imports,
            const_expr_used_params,
            marked_imports,
            marked_used_imports,
            macro_group,
            self_macro,
            fragment_scope,
            queue: queue::ExpansionQueue::new(),
            macro_definitions,
            compiling_definitions,
            generated_reexports,
            used_globs,
            marked_used_globs,
            marked_glob_ambiguous,
            reported_marked_glob_ambiguities,
            glob_ambiguous,
            reported_glob_ambiguities,
            scopes,
            expander,
            expansion_traces,
            expansion_callers,
            expansion_call_sites,
            expansion_stack,
            expansion_budget,
            body_frames,
            deferred_bodies,
            module_scopes,
            marked_names,
            builtin_types,
            builtin_traits,
            function_item_of,
            function_items,
            type_alias_items,
            type_alias_decl,
            type_alias_stack,
            value_items,
            extern_function_items,
            extern_static_items,
            struct_items,
            union_items,
            opaque_items,
            enum_items,
            trait_methods,
            trait_method_order,
            trait_assoc_types,
            trait_assoc_defs,
            trait_assoc_items,
            assoc_const_items,
            pending_assoc_defs,
            current_impl_trait,
            suppress_projection_errors,
            trait_items,
            trait_method_items,
            impl_items,
            impl_self_tys,
            impl_self_ty_of_member,
            impl_trait_of_member,
            pending_trait_impls,
            pending_bounds,
            pending_const_param_types,
            pending_defaults,
            default_decls,
            default_stack,
            generic_param_names,
            generic_scopes,
            generic_owner_stack,
            const_expr_cache,
            self_symbol,
            self_ty,
            function,
            loop_depth,
            item_attributes,
            field_attributes,
            variant_attributes,
            pending_attributes,
            attribute_passes,
            replaced_items,
            kept_items,
            has_attribute_candidates,
            derive_groups,
            derive_registered,
            used_helpers,
            host_items,
            invalid_supermacro_items,
            invalid_supermacros,
            macro_prelude,
            macro_chain,
            plan_compiled,
            plan_pending,
            closure_env,
            capture,
            ptr_regions,
        }
    }
}

impl HeaderSnapshot {
    /// Returns the frozen header tree.
    pub fn hir(&self) -> &Hir {
        &self.state.hir
    }

    /// Returns the definitions whose bodies the snapshot can lower.
    pub fn body_owners(&self) -> impl Iterator<Item = DefId> + '_ {
        self.requests.iter().map(|request| request.owner)
    }

    /// Lowers one owner's body against the frozen header.
    ///
    /// Returns `None` for an owner with no independently lowerable body. The
    /// returned tree contains the header, the compiler-owned default bodies,
    /// and the requested body; diagnostics emitted while lowering go to `dcx`.
    pub fn lower_body_from_header(
        &self,
        owner: DefId,
        dcx: &DiagCtxt,
        host: &mut dyn MacroHost,
    ) -> Option<LoweredBody> {
        let index = *self.request_index.get(&owner)?;
        let request = self.requests[index];
        let mut lowering = self.state.begin(dcx);
        lowering.install_host(host);
        lowering.lower_owner(request);
        lowering.flush_deferred_bodies();
        let body = lowering.hir.body_id_of(owner)?;
        let hir = lowering.into_hir();
        Some(LoweredBody { hir, body, owner })
    }

    /// Lowers every body against the frozen header and runs the passes that
    /// read them.
    ///
    /// This is the snapshot-based whole-package path used to prove that the
    /// frozen image produces the same tree and diagnostics as the facade.
    pub fn lower_all_from_header(&self, dcx: &DiagCtxt, host: &mut dyn MacroHost) -> Hir {
        let mut lowering = self.state.begin(dcx);
        lowering.install_host(host);
        for request in self.requests.iter().copied() {
            lowering.lower_owner(request);
        }
        lowering.finish_body_phase();
        lowering.into_hir()
    }
}

/// Lowers a package plan into an owned header snapshot.
///
/// The trees and contexts are shared, never copied, and the caller keeps the
/// interner and the diagnostic context alive through their [`Arc`] handles.
/// The host runs header-position macro calls and macro-definition compilation.
pub(crate) fn lower_package_header_snapshot(
    plan: &crate::module::PackagePlan,
    asts: &[(FileId, Arc<Ast>)],
    dcx: Arc<DiagCtxt>,
    interner: Arc<Interner>,
    ty_ctxt: TyCtxt,
    host: &mut dyn MacroHost,
) -> Option<HeaderSnapshot> {
    let views: Vec<(FileId, &Ast)> = asts
        .iter()
        .map(|(file, ast)| (*file, ast.as_ref()))
        .collect();
    crate::cfg::validate_env(plan, &views, &dcx, &interner);
    let mut graph = crate::module::ModuleGraph::build(plan, &views, &dcx, &interner);
    reexports::resolve_reexports(&mut graph, &views, &dcx, &interner);
    graph.resolve_deferred_exposures(&dcx, &interner);
    graph.preludes = prelude::resolve_preludes(plan, &graph, &dcx, &interner);
    let imports = imports::resolve_imports(&graph, &views, &dcx, &interner);
    let files: Vec<AstUnit<'_>> = asts
        .iter()
        .enumerate()
        .map(|(index, (file, ast))| {
            let module = graph.file_module[file];
            let package = graph.file_package[file];
            AstUnit {
                file_index: index,
                file: *file,
                ast: ast_ref::AstRef::shared(Arc::clone(ast)),
                module,
                package,
                instance: graph.packages[package].instance,
                origin: None,
                ctx: SyntaxContextId::ROOT,
                def_site: None,
                host: None,
            }
        })
        .collect();
    let mut lowering = Lowering::new(
        files,
        graph,
        imports,
        plan.primary,
        ContextRef::Shared(dcx),
        ContextRef::Shared(interner),
        ty_ctxt,
    );
    lowering.install_host(host);
    let mut headers = lowering.lower_headers();
    headers.finish_header_only();
    headers.into_snapshot()
}
