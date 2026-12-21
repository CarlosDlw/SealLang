//! AST lowering and name resolution.
//!
//! The pass is split by responsibility: [`items`] collects definitions and
//! checks duplicates, [`values`] lowers constant and static initializers,
//! [`bodies`] lowers function and default bodies, and this module owns the pass
//! state, the name-resolution stack, and the diagnostic helpers they share.
//!
//! Lowering runs over every file of a package at once. Items are collected in
//! dependency order across files, so a function in one file may call a function
//! in another and a struct may name a struct declared elsewhere. Each item is
//! resolved in its own module: unqualified names consult the module namespace
//! and the imports of the file that declares the item, never a global map.
//!
//! The pass runs in two phases: [`headers`] collects declarations and lowers
//! signatures, then the body phase lowers each owner's body. No header value
//! depends on a body, so the split is what a consumer holding the header can use
//! to lower one body at a time.

use std::cell::RefCell;
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

use seal_ast::{
    Ast, BlockId as AstBlockId, ExprId as AstExprId, ExprKind as AstExprKind, FieldDeclId,
    GenericParams, ItemId, StmtId as AstStmtId, StmtKind as AstStmtKind, TypeId as AstTypeId,
    VariantDeclId,
};
use seal_attributes::{Attribute, AttributeKind};
use seal_def::{DefData, DefId, DefKind, ModuleId, PackageId, PackageInstanceId};
use seal_diagnostics::{DiagCtxt, ErrorBuilder};
use seal_error_codes as codes;
use seal_error_codes::ErrorCode;
use seal_hash::{FxHashMap, FxHashSet};
use seal_hygiene::ScopeSet;
use seal_span::{FileId, Span};
use seal_symbol::{Interner, Symbol, SyntaxContextId};
use seal_ty::{CAbiProperties, ConstParamId, TraitRef, TyCtxt, TyId};

use crate::body::Body;
use crate::closure::ClosureEnv;
use crate::generics::GenericScopes;
use crate::module::{GlobCandidate, ImportTable, ImportTarget, Namespace};
use crate::pattern::Pattern;
use crate::res::Res;
use crate::{
    Block, Expr, Hir, HirBlockId, HirExprId, HirPatternId, HirStmtId, ModuleScope, Place, Protocol,
    Stmt,
};

/// What an unqualified value name resolves to before it is lowered.
///
/// A variant is not a module item, so it keeps its enum and variant index
/// separate from ordinary item definitions. The distinction is what lets an
/// expression build [`crate::ExprKind::Variant`] without pretending the
/// constructor is a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ValueRes {
    /// A function, constant, static, or other ordinary value item.
    Item(DefId),
    /// An enum variant.
    Variant {
        /// The enum definition.
        adt: DefId,
        /// The variant's index in its enum.
        variant: seal_ty::VariantIdx,
        /// The variant definition.
        def: DefId,
    },
}

/// Returns the definition a value resolution names.
fn value_res_definition(value: &ValueRes) -> DefId {
    match value {
        ValueRes::Item(definition) => *definition,
        ValueRes::Variant { def, .. } => *def,
    }
}

/// The lookup namespace a glob candidate must occupy.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GlobNamespace {
    Value,
    Type,
    Trait,
    Macro,
    Module,
}

/// The glob candidates that apply to one name in one namespace.
struct GlobSelection {
    candidates: Vec<GlobCandidate>,
    targets: Vec<ImportTarget>,
    /// The context of the table the candidates came from, which is what the
    /// used-glob bookkeeping is keyed by.
    ctx: SyntaxContextId,
}

impl GlobSelection {
    fn single(&self) -> Option<ImportTarget> {
        (self.targets.len() == 1).then(|| self.targets[0])
    }
}

/// Walks the import tables a lookup for one context consults.
///
/// The expansion's own table comes first; the file's source table follows. A
/// `ROOT` lookup consults only the source table, so source code never sees a
/// name an expansion imported. A marked table is visible to a reference whose
/// set contains the table's set; only the maximal ones are walked, so a name
/// imported in a wider set shadows one imported in a narrower set.
pub(super) struct ImportTables<'a> {
    tables: Vec<(SyntaxContextId, &'a ImportTable, bool)>,
    index: usize,
}

impl<'a> Iterator for ImportTables<'a> {
    type Item = (SyntaxContextId, &'a ImportTable, bool);

    fn next(&mut self) -> Option<Self::Item> {
        let table = self.tables.get(self.index).copied();
        self.index += 1;
        table
    }
}

mod aggregates;
mod aliases;
mod api;
mod ast_ref;
mod attribute_pass;
mod attributes;
mod bodies;
mod closure;
mod coerce_unsized;
mod coherence;
mod copy;
mod definitions;
mod derive_pass;
mod enums;
mod expr;
mod externs;
mod generics;
mod headers;
mod hosts;
mod imports;
mod item_calls;
mod items;
mod iterator_core;
mod macros;
mod object_safety;
mod opaque;
mod params;
mod paths;
mod patterns;
mod prelude;
mod queries;
mod queue;
mod quote;
mod reexports;
mod scope;
mod self_type;
mod snapshot;
mod stmt;
mod structs;
mod supermacro;
mod supertraits;
mod test_uses;
mod types;
mod unions;
mod values;
mod wrappers;

pub use headers::PackageHeaders;
pub use queue::Job;
pub(crate) use snapshot::lower_package_header_snapshot;
pub use snapshot::{HeaderSnapshot, LoweredBody, OwnerSource};

pub(crate) use closure::CaptureContext;
pub(crate) use types::intern_primitives;

/// How the pass holds a shared compiler context.
///
/// Ordinary compilations borrow the context for one call. A cached header
/// snapshot owns its contexts so it can outlive the call that built it.
pub(crate) enum ContextRef<'a, T> {
    /// Borrowed for one synchronous compilation.
    Borrowed(&'a T),
    /// Shared with a cached snapshot.
    Shared(Arc<T>),
}

impl<T> Clone for ContextRef<'_, T> {
    fn clone(&self) -> Self {
        match self {
            Self::Borrowed(context) => Self::Borrowed(context),
            Self::Shared(context) => Self::Shared(Arc::clone(context)),
        }
    }
}

impl ContextRef<'_, Interner> {
    /// Returns an owned reference when the symbol table is shared.
    pub(crate) fn into_owned(self) -> Option<ContextRef<'static, Interner>> {
        match self {
            Self::Borrowed(_) => None,
            Self::Shared(interner) => Some(ContextRef::Shared(interner)),
        }
    }
}

impl<T> Deref for ContextRef<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(context) => context,
            Self::Shared(context) => context,
        }
    }
}

/// One tree that contributes items to a module.
///
/// A source file is one unit. An item-position expansion appends one more unit
/// to the invocation's module, so the items it produces are lowered like any
/// other items of that module while keeping their own tree. The file is the one
/// whose imports and diagnostics the unit uses; a generated unit shares the
/// invocation's file, because the call sits there.
impl AstUnit<'_> {
    /// Returns an owned unit when its tree is already shared.
    pub(crate) fn into_owned(self) -> Option<AstUnit<'static>> {
        Some(AstUnit {
            file_index: self.file_index,
            file: self.file,
            ast: self.ast.into_owned()?,
            module: self.module,
            package: self.package,
            instance: self.instance,
            origin: self.origin,
            ctx: self.ctx,
            def_site: self.def_site,
            host: self.host,
        })
    }
}

#[derive(Clone)]
pub(crate) struct AstUnit<'a> {
    /// The position of the unit's file among the plan's files.
    pub(crate) file_index: usize,
    pub(crate) file: FileId,
    pub(crate) ast: ast_ref::AstRef<'a>,
    pub(crate) module: ModuleId,
    pub(crate) package: PackageId,
    pub(crate) instance: PackageInstanceId,
    /// The call that produced the unit, as `(unit, item, index among the
    /// call's units)`. `None` for a source file.
    pub(crate) origin: Option<(usize, ItemId, usize)>,
    /// The context every token of the unit carries: `ROOT` for a source file,
    /// and the expansion's context for a unit an item call produced.
    pub(crate) ctx: SyntaxContextId,
    /// The definition site the expansion that produced the unit belongs to.
    ///
    /// The tokens of a generated unit name what the macro's template could
    /// name, so this is the site their contexts resolve at; the unit's own
    /// module is where its declarations land. A source unit has none.
    pub(crate) def_site: Option<seal_expand::DefSiteId>,
    /// The host call that produced the unit, when it ran through the host.
    pub(crate) host: Option<HostUnit>,
}

/// The host invocation that produced one generated unit.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HostUnit {
    /// The index of the invocation record in `hir.expansions()`.
    pub(crate) record: usize,
    /// The context of the call, which decides caller visibility.
    pub(crate) caller_ctx: SyntaxContextId,
}

/// The unit a generated macro was declared in, and the context it carries.
///
/// A macro an expansion produced shares a scope with the declarations of the
/// same unit: its body resolves a sibling name before the template origin, and
/// a sibling macro by spelling. The scope is only entered for tokens that carry
/// the enclosing macro's definition site, so a captured caller token never sees
/// it.
#[derive(Clone, Copy, Debug)]
pub(super) struct FragmentScope {
    pub(super) module: ModuleId,
    pub(super) package: PackageId,
    /// The position of the unit's file among the plan's files.
    pub(super) file: usize,
    pub(super) ctx: SyntaxContextId,
}

/// A top-level item together with the unit that declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ItemRef {
    pub(crate) unit: usize,
    pub(crate) id: ItemId,
}

/// The module, file, package, and instance one name resolves in.
///
/// A token written in source resolves where it stands. A token an expansion
/// emitted carries its definition site in its syntax context, so resolution
/// switches to the macro's module, file, package, and instance. Keeping the four
/// values together lets the existing lookup helpers serve both cases without a
/// second resolver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ResolveSite {
    pub(super) file: usize,
    pub(super) module: ModuleId,
    pub(super) package: PackageId,
    pub(super) instance: PackageInstanceId,
}

pub(crate) fn lower_ast(
    ast: &Ast,
    file: FileId,
    dcx: &DiagCtxt,
    interner: &Interner,
    c_abi: CAbiProperties,
) -> Hir {
    let name = interner.intern("main");
    let plan = crate::module::PackagePlan::single(name, file);
    let asts = [(file, ast)];
    lower_plan(&plan, &asts, dcx, interner, TyCtxt::with_c_abi(c_abi), None).finish()
}

/// Lowers every file of a package plan into one HIR.
pub(crate) fn lower_package(
    plan: &crate::module::PackagePlan,
    asts: &[(FileId, Ast)],
    dcx: &DiagCtxt,
    interner: &Interner,
    ty_ctxt: TyCtxt,
) -> Hir {
    lower_package_headers(plan, asts, dcx, interner, ty_ctxt).finish()
}

/// Lowers every file of a package plan into its header phase.
pub(crate) fn lower_package_headers<'a>(
    plan: &crate::module::PackagePlan,
    asts: &'a [(FileId, Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    ty_ctxt: TyCtxt,
) -> headers::PackageHeaders<'a> {
    let views: Vec<(FileId, &'a Ast)> = asts.iter().map(|(file, ast)| (*file, ast)).collect();
    lower_plan(plan, &views, dcx, interner, ty_ctxt, None)
}

pub(crate) fn lower_package_headers_borrowed<'a>(
    plan: &crate::module::PackagePlan,
    asts: &'a [(FileId, &'a Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    ty_ctxt: TyCtxt,
) -> headers::PackageHeaders<'a> {
    lower_plan(plan, asts, dcx, interner, ty_ctxt, None)
}

pub(crate) fn lower_package_headers_with_host<'a>(
    plan: &crate::module::PackagePlan,
    asts: &'a [(FileId, Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    ty_ctxt: TyCtxt,
    host: &'a mut dyn crate::MacroHost,
) -> headers::PackageHeaders<'a> {
    let views: Vec<(FileId, &'a Ast)> = asts.iter().map(|(file, ast)| (*file, ast)).collect();
    lower_plan(plan, &views, dcx, interner, ty_ctxt, Some(host))
}

pub(crate) fn lower_package_headers_with_host_borrowed<'a>(
    plan: &crate::module::PackagePlan,
    asts: &'a [(FileId, &'a Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    ty_ctxt: TyCtxt,
    host: &'a mut dyn crate::MacroHost,
) -> headers::PackageHeaders<'a> {
    lower_plan(plan, asts, dcx, interner, ty_ctxt, Some(host))
}

fn lower_plan<'a>(
    plan: &crate::module::PackagePlan,
    asts: &[(FileId, &'a Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    ty_ctxt: TyCtxt,
    host: Option<&'a mut dyn crate::MacroHost>,
) -> headers::PackageHeaders<'a> {
    crate::cfg::validate_env(plan, asts, dcx, interner);
    let mut graph = crate::module::ModuleGraph::build(plan, asts, dcx, interner);
    reexports::resolve_reexports(&mut graph, asts, dcx, interner);
    graph.resolve_deferred_exposures(dcx, interner);
    graph.preludes = prelude::resolve_preludes(plan, &graph, dcx, interner);
    let imports = imports::resolve_imports(&graph, asts, dcx, interner);
    let files: Vec<AstUnit<'_>> = asts
        .iter()
        .enumerate()
        .map(|(index, (file, ast))| {
            let module = graph.file_module[file];
            let package = graph.file_package[file];
            AstUnit {
                file_index: index,
                file: *file,
                ast: ast_ref::AstRef::borrowed(ast),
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
        ContextRef::Borrowed(dcx),
        ContextRef::Borrowed(interner),
        ty_ctxt,
    );
    if let Some(host) = host {
        lowering.install_host(host);
    }
    lowering.lower_headers()
}

/// One lowering pass over every file of a package plan.
#[derive(Clone)]
pub(crate) struct Lowering<'a> {
    /// Every tree that contributes items, in append order. Item expansion
    /// appends one unit per call, so this vector grows before bodies are read.
    pub(super) files: Vec<AstUnit<'a>>,
    /// Item calls that already produced a unit, so a round never expands one
    /// twice. A call that failed or deferred is marked when its outcome is
    /// final.
    expanded_item_calls: FxHashSet<(usize, ItemId)>,
    /// Whether any collected unit has an item-position macro call.
    has_item_calls: bool,
    /// Whether any collected unit has an extern item or block.
    has_extern_items: bool,
    /// Whether any collected unit has an implementation block.
    has_impls: bool,
    /// The expansion each item call produced, keyed by its item. The parent
    /// chain of a nested call reads it to detect recursion.
    item_call_expansions: FxHashMap<(usize, ItemId), ItemExpansion>,
    /// The original tokens of each item an expansion produced, including its
    /// attributes. Attribute and derive invocations read these instead of
    /// reconstructing the item from source spans, which generated tokens share.
    generated_item_tokens: FxHashMap<(usize, ItemId), Vec<seal_lexer::Token>>,
    /// The module tree and item name table. Item expansion appends a unit's
    /// names here, so a later round resolves a generated item through the same
    /// lookups a source item uses.
    pub(super) graph: crate::module::ModuleGraph,
    /// Type declarations whose aggregate has been lowered. A macro body may
    /// need the declarations of its package before item expansion finishes, so
    /// the structural passes run twice; this set keeps a source declaration
    /// from being filled twice.
    lowered_types: FxHashSet<DefId>,
    /// Impl items whose impl block has been collected. The item fixed point
    /// appends units after the header collectors ran, so the generated impls
    /// are collected once more, and a source impl must not be duplicated.
    collected_impls: FxHashSet<(usize, ItemId)>,
    /// `impl Copy` blocks already validated and recorded. The deferred header
    /// pass validates generated impls without re-recording source ones.
    validated_copy_impls: FxHashSet<DefId>,
    /// `impl Drop` blocks already validated and recorded. The deferred header
    /// pass validates generated impls without re-recording source ones.
    validated_drop_impls: FxHashSet<DefId>,
    /// Extern items collected before the item fixed point ran.
    collected_externs: FxHashSet<(usize, ItemId)>,
    /// Whether item expansion appended a unit after the header phase.
    pub(super) deferred_item_calls: bool,
    /// Whether the current fixed point leaves host calls for the deferred pass.
    pub(super) defer_host_item_calls: bool,
    /// Whether the item fixed point is running.
    ///
    /// A module's item list is final only after the fixed point returns, so a
    /// query for it while this is true would answer from a prefix. The query
    /// refuses instead of returning an order-dependent list.
    pub(super) expanding_item_calls: bool,
    /// Item calls the header phase left for the deferred pass.
    ///
    /// It includes every call after the first host call, not only host calls:
    /// expanding a later declarative call before the host is available would
    /// append its unit before the host unit and reverse source order.
    deferred_header_calls: FxHashSet<(usize, ItemId)>,
    /// The context of the last supermacro invocation's fragment.
    pub(super) supermacro_ctx: SyntaxContextId,
    pub(super) ast: ast_ref::AstRef<'a>,
    /// The position of the unit being lowered among `files`.
    pub(super) current_unit: usize,
    /// The position of the unit's file among the plan's files; imports are
    /// looked up by it. Several units share one file when a call produced them.
    pub(super) current_file: usize,
    pub(super) current_module: ModuleId,
    pub(super) current_package: PackageId,
    pub(super) current_instance: PackageInstanceId,
    pub(super) dcx: ContextRef<'a, DiagCtxt>,
    pub(super) interner: ContextRef<'a, Interner>,
    /// The tree the pass is building.
    ///
    /// It is shared, not owned outright: an invocation lends the same tree to
    /// the host so a query can answer from the live tables while the pass is
    /// suspended. Nothing mutates the tree while a query is running except the
    /// caches that are interior-mutable, so the sharing is unobservable.
    pub(super) hir: Rc<Hir>,
    /// The diagnostics a query asked for while the pass was suspended.
    ///
    /// A query is a question, not a report: its lowering runs against this
    /// captured sink, so a name that does not resolve becomes an error value and
    /// never a diagnostic. It is installed only for the duration of one query.
    query_dcx: Option<Arc<DiagCtxt>>,
    pub(super) imports: Vec<ImportTable>,
    used_imports: RefCell<Vec<FxHashSet<Symbol>>>,
    /// Parent generic parameters referenced while lowering one type-level
    /// const expression body. `None` outside a const expression.
    const_expr_used_params: RefCell<Option<FxHashSet<DefId>>>,
    /// Imports a generated unit declared, one table per expansion context.
    ///
    /// A generated import is visible only to the tokens of the expansion that
    /// wrote it, so the context is the key and no binding is shared with the
    /// file's source table. The table is built when the unit is appended, which
    /// is what lets a later round's generated code use it.
    marked_imports: FxHashMap<SyntaxContextId, ImportTable>,
    /// Marked imports that resolved at least one name, per context.
    marked_used_imports: RefCell<FxHashMap<SyntaxContextId, FxHashSet<Symbol>>>,
    /// Sibling macros of each generated unit, keyed by the unit and the name.
    ///
    /// Two macros an expansion produced can call each other by spelling, even
    /// when their names are private and carry different contexts, because the
    /// unit that declared them is the scope they share.
    macro_group: FxHashMap<(usize, Symbol), DefId>,
    /// The macro whose template is being lowered, when it was generated.
    ///
    /// A body token of such a macro resolves sibling declarations before the
    /// template origin, and a call whose spelling equals the macro's own name is
    /// a recursive call to it rather than a lookup that could be captured.
    self_macro: Option<DefId>,
    /// The unit the enclosing generated macro was declared in.
    fragment_scope: Option<FragmentScope>,
    /// The queue every supermacro invocation goes through.
    ///
    /// The queue owns the host, so an invocation is never the pass calling a
    /// borrowed host field: the pass describes a job and the queue runs it. A
    /// pass without a host still resolves calls and reports what it can without
    /// running anything; the call becomes an error expression.
    queue: queue::ExpansionQueue<'a>,
    /// Every `@supermacro` definition of this pass, in declaration order.
    ///
    /// The pass records the plan before compiling the first definition, so a
    /// body lowered for a unit can compile a definition it invokes even when
    /// that definition has not run yet (design D40's fixed point).
    macro_definitions: Vec<(crate::MacroDefId, ItemRef, DefId)>,
    /// The definitions whose units are being compiled, outermost first.
    ///
    /// A reached body that invokes one of these depends on code that depends on
    /// it, which the design reports as `E2360` with both ends named (D11).
    compiling_definitions: Vec<DefId>,
    /// Re-exports the generated units declare, collected when each unit is
    /// appended and resolved again after the fixed point.
    generated_reexports: Vec<reexports::Pending>,
    /// Glob indices that resolved at least one name, per file.
    used_globs: RefCell<Vec<FxHashSet<usize>>>,
    /// Marked glob indices that resolved at least one name, per context.
    marked_used_globs: RefCell<FxHashMap<SyntaxContextId, FxHashSet<usize>>>,
    /// Names a marked glob lookup found ambiguous, per context.
    marked_glob_ambiguous: RefCell<FxHashMap<SyntaxContextId, FxHashSet<Symbol>>>,
    /// Marked glob ambiguities already reported, keyed by context, name, and
    /// the span of the `use` declaration.
    reported_marked_glob_ambiguities: RefCell<FxHashSet<(SyntaxContextId, Symbol, Span)>>,
    /// Names that a glob lookup found ambiguous, per file.
    glob_ambiguous: RefCell<Vec<FxHashSet<Symbol>>>,
    /// Ambiguities already reported, keyed by file, name, and use span.
    reported_glob_ambiguities: RefCell<FxHashSet<(usize, Symbol, Span)>>,
    scopes: scope::Scopes,
    /// The expansion engine, which owns the hygiene and trace tables.
    pub(super) expander: seal_expand::Expander<'a>,
    /// The trace of each expansion whose body is being lowered, outermost
    /// first; the last one is the parent of the next nested call.
    expansion_traces: Vec<seal_expand::TraceId>,
    /// The module that made each active call, in the same order as
    /// `expansion_traces`.
    ///
    /// A body path resolves beside the definition, so this is what lets a
    /// failure explain that the name exists at the call site.
    expansion_callers: Vec<ModuleId>,
    /// The span the caller wrote for each active expansion, outermost first.
    ///
    /// A generated token carries the span of the template line that wrote it,
    /// so a query that reports "where the caller is" has to read this instead of
    /// the span of the generated call. `source::location` is one: a record a
    /// macro emits must name the call that asked for it, not the template.
    expansion_call_sites: Vec<Span>,
    /// The macro and argument fingerprint of each active expansion, for cycle
    /// detection on the parent chain.
    expansion_stack: Vec<(DefId, seal_hash::Fingerprint)>,
    /// The token and step budget shared by one top-level expansion.
    ///
    /// Nested calls reuse it, so a macro that calls an expanding macro cannot
    /// multiply the cost. It is dropped when the outermost body finishes.
    expansion_budget: Option<seal_expand::Budget>,
    /// The bodies under construction, innermost last.
    ///
    /// A body owns its nodes, so lowering collects them in this frame and hands
    /// the finished body to the tree. A closure is lowered inside the
    /// expression that creates it, so its frame sits above its parent's.
    body_frames: Vec<Body>,
    /// Anonymous const expression bodies of method call arguments whose return
    /// type waits for method resolution.
    ///
    /// They are appended after every ordinary body so type checking resolves
    /// an enclosing body's method calls before reading one of these bodies.
    deferred_bodies: Vec<Body>,
    /// The declarations of each module, by namespace.
    ///
    /// One map of scopes instead of one flat table per namespace: a module's
    /// declarations are the value consumers read, and grouping them by module
    /// is what makes a lookup unable to see another module's names.
    pub(super) module_scopes: FxHashMap<ModuleId, ModuleScope>,
    /// Module names whose token carries an expansion context.
    ///
    /// A name a template wrote is invisible outside the expansion that wrote
    /// it, so it cannot live in the context-free maps. The namespace is part of
    /// the key so a marked type and a marked value may share a spelling.
    marked_names: FxHashMap<(ModuleId, Symbol, Namespace), Vec<(SyntaxContextId, DefId)>>,
    builtin_types: FxHashMap<Symbol, DefId>,
    builtin_traits: FxHashMap<Symbol, DefId>,
    function_item_of: FxHashMap<DefId, ItemRef>,
    function_items: Vec<(ItemRef, DefId)>,
    type_alias_items: Vec<(ItemRef, DefId)>,
    type_alias_decl: FxHashMap<DefId, ItemRef>,
    type_alias_stack: Vec<DefId>,
    value_items: Vec<(ItemRef, DefId)>,
    pub(super) extern_function_items: Vec<(ItemRef, DefId)>,
    pub(super) extern_static_items: Vec<(ItemRef, DefId)>,
    struct_items: Vec<(ItemRef, DefId)>,
    union_items: Vec<(ItemRef, DefId)>,
    opaque_items: Vec<(ItemRef, DefId)>,
    enum_items: Vec<(ItemRef, DefId)>,
    trait_methods: FxHashMap<(DefId, Symbol), items::TraitMethodSig>,
    trait_method_order: FxHashMap<DefId, Vec<Symbol>>,
    /// The associated types each trait declares, in declaration order.
    trait_assoc_types: FxHashMap<DefId, Vec<Symbol>>,
    /// The definition of each declared associated type, keyed by trait and name.
    trait_assoc_defs: FxHashMap<(DefId, Symbol), DefId>,
    /// One AST item per declared associated type, keyed by trait and name.
    trait_assoc_items: FxHashMap<(DefId, Symbol), ItemRef>,
    /// Every associated constant whose value body still needs lowering.
    assoc_const_items: Vec<(ItemRef, DefId)>,
    /// The associated-type definitions each impl block supplies, deferred until
    /// every type declaration is lowered.
    pending_assoc_defs: Vec<items::PendingImplAssoc>,
    /// The principal trait of the impl whose members are currently lowered, so a
    /// `Self::Name` inside its members resolves to that trait.
    current_impl_trait: Option<TraitRef>,
    /// Whether an unresolvable projection was already reported by its context.
    ///
    /// An implementation header rejects a projection by placement, and it is
    /// lowered before any bound is in scope. Suppressing the resolution error for
    /// that argument keeps one mistake to one diagnostic.
    suppress_projection_errors: bool,
    trait_items: Vec<(ItemRef, DefId)>,
    trait_method_items: Vec<(ItemRef, DefId)>,
    impl_items: Vec<(ItemRef, DefId)>,
    impl_self_tys: FxHashMap<DefId, TyId>,
    /// The concrete self type of each member declared by an impl block.
    ///
    /// Methods and associated constants both name it, because `Self` inside
    /// either body is the implementation's target type.
    impl_self_ty_of_member: FxHashMap<DefId, TyId>,
    /// The principal trait of each member declared by a trait implementation.
    ///
    /// `Self::Name` inside such a member names an associated type or constant
    /// of this trait, which is the only candidate the impl context has.
    impl_trait_of_member: FxHashMap<DefId, TraitRef>,
    pending_trait_impls: Vec<items::PendingTraitImpl>,
    pending_bounds: Vec<PendingBounds>,
    /// Const parameters whose declared scalar types are lowered once module
    /// type names are complete, because a scalar alias may be collected later.
    pending_const_param_types: Vec<PendingConstParamType>,
    /// Owners whose declared defaults still need their semantic type.
    pending_defaults: Vec<PendingDefault>,
    /// One AST default per owner and source position, available while another
    /// default is being resolved on demand.
    default_decls: FxHashMap<(DefId, usize), DefaultDecl>,
    /// The defaults currently being resolved, innermost last, for cycle
    /// detection.
    default_stack: Vec<(DefId, usize)>,
    /// Every declared parameter name, including owners no longer in scope.
    generic_param_names: FxHashMap<Symbol, Span>,
    generic_scopes: GenericScopes,
    /// The owners whose generic scopes are active, outermost first.
    ///
    /// A type-level const expression inherits the parameters of the innermost
    /// owner, and an anonymous body is lowered while its owner is active.
    generic_owner_stack: Vec<DefId>,
    /// Anonymous const expression definitions already lowered, keyed by their
    /// enclosing generic owner, expected scalar type, and structural signature.
    ///
    /// Two identical symbolic expressions such as the annotation
    /// `[u8; { N + 1 }]` and the initializer `[0; { N + 1 }]` then share one
    /// definition, so their types compare equal before substitution.
    pub(super) const_expr_cache: FxHashMap<(DefId, u32, String), DefId>,
    /// The interned `Self` symbol, compared by identity in type syntax.
    self_symbol: Symbol,
    /// The concrete self type while an impl member is lowered.
    self_ty: Option<TyId>,
    function: Option<DefId>,
    loop_depth: usize,
    /// Validated attributes of item `(unit, item)`.
    ///
    /// The key is the unit, not the file: an expansion appends a second tree
    /// that shares the invocation's file, so item ids alone would collide.
    item_attributes: FxHashMap<(usize, ItemId), Vec<Attribute>>,
    /// Validated attributes of named fields.
    field_attributes: FxHashMap<(usize, FieldDeclId), Vec<Attribute>>,
    /// Validated attributes of enum variants.
    variant_attributes: FxHashMap<(usize, VariantDeclId), Vec<Attribute>>,
    /// Unknown attributes waiting for attribute-macro resolution.
    ///
    /// An unknown name is only an error after every macro in scope has had a
    /// chance to claim it. Keeping the candidates here lets the attribute pass
    /// consume the ones that name an attribute macro and report the rest at the
    /// point they were written.
    pending_attributes: Vec<PendingAttribute>,
    /// Items whose attribute pass has finished, including refusals.
    attribute_passes: FxHashSet<(usize, ItemId)>,
    /// Items whose custom attribute replaced them.
    replaced_items: FxHashSet<(usize, ItemId)>,
    /// Items an attribute did not replace, collected after the refusal.
    ///
    /// The header pass skips attributed items, so a kept original is collected
    /// exactly once, after the pass decides the macro will not shape it.
    kept_items: FxHashSet<(usize, ItemId)>,
    /// Whether any source item carries an unknown attribute that may be a macro,
    /// or a derive group the item pass has to run.
    has_attribute_candidates: bool,
    /// Derive groups waiting for the item their attribute output produces.
    ///
    /// A group binds to the item's span, so an attribute that re-emits the item
    /// unchanged keeps the derive and one that removes or rebuilds it does not.
    derive_groups: Vec<DeriveGroup>,
    /// Items whose typed attributes were already scanned for a derive group.
    derive_registered: FxHashSet<(usize, ItemId)>,
    /// Helpers a derive claimed in this package, for the unused warning.
    used_helpers: FxHashSet<(DefId, Symbol)>,
    /// Functions declared with `@host`, awaiting their signature.
    ///
    /// Collection marks the definition, and the pass after generic registration
    /// lowers the operation name and the parameter and return types.
    host_items: Vec<(ItemRef, DefId)>,
    /// Items whose `@supermacro` contract was rejected, keyed by unit and item.
    ///
    /// The contract is checked while the attributes are validated, before the
    /// item has a definition, so the record is by item and translated to the
    /// definition when the item is collected.
    invalid_supermacro_items: FxHashSet<(usize, ItemId)>,
    /// Definitions whose `@supermacro` contract was rejected.
    invalid_supermacros: FxHashSet<DefId>,
    /// The module whose public names a macro body sees unqualified.
    ///
    /// Installed only while a macro owner's body is lowered, so the supermacro
    /// prelude never reaches an ordinary body (finding F10).
    macro_prelude: Option<ModuleId>,
    /// The macro definitions whose bodies are being lowered, outermost first.
    ///
    /// The chain is the syntactic ancestor list `E2315` compares a call with: a
    /// definition inside its own chain that calls itself can never terminate, and
    /// the diagnostic names it before any expansion runs.
    macro_chain: Vec<DefId>,
    /// Whether the plan's definitions have been compiled.
    ///
    /// A definition compiles when the package first reaches one, and that step
    /// compiles the whole plan: a running body can resolve a macro name and run
    /// it, so the table must be complete before the first run.
    plan_compiled: bool,
    /// Whether the plan still waits for a definition body to finish lowering.
    ///
    /// A plan is retried here, not compiled from inside a body it is lowering:
    /// compiling a definition whose body is in flight would lower it twice.
    plan_pending: bool,
    /// The closures whose bodies are currently being lowered, outermost first.
    ///
    /// One frame is pushed per closure. The top frame receives every capture the
    /// body mentions; outer frames receive a value too when a nested closure
    /// needs to read it through them.
    closure_env: Vec<ClosureEnv>,
    /// The enclosing frame while a local static initializer is lowered.
    ///
    /// Resolution reports `E3060` instead of silently binding a name from the
    /// frame, because the static outlives every call to that function.
    capture: Option<CaptureContext>,
    /// The regions a function-pointer type currently being lowered binds.
    ///
    /// A pointer is universal over its regions, so a name in this list lowers
    /// to an erased region and the stored type carries no contract of its own.
    ptr_regions: Vec<(seal_symbol::Symbol, seal_symbol::SyntaxContextId)>,
}

/// One owner's bounds waiting for every type definition to be collected.
#[derive(Clone)]
struct PendingBounds {
    owner: DefId,
    /// The unit that owns `params` and the bound IDs.
    unit: usize,
    params: GenericParams,
    supertraits: Vec<seal_ast::TraitPath>,
    where_clause: seal_ast::WhereClause,
    self_ty: Option<TyId>,
}

/// One const parameter waiting for its scalar type to be lowered.
#[derive(Clone)]
struct PendingConstParamType {
    /// The unit that owns the parameter's type syntax.
    unit: usize,
    /// The declared parameter whose type is filled in.
    param: ConstParamId,
    /// The AST type written for the parameter.
    ast_ty: seal_ast::TypeId,
}

/// One owner's generic list waiting for its defaults to be lowered.
#[derive(Clone)]
struct PendingDefault {
    owner: DefId,
    /// The unit that owns `params` and the default type IDs.
    unit: usize,
    params: GenericParams,
}

/// One unknown attribute awaiting attribute-macro resolution.
#[derive(Clone)]
struct PendingAttribute {
    /// The unit whose file contains the attribute.
    unit: usize,
    /// The top-level item the attribute prefixes, when it is one.
    item: Option<ItemId>,
    /// The written name, without the `@`.
    name: Symbol,
    /// The complete attribute span.
    span: Span,
    /// The declaration kind the attribute was written on.
    target: seal_attributes::AttributeTarget,
}

/// One derive group awaiting the item it annotates.
#[derive(Clone)]
struct DeriveGroup {
    /// The complete `@derive(...)` attribute, for diagnostics.
    span: Span,
    /// The span of the declaration the group binds to.
    target: Span,
    /// The paths the group wrote, in order.
    paths: Vec<seal_ast::AttributePath>,
    /// How many items the pass found with `target`.
    matches: u32,
    /// Whether the group ran or was reported.
    done: bool,
}

/// The expansion one item call produced.
#[derive(Clone, Copy)]
struct ItemExpansion {
    /// The macro that matched the call.
    definition: DefId,
    /// The argument token fingerprint, which makes two calls to the same macro
    /// with different arguments distinct steps of a chain.
    arguments: seal_hash::Fingerprint,
    /// The trace allocated for the expansion, the parent of any call the unit
    /// itself contains.
    trace: Option<seal_expand::TraceId>,
    /// The host invocation record, for a unit a supermacro produced.
    record: Option<usize>,
}

/// One declared default and the file that owns its syntax.
#[derive(Clone, Copy)]
struct DefaultDecl {
    unit: usize,
    value: DefaultValue,
}

/// The syntax of one declared default argument.
#[derive(Clone, Copy)]
enum DefaultValue {
    Type(AstTypeId),
    Const(seal_ast::ExprId),
}

/// Returns the span of one generic parameter's default, when it has one.
fn default_span(ast: &Ast, declaration_id: seal_ast::GenericParamId) -> Option<Span> {
    match &ast.generic_param(declaration_id).kind {
        seal_ast::GenericParamKind::Type {
            default: Some(ty), ..
        } => Some(ast.ty(*ty).span),
        seal_ast::GenericParamKind::Const {
            default: Some(expr),
            ..
        } => Some(ast.expr(*expr).span),
        _ => None,
    }
}

/// Where the pass stood before it entered a unit it does not own.
///
/// Every id the caller holds indexes the tree recorded here, so leaving the
/// entered unit without restoring this makes those ids read another unit's
/// nodes.
pub(super) struct SavedUnit<'a> {
    unit: usize,
    file: usize,
    module: ModuleId,
    package: PackageId,
    instance: PackageInstanceId,
    ast: ast_ref::AstRef<'a>,
}

impl<'a> Lowering<'a> {
    fn new(
        files: Vec<AstUnit<'a>>,
        graph: crate::module::ModuleGraph,
        imports: Vec<ImportTable>,
        primary_package: PackageId,
        dcx: ContextRef<'a, DiagCtxt>,
        interner: ContextRef<'a, Interner>,
        ty_ctxt: TyCtxt,
    ) -> Self {
        let imports_by_file: FxHashMap<FileId, ImportTable> = files
            .iter()
            .zip(imports.iter())
            .map(|(unit, table)| (unit.file, table.clone()))
            .collect();
        let mut hir = Hir::empty(ty_ctxt, &interner);
        hir.install_graph(
            graph.modules.clone(),
            graph.packages.clone(),
            graph.file_module.clone(),
            graph.api.clone(),
            graph.children.clone(),
            graph.exports.clone(),
            graph.preludes.clone(),
            imports_by_file,
            primary_package,
        );
        let mut builtin_traits = FxHashMap::default();
        for protocol in Protocol::ALL {
            let definition = hir.protocol_trait(protocol);
            builtin_traits.insert(hir.definitions().name(definition), definition);
        }
        let drop_trait = hir.drop_trait();
        builtin_traits.insert(hir.definitions().name(drop_trait), drop_trait);
        let copy_trait = hir.copy_trait();
        builtin_traits.insert(hir.definitions().name(copy_trait), copy_trait);
        let coerce_unsized_trait = hir.coerce_unsized_trait();
        builtin_traits.insert(
            hir.definitions().name(coerce_unsized_trait),
            coerce_unsized_trait,
        );
        for kind in seal_ty::ClosureKind::ALL {
            let definition = hir.fn_trait(kind);
            builtin_traits.insert(hir.definitions().name(definition), definition);
        }
        let c_void = hir.c_void();
        let mut builtin_types = FxHashMap::default();
        builtin_types.insert(hir.definitions().name(c_void), c_void);
        let control_flow = hir.control_flow_enum();
        builtin_types.insert(hir.definitions().name(control_flow), control_flow);

        let first = &files[0];
        let (module, package, instance) = (first.module, first.package, first.instance);
        let import_count = imports.len();
        let ast = files[0].ast.clone();
        let expander = match &interner {
            ContextRef::Borrowed(interner) => seal_expand::Expander::new(interner),
            ContextRef::Shared(interner) => seal_expand::Expander::shared(Arc::clone(interner)),
        };
        let self_symbol = interner.intern("Self");
        Self {
            files,
            lowered_types: FxHashSet::default(),
            collected_impls: FxHashSet::default(),
            validated_copy_impls: FxHashSet::default(),
            validated_drop_impls: FxHashSet::default(),
            collected_externs: FxHashSet::default(),
            deferred_item_calls: false,
            defer_host_item_calls: false,
            expanding_item_calls: false,
            deferred_header_calls: FxHashSet::default(),
            supermacro_ctx: SyntaxContextId::ROOT,
            expanded_item_calls: FxHashSet::default(),
            has_item_calls: false,
            has_extern_items: false,
            has_impls: false,
            item_call_expansions: FxHashMap::default(),
            generated_item_tokens: FxHashMap::default(),
            graph,
            ast,
            current_unit: 0,
            current_file: 0,
            current_module: module,
            current_package: package,
            current_instance: instance,
            dcx,
            interner,
            hir: Rc::new(hir),
            query_dcx: None,
            imports,
            marked_imports: FxHashMap::default(),
            generated_reexports: Vec::new(),
            macro_group: FxHashMap::default(),
            self_macro: None,
            fragment_scope: None,
            queue: queue::ExpansionQueue::new(),
            macro_definitions: Vec::new(),
            compiling_definitions: Vec::new(),
            used_imports: RefCell::new(vec![FxHashSet::default(); import_count]),
            const_expr_used_params: RefCell::new(None),
            marked_used_imports: RefCell::new(FxHashMap::default()),
            used_globs: RefCell::new(vec![FxHashSet::default(); import_count]),
            marked_used_globs: RefCell::new(FxHashMap::default()),
            marked_glob_ambiguous: RefCell::new(FxHashMap::default()),
            reported_marked_glob_ambiguities: RefCell::new(FxHashSet::default()),
            glob_ambiguous: RefCell::new(vec![FxHashSet::default(); import_count]),
            reported_glob_ambiguities: RefCell::new(FxHashSet::default()),
            scopes: scope::Scopes::default(),
            body_frames: Vec::new(),
            deferred_bodies: Vec::new(),
            expander,
            expansion_traces: Vec::new(),
            expansion_callers: Vec::new(),
            expansion_call_sites: Vec::new(),
            expansion_stack: Vec::new(),
            expansion_budget: None,
            module_scopes: FxHashMap::default(),
            marked_names: FxHashMap::default(),
            builtin_types,
            builtin_traits,
            function_item_of: FxHashMap::default(),
            function_items: Vec::new(),
            type_alias_items: Vec::new(),
            type_alias_decl: FxHashMap::default(),
            type_alias_stack: Vec::new(),
            value_items: Vec::new(),
            extern_function_items: Vec::new(),
            extern_static_items: Vec::new(),
            struct_items: Vec::new(),
            union_items: Vec::new(),
            opaque_items: Vec::new(),
            enum_items: Vec::new(),
            trait_methods: FxHashMap::default(),
            trait_method_order: FxHashMap::default(),
            trait_assoc_types: FxHashMap::default(),
            trait_assoc_defs: FxHashMap::default(),
            trait_assoc_items: FxHashMap::default(),
            assoc_const_items: Vec::new(),
            pending_assoc_defs: Vec::new(),
            current_impl_trait: None,
            suppress_projection_errors: false,
            trait_items: Vec::new(),
            trait_method_items: Vec::new(),
            impl_items: Vec::new(),
            impl_self_tys: FxHashMap::default(),
            impl_self_ty_of_member: FxHashMap::default(),
            impl_trait_of_member: FxHashMap::default(),
            pending_trait_impls: Vec::new(),
            pending_bounds: Vec::new(),
            pending_const_param_types: Vec::new(),
            pending_defaults: Vec::new(),
            default_decls: FxHashMap::default(),
            default_stack: Vec::new(),
            generic_param_names: FxHashMap::default(),
            generic_scopes: GenericScopes::default(),
            generic_owner_stack: Vec::new(),
            const_expr_cache: FxHashMap::default(),
            self_symbol,
            self_ty: None,
            function: None,
            loop_depth: 0,
            item_attributes: FxHashMap::default(),
            field_attributes: FxHashMap::default(),
            variant_attributes: FxHashMap::default(),
            pending_attributes: Vec::new(),
            attribute_passes: FxHashSet::default(),
            replaced_items: FxHashSet::default(),
            kept_items: FxHashSet::default(),
            has_attribute_candidates: false,
            derive_groups: Vec::new(),
            derive_registered: FxHashSet::default(),
            used_helpers: FxHashSet::default(),
            host_items: Vec::new(),
            invalid_supermacro_items: FxHashSet::default(),
            invalid_supermacros: FxHashSet::default(),
            plan_compiled: false,
            plan_pending: false,
            macro_prelude: None,
            macro_chain: Vec::new(),
            closure_env: Vec::new(),
            capture: None,
            ptr_regions: Vec::new(),
        }
    }

    /// Returns the tree for a mutation.
    ///
    /// An invocation shares the tree with the host, so a mutation is legal only
    /// while nothing else holds a handle to it. A query never reaches this
    /// method: the type caches it can fill are interior-mutable, and the records
    /// it would add are skipped in query mode.
    pub(super) fn hir_mut(&mut self) -> &mut Hir {
        Rc::get_mut(&mut self.hir).expect("the pass owns its HIR outside an invocation's query")
    }

    /// Drops the borrowed host a finished header phase no longer runs.
    pub(super) fn clear_host(&mut self) {
        self.queue.clear_host();
    }

    /// Runs every pass that does not need a body, then hands the pass over to
    /// the body phase.
    ///
    /// `finish` lowers the bodies and the passes that read them, in the order
    /// the compiler has always observed. Splitting the pass here is what lets a
    /// consumer lower one body without redoing the header, because nothing in
    /// this phase reads a body: a signature, a type, and a module table are all
    /// header values.
    fn lower_headers(mut self) -> headers::PackageHeaders<'a> {
        seal_cancel::checkpoint();
        self.lower_attributes();
        self.collect_items();
        // Declarative item calls append their units in the header phase. A host
        // call needs the runtime, which is installed only for the definition and
        // body phases, so it stays pending until then.
        if self.has_item_calls {
            self.defer_host_item_calls = true;
            self.expand_item_calls();
            self.defer_host_item_calls = false;
        }
        self.finish_generated_reexports();
        if self.has_extern_items {
            self.collect_extern_items();
        }
        self.lower_pending_const_types();
        self.lower_pending_defaults();
        if self.has_impls {
            self.collect_impls();
        }
        // Impl and method parameters are registered after the first defaults
        // pass. They cannot declare defaults, but their syntax still has to be
        // reported, so the pass runs once more for the newly queued owners.
        self.lower_pending_const_types();
        self.lower_pending_defaults();
        self.lower_pending_bounds();
        self.lower_type_aliases();
        self.lower_structs();
        self.lower_unions();
        self.lower_opaque_types();
        self.lower_enums();
        self.lower_impl_assoc_types();
        self.lower_host_declarations();
        self.lower_extern_declarations();
        self.mark_compiler_wrappers();
        self.build_trait_definitions();
        self.lower_declared_value_types();
        self.install_iterator_core_methods();
        // Aggregate validation reads the sizedness, `Copy`, and drop answers of
        // every field, and an associated type answers from its declaration, so
        // the trait definitions have to exist first.
        self.validate_aggregates();
        self.validate_supertraits();
        self.validate_coherence();
        self.validate_try_impls();
        self.validate_trait_impls();
        self.validate_coerce_unsized_impls();
        self.validate_copy_impls();
        self.validate_drop_impls();
        self.validate_union_field_drops();

        let requests = self.body_requests();
        // Module scopes are header data: every site that inserts a module name
        // is a collector that already ran, and a body can only declare
        // block-scoped names. The pass keeps its accumulator because
        // `finish_imports` still resolves module names for deprecation warnings.
        let module_scopes = self.module_scopes.clone();
        self.hir_mut().install_module_scopes(module_scopes);
        headers::PackageHeaders::new(self, requests)
    }

    /// Runs the passes that read a lowered body.
    ///
    /// They cannot run before the bodies: `validate_api` reads the declared type
    /// of a public const or static from its body, and `finish_imports` reports
    /// an import as unused from the names the bodies resolved.
    fn finish_body_phase(&mut self) {
        seal_cancel::checkpoint();
        self.flush_deferred_bodies();
        self.validate_api();
        self.validate_dyn_types();
        self.finish_imports();
    }

    /// Moves completed deferred bodies into the tree.
    pub(super) fn flush_deferred_bodies(&mut self) {
        let deferred = std::mem::take(&mut self.deferred_bodies);
        for body in deferred.into_iter().rev() {
            let owner = body.owner;
            let body_id = self.hir_mut().push_body(body);
            self.hir_mut().set_body_of(owner, body_id);
        }
    }

    fn into_hir(self) -> Hir {
        let contexts = self.expander.hygiene().snapshot();
        let macro_prelude = self.supermacro_prelude_module();
        let mut hir = Rc::try_unwrap(self.hir)
            .unwrap_or_else(|_| panic!("an expansion borrowed the HIR after the pass finished"));
        hir.set_contexts(contexts);
        hir.set_macro_prelude(macro_prelude);
        hir
    }

    /// Returns the macro call a statement is, when it is a statement-position
    /// call rather than an ordinary expression statement.
    pub(super) fn macro_statement_call(
        &mut self,
        statement: AstStmtId,
    ) -> Option<seal_ast::MacroCall> {
        let call = match &self.ast.stmt(statement).kind {
            AstStmtKind::Expr(expr) => match &self.ast.expr(*expr).kind {
                AstExprKind::MacroCall(call) => call.clone(),
                _ => return None,
            },
            _ => return None,
        };
        self.as_statement_macro(call)
    }

    /// Returns the statement-macro call a tail expression is, when it can
    /// expand to statements.
    ///
    /// A block tail has no statement list of its own, so such a call leaves the
    /// block with no tail and therefore type `unit`.
    pub(super) fn macro_tail_call(&mut self, expr: AstExprId) -> Option<seal_ast::MacroCall> {
        let call = match &self.ast.expr(expr).kind {
            AstExprKind::MacroCall(call) => call.clone(),
            _ => return None,
        };
        self.as_statement_macro(call)
    }

    /// Returns `call` when it names a macro that expands to statements.
    fn as_statement_macro(&mut self, call: seal_ast::MacroCall) -> Option<seal_ast::MacroCall> {
        let ctx = call.path.segments.last().unwrap_or(&call.path.root).ctx;
        let site = self.resolve_site(ctx);
        let definition = self.with_resolve_site(site, |this| {
            this.macro_def_lookup(call.path.root.name, call.path.root.name_span, false, ctx)
        })?;
        if let Some(mode) = self.hir.supermacro_mode(definition) {
            return (self.interner.resolve(mode) == "Stmt").then_some(call);
        }
        let macro_def = self.hir.macro_def(definition)?;
        (macro_def.kind == seal_ast::MacroKind::Stmt).then_some(call)
    }

    /// Switches the pass to one file and its module.
    pub(super) fn enter_unit(&mut self, index: usize) {
        let unit = &self.files[index];
        self.current_unit = index;
        self.current_file = unit.file_index;
        self.current_module = unit.module;
        self.current_package = unit.package;
        self.current_instance = unit.instance;
        self.ast = unit.ast.clone();
    }

    /// Records the pass's position, so a unit entered inside the current
    /// lowering can be left at the same place it was found.
    ///
    /// Entering a unit swaps the tree the pass indexes, and every id the caller
    /// still holds belongs to the tree it was lowering. A definition lowered on
    /// demand (a macro body a call reaches) is entered in the middle of another
    /// body, so the caller continues with its own tree and not the definition's.
    pub(super) fn saved_unit(&self) -> SavedUnit<'a> {
        SavedUnit {
            unit: self.current_unit,
            file: self.current_file,
            module: self.current_module,
            package: self.current_package,
            instance: self.current_instance,
            ast: self.ast.clone(),
        }
    }

    /// Puts the pass back at the position `saved` recorded.
    pub(super) fn restore_unit(&mut self, saved: SavedUnit<'a>) {
        self.current_unit = saved.unit;
        self.current_file = saved.file;
        self.current_module = saved.module;
        self.current_package = saved.package;
        self.current_instance = saved.instance;
        self.ast = saved.ast;
    }

    /// Returns the site of the source currently being lowered.
    fn current_site(&self) -> ResolveSite {
        ResolveSite {
            file: self.current_file,
            module: self.current_module,
            package: self.current_package,
            instance: self.current_instance,
        }
    }

    /// Returns the site a name written in `ctx` resolves in.
    ///
    /// A source token resolves where it stands. A token an expansion emitted
    /// resolves in the module and file the expansion recorded as its definition
    /// site, which is the macro's own module for a source macro.
    pub(super) fn resolve_site(&self, ctx: SyntaxContextId) -> ResolveSite {
        self.site_of(ctx).unwrap_or_else(|| self.current_site())
    }

    /// Maps a context back to the module, file, package, and instance its
    /// expansion belongs to.
    ///
    /// Returns `None` for the root context and for a context the table does not
    /// know, so a caller falls back to the source currently being lowered.
    fn site_of(&self, ctx: SyntaxContextId) -> Option<ResolveSite> {
        if ctx == SyntaxContextId::ROOT {
            return None;
        }
        let hygiene = self.expander.hygiene();
        let site = hygiene.site(hygiene.def_site_of(ctx))?;
        let file = self
            .files
            .iter()
            .position(|file| file.file.index() == site.file)?;
        Some(ResolveSite {
            file,
            module: ModuleId::from_u32(site.module)?,
            package: PackageId::from_u32(site.package)?,
            instance: PackageInstanceId::from_u32(site.instance)?,
        })
    }

    /// Runs `resolve` with `site` as the current module and file.
    ///
    /// The tree being lowered is not touched: a fragment keeps its own AST while
    /// name resolution reads the macro's world. Every path through the closure
    /// restores the previous site, including one that panics, because the
    /// compiler keeps the previous values on its own stack frame.
    pub(super) fn with_resolve_site<R>(
        &mut self,
        site: ResolveSite,
        resolve: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let previous = self.current_site();
        if site == previous {
            return resolve(self);
        }
        self.current_file = site.file;
        self.current_module = site.module;
        self.current_package = site.package;
        self.current_instance = site.instance;
        let result = resolve(self);
        self.current_file = previous.file;
        self.current_module = previous.module;
        self.current_package = previous.package;
        self.current_instance = previous.instance;
        result
    }

    /// Returns one item's tree without changing the current unit.
    ///
    /// The reference may own a fragment's tree, so it is cloned: a borrow of
    /// `self` would end as soon as the caller mutates the pass.
    pub(super) fn ast_of(&self, item: ItemRef) -> ast_ref::AstRef<'a> {
        self.files[item.unit].ast.clone()
    }

    /// Returns whether the item's `cfg` condition is active in this instance.
    pub(super) fn item_enabled(&self, item_id: ItemId) -> bool {
        self.item_visible(self.current_unit, item_id)
    }

    /// Returns every top-level item, in lowering order.
    pub(super) fn top_level_items(&self) -> Vec<ItemRef> {
        let mut children: FxHashMap<(usize, ItemId), Vec<usize>> = FxHashMap::default();
        for (unit, source) in self.files.iter().enumerate() {
            if let Some((parent, item, _)) = source.origin {
                children.entry((parent, item)).or_default().push(unit);
            }
        }
        let mut items = Vec::new();
        for (unit, source) in self.files.iter().enumerate() {
            if source.origin.is_none() {
                self.push_unit_items(unit, &children, &mut items);
            }
        }
        items
    }

    /// Returns the items one unit contributes, without its expansions.
    ///
    /// A generated unit is collected on its own when it is appended, so it is
    /// not read again from the invocation's tree.
    pub(super) fn unit_items(&self, unit: usize) -> Vec<ItemRef> {
        self.files[unit]
            .ast
            .program()
            .items()
            .iter()
            .filter(|id| self.item_visible(unit, **id))
            .map(|id| ItemRef { unit, id: *id })
            .collect()
    }

    /// Appends one unit's items, expanding a call's units in place.
    ///
    /// This is the item order the plan calls "append after the call site": a
    /// generated declaration is lowered immediately after the item that
    /// produced it, and a nested call recurses depth first. `ItemRef` identity
    /// never changes, so the order is stable across rounds.
    fn push_unit_items(
        &self,
        unit: usize,
        children: &FxHashMap<(usize, ItemId), Vec<usize>>,
        items: &mut Vec<ItemRef>,
    ) {
        for id in self.files[unit].ast.program().items() {
            let id = *id;
            if self.item_visible(unit, id) {
                items.push(ItemRef { unit, id });
            }
            // A replaced item is hidden, but the unit its macro produced takes
            // its place: the output is lowered exactly where the item stood.
            for child in children.get(&(unit, id)).into_iter().flatten() {
                self.push_unit_items(*child, children, items);
            }
        }
    }

    /// Returns whether the item exists in the build of the unit's package.
    ///
    /// Only `@cfg`, `@test`, and `@bench` remove an item; every other attribute
    /// is validated later and cannot change its existence.
    pub(super) fn item_visible(&self, unit: usize, id: ItemId) -> bool {
        if self.replaced_items.contains(&(unit, id)) {
            return false;
        }
        let source = &self.files[unit];
        let cfg = &self.hir.package(source.package).cfg;
        if !crate::cfg::module_enabled(&source.ast, cfg, &self.interner) {
            return false;
        }
        let modifiers = source.ast.item(id).modifiers;
        let has_test_attribute = self.has_test_attribute(unit, id);
        let has_bench_attribute = self.has_bench_attribute(unit, id);
        if (has_test_attribute && !cfg.test)
            || ((modifiers.is_bench || has_bench_attribute) && !cfg.bench)
        {
            return false;
        }
        let condition = self.typed_cfg(unit, id).or(modifiers.cfg);
        !condition.is_some_and(|condition| !cfg.evaluate(&source.ast, condition, &self.interner))
    }

    /// Resolves a name against the local scopes, then the module namespaces.
    ///
    /// Inside a closure body, a name that belongs to an enclosing body becomes a
    /// capture. The innermost closure always receives the capture; outer closures
    /// receive it too when the value has to travel through their environments.
    /// Resolves a name written in `ctx` against the local scopes, then the
    /// module namespaces.
    ///
    /// The context decides which local bindings are in scope: a name a macro
    /// emitted has the definition's context and never sees a caller's binding,
    /// while a captured reference keeps the caller's context and never sees a
    /// binding the template introduced. Module namespaces are context-free.
    pub(super) fn resolve_in(
        &mut self,
        name: Symbol,
        ctx: seal_symbol::SyntaxContextId,
        span: Span,
    ) -> Option<Res> {
        let lookup = self.scopes.lookup_in(name, ctx, self.expander.hygiene());
        let definition = match lookup {
            scope::Lookup::Found(definition) => Some(definition),
            scope::Lookup::Ambiguous { first, second } => {
                self.report_ambiguous(name, span, first, second);
                return None;
            }
            scope::Lookup::Missing => None,
        };
        if let Some(definition) = definition {
            if let Some(barrier) = &self.capture {
                let parent = self.hir.definitions().get(definition).parent;
                if parent.is_some_and(|parent| barrier.forbids(parent)) {
                    self.error(
                        codes::E3060,
                        span,
                        format!(
                            "a local value initializer cannot capture `{}` from the enclosing function",
                            self.interner.resolve(name)
                        ),
                    )
                    .help("move the value into the declaration, or use a file-scope item")
                    .emit();
                    return None;
                }
            }
            let kind = self.hir.definitions().kind(definition);
            if self.const_expr_used_params.borrow().is_some() && kind != DefKind::Const {
                // Only block-scope constants are compile-time values a type-level
                // expression may name. A runtime binding or local static still
                // shadows an outer name, so it does not fall through to the module.
                self.error(
                    codes::E2002,
                    span,
                    format!(
                        "cannot find `{}` in this scope",
                        self.interner.resolve(name)
                    ),
                )
                .help("declare it with `let` or define a function with `func`")
                .emit();
                return None;
            }
            let res = match kind {
                DefKind::Const => Res::Const(definition),
                DefKind::Static => Res::Static(definition),
                DefKind::Param | DefKind::Binding => match self.capture_value(definition, span) {
                    Some((closure, index)) => Res::Capture { closure, index },
                    None => Res::Local(definition),
                },
                _ => Res::Local(definition),
            };
            return Some(res);
        }
        if let Some(param) = self.generic_scopes.lookup_const(name, ctx) {
            let data = self.hir.ty_ctxt().const_param_data(param);
            if let Some(used) = self.const_expr_used_params.borrow_mut().as_mut() {
                used.insert(data.def);
            }
            return Some(Res::ConstParam {
                param,
                def: data.def,
                ty: data.ty,
            });
        }
        let site = self.resolve_site(ctx);
        self.with_resolve_site(site, |this| this.resolve_module_name(name, ctx, span))
    }

    /// Reports two local bindings that are equally specific for one reference.
    fn report_ambiguous(&self, name: Symbol, span: Span, first: DefId, second: DefId) {
        let first_span = self.hir.definitions().get(first).name_span;
        let second_span = self.hir.definitions().get(second).name_span;
        let first_name = self.interner.resolve(name).to_owned();
        self.error(
            codes::E2341,
            span,
            format!("`{first_name}` could name either binding"),
        )
        .secondary(first_span, "one candidate")
        .secondary(second_span, "the other candidate")
        .help("import one of them with `as`, or rename one binding")
        .emit();
    }

    /// Reports two marked imports whose modules both match one reference.
    fn report_module_ambiguous(&self, name: Symbol, span: Span, first: ModuleId, second: ModuleId) {
        let first_data = self.hir.module(first);
        let second_data = self.hir.module(second);
        let first_path = self.module_label(first);
        let second_path = self.module_label(second);
        self.error(
            codes::E2341,
            span,
            format!(
                "`{}` could name a module from either expansion",
                self.interner.resolve(name)
            ),
        )
        .secondary(first_data.declaration_span, format!("`{first_path}` here"))
        .secondary(
            second_data.declaration_span,
            format!("`{second_path}` here"),
        )
        .help("qualify the module, or import it in one expansion")
        .emit();
    }

    /// Returns a short, human-readable name for one module.
    fn module_label(&self, module: ModuleId) -> String {
        match self.hir.module(module).name {
            Some(name) => self.interner.resolve(name).to_owned(),
            None => "the package root".to_owned(),
        }
    }

    /// Returns whether a local binding for `name` is visible to a token in
    /// `ctx`.
    ///
    /// This is the same selection `resolve_in` uses, without reporting: callers
    /// ask whether a name is taken, and an ambiguity between two bindings is
    /// still a binding for that question.
    pub(super) fn local_defined(&self, name: Symbol, ctx: SyntaxContextId) -> bool {
        !matches!(
            self.scopes.lookup_in(name, ctx, self.expander.hygiene()),
            scope::Lookup::Missing
        )
    }

    /// Resolves a name that is not a local binding in the module namespaces.
    ///
    /// The caller has already switched to the site the name resolves in, so the
    /// module, file, and package the lookups read are the definition's own when
    /// the name came from an expansion.
    fn resolve_module_name(
        &mut self,
        name: Symbol,
        ctx: SyntaxContextId,
        span: Span,
    ) -> Option<Res> {
        if let Some(value) = self.value_res(name, span, ctx) {
            return Some(match value {
                ValueRes::Item(definition) => {
                    self.warn_deprecated(definition, span);
                    match self.hir.definitions().kind(definition) {
                        DefKind::Const => Res::Const(definition),
                        DefKind::Static | DefKind::ExternStatic => Res::Static(definition),
                        _ => Res::Function(definition),
                    }
                }
                ValueRes::Variant { adt, variant, def } => {
                    self.warn_deprecated(adt, span);
                    self.warn_deprecated(def, span);
                    Res::Variant { adt, variant, def }
                }
            });
        }
        if self.type_def(name, span, ctx).is_some() {
            self.error(
                codes::E2010,
                span,
                format!("`{}` is a type, not a value", self.interner.resolve(name)),
            )
            .help("construct it with a struct literal, such as `Name { field: value }`")
            .emit();
            return None;
        }
        if self.generic_scope_param(name, ctx).is_some() {
            self.error(
                codes::E2010,
                span,
                format!(
                    "`{}` is a type parameter, not a value",
                    self.interner.resolve(name)
                ),
            )
            .help("type parameters name types; a value must be supplied by the caller")
            .emit();
            return None;
        }
        if self.trait_def(name, span, ctx).is_some() {
            self.error(
                codes::E2027,
                span,
                format!("`{}` is a trait, not a value", self.interner.resolve(name)),
            )
            .help("call one of its methods on a value of an implementing type")
            .emit();
            return None;
        }
        if self.module_named(name, span, ctx).is_some() {
            self.error(
                codes::E2086,
                span,
                format!("`{}` is a module, not a value", self.interner.resolve(name)),
            )
            .help("name an item inside the module")
            .emit();
            return None;
        }
        if self.import_failed(name, ctx) {
            return None;
        }

        if self.report_def_site_invisible(name, span) {
            return None;
        }

        self.error(
            codes::E2002,
            span,
            format!(
                "cannot find `{}` in this scope",
                self.interner.resolve(name)
            ),
        )
        .help("declare it with `let` or define a function with `func`")
        .emit();
        None
    }

    /// Returns the value declared as `name` in the current module or imported.
    /// Emits the shared use-site deprecation warning for `definition`.
    ///
    /// Uses inside a deprecated function's own body are suppressed. The
    /// definition span alone is not enough here because the stored span of a
    /// function covers its declaration, while the body is a separate arena entry.
    pub(super) fn warn_deprecated(&self, definition: DefId, use_span: Span) {
        // A query is a question: the macro decides whether a deprecation is
        // interesting, and a warning here would make an ignored answer noisy.
        if self.query_dcx.is_some() || self.current_owner_is_deprecated() {
            return;
        }
        crate::warn_deprecated(&self.hir, &self.dcx, &self.interner, definition, use_span);
    }

    /// Returns whether the body being lowered belongs to a deprecated item.
    /// Returns the definition whose body is being lowered.
    ///
    /// Every expression body is lowered while its owner is installed, so this
    /// is the generic scope a declaration-relative argument list belongs to.
    pub(super) fn expression_owner(&self) -> DefId {
        self.generic_owner_stack
            .last()
            .copied()
            .or(self.function)
            .expect("invariant: expressions lower with an owner installed")
    }

    fn current_owner_is_deprecated(&self) -> bool {
        let mut owner = self.function;
        while let Some(definition) = owner {
            let data = self.hir.definitions().get(definition);
            if data.deprecated.is_some() {
                return true;
            }
            owner = data.parent;
        }
        false
    }

    pub(super) fn value_res(
        &self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
    ) -> Option<ValueRes> {
        self.value_res_lookup(name, span, ctx, true)
    }

    fn value_res_lookup(
        &self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
        mark_used: bool,
    ) -> Option<ValueRes> {
        if let Some(definition) = self.module_def(Namespace::Value, name, ctx, span, mark_used) {
            return Some(self.value_res_for(definition));
        }
        if let Some(value) = self.imported_value(name, ctx, mark_used, span) {
            return Some(value);
        }
        if let Some(selection) =
            self.glob_selection(name, GlobNamespace::Value, span, mark_used, ctx)
        {
            let target = selection.single()?;
            let value = self.value_target(target)?;
            if mark_used {
                self.mark_glob_target_used(&selection, target);
            }
            return Some(value);
        }
        self.prelude_def(name, Namespace::Value, ctx)
            .map(|definition| self.value_res_for(definition))
    }

    /// Resolves `name` as a variant without falling back to an ordinary item.
    ///
    /// Pattern lowering accepts only variants as path targets. An import is
    /// marked used only when it resolves to a variant, so a pattern binding
    /// that shadows an imported value does not use that import.
    pub(super) fn variant_res(
        &self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
    ) -> Option<ValueRes> {
        if let Some(definition) = self.module_def(Namespace::Value, name, ctx, span, true) {
            let value = self.value_res_for(definition);
            return matches!(value, ValueRes::Variant { .. }).then_some(value);
        }
        if let Some((value, table_ctx)) = self.imported_value_with_context(name, ctx, span) {
            if matches!(value, ValueRes::Variant { .. }) {
                self.mark_import_used(name, table_ctx);
                return Some(value);
            }
            return None;
        }
        if let Some(selection) = self.glob_selection(name, GlobNamespace::Value, span, true, ctx) {
            let target = selection.single()?;
            let value = self.value_target(target)?;
            if matches!(value, ValueRes::Variant { .. }) {
                self.mark_glob_target_used(&selection, target);
                return Some(value);
            }
            return None;
        }
        let value = self.value_res_for(self.prelude_def(name, Namespace::Value, ctx)?);
        matches!(value, ValueRes::Variant { .. }).then_some(value)
    }

    /// Classifies one value definition, recovering a variant's enum and index.
    fn value_res_for(&self, definition: DefId) -> ValueRes {
        if self.hir.definitions().kind(definition) != DefKind::Variant {
            return ValueRes::Item(definition);
        }
        let data = self.hir.definitions().get(definition);
        let adt = data
            .parent
            .expect("every variant is owned by its enum definition");
        let variant = self
            .hir
            .variant(adt, data.name)
            .expect("every variant is registered in its enum");
        ValueRes::Variant {
            adt,
            variant,
            def: definition,
        }
    }

    /// Returns the variant definition and index of `enum_def`'s `variant_name`.
    pub(super) fn variant_definition(
        &self,
        enum_def: DefId,
        variant_name: Symbol,
    ) -> Option<(seal_ty::VariantIdx, seal_ty::VariantDef)> {
        let adt = self.hir.adt(enum_def)?;
        let variant = self.hir.variant(enum_def, variant_name)?;
        let definition = self.hir.ty_ctxt().adt(adt).variant(variant)?.clone();
        Some((variant, definition))
    }

    /// Returns the variant definition of a resolved variant index.
    pub(super) fn variant_definition_at(
        &self,
        enum_def: DefId,
        variant: seal_ty::VariantIdx,
    ) -> Option<seal_ty::VariantDef> {
        let adt = self.hir.adt(enum_def)?;
        self.hir.ty_ctxt().adt(adt).variant(variant).cloned()
    }

    /// Returns the type declared as `name` in the current module or imported.
    pub(super) fn type_def(&self, name: Symbol, span: Span, ctx: SyntaxContextId) -> Option<DefId> {
        self.type_def_lookup(name, span, ctx, true)
    }

    fn type_def_lookup(
        &self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
        report: bool,
    ) -> Option<DefId> {
        if let Some(definition) = self.module_def(Namespace::Type, name, ctx, span, report) {
            return Some(definition);
        }
        if let Some(definition) = self.imported(name, Namespace::Type, ctx, span) {
            return Some(definition);
        }
        if let Some(selection) = self.glob_selection(name, GlobNamespace::Type, span, report, ctx) {
            let target = selection.single()?;
            let definition = self.item_target_def(target)?;
            if report {
                self.mark_glob_target_used(&selection, target);
            }
            return Some(definition);
        }
        self.prelude_def(name, Namespace::Type, ctx)
            .or_else(|| self.builtin_types.get(&name).copied())
    }

    /// Returns the trait declared as `name` in the current module or imported.
    pub(super) fn trait_def(
        &self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
    ) -> Option<DefId> {
        self.trait_def_lookup(name, span, ctx, true)
    }

    fn trait_def_lookup(
        &self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
        report: bool,
    ) -> Option<DefId> {
        if let Some(definition) = self.module_def(Namespace::Trait, name, ctx, span, report) {
            return Some(definition);
        }
        if let Some(definition) = self.imported(name, Namespace::Trait, ctx, span) {
            return Some(definition);
        }
        if let Some(selection) = self.glob_selection(name, GlobNamespace::Trait, span, report, ctx)
        {
            let target = selection.single()?;
            let definition = self.item_target_def(target)?;
            if report {
                self.mark_glob_target_used(&selection, target);
            }
            return Some(definition);
        }
        self.prelude_def(name, Namespace::Trait, ctx)
            .or_else(|| self.builtin_traits.get(&name).copied())
    }

    /// Returns the import tables a lookup for `ctx` consults, in order.
    ///
    /// An expansion's own imports come first. The file's source imports follow,
    /// because a generated body resolves at the macro's definition site, so a
    /// definition-site import stays reachable; a name the expansion imported
    /// itself still wins over it.
    pub(super) fn import_tables(&self, ctx: SyntaxContextId) -> ImportTables<'_> {
        let mut tables = Vec::new();
        // The unit a generated macro was declared in brings its own imports to
        // the macro's body, before the origin file the token resolves at.
        let body = self.body_scope(ctx);
        if let Some(scope) = body
            && let Some(table) = self.marked_imports.get(&scope.ctx)
        {
            tables.push((scope.ctx, table, false));
        }
        // A body also reads the source imports of the file its unit lives in,
        // unless that is the file it already consults at the origin.
        if let Some(scope) = body.filter(|scope| scope.file != self.current_file)
            && let Some(table) = self.imports.get(scope.file)
        {
            tables.push((SyntaxContextId::ROOT, table, false));
        }
        for (table_ctx, table) in self.marked_import_tables(ctx) {
            tables.push((table_ctx, table, true));
        }
        if let Some(table) = self.imports.get(self.current_file) {
            tables.push((SyntaxContextId::ROOT, table, false));
        }
        ImportTables { tables, index: 0 }
    }

    /// Returns the marked import tables a reference in `ctx` may read.
    ///
    /// A table is visible when its set is a subset of the reference's set. The
    /// result keeps only maximal sets and orders them deterministically: the
    /// wider set first, then the table that was interned first. Two visible
    /// tables that both bind one name are incomparable — each is maximal — so
    /// the lookup reports `E2341` rather than choosing between them.
    fn marked_import_tables(&self, ctx: SyntaxContextId) -> Vec<(SyntaxContextId, &ImportTable)> {
        if ctx == SyntaxContextId::ROOT {
            return Vec::new();
        }
        let hygiene = self.expander.hygiene();
        let Some(reference_id) = hygiene.set_context(ctx) else {
            return Vec::new();
        };
        let sets = hygiene.sets();
        let Ok(reference) = sets.scopes_of(reference_id) else {
            return Vec::new();
        };
        let visible: Vec<(SyntaxContextId, &ScopeSet, &ImportTable)> = self
            .marked_imports
            .iter()
            .filter_map(|(table_ctx, table)| {
                let set_id = hygiene.set_context(*table_ctx)?;
                let set = sets.scopes_of(set_id).ok()?;
                set.is_subset(reference).then_some((*table_ctx, set, table))
            })
            .collect();
        let sets_of: Vec<&ScopeSet> = visible.iter().map(|(_, set, _)| *set).collect();
        let kept = scope::maximal_indices(&sets_of);
        let mut tables: Vec<(SyntaxContextId, &ScopeSet, &ImportTable)> =
            kept.into_iter().map(|index| visible[index]).collect();
        tables.sort_by_key(|(table_ctx, set, _)| (std::cmp::Reverse(set.len()), table_ctx.index()));
        tables
            .into_iter()
            .map(|(table_ctx, _, table)| (table_ctx, table))
            .collect()
    }

    fn glob_selection(
        &self,
        name: Symbol,
        namespace: GlobNamespace,
        span: Span,
        report: bool,
        ctx: SyntaxContextId,
    ) -> Option<GlobSelection> {
        for (table_ctx, table, _) in self.import_tables(ctx) {
            let candidates: Vec<GlobCandidate> = table
                .glob_candidates(name)
                .iter()
                .copied()
                .filter(|candidate| self.glob_candidate_in_namespace(candidate.target, namespace))
                .collect();
            if candidates.is_empty() {
                continue;
            }
            let mut targets = Vec::new();
            for candidate in &candidates {
                if !targets.contains(&candidate.target) {
                    targets.push(candidate.target);
                }
            }
            if targets.len() > 1 && report {
                self.report_glob_ambiguity(name, span, table, &candidates, table_ctx);
                self.mark_glob_ambiguous(name, table_ctx);
            }
            return Some(GlobSelection {
                candidates,
                targets,
                ctx: table_ctx,
            });
        }
        None
    }

    /// Records that a glob lookup for `name` was ambiguous in `table_ctx`.
    fn mark_glob_ambiguous(&self, name: Symbol, table_ctx: SyntaxContextId) {
        if table_ctx == SyntaxContextId::ROOT {
            if let Some(ambiguous) = self.glob_ambiguous.borrow_mut().get_mut(self.current_file) {
                ambiguous.insert(name);
            }
        } else if let Some(ambiguous) = self.marked_glob_ambiguous.borrow_mut().get_mut(&table_ctx)
        {
            ambiguous.insert(name);
        }
    }

    fn glob_candidate_in_namespace(&self, target: ImportTarget, namespace: GlobNamespace) -> bool {
        match (target, namespace) {
            (ImportTarget::Module { .. }, GlobNamespace::Module) => true,
            (ImportTarget::Variant { .. }, GlobNamespace::Value) => true,
            (
                ImportTarget::Item {
                    namespace: item_namespace,
                    ..
                },
                GlobNamespace::Value,
            ) => item_namespace == Namespace::Value,
            (
                ImportTarget::Item {
                    namespace: item_namespace,
                    ..
                },
                GlobNamespace::Type,
            ) => item_namespace == Namespace::Type,
            (
                ImportTarget::Item {
                    namespace: item_namespace,
                    ..
                },
                GlobNamespace::Trait,
            ) => item_namespace == Namespace::Trait,
            (
                ImportTarget::Item {
                    module,
                    name,
                    namespace: item_namespace,
                },
                GlobNamespace::Macro,
            ) => self
                .published_name(module, name, item_namespace, Namespace::Macro)
                .is_some(),
            _ => false,
        }
    }

    fn value_target(&self, target: ImportTarget) -> Option<ValueRes> {
        match target {
            ImportTarget::Variant {
                module,
                enum_name,
                variant_name,
            } => self.imported_variant(module, enum_name, variant_name),
            ImportTarget::Item { module, name, .. } => self
                .module_item(module, name, Namespace::Value)
                .map(|(definition, _)| self.value_res_for(definition)),
            _ => None,
        }
    }

    fn item_target_def(&self, target: ImportTarget) -> Option<DefId> {
        let ImportTarget::Item {
            module,
            name,
            namespace,
        } = target
        else {
            return None;
        };
        self.published_name(module, name, namespace, namespace)
    }

    /// Marks every glob that contributed the selected canonical target used.
    fn mark_glob_target_used(&self, selection: &GlobSelection, target: ImportTarget) {
        let globs: Vec<usize> = selection
            .candidates
            .iter()
            .filter(|candidate| candidate.target == target)
            .map(|candidate| candidate.glob)
            .collect();
        if selection.ctx == SyntaxContextId::ROOT {
            let mut used = self.used_globs.borrow_mut();
            let Some(entry) = used.get_mut(self.current_file) else {
                return;
            };
            entry.extend(globs);
        } else {
            let mut used = self.marked_used_globs.borrow_mut();
            let entry = used.entry(selection.ctx).or_default();
            entry.extend(globs);
        }
    }

    fn report_glob_ambiguity(
        &self,
        name: Symbol,
        span: Span,
        table: &ImportTable,
        candidates: &[GlobCandidate],
        table_ctx: SyntaxContextId,
    ) {
        let first_report = if table_ctx == SyntaxContextId::ROOT {
            self.reported_glob_ambiguities
                .borrow_mut()
                .insert((self.current_file, name, span))
        } else {
            self.reported_marked_glob_ambiguities
                .borrow_mut()
                .insert((table_ctx, name, span))
        };
        if !first_report {
            return;
        }
        let mut builder = self
            .dcx
            .error(format!(
                "the glob import of `{}` is ambiguous",
                self.interner.resolve(name)
            ))
            .code(codes::E2105.diag_code())
            .primary(span, "this name is provided by more than one glob");
        let mut paths = Vec::new();
        for candidate in candidates {
            let path = self.display_import_target(candidate.target);
            if let Some(glob) = table.glob(candidate.glob) {
                builder = builder.secondary(glob.glob_span, format!("this glob provides `{path}`"));
            }
            let entry = format!("`{path}`");
            if !paths.contains(&entry) {
                paths.push(entry);
            }
        }
        builder
            .help(format!(
                "import the intended name explicitly, or alias one of the glob imports; candidates: {}",
                paths.join(", ")
            ))
            .emit();
    }

    fn display_import_target(&self, target: ImportTarget) -> String {
        match target {
            ImportTarget::Module { module } => self.display_module(module),
            ImportTarget::Item {
                module,
                name,
                namespace: _,
            } => format!(
                "{}::{}",
                self.display_module(module),
                self.interner.resolve(name)
            ),
            ImportTarget::Variant {
                module,
                enum_name,
                variant_name,
            } => format!(
                "{}::{}::{}",
                self.display_module(module),
                self.interner.resolve(enum_name),
                self.interner.resolve(variant_name)
            ),
        }
    }

    fn display_module(&self, module: ModuleId) -> String {
        let path = &self.hir.module(module).path;
        if path.is_root() {
            return "root".to_owned();
        }
        path.segments()
            .iter()
            .map(|segment| self.interner.resolve(*segment))
            .collect::<Vec<_>>()
            .join("::")
    }

    fn glob_module(
        &self,
        name: Symbol,
        span: Span,
        report: bool,
        ctx: SyntaxContextId,
    ) -> Option<ModuleId> {
        let selection = self.glob_selection(name, GlobNamespace::Module, span, report, ctx)?;
        let target = selection.single()?;
        let ImportTarget::Module { module } = target else {
            return None;
        };
        if report {
            self.mark_glob_target_used(&selection, target);
        }
        Some(module)
    }

    fn glob_ambiguous(&self, name: Symbol, ctx: SyntaxContextId) -> bool {
        if ctx != SyntaxContextId::ROOT
            && self
                .marked_glob_ambiguous
                .borrow()
                .get(&ctx)
                .is_some_and(|ambiguous| ambiguous.contains(&name))
        {
            return true;
        }
        self.glob_ambiguous
            .borrow()
            .get(self.current_file)
            .is_some_and(|ambiguous| ambiguous.contains(&name))
    }

    /// Resolves one unqualified name through the current package's prelude.
    fn prelude_def(
        &self,
        name: Symbol,
        namespace: Namespace,
        ctx: SyntaxContextId,
    ) -> Option<DefId> {
        // A macro body sees the supermacro surface first and the package prelude
        // second; an ordinary body never has a macro prelude installed. Both are
        // last in precedence, so a local name and an explicit import shadow them.
        if let Some(module) = self.macro_prelude {
            if let Some((definition, _)) = self.module_item(module, name, namespace) {
                return Some(definition);
            }
        }
        let package = self
            .body_scope(ctx)
            .map_or(self.current_package, |scope| scope.package);
        let table = self.hir.prelude(package)?;
        let Some(binding) = table.binding(name, namespace) else {
            // A `@supermacro` function is published in the macro namespace and
            // stays a function item, so the prelude records it as a value. The
            // macro lookup accepts the same name when the value binding names a
            // plain item and that declaration is published as a macro.
            if namespace != Namespace::Macro {
                return None;
            }
            let binding = table.binding(name, Namespace::Value)?;
            if binding.variant.is_some() {
                return None;
            }
            return self.published_name(
                binding.module,
                binding.name,
                Namespace::Value,
                Namespace::Macro,
            );
        };
        match namespace {
            Namespace::Value => {
                if let Some(variant_name) = binding.variant {
                    let enum_def =
                        self.module_name(binding.module, Namespace::Type, binding.name)?;
                    let (variant, _) = self.variant_definition(enum_def, variant_name)?;
                    let adt = self.hir.adt(enum_def)?;
                    return self
                        .hir
                        .ty_ctxt()
                        .adt(adt)
                        .variant(variant)
                        .map(|variant| variant.def);
                }
                self.module_name(binding.module, Namespace::Value, binding.name)
            }
            _ => self.module_name(binding.module, namespace, binding.name),
        }
    }

    /// Resolves one item directly in `module` or through a resolved re-export.
    pub(super) fn module_item(
        &self,
        module: ModuleId,
        name: Symbol,
        namespace: Namespace,
    ) -> Option<(DefId, Option<crate::module::ExportBinding>)> {
        let direct = self.module_name(module, namespace, name);
        if let Some(definition) = direct {
            return Some((definition, None));
        }
        let export = self.hir.module_export(module, name).copied()?;
        let crate::module::ExportTarget::Item {
            module: target_module,
            name: target_name,
            namespace: target_namespace,
        } = export.target
        else {
            return None;
        };
        let definition =
            self.published_name(target_module, target_name, target_namespace, namespace)?;
        Some((definition, Some(export)))
    }

    /// Returns the definition `module` publishes for `name` in `namespace`.
    ///
    /// The module graph records one namespace per declaration: the namespace of
    /// its item kind. A `@supermacro` function is a function item, so every path,
    /// import, glob, re-export, and prelude binding that names it records the
    /// value namespace, while a macro call resolves against the macro namespace.
    /// The declaration is published in both (see `record_macro_definition`), so a
    /// macro lookup accepts a name recorded as a value when the same module
    /// publishes it as a macro.
    ///
    /// The module's macro table stays the authority: a declaration whose
    /// contract was rejected is never published there, and it does not resolve
    /// here either.
    /// Resolves `name` in `wanted` for a name an import brought into scope.
    ///
    /// The recorded namespace is only the one the import resolver saw first: a
    /// name may be declared or re-exported in several namespaces at once, and
    /// one import binds all of them. The lookup therefore asks for the namespace
    /// it needs and follows a re-export of that same namespace.
    fn published_name(
        &self,
        module: ModuleId,
        name: Symbol,
        _recorded: Namespace,
        wanted: Namespace,
    ) -> Option<DefId> {
        self.module_item(module, name, wanted)
            .map(|(definition, _)| definition)
    }

    /// Checks that a re-export used by a qualified path is reachable here.
    pub(super) fn export_reachable(
        &mut self,
        export: Option<crate::module::ExportBinding>,
        span: Span,
    ) -> bool {
        let Some(export) = export else {
            return true;
        };
        let owner = export.module;
        let owner_package = self.hir.module(owner).package;
        if export.visibility == seal_def::Visibility::Internal
            && owner_package != self.current_package
        {
            self.error(
                codes::E2072,
                span,
                "the re-export is internal to its package",
            )
            .help("use a public re-export, or keep the path inside the package")
            .emit();
            return false;
        }
        if owner_package != self.current_package && !self.hir.module(owner).exposed {
            self.error(codes::E2080, span, "the re-export module is not exposed")
                .help("expose the module in `[package.api]`")
                .emit();
            return false;
        }
        true
    }

    /// Returns `true` when the current module or an import names a value.
    ///
    /// A macro definition is not a value: it has no run-time body, no address,
    /// and no function pointer, which is why a call written as `name(...)`
    /// reports that the name is a macro (`E2314`). Because it is not a value, it
    /// also never shadows a built-in: the standard library declares `panic!` as
    /// a macro, and `panic(...)` keeps naming the built-in expression.
    pub(super) fn value_exists(&self, name: Symbol) -> bool {
        match self.value_res_lookup(name, Span::default(), SyntaxContextId::ROOT, false) {
            Some(ValueRes::Item(def)) => {
                !self.hir.is_supermacro(def) && self.hir.macro_def(def).is_none()
            }
            Some(_) => true,
            None => false,
        }
    }

    /// Returns `true` when the current module or an import names a type.
    pub(super) fn type_exists(&self, name: Symbol) -> bool {
        self.type_def_lookup(name, Span::default(), SyntaxContextId::ROOT, false)
            .is_some()
    }

    /// Returns `true` when the current module or an import names a trait.
    pub(super) fn trait_exists(&self, name: Symbol) -> bool {
        self.trait_def_lookup(name, Span::default(), SyntaxContextId::ROOT, false)
            .is_some()
    }

    /// Returns the body whose nodes are being lowered.
    ///
    /// # Panics
    ///
    /// Panics outside body lowering, which is an internal invariant: only a
    /// body owns nodes.
    fn body_frame(&mut self) -> &mut Body {
        self.body_frames
            .last_mut()
            .expect("nodes are lowered inside a body")
    }

    /// Appends one pattern to the body being lowered.
    pub(super) fn push_pattern(&mut self, pattern: Pattern) -> HirPatternId {
        self.body_frame().push_pattern(pattern)
    }

    /// Appends one block to the body being lowered.
    pub(super) fn push_block(&mut self, block: Block) -> HirBlockId {
        self.body_frame().push_block(block)
    }

    /// Appends one expression to the body being lowered.
    pub(super) fn push_expr(&mut self, expr: Expr) -> HirExprId {
        self.body_frame().push_expr(expr)
    }

    /// Records what one macro call produced.
    ///
    /// The record is the only link from a call to the node it became: an
    /// expansion replaces the call in place and the produced node carries the
    /// fragment's spans, so nothing else in the tree points back at the call.
    pub(super) fn record_production(&mut self, call: Span, produced: crate::Produced) {
        self.body_frame()
            .push_macro_production(crate::MacroProduction { call, produced });
    }

    /// Returns the body being lowered, for reading.
    fn current_body(&self) -> &Body {
        self.body_frames
            .last()
            .expect("nodes are lowered inside a body")
    }

    /// Returns an expression of the body being lowered.
    pub(super) fn expr(&self, id: HirExprId) -> &Expr {
        self.current_body().expr(id)
    }

    /// Returns the place denoted by an expression of the body being lowered.
    pub(super) fn place(&self, id: HirExprId) -> Option<Place> {
        self.hir.place(self.current_body(), id)
    }

    /// Appends one statement to the body being lowered.
    pub(super) fn push_stmt(&mut self, stmt: Stmt) -> HirStmtId {
        self.body_frame().push_stmt(stmt)
    }

    /// Looks a name up in the current module only, ignoring imports.
    pub(super) fn local_value(&self, name: Symbol) -> Option<DefId> {
        self.module_name(self.current_module, Namespace::Value, name)
    }

    /// Returns the declaration `name` names in `module`, ignoring imports.
    ///
    /// The scope of a module holds only the names it declares, so a name that
    /// arrives through an import, a glob, a re-export, or the prelude is not
    /// found here.
    pub(super) fn module_name(
        &self,
        module: ModuleId,
        namespace: Namespace,
        name: Symbol,
    ) -> Option<DefId> {
        self.module_scopes.get(&module)?.get(namespace, name)
    }

    /// Returns the definition a marked name refers to from a token in `ctx`.
    ///
    /// `ROOT` names live in the context-free maps; a name an expansion emitted
    /// is visible only to tokens carrying the same context, which is what lets
    /// two expansions declare the same private name.
    pub(super) fn marked_name(
        &self,
        namespace: Namespace,
        name: Symbol,
        ctx: SyntaxContextId,
    ) -> Option<DefId> {
        let entries = self
            .marked_names
            .get(&(self.current_module, name, namespace))?;
        entries
            .iter()
            .find(|(entry, _)| *entry == ctx)
            .map(|(_, definition)| *definition)
    }

    /// Returns the definition a marked name refers to in one module.
    ///
    /// The name is visible when the declaration's set is a subset of the
    /// reference's set. Inside one namespace the most specific set wins, the
    /// same rule locals use; two maximal but incomparable sets are `E2341`.
    pub(super) fn marked_name_in(
        &self,
        module: ModuleId,
        namespace: Namespace,
        name: Symbol,
        ctx: SyntaxContextId,
        span: Span,
        report: bool,
    ) -> Option<DefId> {
        if ctx == SyntaxContextId::ROOT {
            return None;
        }
        let hygiene = self.expander.hygiene();
        let reference_id = hygiene.set_context(ctx)?;
        let sets = hygiene.sets();
        let reference = sets.scopes_of(reference_id).ok()?;
        let entries = self.marked_names.get(&(module, name, namespace))?;
        let candidates: Vec<(&ScopeSet, DefId)> = entries
            .iter()
            .filter_map(|(entry_ctx, definition)| {
                if *entry_ctx == SyntaxContextId::ROOT {
                    return None;
                }
                let set_id = hygiene.set_context(*entry_ctx)?;
                let set = sets.scopes_of(set_id).ok()?;
                set.is_subset(reference).then_some((set, *definition))
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let sets_of: Vec<&ScopeSet> = candidates.iter().map(|(set, _)| *set).collect();
        let kept = scope::maximal_indices(&sets_of);
        match kept.len() {
            0 => None,
            1 => Some(candidates[kept[0]].1),
            _ => {
                let first = candidates[kept[0]].1;
                let second = candidates[kept[1]].1;
                if first == second {
                    return Some(first);
                }
                if report {
                    self.report_ambiguous(name, span, first, second);
                }
                None
            }
        }
    }

    /// Returns the sibling scope a token in `ctx` may enter.
    ///
    /// Only a token the enclosing generated macro's template emitted carries
    /// that macro's definition site; a captured caller token keeps the caller's
    /// site and resolves where it was written. A source macro has no sibling
    /// scope, because its unit is the caller's own.
    pub(super) fn body_scope(&self, ctx: SyntaxContextId) -> Option<FragmentScope> {
        if self.self_macro.is_some() && self.template_origin(ctx) {
            return self.fragment_scope;
        }
        self.current_unit_scope(ctx)
    }

    /// Returns the scope of the unit being lowered, when the token belongs to
    /// it.
    ///
    /// The declarations of one generated unit share a scope: an item call the
    /// unit contains names a macro the same unit declared, and an item of the
    /// unit resolves its siblings. The context is the unit's own, so a token of
    /// another expansion never enters it.
    fn current_unit_scope(&self, ctx: SyntaxContextId) -> Option<FragmentScope> {
        let unit = &self.files[self.current_unit];
        (unit.origin.is_some() && unit.ctx == ctx).then_some(FragmentScope {
            module: unit.module,
            package: unit.package,
            file: unit.file_index,
            ctx: unit.ctx,
        })
    }

    /// Returns whether a token in `ctx` was written by the enclosing macro's
    /// template rather than captured from the caller.
    pub(super) fn template_origin(&self, ctx: SyntaxContextId) -> bool {
        if ctx == SyntaxContextId::ROOT {
            return false;
        }
        let Some(definition) = self.enclosing_definition() else {
            return false;
        };
        let Some(macro_def) = self.hir.macro_def(definition) else {
            return false;
        };
        self.expander.hygiene().def_site_of(ctx) == macro_def.def_site
    }

    /// Returns the macro a token of the current unit was expanded from.
    ///
    /// The declarations of a unit an item call produced are the macro's
    /// template, so a call among them resolves like a call in its body would.
    fn unit_macro(&self) -> Option<DefId> {
        let (parent, item, _) = self.files[self.current_unit].origin?;
        self.item_call_expansions
            .get(&(parent, item))
            .map(|expansion| expansion.definition)
    }

    /// Returns the macro whose template is being lowered.
    ///
    /// A body expansion is the innermost one; otherwise the current unit's
    /// declarations are the template of the call that produced it.
    fn enclosing_definition(&self) -> Option<DefId> {
        self.self_macro.or_else(|| self.unit_macro())
    }

    /// Returns the definition already declared for `name` in the same scope.
    pub(super) fn module_name_conflict(
        &self,
        namespace: Namespace,
        name: Symbol,
        ctx: SyntaxContextId,
    ) -> Option<DefId> {
        if ctx != SyntaxContextId::ROOT {
            return self.marked_name(namespace, name, ctx);
        }
        self.module_name(self.current_module, namespace, name)
    }

    /// Records a module-level name in the scope of its name token.
    ///
    /// A `ROOT` name joins the context-free namespace maps, where every token
    /// finds it. A marked name joins `marked_names` and is visible only to
    /// tokens carrying the same context.
    pub(super) fn insert_module_name(
        &mut self,
        namespace: Namespace,
        name: Symbol,
        ctx: SyntaxContextId,
        definition: DefId,
    ) {
        if ctx != SyntaxContextId::ROOT {
            self.marked_names
                .entry((self.current_module, name, namespace))
                .or_default()
                .push((ctx, definition));
            return;
        }
        self.module_scopes
            .entry(self.current_module)
            .or_default()
            .insert(namespace, name, definition);
    }

    /// Rejects a generated name that code outside the expansion cannot spell.
    ///
    /// A name written literally in a template carries the expansion's context,
    /// so a caller cannot write it. A `public` or `internal` declaration with
    /// such a name is unreachable from its own module, which is almost never
    /// what the macro meant: the macro has to emit a caller-visible name, or
    /// keep the declaration private to the expansion.
    pub(super) fn reject_unspellable_name(
        &mut self,
        definition: DefId,
        item_id: ItemId,
        name: Symbol,
        name_span: Span,
        ctx: SyntaxContextId,
    ) {
        let host = self.files[self.current_unit].host;
        if let Some(host) = host {
            let visible = ctx == SyntaxContextId::ROOT
                || self
                    .expander
                    .hygiene()
                    .scope_set(ctx)
                    .zip(self.expander.hygiene().scope_set(host.caller_ctx))
                    .is_some_and(|(name, caller)| name.is_subset(caller));
            if visible {
                return;
            }
            let declared =
                crate::module::visibility_from(self.ast.item(item_id).modifiers.visibility);
            if declared == seal_def::Visibility::Private {
                return;
            }
            self.error(
                codes::E2333,
                name_span,
                format!(
                    "the generated name `{}` is not visible to the code around the call",
                    self.interner.resolve(name)
                ),
            )
            .help("capture the name from the call, or make the declaration private")
            .emit();
            return;
        }
        if ctx == SyntaxContextId::ROOT {
            return;
        }
        // The declared visibility decides, not the semantic one: a `@test` or
        // `@bench` entry point is made `internal` so the harness can call it,
        // and that is the compiler's visibility, not the author's.
        let declared = crate::module::visibility_from(self.ast.item(item_id).modifiers.visibility);
        if declared == seal_def::Visibility::Private {
            return;
        }
        let _ = definition;
        self.error(
            codes::E2242,
            name_span,
            format!(
                "the generated name `{}` is not visible to the code around the call",
                self.interner.resolve(name)
            ),
        )
        .help(
            "write the name as `#name` or as a backtick template, or make the declaration private",
        )
        .emit();
    }

    /// Resolves a macro in the current module, its imports, its globs, or the
    /// package prelude, in that order.
    pub(super) fn macro_def_lookup(
        &self,
        name: Symbol,
        span: Span,
        report: bool,
        ctx: SyntaxContextId,
    ) -> Option<DefId> {
        if let Some(definition) = self.enclosing_macro(name, ctx, span, report) {
            return Some(definition);
        }
        if let Some(definition) = self.module_def(Namespace::Macro, name, ctx, span, report) {
            return Some(definition);
        }
        if let Some(definition) = self.imported(name, Namespace::Macro, ctx, span) {
            return Some(definition);
        }
        if let Some(selection) = self.glob_selection(name, GlobNamespace::Macro, span, report, ctx)
        {
            let target = selection.single()?;
            let definition = self.item_target_def(target)?;
            if report {
                self.mark_glob_target_used(&selection, target);
            }
            return Some(definition);
        }
        self.prelude_def(name, Namespace::Macro, ctx)
    }

    /// Resolves a call a generated macro's body makes to that macro or a
    /// sibling.
    ///
    /// A recursive call spells the macro's own name, and a call to a macro the
    /// same unit declared spells that name; both are resolved before any lookup,
    /// so a caller's macro with the same spelling cannot capture them. The
    /// rules only apply to tokens carrying the enclosing macro's definition
    /// site, because a captured caller token is written outside the template.
    pub(super) fn enclosing_macro(
        &self,
        name: Symbol,
        ctx: SyntaxContextId,
        span: Span,
        report: bool,
    ) -> Option<DefId> {
        if self.template_origin(ctx) {
            let definition = self.enclosing_definition()?;
            if name == self.hir.definitions().name(definition) {
                return Some(definition);
            }
        }
        let group = self.fragment_group(ctx)?;
        let scope = self.body_scope(ctx)?;
        self.macro_group.get(&(group, name)).copied().or_else(|| {
            self.marked_name_in(
                scope.module,
                Namespace::Macro,
                name,
                scope.ctx,
                span,
                report,
            )
        })
    }

    /// Returns the generated unit whose scope a token in `ctx` may use.
    fn fragment_group(&self, ctx: SyntaxContextId) -> Option<usize> {
        if self.template_origin(ctx) {
            let definition = self.enclosing_definition()?;
            return self.hir.macro_def(definition)?.group;
        }
        self.current_unit_scope(ctx).map(|_| self.current_unit)
    }

    fn module_def(
        &self,
        namespace: Namespace,
        name: Symbol,
        ctx: SyntaxContextId,
        span: Span,
        report: bool,
    ) -> Option<DefId> {
        if let Some(definition) =
            self.marked_name_in(self.current_module, namespace, name, ctx, span, report)
        {
            return Some(definition);
        }
        // A body token of a generated macro shares the scope of the unit that
        // declared it, so a sibling declaration is found before the template
        // origin the token would otherwise resolve at.
        if let Some(scope) = self.body_scope(ctx)
            && let Some(definition) = self
                .marked_name_in(scope.module, namespace, name, scope.ctx, span, report)
                .or_else(|| self.module_name(scope.module, namespace, name))
        {
            return Some(definition);
        }
        self.module_name(self.current_module, namespace, name)
    }

    /// Resolves an unqualified value through the imports visible to `ctx`.
    fn imported_value(
        &self,
        name: Symbol,
        ctx: SyntaxContextId,
        mark_used: bool,
        span: Span,
    ) -> Option<ValueRes> {
        let (value, table_ctx) = self.imported_value_with_context(name, ctx, span)?;
        if mark_used {
            self.mark_import_used(name, table_ctx);
        }
        Some(value)
    }

    /// Resolves an unqualified value, reporting which table matched.
    ///
    /// Two maximal marked tables that both bind the name are incomparable, so
    /// the lookup reports `E2341` instead of preferring whichever table was
    /// walked first. A source table has lower priority than a marked one and
    /// never overrides it.
    fn imported_value_with_context(
        &self,
        name: Symbol,
        ctx: SyntaxContextId,
        span: Span,
    ) -> Option<(ValueRes, SyntaxContextId)> {
        let mut marked: Option<(ValueRes, SyntaxContextId, DefId)> = None;
        for (table_ctx, table, is_marked) in self.import_tables(ctx) {
            let Some(value) = self.value_from_import(table, name) else {
                continue;
            };
            if is_marked {
                let definition = value_res_definition(&value);
                if let Some((_, _, first)) = &marked
                    && *first != definition
                {
                    self.report_ambiguous(name, span, *first, definition);
                    return None;
                }
                marked = Some((value, table_ctx, definition));
                continue;
            }
            if marked.is_some() {
                continue;
            }
            return Some((value, table_ctx));
        }
        marked.map(|(value, table_ctx, _)| (value, table_ctx))
    }

    /// Resolves `name` as a value through one import table.
    fn value_from_import(&self, table: &ImportTable, name: Symbol) -> Option<ValueRes> {
        let binding = table.get(name)?;
        match binding.target {
            crate::module::ImportTarget::Item {
                module,
                name: target,
                ..
            } => self
                .module_item(module, target, Namespace::Value)
                .map(|(definition, _)| self.value_res_for(definition)),
            crate::module::ImportTarget::Variant {
                module,
                enum_name,
                variant_name,
            } => self.imported_variant(module, enum_name, variant_name),
            _ => None,
        }
    }

    /// Records that the import of `name` in `table_ctx` was used.
    fn mark_import_used(&self, name: Symbol, table_ctx: SyntaxContextId) {
        if table_ctx == SyntaxContextId::ROOT {
            if let Some(used) = self.used_imports.borrow_mut().get_mut(self.current_file) {
                used.insert(name);
            }
        } else {
            self.marked_used_imports
                .borrow_mut()
                .entry(table_ctx)
                .or_default()
                .insert(name);
        }
    }

    /// Resolves one variant import to its canonical definition.
    fn imported_variant(
        &self,
        module: ModuleId,
        enum_name: Symbol,
        variant_name: Symbol,
    ) -> Option<ValueRes> {
        let enum_def = self.module_name(module, Namespace::Type, enum_name)?;
        let variant = self.hir.variant(enum_def, variant_name)?;
        let adt = self.hir.adt(enum_def)?;
        let def = self.hir.ty_ctxt().adt(adt).variant(variant)?.def;
        Some(ValueRes::Variant {
            adt: enum_def,
            variant,
            def,
        })
    }

    /// Resolves an unqualified name through the imports visible to `ctx`.
    fn imported(
        &self,
        name: Symbol,
        namespace: Namespace,
        ctx: SyntaxContextId,
        span: Span,
    ) -> Option<DefId> {
        let mut marked: Option<(DefId, SyntaxContextId)> = None;
        for (table_ctx, table, is_marked) in self.import_tables(ctx) {
            let Some(definition) = self.definition_from_import(table, name, namespace) else {
                continue;
            };
            if is_marked {
                if let Some((first, _)) = marked
                    && first != definition
                {
                    self.report_ambiguous(name, span, first, definition);
                    return None;
                }
                marked = Some((definition, table_ctx));
                continue;
            }
            if marked.is_some() {
                continue;
            }
            self.mark_import_used(name, table_ctx);
            return Some(definition);
        }
        if let Some((definition, table_ctx)) = marked {
            self.mark_import_used(name, table_ctx);
            return Some(definition);
        }
        None
    }

    /// Resolves `name` as `namespace` through one import table.
    fn definition_from_import(
        &self,
        table: &ImportTable,
        name: Symbol,
        namespace: Namespace,
    ) -> Option<DefId> {
        let binding = table.get(name)?;
        let crate::module::ImportTarget::Item {
            module,
            name: target,
            namespace: target_namespace,
        } = binding.target
        else {
            return None;
        };
        self.published_name(module, target, target_namespace, namespace)
    }

    /// Returns `true` when an import or glob of `name` failed to resolve.
    pub(super) fn import_failed(&self, name: Symbol, ctx: SyntaxContextId) -> bool {
        self.import_tables(ctx)
            .any(|(_, table, _)| table.is_poisoned(name))
            || self.glob_ambiguous(name, ctx)
    }

    /// Resolves a module binding visible to `ctx`.
    pub(super) fn imported_module(
        &self,
        name: Symbol,
        span: Span,
        ctx: SyntaxContextId,
    ) -> Option<ModuleId> {
        let mut marked: Option<(ModuleId, SyntaxContextId)> = None;
        for (table_ctx, table, is_marked) in self.import_tables(ctx) {
            let Some(binding) = table.get(name) else {
                continue;
            };
            let crate::module::ImportTarget::Module { module } = binding.target else {
                continue;
            };
            if is_marked {
                if let Some((first, _)) = marked
                    && first != module
                {
                    self.report_module_ambiguous(name, span, first, module);
                    return None;
                }
                marked = Some((module, table_ctx));
                continue;
            }
            if marked.is_some() {
                continue;
            }
            self.mark_import_used(name, table_ctx);
            return Some(module);
        }
        if let Some((module, table_ctx)) = marked {
            self.mark_import_used(name, table_ctx);
            return Some(module);
        }
        self.glob_module(name, span, true, ctx)
    }

    /// Emits use-site warnings for imports and re-exports.
    ///
    /// An import is a source-level use even when the local binding is unused.
    /// A re-export is also a use of its canonical target, so both warn at the
    /// span of the import path. Diagnostics are emitted after every definition
    /// exists, which is why this runs at the end of lowering.
    fn warn_deprecated_imports(&mut self) {
        for (_, _, binding) in self.hir.module_exports().collect::<Vec<_>>() {
            let crate::module::ExportTarget::Item {
                module,
                name,
                namespace,
            } = binding.target
            else {
                continue;
            };
            let definition = self.module_name(module, namespace, name);
            if let Some(definition) = definition {
                self.warn_deprecated(definition, binding.span);
            }
        }
    }

    /// Resolves the re-exports the generated units declare.
    ///
    /// Collection happens once per unit, when the unit is appended, so a
    /// `public use` of a name a later round generates still resolves. This pass
    /// reports the ones that never did.
    fn finish_generated_reexports(&mut self) {
        let pending = std::mem::take(&mut self.generated_reexports);
        reexports::resolve_pending(&mut self.graph, pending, &self.dcx, &self.interner, true);
        let exports = self.graph.exports.clone();
        self.hir_mut().refresh_exports(exports);
    }

    /// Emits `unused_import` for every binding the file never resolved.
    fn finish_imports(&mut self) {
        self.warn_deprecated_imports();
        let tables = self.imports.clone();
        for (file, table) in tables.iter().enumerate() {
            let mut used = self
                .used_imports
                .borrow()
                .get(file)
                .cloned()
                .unwrap_or_default();
            self.mark_inactive_test_uses(file, table, &mut used);
            let used_globs = self
                .used_globs
                .borrow()
                .get(file)
                .cloned()
                .unwrap_or_default();
            self.report_unused_imports(table, &used, &used_globs);
        }
        // A generated import is private to its expansion, so its own tokens are
        // the only ones that can use it.
        let marked = std::mem::take(&mut self.marked_imports);
        for (ctx, table) in &marked {
            let used = self
                .marked_used_imports
                .borrow()
                .get(ctx)
                .cloned()
                .unwrap_or_default();
            let used_globs = self
                .marked_used_globs
                .borrow()
                .get(ctx)
                .cloned()
                .unwrap_or_default();
            self.report_unused_imports(table, &used, &used_globs);
        }
        self.marked_imports = marked;
    }

    /// Reports the unused globs and bindings of one import table.
    fn report_unused_imports(
        &mut self,
        table: &ImportTable,
        used: &FxHashSet<Symbol>,
        used_globs: &FxHashSet<usize>,
    ) {
        {
            for (glob_index, glob) in table.globs() {
                if used_globs.contains(&glob_index) {
                    continue;
                }
                self.dcx
                    .warning("the glob import is never used")
                    .lint(seal_diagnostics::UNUSED_IMPORT)
                    .primary(glob.span, "this glob is unused")
                    .help("remove it, or use at least one of the names it provides")
                    .suggestion("remove the unused import", vec![(glob.span, String::new())])
                    .emit();
            }
            for (name, binding) in table.iter() {
                match binding.target {
                    crate::module::ImportTarget::Item {
                        module,
                        name: target,
                        namespace,
                    } => {
                        if let Some((definition, _)) = self.module_item(module, target, namespace) {
                            self.warn_deprecated(definition, binding.span);
                        }
                    }
                    crate::module::ImportTarget::Variant {
                        module,
                        enum_name,
                        variant_name,
                    } => {
                        if let Some(enum_def) = self.module_name(module, Namespace::Type, enum_name)
                        {
                            self.warn_deprecated(enum_def, binding.span);
                            if let Some((_, definition)) =
                                self.variant_definition(enum_def, variant_name)
                            {
                                self.warn_deprecated(definition.def, binding.span);
                            }
                        }
                    }
                    crate::module::ImportTarget::Module { .. } => {}
                }
                if used.contains(&name) {
                    continue;
                }
                self.dcx
                    .warning(format!(
                        "the import `{}` is never used",
                        self.interner.resolve(name)
                    ))
                    .lint(seal_diagnostics::UNUSED_IMPORT)
                    .primary(binding.span, "this import is unused")
                    .help("remove it, or use the imported name")
                    .suggestion(
                        "remove the unused import",
                        vec![(binding.span, String::new())],
                    )
                    .emit();
            }
        }
    }

    /// Builds a diagnostic with this phase's codes.
    pub(super) fn error(
        &self,
        code: ErrorCode,
        span: Span,
        message: impl Into<String>,
    ) -> ErrorBuilder<'_> {
        let dcx = self.query_dcx.as_deref().unwrap_or(&self.dcx);
        let builder = dcx.error(message).code(code.diag_code()).primary(span, "");
        // A body error is inside the expansion that is running; a generated
        // declaration is read later, so its expansion is the unit it came from.
        match self.current_expansion().or_else(|| self.unit_expansion()) {
            Some(expansion) => builder.expansion(expansion),
            None => builder,
        }
    }

    /// Returns the expansion whose body is being lowered, as a diagnostic
    /// field.
    ///
    /// Only the innermost expansion is reported: a consumer can follow the
    /// parent identifiers to the outermost call.
    fn current_expansion(&self) -> Option<seal_diagnostics::ExpansionInfo> {
        let trace = *self.expansion_traces.last()?;
        let record = self
            .hir
            .expansions()
            .iter()
            .find(|record| record.trace == trace)?;
        Some(seal_diagnostics::ExpansionInfo {
            rule: record.rule_index,
            mark: record.mark.as_u32(),
            parent: record.parent,
            call_site: record.call_span,
        })
    }

    /// Reports `E2240` when a path in an expansion body names an item that
    /// exists only at the call site.
    ///
    /// A body resolves beside its definition, so this is not a misspelling: the
    /// item is real and it is in the wrong module for this position. Returns
    /// `true` when it reported, so the caller does not add the generic "not
    /// found" diagnostic on top.
    pub(super) fn report_def_site_invisible(&self, name: Symbol, span: Span) -> bool {
        let visible_at_call = self
            .expansion_callers
            .last()
            .copied()
            .is_some_and(|caller| {
                self.hir
                    .items_in_module(caller)
                    .into_iter()
                    .any(|definition| self.hir.definitions().name(definition) == name)
            });
        if !visible_at_call {
            return false;
        }
        self.error(
            codes::E2240,
            span,
            format!(
                "the macro body cannot see `{}`: it is declared in the module that calls the macro",
                self.interner.resolve(name)
            ),
        )
        .help(
            "import it beside the macro definition, or pass it through a capture and write `#name`",
        )
        .note("the body resolves names beside the definition, not at the call site")
        .emit();
        true
    }

    /// Reports one failure of the expansion engine.
    ///
    /// The engine owns the message, the secondary labels, the help, and the notes
    /// of a code, so both lowering paths (a body call and an item call) report a
    /// definition or call error through this one adapter and cannot drift apart.
    ///
    /// A budget error leaves the engine without the call chain, because the
    /// chain is made of definitions the lowering resolved; the adapter fills it
    /// in before the text is built.
    pub(super) fn report_expand_error(&mut self, error: &seal_expand::ExpandError) {
        let error = match error {
            seal_expand::ExpandError::Budget {
                span,
                kind,
                limit,
                chain,
            } if chain.is_empty() => seal_expand::ExpandError::Budget {
                span: *span,
                kind: *kind,
                limit: *limit,
                chain: self.expansion_chain(),
            },
            other => other.clone(),
        };
        let mut diagnostic = self.error(error.code(), error.span(), error.message());
        for (span, label) in error.secondaries() {
            diagnostic = diagnostic.secondary(span, label);
        }
        for note in error.notes() {
            diagnostic = diagnostic.note(note);
        }
        // A budget error already names the chain it walked; every other call
        // error says which expansions contained the call, outermost first, so
        // the reader can walk from the call back to the definition.
        if !matches!(&error, seal_expand::ExpandError::Budget { .. }) {
            let chain = self.expansion_chain();
            if !chain.is_empty() {
                let steps: Vec<String> = chain.iter().map(|name| format!("`{name}`")).collect();
                diagnostic = diagnostic.note(format!(
                    "the call is inside the expansion of {}",
                    steps.join(" -> ")
                ));
            }
        }
        if let Some(help) = error.help() {
            diagnostic = diagnostic.help(help);
        }
        diagnostic.emit();
    }

    /// Returns the names of the macros whose expansion contains this position,
    /// outermost first.
    ///
    /// A body call keeps its enclosing expansions on a stack; an item call keeps
    /// them on the generated unit it is lowering, so a budget error inside
    /// either path can name the same chain the user wrote.
    fn expansion_chain(&self) -> Vec<String> {
        let definitions: Vec<DefId> = if self.expansion_stack.is_empty() {
            self.item_call_chain(self.current_unit)
                .into_iter()
                .map(|(definition, _)| definition)
                .collect()
        } else {
            self.expansion_stack
                .iter()
                .map(|(definition, _)| *definition)
                .collect()
        };
        definitions
            .into_iter()
            .map(|definition| {
                let name = self.hir.definitions().name(definition);
                self.interner.resolve(name).to_owned()
            })
            .collect()
    }

    /// Reports a duplicate declared by two different files.
    pub(super) fn duplicate(
        &mut self,
        first: DefId,
        name_span: Span,
        message: String,
        same_namespace: ErrorCode,
    ) {
        let first_span = self.hir.definitions().get(first).name_span;
        let first_file = self.hir.definitions().file(first);
        let file = self.files[self.current_unit].file;
        let code = if self.files[self.current_unit].host.is_some() {
            codes::E2332
        } else if first_file.is_some_and(|first_file| first_file != file) {
            codes::E2083
        } else {
            same_namespace
        };
        self.error(code, name_span, message)
            .secondary(first_span, "first defined here")
            .help("give each definition a distinct name")
            .emit();
    }

    /// Creates a definition in the current module.
    fn define(&mut self, mut data: DefData) -> DefId {
        data.package = self.current_package;
        data.instance = self.current_instance;
        data.module = self.current_module;
        data.file = Some(self.files[self.current_unit].file);
        data.expansion = self
            .expansion_traces
            .last()
            .copied()
            .or_else(|| self.item_call_trace(self.current_unit))
            .map(seal_expand::TraceId::as_u32);
        let definition = self.hir_mut().define(data);
        // A declaration of a unit an item call produced is generated, and every
        // tool that lists user code needs to know it.
        if self.files[self.current_unit].origin.is_some() {
            self.hir_mut().mark_generated(definition);
        }
        definition
    }

    /// Returns the validated `@supermacro` contract of `item_id`, if any.
    pub(super) fn supermacro_spec_of(
        &self,
        item_id: ItemId,
    ) -> Option<&seal_attributes::SupermacroSpec> {
        self.item_attributes
            .get(&(self.current_unit, item_id))?
            .iter()
            .find_map(|attribute| match &attribute.kind {
                AttributeKind::Supermacro(spec) => Some(spec),
                _ => None,
            })
    }

    /// Creates a top-level item definition and records its declared visibility.
    pub(super) fn define_item(&mut self, item_id: ItemId, data: DefData) -> DefId {
        let modifiers = self.ast.item(item_id).modifiers;
        let definition = self.define(data);
        let attributes = self
            .item_attributes
            .get(&(self.current_unit, item_id))
            .cloned()
            .unwrap_or_default();
        let is_test_attribute = attributes
            .iter()
            .any(|attribute| attribute.kind == AttributeKind::Test);
        let is_bench_attribute = attributes
            .iter()
            .any(|attribute| attribute.kind == AttributeKind::Bench);
        let typed_deprecation = attributes
            .iter()
            .find_map(|attribute| match attribute.kind {
                AttributeKind::Deprecated(deprecation) => Some(deprecation),
                _ => None,
            });
        let typed_cfg = attributes
            .iter()
            .find_map(|attribute| match attribute.kind {
                AttributeKind::Cfg(condition) => Some(condition),
                _ => None,
            });
        self.hir_mut().insert_attributes(definition, attributes);
        // A rejected macro contract leaves an ordinary function behind. The
        // record is by definition so collection and definition compilation can
        // ask one question: is this declaration a macro?
        if self
            .invalid_supermacro_items
            .contains(&(self.current_unit, item_id))
        {
            self.invalid_supermacros.insert(definition);
        }
        // The generated harness lives in the package root, outside the module
        // that declares a test or benchmark. Making an entry point internal
        // under its own configuration keeps it reachable without exposing it in
        // normal builds, where the harness does not exist.
        let is_bench = modifiers.is_bench || is_bench_attribute;
        let harness_visible = (is_test_attribute
            && self.hir.package(self.current_package).cfg.test)
            || (is_bench && self.hir.package(self.current_package).cfg.bench);
        let visibility = if harness_visible {
            seal_ast::Visibility::Internal
        } else {
            modifiers.visibility
        };
        self.hir_mut()
            .definitions_mut()
            .set_visibility(definition, crate::module::visibility_from(visibility));
        self.hir_mut()
            .definitions_mut()
            .set_bench(definition, is_bench);
        self.hir_mut()
            .definitions_mut()
            .set_deprecated(definition, modifiers.deprecated.or(typed_deprecation));
        let docs = self.ast.item(item_id).docs;
        self.hir_mut()
            .definitions_mut()
            .set_doc_span(definition, docs);
        if let Some(condition) = typed_cfg.or(modifiers.cfg) {
            let text = crate::cfg::format(&self.ast, condition, &self.interner);
            let symbol = self.interner.intern(&text);
            self.hir_mut()
                .definitions_mut()
                .set_cfg(definition, Some(symbol));
        }
        definition
    }

    /// Creates a field definition and records its declared visibility.
    pub(super) fn define_field(
        &mut self,
        visibility: seal_ast::Visibility,
        data: DefData,
    ) -> DefId {
        let definition = self.define(data);
        self.hir_mut()
            .definitions_mut()
            .set_visibility(definition, crate::module::visibility_from(visibility));
        definition
    }

    /// Reports an implementation written outside the package that owns its type
    /// or trait.
    ///
    /// Returns `true` when the implementation is an orphan. The declaration is
    /// still lowered, so later diagnostics do not cascade from the missing
    /// implementation.
    pub(super) fn check_orphan_impl(
        &mut self,
        type_def: Option<DefId>,
        trait_def: Option<DefId>,
        span: Span,
    ) -> bool {
        let local_type =
            type_def.is_some_and(|def| self.hir.definitions().package(def) == self.current_package);
        let local_trait = trait_def
            .is_some_and(|def| self.hir.definitions().package(def) == self.current_package);
        if local_type || local_trait {
            return false;
        }
        let what = match (type_def, trait_def) {
            (_, Some(_)) => "neither the type nor the trait",
            _ => "the type",
        };
        let generated = self.files[self.current_unit].host.is_some();
        let code = if generated {
            codes::E2331
        } else {
            codes::E2082
        };
        let message = if generated {
            format!(
                "a macro cannot generate an implementation: {what} is declared in another package"
            )
        } else {
            format!("this implementation is an orphan: {what} is declared in another package")
        };
        self.error(code, span, message)
            .help("move the implementation into the package that declares it, or wrap the type in a local struct")
            .emit();
        true
    }

    /// Returns the item reference of a definition declared in the current file.
    pub(super) fn item_ref(&self, id: ItemId) -> ItemRef {
        ItemRef {
            unit: self.current_unit,
            id,
        }
    }
}

impl Lowering<'_> {
    /// Lowers a block, entering its scope.
    pub(super) fn lower_block(&mut self, block: AstBlockId) -> HirBlockId {
        seal_cancel::checkpoint();
        self.scopes.push();

        let statement_count = self.ast.block(block).statements.len();
        let mut statements = Vec::with_capacity(statement_count);
        for index in 0..statement_count {
            seal_cancel::checkpoint();
            let statement = self.ast.block(block).statements[index];
            // A statement-position macro call expands to a statement list, so
            // the block splices whatever the call produces instead of lowering
            // one statement for it.
            match self.macro_statement_call(statement) {
                Some(call) => {
                    if let Some(expanded) = self.lower_macro_statements(&call) {
                        statements.extend(expanded);
                    }
                }
                None => statements.push(self.lower_stmt(statement)),
            }
        }
        let mut tail = None;
        if let Some(expr) = self.ast.block(block).tail {
            // A list macro in tail position splices its statements; the block
            // keeps no tail expression and evaluates to unit.
            match self.macro_tail_call(expr) {
                Some(call) => {
                    if let Some(expanded) = self.lower_macro_statements(&call) {
                        statements.extend(expanded);
                    }
                }
                None => tail = Some(self.lower_expr(expr)),
            }
        }
        let span = self.ast.block(block).span;

        self.scopes.pop();
        self.push_block(Block {
            statements,
            tail,
            span,
        })
    }
}
