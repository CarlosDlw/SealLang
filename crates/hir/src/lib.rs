//! The Seal high-level intermediate representation.
//!
//! Lowering turns the parser's [`Ast`](seal_ast::Ast) into a tree where every
//! name is resolved and every syntactic convenience is gone: parentheses are
//! dropped, and each function owns exactly one [`Body`]. A closure owns its own
//! [`BodyKind::Closure`] body and a synthetic environment aggregate whose fields
//! are its captures.
//!
//! The result is total. A name that does not resolve, or a `break` outside a
//! loop, produces a diagnostic (`E2xxx`) and an `Error` node, so consumers can
//! keep walking without special cases.
//!
//! # Resolution
//!
//! Functions are collected before any body is lowered, so a function can call
//! one declared later. Inside a body, names resolve through a stack of ribs:
//! the innermost block wins, `let` bindings shadow parameters and outer
//! bindings, and a binding is not visible in its own initializer. Parameters and
//! bindings become [`DefId`](seal_def::DefId)s carrying their mutability, which
//! later phases use instead of re-reading the source. Inside a closure body, a
//! name from an enclosing body resolves to [`ExprKind::Capture`], so no consumer
//! ever binds an outer local through the scope stack.
//!
//! # Example
//!
//! ```ignore
//! let ast = seal_parser::parse(&lexed, session.diag(), session.interner());
//! let hir = seal_hir::lower(&ast, session.diag(), session.interner());
//! ```

#![warn(missing_docs)]

mod body;
mod builtin;
mod cfg;
mod closure;
mod deprecation;
mod expansion;
mod export;
mod expr;
mod extern_decl;
mod generics;
mod host;
mod id;
mod lower;

use std::sync::Arc;
mod macro_host;
mod macros;
mod module;
mod module_scope;
mod pattern;
mod primitives;
pub mod projection;
mod res;
mod signature;
pub mod trait_solver;
mod traits;

#[cfg(test)]
mod tests;

pub use body::{
    Block, Body, BodyKind, ForSource, MacroProduction, ParamData, Produced, Stmt, StmtKind,
};
pub use builtin::control_flow::{ControlFlowDefs, ControlFlowVariant};
pub use builtin::functions::BuiltinFunction;
pub use builtin::protocols::{Protocol, ProtocolDefs, ProtocolMethod};
pub use builtin::wrappers::CompilerWrapper;
pub use cfg::CfgEnvironment;
pub use closure::{CaptureDef, CaptureSource, ClosureDef};
pub use deprecation::warn_deprecated;
pub use expansion::{
    ExpansionCost, ExpansionForm, ExpansionMode, ExpansionOrigin, Provenance, SupermacroExpansion,
    printed_count,
};
pub use export::Export;
pub use expr::{
    Expr, ExprKind, MethodGenericArg, MethodGenericArgs, OffsetSelector, Place, Projection,
};
pub use extern_decl::{ExternFunction, ExternStatic, LinkDirective};
pub use generics::InherentImpl;
pub use host::HostFunction;
pub use id::{BodyId, HirBlockId, HirExprId, HirPatternId, HirStmtId};
pub use lower::{HeaderSnapshot, Job, LoweredBody, OwnerSource, PackageHeaders};
pub use macro_host::{
    AttributeInvocation, ConstValue, ContextError, DefinitionOutcome, DeriveInvocation, EmptyHost,
    Expansion, ExpansionRequest, GeneratedSource, HelperMember, HelperMemberKind,
    InvocationPosition, MacroDefId, MacroDefinition, MacroHost, PreparedExpansion, TypeQueries,
    TypeQueryError, TypeQueryKind,
};
pub use macros::{ExpansionRecord, MacroCapture, MacroDef, MacroRuleText};
pub use module::{
    ApiTable, ExportBinding, ExportTarget, ImportBinding, ImportTable, ImportTarget, ModuleData,
    ModuleFragment, ModulePath, Namespace, PackageData, PackageDependency, PackagePlan,
    PackagePlanDependency, PackagePlanEntry, PackagePlanFile, PreludeBinding, PreludeSource,
    PreludeTable,
};
pub use module_scope::ModuleScope;
pub use pattern::{MatchArm, Pattern, PatternKind};
pub use primitives::primitive_kind;
pub use res::Res;
pub use signature::FunctionSignature;
pub(crate) use traits::ImplOwner;
pub use traits::{TraitConstLookup, TraitMethodLookup};

/// The result of looking for the default process entry point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainDefinition {
    /// No free function is named `main`.
    Missing,
    /// More than one free function is named `main`.
    Multiple(usize),
    /// Exactly one free function is named `main`.
    Found(DefId),
}

use std::sync::{PoisonError, RwLock};

use seal_ast::Ast;
use seal_attributes::{Attribute, AttributeKind, SupermacroSpec};
use seal_def::{DefData, DefId, DefKind, Definitions, ModuleId, PackageId, Visibility};
use seal_diagnostics::DiagCtxt;
use seal_hash::{FxHashMap, FxHashSet};
use seal_index::{Idx, IndexVec};
use seal_span::{FileId, Span};
use seal_symbol::{Interner, PredefinedSymbol, Symbol};
use seal_ty::{
    AdtId, CAbiProperties, GenericParamDef, Generics, Instance, ParamEnv, ParamTyId, TraitDef,
    TraitImplDef, TraitRef, TyCtxt, TyId, TyKind, VariantIdx,
};

/// How an instance method takes its receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiverKind {
    /// `self: Type` takes the value, moving or copying it.
    Value,
    /// `self: *Type` borrows the receiver for reading.
    Shared,
    /// `self: *mut Type` borrows the receiver for writing.
    Exclusive,
}

/// One source-level use of a `dyn Trait` type.
///
/// The type is recorded during lowering, but object safety can only be checked
/// once every trait definition exists, so validation runs as a final pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynTypeUse {
    /// The lowered trait-object type.
    pub ty: TyId,
    /// The source span of the complete `dyn ...` type.
    pub span: Span,
}

/// One source-level use of a C function signature.
///
/// The signature is recorded during lowering so the checker can validate every
/// parameter and the return type with the same FFI-safety predicate it uses for
/// external declarations. The span points at the complete signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FnSigUse {
    /// The lowered signature type, normally the pointee of a raw pointer.
    pub ty: TyId,
    /// The source span of the signature.
    pub span: Span,
}

/// One source-level use of a const generic parameter.
///
/// A const parameter written directly in a type-level const argument lowers to
/// a [`seal_ty::ConstArg`] without an expression body, so the span is recorded
/// during lowering for diagnostics and editor tooling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConstParamUse {
    /// The const parameter definition the name resolves to.
    pub def: DefId,
    /// The source span of the name.
    pub span: Span,
}

/// The lazily filled cache of lowered type aliases.
///
/// The cache is additive, so a shared read and an interning write never
/// conflict semantically. A read-write lock makes the cache safe for parallel
/// readers while preserving the deep-clone behavior of a copied tree.
#[derive(Debug, Default)]
struct TypeAliases(RwLock<FxHashMap<DefId, TyId>>);

impl TypeAliases {
    fn get(&self, def: DefId) -> Option<TyId> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&def)
            .copied()
    }

    fn insert(&self, def: DefId, target: TyId) {
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(def, target);
    }
}

impl Clone for TypeAliases {
    fn clone(&self) -> Self {
        Self(RwLock::new(
            self.0
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        ))
    }
}

/// The lowered representation of one file.
#[derive(Clone, Debug)]
pub struct Hir {
    definitions: Definitions,
    bodies: IndexVec<BodyId, Body>,
    ty_ctxt: TyCtxt,
    body_of: FxHashMap<DefId, BodyId>,
    adts: FxHashMap<DefId, AdtId>,
    /// The lowered target of every type alias, filled lazily.
    ///
    /// The cell is what lets a query lower an alias while the pass shares the
    /// tree with the host: the cache is additive, so a shared read and an
    /// interning write do not conflict.
    type_aliases: TypeAliases,
    variants: FxHashMap<(DefId, Symbol), VariantIdx>,
    traits: FxHashMap<Symbol, DefId>,
    builtin: Option<builtin::BuiltinTraits>,
    trait_impls: traits::TraitImpls,
    /// The associated constants each trait declares, in declaration order.
    ///
    /// A constant is part of its owner's value namespace, so it is stored per
    /// trait and name rather than in the module table. Keeping declaration order
    /// makes every consumer of the list deterministic.
    trait_consts: FxHashMap<DefId, Vec<(Symbol, DefId)>>,
    /// The trait constants whose declaration writes a default value.
    ///
    /// An implementation that omits the name inherits the default, so the
    /// lookup needs the flag. It is recorded while the trait is collected and
    /// not read from the value's body, because bodies are lowered after the
    /// items that use them.
    trait_const_defaults: FxHashSet<DefId>,
    /// Inherent associated functions, in declaration order per type and name.
    ///
    /// Several impl blocks may declare the same name for disjoint instances of
    /// one generic type, so a name maps to every candidate. Choosing one needs
    /// the type arguments or the receiver, which only the caller has.
    methods: FxHashMap<(DefId, Symbol), Vec<DefId>>,
    /// Inherent associated constants, in declaration order per type and name.
    ///
    /// A constant is a member of the type's value namespace, exactly like an
    /// inherent associated function, so `Type::NAME` must find it here before
    /// asking the trait registry. Several impl blocks may declare one name for
    /// disjoint instances, so a name maps to every candidate.
    assoc_consts: FxHashMap<(DefId, Symbol), Vec<DefId>>,
    /// Inherent functions declared by `impl str`, in declaration order per
    /// method name. `str` has no `DefId`, so its methods need a separate
    /// registry from the nominal one.
    str_methods: FxHashMap<Symbol, Vec<DefId>>,
    /// Inherent members declared by `impl <primitive>`, keyed by the primitive's
    /// canonical type and the member name. A primitive has no `DefId`, so its
    /// members need a registry of their own; functions and constants share the
    /// key because they share the value namespace.
    primitive_members: FxHashMap<(TyId, Symbol), Vec<DefId>>,
    receivers: FxHashMap<DefId, ReceiverKind>,
    inherent_impls: Vec<InherentImpl>,
    dyn_types: Vec<DynTypeUse>,
    fn_sigs: Vec<FnSigUse>,
    const_param_uses: Vec<ConstParamUse>,
    extern_functions: FxHashMap<DefId, extern_decl::ExternFunction>,
    extern_function_order: Vec<DefId>,
    host_functions: FxHashMap<DefId, host::HostFunction>,
    host_function_order: Vec<DefId>,
    exports: FxHashMap<DefId, Export>,
    export_order: Vec<DefId>,
    extern_statics: FxHashMap<DefId, extern_decl::ExternStatic>,
    extern_static_order: Vec<DefId>,
    link_directives: Vec<extern_decl::LinkDirective>,
    extern_structs: Vec<AdtId>,
    /// Compiled declarative macros, keyed by definition.
    macro_defs: macros::MacroTable,
    /// The handle of every compiled `@supermacro` definition.
    ///
    /// The front end assigns the handle in declaration order and records it here
    /// only when the host produced a definition, so a call site can tell "this is
    /// a macro" from "this macro failed to compile".
    supermacro_defs: FxHashMap<DefId, MacroDefId>,
    /// The mode each `@supermacro` declaration returns, by definition.
    ///
    /// The mode is read from the return type once, during collection, so a
    /// compiled definition and the call sites that consume it never re-read the
    /// declaration's syntax.
    supermacro_modes: FxHashMap<DefId, Symbol>,
    /// The definition site each `@supermacro` body belongs to.
    ///
    /// A token a `quote!` template produces resolves at the macro's own site,
    /// so the site is interned once, when the definition is compiled, and a
    /// fresh context over it is allocated for every invocation.
    supermacro_sites: FxHashMap<DefId, seal_expand::DefSiteId>,
    /// The signature every function declaration promises, lowered once.
    ///
    /// A macro definition is type-checked before the rest of the package's
    /// bodies exist, so a callee's types cannot be read from its body there.
    /// The declaration is the source of truth for both paths.
    declared_signatures: FxHashMap<DefId, signature::FunctionSignature>,
    /// Completed expansions, in call order.
    expansions: Vec<macros::ExpansionRecord>,
    /// Completed supermacro invocations, in call order.
    ///
    /// Shared with the memo entry that holds them while the package lowers: a
    /// report reads the same allocation the interpreter kept, and a reuse of the
    /// expansion does not copy it.
    supermacro_expansions: Vec<std::sync::Arc<expansion::SupermacroExpansion>>,
    /// The hygiene table when lowering finished, as an owned snapshot.
    ///
    /// The table itself belongs to the pass and is dropped with it; a report
    /// needs the scopes the resolver used, so the pass copies them once here.
    contexts: Vec<seal_expand::ContextSnapshot>,
    closures: FxHashMap<DefId, ClosureDef>,
    closure_adt: FxHashMap<AdtId, DefId>,
    packages: IndexVec<PackageId, module::PackageData>,
    modules: IndexVec<ModuleId, module::ModuleData>,
    /// The declarations of each module, by namespace.
    ///
    /// A module with no declarations has no entry, so a consumer can tell "no
    /// scope" from "empty scope".
    module_scopes: FxHashMap<ModuleId, module_scope::ModuleScope>,
    /// The standard library module a macro declaration sees unqualified.
    ///
    /// The module is part of the compilation, not an installation path: a
    /// compilation without it simply has no macro prelude. Consumers that need
    /// a stable name translate it to its module path before crossing a revision
    /// boundary.
    macro_prelude: Option<ModuleId>,
    file_modules: FxHashMap<FileId, ModuleId>,
    module_children: FxHashMap<(ModuleId, seal_symbol::Symbol), ModuleId>,
    module_exports:
        FxHashMap<(ModuleId, seal_symbol::Symbol, module::ExportNamespace), module::ExportBinding>,
    preludes: FxHashMap<PackageId, module::PreludeTable>,
    imports: FxHashMap<FileId, module::ImportTable>,
    attributes: FxHashMap<DefId, Vec<Attribute>>,
    /// Definitions an item expansion produced, in creation order.
    ///
    /// A generated declaration lives in the invoking module and is otherwise
    /// indistinguishable from a source one, so tools that answer "is this the
    /// user's code" read this table instead of comparing spans.
    generated_defs: Vec<DefId>,
    /// Hidden parameter definitions created for structural parameter patterns.
    synthetic_params: FxHashSet<DefId>,
    api: module::ApiTable,
    primary_package: PackageId,
}

impl Hir {
    /// Lowers a parsed file, reporting name-resolution errors through `dcx`.
    ///
    /// The returned tree is always complete; syntax or names that failed are
    /// represented by `Error` nodes after their diagnostic was emitted.
    pub fn lower(ast: &Ast, dcx: &DiagCtxt, interner: &Interner) -> Self {
        Self::lower_with_c_abi(ast, dcx, interner, CAbiProperties::default())
    }

    /// Lowers a parsed file whose C scalar names resolve for `c_abi`.
    ///
    /// The compiler passes the target's C ABI so `c_char`, `c_long`, and
    /// `c_wchar` have the width and signedness C uses on that target.
    pub fn lower_with_c_abi(
        ast: &Ast,
        dcx: &DiagCtxt,
        interner: &Interner,
        c_abi: CAbiProperties,
    ) -> Self {
        Self::lower_file_with_c_abi(ast, FileId::from_usize(0), dcx, interner, c_abi)
    }

    /// Lowers a parsed file registered under an explicit source-file id.
    ///
    /// A persistent session may compile several generations of one path, each
    /// with its own [`FileId`]. The id must identify the file that produced
    /// `ast`, otherwise every span in the HIR points at the wrong generation.
    pub fn lower_file_with_c_abi(
        ast: &Ast,
        file: FileId,
        dcx: &DiagCtxt,
        interner: &Interner,
        c_abi: CAbiProperties,
    ) -> Self {
        lower::lower_ast(ast, file, dcx, interner, c_abi)
    }

    /// Returns every C-exported function in declaration order.
    pub fn exports(&self) -> &[DefId] {
        &self.export_order
    }

    /// Returns the export record of `def`, if it is C-exported.
    pub fn export(&self, def: DefId) -> Option<&Export> {
        self.exports.get(&def)
    }

    /// Returns the definition table.
    pub fn definitions(&self) -> &Definitions {
        &self.definitions
    }

    /// Returns the validated attributes of `def`, in source order.
    pub fn attributes(&self, def: DefId) -> &[Attribute] {
        self.attributes.get(&def).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Returns whether `def` carries the typed attribute `kind`.
    pub fn has_attribute(&self, def: DefId, kind: AttributeKind) -> bool {
        self.attributes(def)
            .iter()
            .any(|attribute| attribute.kind == kind)
    }

    /// Returns whether `def` is a test entry point.
    ///
    /// The legacy `test` word is normalized to `AttributeKind::Test` during
    /// parsing, so this is the only semantic representation.
    pub fn is_test(&self, def: DefId) -> bool {
        self.has_attribute(def, AttributeKind::Test)
    }

    /// Returns the validated contract of a `@supermacro` definition.
    ///
    /// The contract is validated once, during attribute lowering, and stored
    /// with the attributes, so later phases consume it without re-parsing the
    /// declaration. `None` means the definition is not a macro, including the
    /// case where `@supermacro` was written but its arguments were invalid.
    pub fn supermacro_spec(&self, def: DefId) -> Option<&SupermacroSpec> {
        self.attributes(def)
            .iter()
            .find_map(|attribute| match &attribute.kind {
                AttributeKind::Supermacro(spec) => Some(spec),
                _ => None,
            })
    }

    /// Returns whether `def` reports panics at its caller's source location.
    ///
    /// The attribute is only accepted on a statically dispatched function, so
    /// a `true` answer implies the function's ABI carries the hidden caller
    /// location argument.
    pub fn is_track_caller(&self, def: DefId) -> bool {
        self.has_attribute(def, AttributeKind::TrackCaller)
    }

    /// Returns whether `def` may call host operations as a macro helper.
    ///
    /// A macro helper is reachable only from a macro body or from another
    /// helper, so its host calls always have an invocation to dispatch into.
    pub fn is_macro_helper(&self, def: DefId) -> bool {
        self.has_attribute(def, AttributeKind::MacroHelper)
    }

    /// Returns every package in the compilation.
    pub fn packages(&self) -> &IndexVec<PackageId, module::PackageData> {
        &self.packages
    }

    /// Returns the resolved prelude of `package`, if it has one.
    pub fn prelude(&self, package: PackageId) -> Option<&module::PreludeTable> {
        self.preludes.get(&package)
    }

    /// Returns the standard library module a macro declaration sees unqualified.
    ///
    /// The module is found by package fact and by the `supermacro::prelude`
    /// path, never by a name a package can shadow. `None` means this compilation
    /// has no such module.
    pub fn macro_prelude(&self) -> Option<ModuleId> {
        self.macro_prelude
    }

    /// Records the macro-prelude module once the package is lowered.
    pub(crate) fn set_macro_prelude(&mut self, module: Option<ModuleId>) {
        self.macro_prelude = module;
    }

    /// Returns every module in the compilation.
    pub fn modules(&self) -> &IndexVec<ModuleId, module::ModuleData> {
        &self.modules
    }

    /// Returns every source file that contributed to this compilation.
    ///
    /// The list is sorted by [`FileId`] so fingerprints are deterministic. A
    /// persistent session may have older generations of the same path in its
    /// source map; those files are not part of this HIR and are not returned.
    pub fn source_files(&self) -> Vec<FileId> {
        let mut files: Vec<FileId> = self.file_modules.keys().copied().collect();
        files.sort_unstable();
        files
    }

    /// Returns one module.
    ///
    /// # Panics
    ///
    /// Panics if `id` did not come from this compilation.
    pub fn module(&self, id: ModuleId) -> &module::ModuleData {
        &self.modules[id]
    }

    /// Returns one package.
    ///
    /// # Panics
    ///
    /// Panics if `id` did not come from this compilation.
    pub fn package(&self, id: PackageId) -> &module::PackageData {
        &self.packages[id]
    }

    /// Returns the module of the file `file`, if it is part of the compilation.
    pub fn module_of_file(&self, file: FileId) -> Option<ModuleId> {
        self.file_modules.get(&file).copied()
    }

    /// Returns the declarations of `module`, when it declares anything.
    ///
    /// The scope holds only the names declared in the module itself: imports,
    /// re-exports, the prelude, and names an expansion emitted live in their
    /// own tables. A consumer resolving a path composes those tables with this
    /// one.
    pub fn module_scope(&self, module: ModuleId) -> Option<&module_scope::ModuleScope> {
        self.module_scopes.get(&module)
    }

    /// Returns every module that declares at least one name, in module order.
    pub fn module_scopes(
        &self,
    ) -> impl Iterator<Item = (ModuleId, &module_scope::ModuleScope)> + '_ {
        self.module_scopes
            .iter()
            .map(|(module, scope)| (*module, scope))
    }

    /// Returns the module that declares `def`.
    pub fn module_of_def(&self, def: DefId) -> ModuleId {
        self.definitions.module(def)
    }

    /// Returns the package that declares `def`.
    pub fn package_of_def(&self, def: DefId) -> PackageId {
        self.definitions.package(def)
    }

    /// Returns the child module `name` of `parent`.
    ///
    /// A resolved module re-export is a child for path resolution purposes.
    pub fn child_module(&self, parent: ModuleId, name: seal_symbol::Symbol) -> Option<ModuleId> {
        if let Some(module) = self.module_children.get(&(parent, name)).copied() {
            return Some(module);
        }
        let export = self
            .module_exports
            .get(&(parent, name, module::ExportNamespace::Module))?;
        let module::ExportTarget::Module { module } = export.target else {
            return None;
        };
        Some(module)
    }

    /// Returns the re-export binding under `parent::name`, when any.
    ///
    /// A name may be re-exported in more than one namespace; this answers
    /// whether one exists at all. Resolution that needs a specific target asks
    /// for its namespace.
    pub fn module_export(
        &self,
        parent: ModuleId,
        name: seal_symbol::Symbol,
    ) -> Option<&module::ExportBinding> {
        self.module_exports
            .iter()
            .find(|((module, entry, _), _)| *module == parent && *entry == name)
            .map(|(_, binding)| binding)
    }

    /// Returns the canonical `(enum module, enum name, variant name)` for a
    /// variant re-export under `parent::name`.
    pub fn variant_export(
        &self,
        parent: ModuleId,
        name: seal_symbol::Symbol,
    ) -> Option<(ModuleId, seal_symbol::Symbol, seal_symbol::Symbol)> {
        let export = self.module_exports.get(&(
            parent,
            name,
            module::ExportNamespace::Item(module::Namespace::Value),
        ))?;
        let module::ExportTarget::Variant {
            module,
            enum_name,
            variant_name,
        } = export.target
        else {
            return None;
        };
        Some((module, enum_name, variant_name))
    }

    /// Returns every module re-export with its declaring module and name.
    pub fn module_exports(
        &self,
    ) -> impl Iterator<Item = (ModuleId, seal_symbol::Symbol, &module::ExportBinding)> + '_ {
        self.module_exports
            .iter()
            .map(|((module, name, _), binding)| (*module, *name, binding))
    }

    /// Returns the imports of one file.
    pub fn imports(&self, file: FileId) -> Option<&module::ImportTable> {
        self.imports.get(&file)
    }

    /// Returns the public API table.
    pub fn api(&self) -> &module::ApiTable {
        &self.api
    }

    pub(crate) fn api_mut(&mut self) -> &mut module::ApiTable {
        &mut self.api
    }

    /// Returns the package this compilation produced.
    pub fn primary_package(&self) -> PackageId {
        self.primary_package
    }

    /// Returns `true` when `def` is part of the package's public API.
    pub fn is_public_api(&self, def: DefId) -> bool {
        self.definitions.visibility(def) == Visibility::Public
            && self.modules[self.definitions.module(def)].exposed
    }

    /// Returns every top-level item declared in `module`, in source order.
    pub fn items_in_module(&self, module: ModuleId) -> Vec<DefId> {
        let mut items: Vec<DefId> = self
            .definitions
            .iter_enumerated()
            .filter(|(_, data)| data.module == module && data.parent.is_none())
            .map(|(id, _)| id)
            .collect();
        items.sort_by_key(|def| self.definitions.get(*def).span.lo());
        items
    }

    /// Returns `true` when `def` is reachable from `from`.
    ///
    /// A private item is reachable in its own module and in descendants of that
    /// module. An internal item is reachable anywhere in its package. A public
    /// item is reachable from another package only when every module on its path
    /// is exposed.
    pub fn is_visible_from(&self, def: DefId, from: ModuleId) -> bool {
        // Compiler-owned traits are part of the language surface and are
        // installed before user modules exist, so they have no exposed module
        // to navigate. Their names and protocol methods are always visible.
        if self.is_builtin_def(def) {
            return true;
        }
        let target = self.definitions.module(def);
        let target_package = self.definitions.package(def);
        let from_package = self.modules[from].package;
        if target_package == from_package {
            return match self.definitions.visibility(def) {
                Visibility::Private => self.modules[from]
                    .path
                    .starts_with(&self.modules[target].path),
                Visibility::Internal | Visibility::Public => true,
            };
        }
        self.definitions.visibility(def) == Visibility::Public && self.modules[target].exposed
    }

    /// Returns the public items of the package's API, in declaration order.
    pub fn public_items(&self) -> &[DefId] {
        self.api.items()
    }

    /// Returns the type context that owns every lowered type.
    pub fn ty_ctxt(&self) -> &TyCtxt {
        &self.ty_ctxt
    }

    /// Returns all bodies, indexable by [`BodyId`].
    pub fn bodies(&self) -> &IndexVec<BodyId, Body> {
        &self.bodies
    }

    /// Returns a body.
    ///
    /// # Panics
    ///
    /// Panics if `id` did not come from this tree.
    pub fn body(&self, id: BodyId) -> &Body {
        &self.bodies[id]
    }

    /// Returns the ID of the body owned by `owner`, if it has one.
    pub fn body_id_of(&self, owner: DefId) -> Option<BodyId> {
        self.body_of.get(&owner).copied()
    }

    /// Returns the body owned by `owner`, if it has one.
    pub fn body_of(&self, owner: DefId) -> Option<&Body> {
        self.body_id_of(owner).map(|id| &self.bodies[id])
    }

    /// Returns the return type of `owner`'s body.
    ///
    /// A const expression body lowered for an explicit method const argument
    /// receives its return type from type checking before any other phase
    /// reads it, so the resolved type takes precedence over the body field.
    pub fn body_ret(&self, owner: DefId) -> Option<TyId> {
        self.ty_ctxt
            .declared_ret(owner)
            .or_else(|| self.ty_ctxt.deferred_const_ret(owner))
            .or_else(|| self.body_of(owner).and_then(|body| body.ret))
    }

    /// Returns whether `owner`'s body waits for a return type from method
    /// resolution.
    pub fn is_deferred_const_body(&self, owner: DefId) -> bool {
        self.ty_ctxt.is_deferred_const_body(owner)
    }

    /// Returns whether calling `function` requires an `unsafe` block.
    ///
    /// A function with a body carries the marker on that body. A trait method
    /// without a body has no body of its own, so its declaration supplies the
    /// marker instead.
    pub fn is_unsafe_function(&self, function: DefId) -> bool {
        if self.definitions.get(function).kind == DefKind::ExternFunction {
            return true;
        }
        if let Some(body) = self.body_of(function) {
            return body.is_unsafe;
        }
        let definition = self.definitions.get(function);
        if definition.kind != DefKind::TraitMethod {
            return false;
        }
        let Some(parent) = definition.parent else {
            return false;
        };
        self.trait_definition(parent).is_some_and(|declaration| {
            declaration
                .methods
                .iter()
                .any(|method| method.def == function && method.is_unsafe)
        })
    }

    /// Returns the place denoted by `expr` of `body`, when it denotes storage.
    ///
    /// A local path is a place rooted at its definition; a capture is a place
    /// rooted at its synthetic environment binding; `*reference` is the place
    /// reached by one dereference; a field access projects from its base place.
    /// Borrows, calls, and literals are not places. Assignment and update
    /// targets are expressions, so this is how a consumer asks whether the
    /// target is assignable without matching on the tree.
    ///
    /// The walk is over the body's own arena, while the closure environments a
    /// capture names live in the tree, so the caller supplies both.
    pub fn place(&self, body: &Body, expr: HirExprId) -> Option<Place> {
        match body.expr(expr).kind {
            ExprKind::Path {
                res: Res::Local(def) | Res::Const(def) | Res::Static(def),
                ..
            } => Some(Place::local(def)),
            ExprKind::Deref { operand } => self.place(body, operand).map(Place::deref),
            ExprKind::Field { base, name, .. } => {
                self.place(body, base).map(|place| place.field(name))
            }
            ExprKind::TupleField { base, index, .. } => self
                .place(body, base)
                .map(|place| place.tuple_field(index as usize)),
            ExprKind::Index { base, index } => {
                self.place(body, base).map(|place| place.index(index))
            }
            // A capture is a place rooted at the synthetic binding that names
            // its environment slot, so field and index projections work without
            // a new place root.
            ExprKind::Capture { closure, index } => self
                .closures
                .get(&closure)
                .and_then(|closure| closure.captures.get(index as usize))
                .map(|capture| Place::local(capture.binding)),
            _ => None,
        }
    }

    /// Returns the aggregate reserved for the nominal type definition `def`.
    ///
    /// Structs and enums both reserve one aggregate; use the type context to
    /// distinguish them when the distinction matters. A type alias has no
    /// aggregate of its own; use [`Hir::type_alias_target`] to reach its
    /// expanded type.
    pub fn adt(&self, def: DefId) -> Option<AdtId> {
        self.adts.get(&def).copied()
    }

    /// Returns the expanded target of the type alias `def`.
    ///
    /// The target is stored with the alias's generic parameters still in
    /// place. A use must substitute the supplied arguments before consuming
    /// it. A missing entry means the alias never finished lowering; the
    /// alias use produced an error type and the caller keeps recovering.
    pub fn type_alias_target(&self, def: DefId) -> Option<TyId> {
        self.type_aliases.get(def)
    }

    /// Returns the variant of the enum `type_def` named `name`.
    ///
    /// The registry is keyed by the enum definition, so a variant name is only
    /// found through its own enum. Structs have no entries.
    pub fn variant(&self, type_def: DefId, name: Symbol) -> Option<VariantIdx> {
        self.variants.get(&(type_def, name)).copied()
    }

    /// Returns the table that maps an aggregate and a name to its variant.
    ///
    /// A frozen view copies it: a run that reads an outcome asks which variant
    /// `Ok` and `Failed` name, and it must ask the same table the front end
    /// used, not a name lookup it rebuilt.
    pub fn variant_table(&self) -> &FxHashMap<(DefId, Symbol), VariantIdx> {
        &self.variants
    }

    /// Returns the impl function named `name` attached to `type_def`.
    ///
    /// The lookup covers methods and associated functions. Use
    /// [`Hir::receiver`] to distinguish them.
    pub fn method(&self, type_def: DefId, name: Symbol) -> Option<DefId> {
        let candidates = self.methods(type_def, name);
        (candidates.len() == 1).then(|| candidates[0])
    }

    /// Returns every inherent function `name` declared for `type_def`.
    ///
    /// The candidates are in declaration order. Each one belongs to an impl
    /// block whose self type may restrict the instances where it applies.
    pub fn methods(&self, type_def: DefId, name: Symbol) -> &[DefId] {
        self.methods
            .get(&(type_def, name))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Returns every inherent constant `name` declared for `type_def`.
    ///
    /// The candidates are in declaration order. Each one belongs to an impl
    /// block whose self type may restrict the instances where it applies, the
    /// same way an inherent associated function does.
    pub fn inherent_consts(&self, type_def: DefId, name: Symbol) -> &[DefId] {
        self.assoc_consts
            .get(&(type_def, name))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Returns the trait constant `name` implemented by `type_def`.
    ///
    /// Inherent constants are not considered here: callers try
    /// [`Hir::inherent_consts`] first, so an inherent constant shadows a trait
    /// constant with the same name.
    pub fn trait_const_of(&self, type_def: DefId, name: Symbol) -> TraitConstLookup {
        self.trait_impls
            .lookup_const(type_def, name, |trait_ref, name| {
                self.trait_const(trait_ref.trait_def, name)
                    .filter(|constant| self.trait_const_has_default(*constant))
            })
    }

    /// Returns the constant `name` an implemented trait supplies for a primitive.
    ///
    /// `primitive` is the canonical type of the primitive (`i32`, `u8`, `bool`,
    /// and so on). The search covers implementations written for that primitive
    /// and blanket implementations, exactly like [`Hir::trait_const_of`] does for
    /// a declared type.
    pub fn primitive_const_of(&self, primitive: seal_ty::TyId, name: Symbol) -> TraitConstLookup {
        self.trait_impls
            .lookup_const_primitive(primitive, name, |trait_ref, name| {
                self.trait_const(trait_ref.trait_def, name)
                    .filter(|constant| self.trait_const_has_default(*constant))
            })
    }

    /// Returns the inherent `impl str` method named `name`.
    ///
    /// The lookup succeeds only when exactly one method has the name. Use
    /// [`Hir::str_methods`] when every declaration is needed, such as when
    /// reporting a duplicate or choosing among candidates.
    pub fn str_method(&self, name: Symbol) -> Option<DefId> {
        let candidates = self.str_methods(name);
        (candidates.len() == 1).then(|| candidates[0])
    }

    /// Returns every inherent member of `primitive` named `name`.
    ///
    /// The candidates are in declaration order. A primitive it has no generic
    /// parameters and no type arguments, so the lookup takes the primitive's
    /// canonical type as the whole key. Functions and constants share the list,
    /// because they share the value namespace of the type.
    pub fn primitive_members(&self, primitive: TyId, name: Symbol) -> &[DefId] {
        self.primitive_members
            .get(&(primitive, name))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Returns every inherent `impl str` method named `name`.
    ///
    /// The candidates are in declaration order. `str` is a primitive, so no
    /// type arguments or impl generics are involved in the lookup.
    pub fn str_methods(&self, name: Symbol) -> &[DefId] {
        self.str_methods
            .get(&name)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Returns the receiver kind of `function`, or `None` when it is associated.
    pub fn receiver(&self, function: DefId) -> Option<ReceiverKind> {
        self.receivers.get(&function).copied()
    }

    /// Returns the trait declared with `name`, if any.
    pub fn trait_def(&self, name: Symbol) -> Option<DefId> {
        self.traits.get(&name).copied()
    }

    /// Returns the semantic declaration of a trait.
    pub fn trait_definition(&self, def: DefId) -> Option<TraitDef> {
        self.ty_ctxt.trait_def(def)
    }

    /// Returns the definition IDs of the compiler-provided protocols.
    ///
    /// # Panics
    ///
    /// Panics only if the HIR was constructed without installing its built-in
    /// protocols, which is an internal invariant violation.
    pub fn protocol_defs(&self) -> ProtocolDefs {
        self.builtin_traits().protocols
    }

    /// Returns the compiler-provided `ControlFlow` enum and its members.
    ///
    /// # Panics
    ///
    /// Panics only if the HIR was constructed without installing its built-in
    /// types, which is an internal invariant violation.
    pub fn control_flow_defs(&self) -> ControlFlowDefs {
        self.builtin_traits().control_flow
    }

    /// Returns the compiler-provided `ControlFlow` enum declaration.
    pub fn control_flow_enum(&self) -> DefId {
        self.control_flow_defs().enum_def()
    }

    /// Returns the aggregate reserved for the compiler-provided `ControlFlow`.
    pub fn control_flow_adt(&self) -> AdtId {
        self.control_flow_defs().adt()
    }

    /// Returns the compiler-provided `Try` trait declaration.
    pub fn try_trait(&self) -> DefId {
        self.protocol_trait(Protocol::Try)
    }

    /// Returns the compiler-provided `Try::branch` declaration.
    pub fn try_branch_method(&self) -> DefId {
        self.protocol_defs()
            .method(Protocol::Try, ProtocolMethod::Branch)
    }

    /// Returns the compiler-provided `FromResidual` trait declaration.
    pub fn from_residual_trait(&self) -> DefId {
        self.protocol_trait(Protocol::FromResidual)
    }

    /// Returns the compiler-provided `FromResidual::from_residual` declaration.
    pub fn from_residual_method(&self) -> DefId {
        self.protocol_defs()
            .method(Protocol::FromResidual, ProtocolMethod::FromResidual)
    }

    /// Returns `true` when `def` is the `ControlFlow` enum declaration.
    pub fn is_control_flow_enum(&self, def: DefId) -> bool {
        self.control_flow_enum() == def
    }

    /// Returns the `Drop` trait declaration installed into every HIR.
    pub fn drop_trait(&self) -> DefId {
        self.builtin_traits().drop.trait_def
    }

    /// Returns the `Drop::drop` method declaration installed into every HIR.
    pub fn drop_method(&self) -> DefId {
        self.builtin_traits().drop.method
    }

    /// Returns `true` when `def` is the `Drop` trait declaration.
    pub fn is_drop_trait(&self, def: DefId) -> bool {
        self.drop_trait() == def
    }

    /// Returns the `Copy` trait declaration installed into every HIR.
    pub fn copy_trait(&self) -> DefId {
        self.builtin_traits().copy.trait_def
    }

    /// Returns `true` when `def` is the `Copy` trait declaration.
    pub fn is_copy_trait(&self, def: DefId) -> bool {
        self.copy_trait() == def
    }

    /// Returns the `CoerceUnsized` trait declaration installed into every HIR.
    pub fn coerce_unsized_trait(&self) -> DefId {
        self.builtin_traits().coerce_unsized.trait_def
    }

    /// Returns `true` when `def` is the `CoerceUnsized` trait declaration.
    pub fn is_coerce_unsized_trait(&self, def: DefId) -> bool {
        self.coerce_unsized_trait() == def
    }

    /// Returns the built-in trait declaration for `kind`.
    pub fn fn_trait(&self, kind: seal_ty::ClosureKind) -> DefId {
        self.builtin_traits().fn_traits.trait_def(kind)
    }

    /// Returns the closure kind named by `trait_def`, if it is a function
    /// trait.
    pub fn fn_trait_kind(&self, trait_def: DefId) -> Option<seal_ty::ClosureKind> {
        self.builtin.as_ref()?.fn_traits.kind(trait_def)
    }

    /// Returns the closure kind named by `name`, if it is a function trait.
    pub fn fn_trait_named(&self, name: Symbol) -> Option<seal_ty::ClosureKind> {
        seal_ty::ClosureKind::ALL
            .into_iter()
            .find(|kind| self.definitions().name(self.fn_trait(*kind)) == name)
    }

    /// Returns `true` when `def` is a function trait declaration.
    pub fn is_fn_trait(&self, def: DefId) -> bool {
        self.fn_trait_kind(def).is_some()
    }

    /// Returns the definition IDs of the compiler-provided function traits.
    pub(crate) fn function_traits(&self) -> &builtin::fn_traits::FnTraits {
        &self.builtin_traits().fn_traits
    }

    /// Returns the call method declared by the function trait `kind`.
    pub fn fn_trait_method(&self, kind: seal_ty::ClosureKind) -> DefId {
        self.builtin_traits().fn_traits.method(kind)
    }

    /// Returns the definition of the built-in opaque `c_void` type.
    pub fn c_void(&self) -> DefId {
        self.builtin_traits().c_void
    }

    /// Returns `true` when `def` is the built-in `c_void` type.
    pub fn is_c_void(&self, def: DefId) -> bool {
        self.c_void() == def
    }

    /// Returns every `extern struct` aggregate, in declaration order.
    pub fn extern_structs(&self) -> &[AdtId] {
        &self.extern_structs
    }

    /// Returns the semantic data of the closure `def`, if it is a closure.
    pub fn closure(&self, def: DefId) -> Option<&ClosureDef> {
        self.closures.get(&def)
    }

    /// Returns every closure in the file, keyed by its definition.
    pub fn closures(&self) -> &FxHashMap<DefId, ClosureDef> {
        &self.closures
    }

    /// Returns the closure whose environment is the aggregate `adt`.
    pub fn closure_for_adt(&self, adt: AdtId) -> Option<DefId> {
        self.closure_adt.get(&adt).copied()
    }

    /// Returns `true` when `def` is a closure expression.
    pub fn is_closure(&self, def: DefId) -> bool {
        self.definitions.kind(def) == DefKind::Closure
    }

    fn builtin_traits(&self) -> &builtin::BuiltinTraits {
        self.builtin
            .as_ref()
            .expect("every HIR installs its built-in traits")
    }

    fn builtin_traits_mut(&mut self) -> &mut builtin::BuiltinTraits {
        self.builtin
            .as_mut()
            .expect("every HIR installs its built-in traits")
    }

    /// Returns the trait definition for `protocol`.
    pub fn protocol_trait(&self, protocol: Protocol) -> DefId {
        self.protocol_defs().trait_def(protocol)
    }

    /// Returns the default process entry point and how many definitions
    /// matched `main`.
    ///
    /// The default entry is the unique free function named `main`. A project
    /// may select a different function for a target, so this only answers the
    /// default question; every layer that needs the default entry reads it
    /// here instead of repeating the search.
    pub fn main_definition(&self) -> MainDefinition {
        let main = PredefinedSymbol::Main.symbol();
        let mut found = None;
        let mut count = 0;
        for (definition, data) in self.definitions.iter_enumerated() {
            if data.kind == DefKind::Function && data.parent.is_none() && data.name == main {
                count += 1;
                found = Some(definition);
            }
        }
        match count {
            0 => MainDefinition::Missing,
            1 => MainDefinition::Found(found.expect("one matching definition was counted")),
            count => MainDefinition::Multiple(count),
        }
    }

    /// Returns the protocol owned by the trait definition `def`.
    pub fn protocol_of_trait(&self, def: DefId) -> Option<Protocol> {
        self.builtin.as_ref()?.protocols.protocol_of_trait(def)
    }

    /// Returns the protocol and method named by a method definition.
    pub fn protocol_method_of(&self, def: DefId) -> Option<(Protocol, ProtocolMethod)> {
        self.builtin.as_ref()?.protocols.protocol_method_of(def)
    }

    /// Returns `true` when `def` is a compiler-provided protocol definition or
    /// one of its generic parameters.
    pub fn is_builtin_def(&self, def: DefId) -> bool {
        if self.protocol_of_trait(def).is_some()
            || self.is_control_flow_enum(def)
            || self.is_drop_trait(def)
            || self.is_copy_trait(def)
            || self.is_coerce_unsized_trait(def)
            || self.is_fn_trait(def)
            || self.is_c_void(def)
        {
            return true;
        }
        self.definitions
            .get(def)
            .parent
            .is_some_and(|parent| self.is_builtin_def(parent))
    }

    /// Returns the generic parameters declared by `owner`.
    ///
    /// An impl method reports the impl as its parent; use
    /// [`Hir::flattened_generics`] for every parameter visible from its body.
    pub fn generics(&self, owner: DefId) -> Option<Generics> {
        self.ty_ctxt.generics(owner)
    }

    /// Returns every parameter visible from `owner`, outermost first.
    pub fn flattened_generics(&self, owner: DefId) -> Vec<GenericParamDef> {
        self.ty_ctxt.flattened_generics(owner)
    }

    /// Returns the bounds visible while checking `owner`.
    pub fn param_env(&self, owner: DefId) -> ParamEnv {
        self.ty_ctxt.param_env(owner)
    }

    /// Returns every trait implementation in declaration order.
    pub fn trait_impls(&self) -> Vec<TraitImplDef> {
        self.ty_ctxt.trait_impls()
    }

    /// Returns every `dyn Trait` use recorded during lowering.
    pub fn dyn_types(&self) -> &[DynTypeUse] {
        &self.dyn_types
    }

    /// Returns every C function-signature use recorded during lowering.
    pub fn fn_sigs(&self) -> &[FnSigUse] {
        &self.fn_sigs
    }

    /// Returns every direct type-level const-parameter use recorded during
    /// lowering.
    pub fn const_param_uses(&self) -> &[ConstParamUse] {
        &self.const_param_uses
    }

    /// Returns the compiled declaration for `def`, if it is a macro.
    pub fn macro_def(&self, def: DefId) -> Option<&macros::MacroDef> {
        self.macro_defs.get(&def)
    }

    /// Returns the handle of `def`'s compiled definition, if it is a macro.
    ///
    /// The handle exists only when the host produced a definition, which is what
    /// tells a call site that the macro is callable. A definition that failed to
    /// compile has none, and its own diagnostic is the report.
    pub fn supermacro_def(&self, def: DefId) -> Option<MacroDefId> {
        self.supermacro_defs.get(&def).copied()
    }

    /// Returns whether `def` is a macro definition, compiled or not.
    ///
    /// The answer is the declaration's: a macro whose body was not compiled (a
    /// package lowered without a runtime, or a compilation that failed) is still
    /// a macro, and a declaration the contract pass rejected is an ordinary
    /// function. The recorded mode is what separates the two, because only an
    /// accepted contract has one.
    pub fn is_supermacro(&self, def: DefId) -> bool {
        self.supermacro_mode(def).is_some()
    }

    /// Returns every compiled definition as `(definition, handle)`, in
    /// declaration order.
    pub fn supermacro_defs(&self) -> impl Iterator<Item = (DefId, MacroDefId)> + '_ {
        let mut entries: Vec<(DefId, MacroDefId)> = self
            .supermacro_defs
            .iter()
            .map(|(definition, id)| (*definition, *id))
            .collect();
        entries.sort_by_key(|(_, id)| *id);
        entries.into_iter()
    }

    /// Records the handle of a compiled definition.
    pub(crate) fn insert_supermacro_def(&mut self, def: DefId, id: MacroDefId) {
        self.supermacro_defs.insert(def, id);
    }

    /// Clears the compiled definition handles before a body pass against a
    /// fresh host.
    ///
    /// A formula's handle names a unit the host compiled. A cached header
    /// snapshot keeps the declaration image, not the host table, so a body
    /// pass with its own host must compile each invoked definition against
    /// that host instead of trusting a stale handle.
    pub(crate) fn clear_supermacro_defs(&mut self) {
        self.supermacro_defs.clear();
    }

    /// Returns the mode a macro definition produces, as written in
    /// `Outcome<M>`.
    pub fn supermacro_mode(&self, def: DefId) -> Option<Symbol> {
        self.supermacro_modes.get(&def).copied()
    }

    /// Returns the definition site a `@supermacro` body was compiled at.
    ///
    /// `None` means the definition was never compiled, so no invocation can run
    /// it and no `quote!` can name the site it would resolve at.
    pub fn supermacro_site(&self, def: DefId) -> Option<seal_expand::DefSiteId> {
        self.supermacro_sites.get(&def).copied()
    }

    /// Records the definition site of a `@supermacro` body.
    pub(crate) fn insert_supermacro_site(&mut self, def: DefId, site: seal_expand::DefSiteId) {
        self.supermacro_sites.insert(def, site);
    }

    /// Records the mode a macro definition produces.
    pub(crate) fn insert_supermacro_mode(&mut self, def: DefId, mode: Symbol) {
        self.supermacro_modes.insert(def, mode);
    }

    /// Returns whether an expansion produced `def`.
    pub fn is_generated_def(&self, def: DefId) -> bool {
        self.generated_defs.binary_search(&def).is_ok()
    }

    /// Returns the definitions the item expansions produced, in creation order.
    pub fn generated_items(&self) -> &[DefId] {
        &self.generated_defs
    }

    /// Records that an item expansion produced `def`.
    ///
    /// Definitions are created in increasing order, so the table stays sorted
    /// and a membership test is a binary search.
    pub(crate) fn mark_generated(&mut self, def: DefId) {
        self.generated_defs.push(def);
    }

    /// Stores a compiled macro definition.
    pub(crate) fn insert_macro_def(&mut self, def: DefId, macro_def: macros::MacroDef) {
        self.macro_defs.insert(def, macro_def);
    }

    /// Records one completed expansion.
    pub(crate) fn push_expansion(&mut self, record: macros::ExpansionRecord) {
        self.expansions.push(record);
    }

    /// Records one supermacro invocation.
    pub(crate) fn push_supermacro_expansion(
        &mut self,
        record: std::sync::Arc<expansion::SupermacroExpansion>,
    ) {
        self.supermacro_expansions.push(record);
    }

    /// Returns every supermacro invocation that ran, in call order.
    pub fn supermacro_expansions(&self) -> &[std::sync::Arc<expansion::SupermacroExpansion>] {
        &self.supermacro_expansions
    }

    /// Returns every syntax context the pass interned, sorted by handle.
    ///
    /// The snapshot is taken once, when lowering finishes, so a report sees the
    /// table the resolver actually used and never reads a live handle.
    pub fn contexts(&self) -> &[seal_expand::ContextSnapshot] {
        &self.contexts
    }

    /// Replaces the context snapshot with the finished table's.
    pub(crate) fn set_contexts(&mut self, contexts: Vec<seal_expand::ContextSnapshot>) {
        self.contexts = contexts;
    }

    /// Returns every expansion that ran, in call order.
    pub fn expansions(&self) -> &[macros::ExpansionRecord] {
        &self.expansions
    }

    /// Returns one expansion by the trace identifier stored on its generated
    /// definitions.
    pub fn expansion(&self, trace: u32) -> Option<&macros::ExpansionRecord> {
        self.expansions
            .iter()
            .find(|record| record.trace.as_u32() == trace)
    }

    /// Returns the expansions a definition produced.
    pub fn expansions_of(
        &self,
        definition: DefId,
    ) -> impl Iterator<Item = &macros::ExpansionRecord> {
        self.expansions
            .iter()
            .filter(move |record| record.definition == definition)
    }

    /// Returns the external declaration for `def`, if it is an external function.
    pub fn extern_function(&self, def: DefId) -> Option<&extern_decl::ExternFunction> {
        self.extern_functions.get(&def)
    }

    /// Returns the external declaration for `def`, if it is an external static.
    pub fn extern_static(&self, def: DefId) -> Option<&extern_decl::ExternStatic> {
        self.extern_statics.get(&def)
    }

    /// Returns every external function definition, in declaration order.
    pub fn extern_functions(&self) -> &[DefId] {
        &self.extern_function_order
    }

    /// Returns every external static definition, in declaration order.
    pub fn extern_statics(&self) -> &[DefId] {
        &self.extern_static_order
    }

    /// Returns every `link` directive, in source order.
    pub fn link_directives(&self) -> &[extern_decl::LinkDirective] {
        &self.link_directives
    }

    /// Returns `true` when `def` is an external function declaration.
    pub fn is_extern_function(&self, def: DefId) -> bool {
        self.definitions.get(def).kind == DefKind::ExternFunction
    }

    /// Returns `true` when `def` is an external static declaration.
    pub fn is_extern_static(&self, def: DefId) -> bool {
        self.definitions.get(def).kind == DefKind::ExternStatic
    }

    /// Returns the host operation `def` declares, if it declares one.
    pub fn host_function(&self, def: DefId) -> Option<&host::HostFunction> {
        self.host_functions.get(&def)
    }

    /// Returns the host operation table, keyed by the declaration's definition.
    ///
    /// A run over a frozen copy of the program needs the whole table, not one
    /// entry: the interpreter resolves the operation of every host declaration it
    /// reaches.
    pub fn host_function_table(&self) -> &FxHashMap<DefId, host::HostFunction> {
        &self.host_functions
    }

    /// Returns every closure aggregate, keyed by the aggregate it owns.
    ///
    /// A call through a function-trait bound reaches a closure body from the
    /// aggregate of its environment, which is why a frozen view keeps the map.
    pub fn closure_adt_table(&self) -> &FxHashMap<AdtId, DefId> {
        &self.closure_adt
    }

    /// Returns the external declaration table, keyed by the declaring definition.
    ///
    /// A run that calls a C function resolves its declaration here, so a frozen
    /// view keeps the whole table for the same reason it keeps the host one.
    pub fn extern_function_table(&self) -> &FxHashMap<DefId, extern_decl::ExternFunction> {
        &self.extern_functions
    }

    /// Returns every host operation definition, in declaration order.
    pub fn host_functions(&self) -> &[DefId] {
        &self.host_function_order
    }

    /// Returns `true` when `def` is a host operation declaration.
    pub fn is_host_function(&self, def: DefId) -> bool {
        self.definitions.get(def).kind == DefKind::HostFunction
    }

    pub(crate) fn insert_host_function(&mut self, def: DefId, data: host::HostFunction) {
        self.host_function_order.push(def);
        self.host_functions.insert(def, data);
    }

    pub(crate) fn insert_export(&mut self, def: DefId, export: Export) {
        if self.exports.insert(def, export).is_none() {
            self.export_order.push(def);
        }
    }

    pub(crate) fn insert_extern_function(&mut self, def: DefId, data: extern_decl::ExternFunction) {
        self.extern_function_order.push(def);
        self.extern_functions.insert(def, data);
    }

    pub(crate) fn insert_extern_static(&mut self, def: DefId, data: extern_decl::ExternStatic) {
        self.extern_static_order.push(def);
        self.extern_statics.insert(def, data);
    }

    pub(crate) fn push_link_directive(&mut self, directive: extern_decl::LinkDirective) {
        self.link_directives.push(directive);
    }

    /// Returns every inherent implementation in declaration order.
    pub fn inherent_impls(&self) -> &[InherentImpl] {
        &self.inherent_impls
    }

    /// Returns the impl blocks whose self type is the nominal type `type_def`.
    ///
    /// Both inherent and trait implementations are included, in declaration
    /// order. Generic impls match their nominal head, not a particular
    /// instantiation.
    pub fn impls_for(&self, type_def: DefId) -> Vec<DefId> {
        let matches = |ty: seal_ty::TyId| match self.ty_ctxt.kind(ty) {
            TyKind::Adt { adt, .. } => self.ty_ctxt.adt(adt).def == type_def,
            _ => false,
        };
        let mut impls: Vec<DefId> = self
            .inherent_impls
            .iter()
            .filter(|implementation| matches(implementation.self_ty))
            .map(|implementation| implementation.def)
            .collect();
        impls.extend(
            self.ty_ctxt
                .trait_impls()
                .into_iter()
                .filter(|implementation| matches(implementation.trait_ref.self_ty))
                .map(|implementation| implementation.def),
        );
        impls.sort_unstable();
        impls
    }

    pub(crate) fn insert_inherent_impl(&mut self, implementation: InherentImpl) {
        self.inherent_impls.push(implementation);
    }

    /// Returns how many implementations of `trait_def` can apply to `type_def`.
    ///
    /// A nominal type may implement one trait several times with disjoint trait
    /// arguments. Calls such as `Type::name(value)` then stay symbolic until
    /// type checking selects the implementation from the argument types.
    pub fn trait_impl_count(&self, type_def: DefId, trait_def: DefId) -> usize {
        self.trait_impls
            .impl_count(ImplOwner::Type(type_def), trait_def)
    }

    /// Returns the trait method `name` implemented by `type_def`.
    ///
    /// Inherent functions are not considered here: callers try [`Hir::method`]
    /// first, so an inherent method shadows a trait method with the same name.
    pub fn trait_method(&self, type_def: DefId, name: Symbol) -> TraitMethodLookup {
        self.trait_impls.lookup(type_def, name, |trait_ref, name| {
            self.trait_definition(trait_ref.trait_def)
                .and_then(|definition| definition.method(name).cloned())
                .filter(|method| method.has_body)
                .map(|method| method.def)
        })
    }

    pub(crate) fn insert_adt(&mut self, def: DefId, adt: AdtId) {
        self.adts.insert(def, adt);
    }

    pub(crate) fn insert_type_alias(&self, def: DefId, target: TyId) {
        self.type_aliases.insert(def, target);
    }

    pub(crate) fn push_extern_struct(&mut self, adt: AdtId) {
        self.extern_structs.push(adt);
    }

    pub(crate) fn insert_variant(&mut self, type_def: DefId, name: Symbol, variant: VariantIdx) {
        self.variants.insert((type_def, name), variant);
    }

    pub(crate) fn insert_trait_name(&mut self, name: Symbol, def: DefId) {
        self.traits.insert(name, def);
    }

    pub(crate) fn insert_trait_impl(
        &mut self,
        trait_ref: seal_ty::TraitRef,
        owner: ImplOwner,
        functions: FxHashMap<Symbol, DefId>,
        constants: FxHashMap<Symbol, DefId>,
    ) {
        self.trait_impls
            .insert(trait_ref, owner, functions, constants);
    }

    pub(crate) fn insert_method(&mut self, type_def: DefId, name: Symbol, function: DefId) {
        self.methods
            .entry((type_def, name))
            .or_default()
            .push(function);
    }

    pub(crate) fn insert_inherent_const(&mut self, type_def: DefId, name: Symbol, constant: DefId) {
        self.assoc_consts
            .entry((type_def, name))
            .or_default()
            .push(constant);
    }

    pub(crate) fn insert_str_method(&mut self, name: Symbol, function: DefId) {
        self.str_methods.entry(name).or_default().push(function);
    }

    pub(crate) fn insert_primitive_member(&mut self, primitive: TyId, name: Symbol, member: DefId) {
        self.primitive_members
            .entry((primitive, name))
            .or_default()
            .push(member);
    }

    pub(crate) fn insert_receiver(&mut self, function: DefId, receiver: ReceiverKind) {
        self.receivers.insert(function, receiver);
    }

    pub(crate) fn insert_dyn_type(&mut self, usage: DynTypeUse) {
        self.dyn_types.push(usage);
    }

    pub(crate) fn insert_fn_sig(&mut self, usage: FnSigUse) {
        self.fn_sigs.push(usage);
    }

    pub(crate) fn insert_const_param_use(&mut self, usage: ConstParamUse) {
        self.const_param_uses.push(usage);
    }

    pub(crate) fn insert_closure(&mut self, closure: ClosureDef) {
        self.closure_adt.insert(closure.adt, closure.def);
        self.closures.insert(closure.def, closure);
    }

    /// Appends one capture to a closure and returns its environment slot.
    ///
    /// The closure exists before its body is lowered, so the slot is available
    /// to every expression that mentions the captured value, including the
    /// `Hir::place` lookups performed while that body is still being built.
    pub(crate) fn push_closure_capture(&mut self, closure: DefId, capture: CaptureDef) -> u32 {
        let definition = self
            .closures
            .get_mut(&closure)
            .expect("captures belong to an inserted closure");
        let index = definition.captures.len() as u32;
        definition.captures.push(capture);
        index
    }

    pub(crate) fn empty(mut ty_ctxt: TyCtxt, interner: &Interner) -> Self {
        lower::intern_primitives(&mut ty_ctxt);
        let mut hir = Self {
            definitions: Definitions::new(),
            bodies: IndexVec::new(),
            ty_ctxt,
            body_of: FxHashMap::default(),
            adts: FxHashMap::default(),
            type_aliases: TypeAliases::default(),
            variants: FxHashMap::default(),
            traits: FxHashMap::default(),
            builtin: None,
            trait_impls: traits::TraitImpls::default(),
            trait_consts: FxHashMap::default(),
            trait_const_defaults: FxHashSet::default(),
            methods: FxHashMap::default(),
            assoc_consts: FxHashMap::default(),
            str_methods: FxHashMap::default(),
            primitive_members: FxHashMap::default(),
            receivers: FxHashMap::default(),
            inherent_impls: Vec::new(),
            dyn_types: Vec::new(),
            fn_sigs: Vec::new(),
            const_param_uses: Vec::new(),
            extern_functions: FxHashMap::default(),
            extern_function_order: Vec::new(),
            host_functions: FxHashMap::default(),
            host_function_order: Vec::new(),
            exports: FxHashMap::default(),
            export_order: Vec::new(),
            extern_statics: FxHashMap::default(),
            extern_static_order: Vec::new(),
            link_directives: Vec::new(),
            extern_structs: Vec::new(),
            macro_defs: FxHashMap::default(),
            supermacro_defs: FxHashMap::default(),
            supermacro_modes: FxHashMap::default(),
            supermacro_sites: FxHashMap::default(),
            declared_signatures: FxHashMap::default(),
            expansions: Vec::new(),
            supermacro_expansions: Vec::new(),
            contexts: Vec::new(),
            closures: FxHashMap::default(),
            closure_adt: FxHashMap::default(),
            packages: IndexVec::new(),
            modules: IndexVec::new(),
            module_scopes: FxHashMap::default(),
            macro_prelude: None,
            file_modules: FxHashMap::default(),
            module_children: FxHashMap::default(),
            module_exports: FxHashMap::default(),
            preludes: FxHashMap::default(),
            imports: FxHashMap::default(),
            attributes: FxHashMap::default(),
            generated_defs: Vec::new(),
            synthetic_params: FxHashSet::default(),
            api: module::ApiTable::default(),
            primary_package: PackageId::from_usize(0),
        };
        hir.builtin = Some(builtin::install(&mut hir, interner));
        hir
    }

    pub(crate) fn define(&mut self, data: DefData) -> DefId {
        self.definitions.push(data)
    }

    /// Returns whether `def` is the hidden parameter definition created for a
    /// structural parameter pattern.
    pub fn is_synthetic_param(&self, def: DefId) -> bool {
        self.synthetic_params.contains(&def)
    }

    /// Marks a definition as a hidden synthetic parameter.
    pub(crate) fn mark_synthetic_param(&mut self, def: DefId) {
        self.synthetic_params.insert(def);
    }

    /// Records the signature a function declaration promises.
    pub(crate) fn insert_declared_signature(
        &mut self,
        owner: DefId,
        signature: signature::FunctionSignature,
    ) {
        self.declared_signatures.insert(owner, signature);
    }

    /// Returns the declared signature of `owner`, when it was recorded.
    pub fn declared_signature(&self, owner: DefId) -> Option<&signature::FunctionSignature> {
        self.declared_signatures.get(&owner)
    }

    /// Returns every declared signature, in definition order.
    ///
    /// The order is the definition table's, not the map's, so a pass that reads
    /// every declaration produces the same order on every run.
    pub fn declared_signatures(
        &self,
    ) -> impl Iterator<Item = (DefId, &signature::FunctionSignature)> + '_ {
        self.definitions.iter_enumerated().filter_map(|(id, _)| {
            self.declared_signatures
                .get(&id)
                .map(|signature| (id, signature))
        })
    }

    /// Records the associated constants one trait declares, in order.
    pub(crate) fn insert_trait_consts(
        &mut self,
        trait_def: DefId,
        constants: Vec<(Symbol, DefId)>,
    ) {
        if !constants.is_empty() {
            self.trait_consts.insert(trait_def, constants);
        }
    }

    /// Returns the associated constants `trait_def` declares, in order.
    pub fn trait_consts(&self, trait_def: DefId) -> &[(Symbol, DefId)] {
        self.trait_consts
            .get(&trait_def)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Returns the definition of the associated constant `name` that
    /// `trait_def` declares.
    pub fn trait_const(&self, trait_def: DefId, name: Symbol) -> Option<DefId> {
        self.trait_consts(trait_def)
            .iter()
            .find(|(declared, _)| *declared == name)
            .map(|(_, definition)| *definition)
    }

    /// Returns the type a constant reference produces.
    ///
    /// A definition reference names the constant whose initializer is evaluated,
    /// so its declared type substituted with the reference's arguments is the
    /// type of the read. A projection names the trait declaration instead, and
    /// the declaration alone answers the type: every implementation repeats
    /// exactly that type after `Self` and the trait's arguments are substituted,
    /// which the trait reference already supplies.
    pub fn const_ref_ty(&self, reference: seal_ty::ConstRef) -> Option<TyId> {
        let tcx = self.ty_ctxt();
        match reference {
            seal_ty::ConstRef::Def { def, substs } => {
                Some(tcx.substitute(self.body_ret(def)?, substs))
            }
            seal_ty::ConstRef::Projection {
                constant,
                trait_ref,
            } => {
                let declared = tcx.assoc_const_def(constant)?;
                let definition = tcx.trait_def(trait_ref.trait_def)?;
                let substs = seal_ty::trait_ref_substs(tcx, &definition, trait_ref);
                Some(tcx.substitute(declared.ty, substs))
            }
        }
    }

    /// Returns the instance whose initializer produces the value of a constant
    /// reference.
    ///
    /// A definition reference is already an instance: the definition and the
    /// arguments its owner was declared with. A projection still has to choose,
    /// so the unique implementation that unifies with the trait reference is
    /// selected and its own constant answers when it defines one. Otherwise the
    /// trait's default body answers, already declared with `[Self, args...]` as
    /// its parameters, which the trait reference supplies verbatim.
    ///
    /// Returns `None` when the reference is still open over a parameter, when no
    /// implementation matches, or when the implementation does not determine its
    /// own arguments. Coherence rejects the last two before this pass, and a
    /// reader whose self type is a parameter is a reader whose body is not yet
    /// instantiated: it selects an implementation once the parameter is
    /// substituted.
    pub fn const_instance(&self, reference: seal_ty::ConstRef) -> Option<Instance> {
        let tcx = self.ty_ctxt();
        match reference {
            seal_ty::ConstRef::Def { def, substs } => Some(Instance::new(def, substs)),
            seal_ty::ConstRef::Projection {
                constant,
                trait_ref,
            } => {
                // A read through an open parameter selects nothing yet: the
                // parameter becomes a type only when its body is instantiated,
                // and matching an implementation against a parameter would
                // answer with an arbitrary implementation of the trait.
                if tcx.contains_param(trait_ref.self_ty)
                    || tcx.substs_args(trait_ref.args).into_iter().any(|argument| {
                        matches!(argument, seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(_)))
                            || matches!(argument, seal_ty::GenericArg::Type(ty) if tcx.contains_param(ty))
                    })
                {
                    return None;
                }
                let definition = tcx.trait_def(trait_ref.trait_def)?;
                let (implementation, impl_arguments) = self.select_trait_impl(trait_ref)?;
                match implementation.assoc_const(constant) {
                    Some(value) if value != constant => {
                        Some(Instance::new(value, tcx.generic_substs(&impl_arguments)))
                    }
                    // The impl repeats the declaration when it inherits the
                    // default, so the default body answers with the trait's own
                    // parameters: `Self` and the trait arguments.
                    _ => Some(Instance::new(
                        constant,
                        seal_ty::trait_ref_substs(tcx, &definition, trait_ref),
                    )),
                }
            }
        }
    }

    /// Selects the unique implementation whose header unifies with `trait_ref`.
    ///
    /// Returns the implementation and its own arguments, resolved from the
    /// unification: `impl<T> Trait for Vec<T>` matched against `Trait for Vec<u8>`
    /// answers `[u8]`. Returns `None` when nothing matches, when more than one
    /// implementation matches, or when a parameter is not determined by the
    /// header; coherence rejects the middle case before any phase asks.
    pub fn select_trait_impl(
        &self,
        trait_ref: TraitRef,
    ) -> Option<(TraitImplDef, Vec<seal_ty::GenericArg>)> {
        self.ty_ctxt().select_trait_impl(trait_ref)
    }

    /// Returns whether the trait constant `constant` declares a default value.
    ///
    /// A required declaration (`const NAME: Type;`) has no value and must be
    /// defined by every implementation; a default one may be inherited.
    pub fn trait_const_has_default(&self, constant: DefId) -> bool {
        self.trait_const_defaults.contains(&constant)
    }

    pub(crate) fn insert_trait_const_default(&mut self, constant: DefId) {
        self.trait_const_defaults.insert(constant);
    }

    pub(crate) fn insert_attributes(&mut self, def: DefId, attributes: Vec<Attribute>) {
        if !attributes.is_empty() {
            self.attributes.insert(def, attributes);
        }
    }

    pub(crate) fn definitions_mut(&mut self) -> &mut Definitions {
        &mut self.definitions
    }

    /// Replaces the re-export table with the one item expansion produced.
    ///
    /// The graph is installed before expansion starts, and a generated
    /// `public use` joins it while the fixed point runs, so the resolver's copy
    /// has to follow before any body or API check reads it.
    pub(crate) fn refresh_exports(
        &mut self,
        module_exports: FxHashMap<
            (ModuleId, seal_symbol::Symbol, module::ExportNamespace),
            module::ExportBinding,
        >,
    ) {
        self.module_exports = module_exports;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn install_graph(
        &mut self,
        modules: IndexVec<ModuleId, module::ModuleData>,
        packages: IndexVec<PackageId, module::PackageData>,
        file_modules: FxHashMap<FileId, ModuleId>,
        api: module::ApiTable,
        module_children: FxHashMap<(ModuleId, seal_symbol::Symbol), ModuleId>,
        module_exports: FxHashMap<
            (ModuleId, seal_symbol::Symbol, module::ExportNamespace),
            module::ExportBinding,
        >,
        preludes: FxHashMap<PackageId, module::PreludeTable>,
        imports: FxHashMap<FileId, module::ImportTable>,
        primary_package: PackageId,
    ) {
        self.primary_package = primary_package;
        self.modules = modules;
        self.packages = packages;
        self.file_modules = file_modules;
        self.api = api;
        self.module_children = module_children;
        self.module_exports = module_exports;
        self.preludes = preludes;
        self.imports = imports;
    }

    /// Installs the per-module declaration tables this compilation produced.
    pub(crate) fn install_module_scopes(
        &mut self,
        module_scopes: FxHashMap<ModuleId, module_scope::ModuleScope>,
    ) {
        self.module_scopes = module_scopes;
    }

    pub(crate) fn push_body(&mut self, mut body: Body) -> BodyId {
        let id = BodyId::from_usize(self.bodies.len());
        body.id = id;
        self.bodies.push(body)
    }

    pub(crate) fn set_body_of(&mut self, owner: DefId, body: BodyId) {
        self.body_of.insert(owner, body);
    }

    /// Returns the type context, which is mutable through its own cells.
    ///
    /// The name is historical: every constructor interns through `&self`, so a
    /// caller never needs a mutable borrow of the tree. Keeping the shared
    /// receiver is what lets an invocation answer a query while it holds the
    /// same tree.
    pub(crate) fn ty_ctxt_mut(&self) -> &TyCtxt {
        &self.ty_ctxt
    }

    #[allow(dead_code)]
    pub(crate) fn generic_param_owner(&self, param: ParamTyId) -> DefId {
        self.ty_ctxt.param_data(param).owner
    }
}

/// Lowers a parsed file, reporting name-resolution errors through `dcx`.
pub fn lower(ast: &Ast, dcx: &DiagCtxt, interner: &Interner) -> Hir {
    Hir::lower(ast, dcx, interner)
}

/// Lowers a parsed file whose C scalar names resolve for `c_abi`.
pub fn lower_with_c_abi(
    ast: &Ast,
    dcx: &DiagCtxt,
    interner: &Interner,
    c_abi: CAbiProperties,
) -> Hir {
    Hir::lower_with_c_abi(ast, dcx, interner, c_abi)
}

/// Lowers every file of a package plan into one HIR.
///
/// The plan names the packages, their files, their dependencies, and the
/// modules their public API exposes. Each file must name a module whose path is
/// either the package root or a source-declared path.
pub fn lower_package(
    plan: &PackagePlan,
    asts: &[(FileId, Ast)],
    dcx: &DiagCtxt,
    interner: &Interner,
    c_abi: CAbiProperties,
) -> Hir {
    lower_package_with_pointer_width(plan, asts, dcx, interner, c_abi, 64)
}

/// Lowers a package plan with an explicit target pointer width.
///
/// `pointer_width` controls the range of `isize` and `usize` const generic
/// literals and defaults evaluated during lowering. It must be 32 or 64; the
/// driver reads it from the session target, and tests that model a 32-bit
/// target pass it explicitly.
pub fn lower_package_with_pointer_width(
    plan: &PackagePlan,
    asts: &[(FileId, Ast)],
    dcx: &DiagCtxt,
    interner: &Interner,
    c_abi: CAbiProperties,
    pointer_width: u8,
) -> Hir {
    lower_package_headers_with_pointer_width(plan, asts, dcx, interner, c_abi, pointer_width)
        .finish()
}

/// Lowers every file of a package plan into the header phase of one HIR.
///
/// The returned value holds every declaration, signature, type, and module table
/// of the package, plus one request per body it found, and it borrows the trees
/// and contexts it lowers against. [`PackageHeaders::lower_body`] lowers a body
/// on demand, [`PackageHeaders::hir`] reads the tree built so far, and
/// [`PackageHeaders::finish`] lowers the rest, runs the checks that need them,
/// and returns the tree. [`lower_package`] is that last call.
pub fn lower_package_headers<'a>(
    plan: &PackagePlan,
    asts: &'a [(FileId, Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    c_abi: CAbiProperties,
) -> PackageHeaders<'a> {
    lower_package_headers_with_pointer_width(plan, asts, dcx, interner, c_abi, 64)
}

/// Lowers every file of a package plan, borrowing ASTs owned by the caller.
///
/// This is the shared-tree form of [`lower_package_headers`]: callers that
/// keep parsed trees behind an [`Arc`](std::sync::Arc) pass references instead
/// of cloning every tree.
pub fn lower_package_headers_borrowed<'a>(
    plan: &PackagePlan,
    asts: &'a [(FileId, &'a Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    c_abi: CAbiProperties,
) -> PackageHeaders<'a> {
    lower::lower_package_headers_borrowed(plan, asts, dcx, interner, TyCtxt::with_c_abi(c_abi))
}

/// Lowers a package plan into an owned header snapshot.
///
/// The trees and contexts are shared behind [`Arc`](std::sync::Arc), so the
/// returned snapshot owns its declaration image without borrowing the caller.
/// It can be frozen and cached, and each
/// [`HeaderSnapshot::lower_body_from_header`] call lowers one owner against it.
/// Returns `None` when a pass cannot be frozen (an internal invariant).
pub fn lower_package_header_snapshot(
    plan: &PackagePlan,
    asts: &[(FileId, Arc<seal_ast::Ast>)],
    dcx: Arc<DiagCtxt>,
    interner: Arc<Interner>,
    ty_ctxt: TyCtxt,
    host: &mut dyn MacroHost,
) -> Option<HeaderSnapshot> {
    let _lower = seal_metrics::Timer::start(seal_metrics::Stage::Lowering);
    ty_ctxt.reset_hir_registries();
    lower::lower_package_header_snapshot(plan, asts, dcx, interner, ty_ctxt, host)
}

/// Lowers a package plan into the header phase with an explicit pointer width.
///
/// The pointer width is installed on the type context before lowering, so a
/// const generic literal in a declaration is checked against the target the
/// package is compiled for instead of the host default.
pub fn lower_package_headers_with_pointer_width<'a>(
    plan: &PackagePlan,
    asts: &'a [(FileId, Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    c_abi: CAbiProperties,
    pointer_width: u8,
) -> PackageHeaders<'a> {
    lower::lower_package_headers(
        plan,
        asts,
        dcx,
        interner,
        TyCtxt::with_c_abi_and_pointer_width(c_abi, pointer_width),
    )
}

/// Lowers a package plan into the header phase of an existing type arena.
///
/// The arena contract is the one [`lower_package_in_arena`] documents: a caller
/// may reuse a `TyCtxt` only for a recomputation of the same unit, and only when
/// the declarations permit reusing the cached bodies.
pub fn lower_package_headers_in_arena<'a>(
    plan: &PackagePlan,
    asts: &'a [(FileId, Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    ty_ctxt: TyCtxt,
) -> PackageHeaders<'a> {
    ty_ctxt.reset_hir_registries();
    lower::lower_package_headers(plan, asts, dcx, interner, ty_ctxt)
}

/// Lowers a package plan into an existing type arena with a host installed.
///
/// The host is live while the headers are lowered, so a supermacro call in item
/// position can run and append its declarations before the body requests are
/// built. The returned value borrows the host until it is finished.
pub fn lower_package_headers_in_arena_with_host<'a>(
    plan: &PackagePlan,
    asts: &'a [(FileId, Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    ty_ctxt: TyCtxt,
    host: &'a mut dyn MacroHost,
) -> PackageHeaders<'a> {
    let _lower = seal_metrics::Timer::start(seal_metrics::Stage::Lowering);
    ty_ctxt.reset_hir_registries();
    lower::lower_package_headers_with_host(plan, asts, dcx, interner, ty_ctxt, host)
}

/// Lowers a package plan into an existing type arena with a host installed,
/// borrowing ASTs owned by the caller.
///
/// This is the shared-tree form of
/// [`lower_package_headers_in_arena_with_host`]: callers that keep parsed
/// trees behind an [`Arc`](std::sync::Arc) pass references instead of cloning
/// every tree. The result borrows the trees and host until it is finished.
pub fn lower_package_headers_in_arena_with_host_borrowed<'a>(
    plan: &PackagePlan,
    asts: &'a [(FileId, &'a Ast)],
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    ty_ctxt: TyCtxt,
    host: &'a mut dyn MacroHost,
) -> PackageHeaders<'a> {
    let _lower = seal_metrics::Timer::start(seal_metrics::Stage::Lowering);
    ty_ctxt.reset_hir_registries();
    lower::lower_package_headers_with_host_borrowed(plan, asts, dcx, interner, ty_ctxt, host)
}

/// Lowers a package plan into an existing type arena.
///
/// The arena keeps every [`TyId`] of the previous HIR for the same unit, which
/// lets cached bodies from a persistent session reuse their typed results.
/// Reusing an arena across units is unsound unless the new HIR is a
/// recomputation of the same unit and the declarations did not change; callers
/// store one arena per unit and only reuse it when the HIR fingerprint permits
/// body reuse. The arena's C ABI must match the session target.
pub fn lower_package_in_arena(
    plan: &PackagePlan,
    asts: &[(FileId, Ast)],
    dcx: &DiagCtxt,
    interner: &Interner,
    ty_ctxt: TyCtxt,
) -> Hir {
    ty_ctxt.reset_hir_registries();
    lower::lower_package(plan, asts, dcx, interner, ty_ctxt)
}
