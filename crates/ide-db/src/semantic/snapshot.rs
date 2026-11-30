//! Compact semantic facts extracted from a lowered package.
//!
//! The snapshot is the only hover-facing value produced from `Hir` and
//! `TypeckResults`. It replaces compiler identities with stable [`DeclKey`]s,
//! renders types once, and keeps source ranges for the requested file only.
//! No `DefId`, `TyId`, `AdtId`, `Hir`, or `TypeckResults` leaves this module.

#![allow(clippy::incompatible_msrv)]

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use seal_def::{DefId, DefKind, PackageId};
use seal_diagnostics::DiagCtxt;
use seal_hir::{BodyKind, ExprKind, Hir, Res, lower_package_headers};
use seal_index::Idx;
use seal_layout::LayoutCtxt;
use seal_span::SourceMap;
use seal_symbol::{Interner, Symbol};
use seal_ty::{
    CAbiProperties, GenericParamDef, Instance, TraitImplDef, TraitRef, TyCtxt, TyId, TyKind,
};
use seal_typeck::{MethodKind, ResolvedMethod, TypeckResults};
use seal_vfs::{FileId, TextRange};

use super::declaration::{DeclKey, MemberKind};
use super::expressions::{self, ExpressionFacts};
use super::facts::{SpanFiles, collect_keys};
use super::locals::{self, LocalFacts};
use crate::Visibility;

pub(super) const POINTER_WIDTH: u8 = 64;

/// The compact facts of every declaration in one package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageSemantics {
    items: BTreeMap<DeclKey, ItemFacts>,
    complete: bool,
}

impl PackageSemantics {
    /// Returns whether every file of the package was lowered.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Returns the facts of one declaration.
    pub fn item(&self, key: &DeclKey) -> Option<&ItemFacts> {
        self.items.get(key)
    }

    /// Returns every declaration in stable key order.
    pub fn items(&self) -> impl Iterator<Item = (&DeclKey, &ItemFacts)> {
        self.items.iter()
    }

    /// Returns the facts of one member, when a declaration owns it.
    pub fn member(&self, key: &DeclKey) -> Option<&MemberFacts> {
        self.items
            .values()
            .flat_map(|item| item.members.iter())
            .find(|member| member.key == *key)
    }
}

/// One declaration's semantic facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemFacts {
    /// The stable identity of the declaration.
    pub key: DeclKey,
    /// The declaration's source name.
    pub name: String,
    /// What the declaration introduces.
    pub kind: DefKind,
    /// A semantic signature rendered in source syntax.
    pub signature: Option<String>,
    /// A semantic type, for fields, variants, and value declarations.
    pub ty: Option<String>,
    /// Declared generic parameters with their bounds.
    pub generics: Vec<String>,
    /// The declared visibility.
    pub visibility: Visibility,
    /// The source deprecation metadata, when present.
    pub deprecation: Option<DeprecationFacts>,
    /// The source `cfg(...)` condition, when present.
    pub cfg: Option<String>,
    /// The layout of a non-generic aggregate.
    pub layout: Option<LayoutFacts>,
    /// Fields, variants, methods, and associated types in declaration order.
    pub members: Vec<MemberFacts>,
    /// Traits implemented by this aggregate.
    pub traits: Vec<String>,
    /// Supertraits declared by this trait.
    pub supertraits: Vec<String>,
    /// The expansion that generated this declaration, when it is generated.
    pub expanded_from: Option<ExpansionFacts>,
}

/// Where a generated declaration came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionFacts {
    /// The macro that produced the declaration.
    pub macro_name: String,
    /// The file containing the call site.
    pub call_file: FileId,
    /// The range of the whole call at the call site.
    pub call_range: TextRange,
    /// The macros whose expansions contain the call, outermost first.
    pub chain: Vec<String>,
}

/// A member of a declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberFacts {
    /// The stable identity of the member.
    pub key: DeclKey,
    /// The declared name.
    pub name: String,
    /// What the member introduces.
    pub kind: MemberKind,
    /// The declared visibility.
    pub visibility: Visibility,
    /// The source deprecation metadata, when present.
    pub deprecation: Option<DeprecationFacts>,
    /// The source `cfg(...)` condition, when present.
    pub cfg: Option<String>,
    /// A semantic type, when the member is a field or variant payload.
    pub ty: Option<String>,
    /// A semantic signature, when the member is a function.
    pub signature: Option<String>,
    /// Whether the member declares a body.
    ///
    /// A trait method without a body is required; one with a body is a
    /// default implementation.
    pub has_body: bool,
}

/// Compact byte layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutFacts {
    /// The size in bytes.
    pub size: u64,
    /// The alignment in bytes.
    pub align: u64,
}

/// The compact facts of one file's bodies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileSemantics {
    methods: Vec<MethodFacts>,
    fields: Vec<FieldFacts>,
    variants: Vec<VariantFacts>,
    calls: Vec<CallFacts>,
    locals: Vec<LocalFacts>,
    expressions: Vec<ExpressionFacts>,
    expansions: Vec<CallExpansionFacts>,
}

impl FileSemantics {
    /// Returns the method call whose name covers `offset`.
    pub fn method_at(&self, offset: u32) -> Option<&MethodFacts> {
        self.methods.iter().find(|fact| fact.range.contains(offset))
    }

    /// Returns the field access whose name covers `offset`.
    pub fn field_at(&self, offset: u32) -> Option<&FieldFacts> {
        self.fields.iter().find(|fact| fact.range.contains(offset))
    }

    /// Returns the variant path whose range covers `offset`.
    pub fn variant_at(&self, offset: u32) -> Option<&VariantFacts> {
        self.variants
            .iter()
            .find(|fact| fact.range.contains(offset))
    }

    /// Returns the direct call whose callee covers `offset`.
    pub fn call_at(&self, offset: u32) -> Option<&CallFacts> {
        self.calls.iter().find(|fact| fact.range.contains(offset))
    }

    /// Returns every recorded method call.
    pub fn methods(&self) -> &[MethodFacts] {
        &self.methods
    }

    /// Returns every recorded field access.
    pub fn fields(&self) -> &[FieldFacts] {
        &self.fields
    }

    /// Returns every recorded variant path.
    pub fn variants(&self) -> &[VariantFacts] {
        &self.variants
    }

    /// Returns every recorded direct call.
    pub fn calls(&self) -> &[CallFacts] {
        &self.calls
    }

    /// Returns the local declaration or use whose range covers `offset`.
    pub fn local_at(&self, offset: u32) -> Option<(&LocalFacts, TextRange)> {
        self.locals
            .iter()
            .find_map(|local| local.range_at(offset).map(|range| (local, range)))
    }

    /// Returns every local declaration in source order.
    pub fn locals(&self) -> &[LocalFacts] {
        &self.locals
    }

    /// Returns the smallest expression whose range covers `offset`.
    ///
    /// An expression end is exclusive, so an offset at the end of an expression
    /// selects the enclosing expression instead of the one that just ended.
    pub fn expression_at(&self, offset: u32) -> Option<&ExpressionFacts> {
        self.expressions
            .iter()
            .filter(|expression| expression.range.contains(offset))
            .min_by_key(|expression| (expression.range.len(), Reverse(expression.range.start)))
    }

    /// Returns every expression fact in source order.
    pub fn expressions(&self) -> &[ExpressionFacts] {
        &self.expressions
    }

    /// Returns the macro call whose path covers `offset`.
    pub fn expansion_at(&self, offset: u32) -> Option<&CallExpansionFacts> {
        self.expansions
            .iter()
            .find(|expansion| expansion.range.contains(offset))
    }

    /// Returns every recorded macro call in source order.
    pub fn expansions(&self) -> &[CallExpansionFacts] {
        &self.expansions
    }
}

/// One macro call that expanded in the requested file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallExpansionFacts {
    /// The range of the macro path, which is the hover subject.
    pub range: TextRange,
    /// The range of the whole call, arguments included.
    pub call_range: TextRange,
    /// The macro declaration the call resolved to.
    pub target: DeclKey,
    /// The macro name.
    pub macro_name: String,
    /// The position the macro produces.
    pub output: String,
    /// The zero-based index of the rule that matched.
    pub rule_index: usize,
    /// The matched rule, rendered as `matcher => template`.
    pub rule: String,
    /// The macros whose expansions contain this call, outermost first.
    pub chain: Vec<String>,
}

/// One resolved method call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeprecationFacts {
    /// The release that deprecated the declaration.
    pub since: String,
    /// Optional migration guidance.
    pub note: Option<String>,
    /// Optional replacement name.
    pub replacement: Option<String>,
}

/// One resolved method call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodFacts {
    /// The range of the method name in the requested file.
    pub range: TextRange,
    /// The selected declaration, unless the method is an intrinsic.
    pub target: Option<DeclKey>,
    /// The method name.
    pub name: String,
    /// The concrete receiver type.
    pub receiver: Option<String>,
    /// Argument types after the receiver.
    pub arguments: Vec<String>,
    /// The result type.
    pub return_ty: Option<String>,
    /// Concrete substitutions recorded for the call.
    pub substitutions: Vec<String>,
    /// The package origin of the selected declaration.
    pub origin: Origin,
    /// Whether the call selects a compiler intrinsic.
    pub intrinsic: bool,
    /// How the selected method is dispatched.
    pub dispatch: Dispatch,
}

/// How a method call reaches its implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    /// A method declared by an inherent implementation.
    Inherent,
    /// A method declared by a trait implementation.
    TraitImpl,
    /// The trait's default body, with no implementation override.
    DefaultTrait,
    /// A method reached through a type-parameter bound.
    TraitBound,
    /// A method called through a trait-object vtable.
    Dynamic,
    /// A method from the compiler-owned intrinsic catalog.
    Intrinsic,
}

impl Dispatch {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Inherent => "inherent",
            Self::TraitImpl => "trait implementation",
            Self::DefaultTrait => "default trait method",
            Self::TraitBound => "trait bound",
            Self::Dynamic => "dynamic dispatch",
            Self::Intrinsic => "intrinsic",
        }
    }
}

/// One resolved field access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantFacts {
    /// The range of the variant path in the requested file.
    pub range: TextRange,
    /// The variant declaration.
    pub target: DeclKey,
    /// The variant name.
    pub name: String,
}

/// One resolved field access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldFacts {
    /// The range of the field name in the requested file.
    pub range: TextRange,
    /// The field declaration.
    pub target: DeclKey,
    /// The field name.
    pub name: String,
    /// The field's owner type.
    pub owner: String,
    /// The field's declared type.
    pub ty: String,
    /// The layout of the concrete owner type.
    pub owner_layout: Option<LayoutFacts>,
}

/// One resolved direct call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallFacts {
    /// The range of the callee in the requested file.
    pub range: TextRange,
    /// The selected declaration.
    pub target: DeclKey,
    /// The callee name.
    pub name: String,
    /// Argument types at the call.
    pub arguments: Vec<String>,
    /// The result type.
    pub return_ty: Option<String>,
    /// Concrete substitutions recorded for the call.
    pub substitutions: Vec<String>,
    /// The package origin of the selected declaration.
    pub origin: Origin,
}

/// The package origin of a semantic target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A package of the current workspace.
    Workspace,
    /// A dependency package.
    Dependency,
    /// The standard library.
    Stdlib,
    /// A compiler intrinsic.
    Intrinsic,
}

impl Origin {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Dependency => "dependency",
            Self::Stdlib => "stdlib",
            Self::Intrinsic => "intrinsic",
        }
    }
}

/// One revision-bound semantic snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticSnapshot {
    /// The requested package's facts.
    pub package: Arc<PackageSemantics>,
    /// The requested file's body facts.
    pub file: Arc<FileSemantics>,
}

impl SemanticSnapshot {
    /// Returns an empty snapshot for a file outside a complete package.
    pub(crate) fn empty() -> Self {
        Self {
            package: Arc::new(PackageSemantics::default()),
            file: Arc::new(FileSemantics::default()),
        }
    }
}

/// Returns the compact semantic snapshot for one file, memoized per revision.
#[salsa::tracked]
pub(crate) fn file_semantics_query(
    db: &dyn crate::Db,
    project: super::ProjectModel,
    file: crate::FileText,
) -> Arc<SemanticSnapshot> {
    let model = project.model(db);
    let requested = *file.file(db);
    let file_id = model
        .packages
        .iter()
        .flat_map(|package| package.files.iter())
        .map(|entry| entry.file)
        .find(|candidate| *candidate == requested);
    let Some(file_id) = file_id else {
        return Arc::new(SemanticSnapshot::empty());
    };
    let Some(package) = model.package_of_file(file_id) else {
        return Arc::new(SemanticSnapshot::empty());
    };
    let Some(prepared) = super::prepare(db, model) else {
        return Arc::new(SemanticSnapshot::empty());
    };
    Arc::new(build(db, model, prepared, file_id, package))
}

/// Returns the compact package facts for a cross-package target.
#[salsa::tracked]
pub(crate) fn package_semantics_query(
    db: &dyn crate::Db,
    project: super::ProjectModel,
    package: u32,
) -> Arc<PackageSemantics> {
    let model = project.model(db);
    let package = package as usize;
    if package >= model.packages.len() {
        return Arc::new(PackageSemantics::default());
    }
    let Some(prepared) = super::prepare(db, model) else {
        return Arc::new(PackageSemantics::default());
    };
    let super::Prepared {
        plan, asts, files, ..
    } = prepared;
    let recorder = crate::compiler::Recording::default();
    let dcx = DiagCtxt::new(Box::new(recorder.clone()), Arc::new(SourceMap::new()));
    let headers = lower_package_headers(
        &plan,
        &asts,
        &dcx,
        db.symbols().as_ref(),
        CAbiProperties::default(),
    );
    let _ = recorder.take();
    let hir = headers.finish();
    let results = seal_typeck::check_declarations(&hir, &dcx, db.symbols().as_ref(), POINTER_WIDTH);
    let _ = recorder.take();
    let keys = declarations_keys(&hir, &files);
    Arc::new(build_package(
        &hir,
        &results,
        package,
        &keys,
        &files,
        db.symbols(),
    ))
}

/// Builds the compact semantic snapshot for one file.
///
/// The package is lowered once, declarations are checked once, and only the
/// requested file's bodies are checked. A closure is checked by its creating
/// expression and is not checked on its own, matching the diagnostics query.
pub(crate) fn build(
    db: &dyn crate::Db,
    model: &crate::Project,
    prepared: super::Prepared,
    file: FileId,
    package_index: usize,
) -> SemanticSnapshot {
    let super::Prepared {
        plan, asts, files, ..
    } = prepared;
    let recorder = crate::compiler::Recording::default();
    let dcx = DiagCtxt::new(Box::new(recorder.clone()), Arc::new(SourceMap::new()));
    let headers = lower_package_headers(
        &plan,
        &asts,
        &dcx,
        db.symbols().as_ref(),
        CAbiProperties::default(),
    );
    let _ = recorder.take();
    let hir = headers.finish();
    let declarations =
        seal_typeck::check_declarations(&hir, &dcx, db.symbols().as_ref(), POINTER_WIDTH);
    let _ = recorder.take();

    let mut results = declarations;
    for (owner, data) in hir.definitions().iter_enumerated() {
        if files.get(data.span.file()) != file {
            continue;
        }
        let Some(body) = hir.body_id_of(owner) else {
            continue;
        };
        if hir.body(body).kind == BodyKind::Closure {
            continue;
        }
        let checked = seal_typeck::check_body(
            &hir,
            &dcx,
            db.symbols().as_ref(),
            POINTER_WIDTH,
            &results,
            body,
        );
        let _ = recorder.take();
        results.merge(checked);
    }

    let keys = declarations_keys(&hir, &files);
    let package = build_package(&hir, &results, package_index, &keys, &files, db.symbols());
    let file_facts = build_file(&hir, &files, &results, file, &keys, model, db.symbols());
    SemanticSnapshot {
        package: Arc::new(package),
        file: Arc::new(file_facts),
    }
}

/// The stable key of every declaration and member.
pub(crate) type DeclarationKeys = HashMap<DefId, DeclKey>;

pub(super) fn declarations_keys(hir: &Hir, files: &SpanFiles) -> DeclarationKeys {
    let mut item_keys = collect_keys(hir, files);
    let mut impl_methods = std::collections::HashSet::new();
    for implementation in hir.inherent_impls() {
        impl_methods.extend(implementation.methods.iter().map(|(_, def)| *def));
    }
    for implementation in hir.ty_ctxt().trait_impls() {
        impl_methods.extend(implementation.methods.iter().map(|(_, def)| *def));
    }
    let mut keys = HashMap::new();
    let mut member_ordinals: HashMap<(FileId, MemberKind, Symbol), u32> = HashMap::new();
    let mut external_ordinals: HashMap<(FileId, DefKind, Symbol), u32> = HashMap::new();
    for (def, data) in hir.definitions().iter_enumerated() {
        let file = files.get(data.span.file());
        if let Some(key) = item_keys.remove(&def) {
            keys.insert(def, DeclKey::from_item(key));
            continue;
        }
        if let Some(member) = member_kind(hir, &impl_methods, def) {
            let ordinal = member_ordinals
                .entry((file, member, data.name))
                .or_insert(0);
            keys.insert(def, DeclKey::member(file, member, data.name, *ordinal));
            *ordinal += 1;
            continue;
        }
        if matches!(data.kind, DefKind::ExternFunction | DefKind::ExternStatic) {
            let ordinal = external_ordinals
                .entry((file, data.kind, data.name))
                .or_insert(0);
            keys.insert(
                def,
                DeclKey::from_item(super::declaration::ItemKey {
                    file,
                    kind: data.kind,
                    name: data.name,
                    ordinal: *ordinal,
                }),
            );
            *ordinal += 1;
        }
    }
    keys
}

fn member_kind(
    hir: &Hir,
    impl_methods: &std::collections::HashSet<DefId>,
    def: DefId,
) -> Option<MemberKind> {
    let data = hir.definitions().get(def);
    match data.kind {
        DefKind::Field => Some(MemberKind::Field),
        DefKind::Variant => Some(MemberKind::Variant),
        DefKind::TraitMethod => Some(MemberKind::TraitMethod),
        DefKind::AssocType => Some(MemberKind::AssocType),
        DefKind::Function if impl_methods.contains(&def) => Some(MemberKind::ImplMethod),
        _ => None,
    }
}

fn build_package(
    hir: &Hir,
    results: &TypeckResults,
    package_index: usize,
    keys: &DeclarationKeys,
    files: &SpanFiles,
    interner: &Interner,
) -> PackageSemantics {
    let package = PackageId::from_usize(package_index);
    let mut items = BTreeMap::new();
    for (def, data) in hir.definitions().iter_enumerated() {
        if data.package != package || data.kind.is_local() || data.kind == DefKind::GenericParam {
            continue;
        }
        let Some(&key) = keys.get(&def) else {
            continue;
        };
        let facts = build_item(hir, results, def, key, keys, files, interner);
        items.insert(key, facts);
    }
    PackageSemantics {
        items,
        complete: true,
    }
}

fn build_item(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    key: DeclKey,
    keys: &DeclarationKeys,
    files: &SpanFiles,
    interner: &Interner,
) -> ItemFacts {
    let data = hir.definitions().get(def);
    let ctxt = hir.ty_ctxt();
    let name = hir_display_name(interner, data.name);
    let generics = render_generics(ctxt, hir, def, interner);
    let signature = semantic_signature(hir, results, def, &name, data.kind, interner);
    let ty = item_type(hir, def, interner, ctxt);
    let layout = item_layout(hir, def, ctxt);
    let (members, traits, supertraits) = item_members(hir, results, def, keys, interner);
    ItemFacts {
        key,
        name,
        kind: data.kind,
        signature,
        ty,
        generics,
        visibility: data.visibility,
        deprecation: deprecation_facts(data.deprecated, interner),
        cfg: data.cfg.map(|cfg| hir_display_name(interner, cfg)),
        layout,
        members,
        traits,
        supertraits,
        expanded_from: data
            .expansion
            .and_then(|trace| expansion_facts(hir, files, trace, interner)),
    }
}

/// Returns the compact expansion origin of a generated declaration.
fn expansion_facts(
    hir: &Hir,
    files: &SpanFiles,
    trace: u32,
    interner: &Interner,
) -> Option<ExpansionFacts> {
    let record = hir.expansion(trace)?;
    let data = hir.definitions().get(record.definition);
    Some(ExpansionFacts {
        macro_name: hir_display_name(interner, data.name),
        call_file: files.get(record.call_span.file()),
        call_range: span_range(record.call_span),
        chain: expansion_chain(hir, trace, interner),
    })
}

/// Returns the macro names of an expansion and its ancestors, outermost first.
fn expansion_chain(hir: &Hir, trace: u32, interner: &Interner) -> Vec<String> {
    let mut chain = Vec::new();
    let mut current = Some(trace);
    while let Some(trace) = current {
        let Some(record) = hir.expansion(trace) else {
            break;
        };
        let data = hir.definitions().get(record.definition);
        chain.push(hir_display_name(interner, data.name));
        current = record.parent;
    }
    chain.reverse();
    chain
}

fn item_members(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    keys: &DeclarationKeys,
    interner: &Interner,
) -> (Vec<MemberFacts>, Vec<String>, Vec<String>) {
    let mut members = Vec::new();
    let mut traits = Vec::new();
    let mut supertraits = Vec::new();
    let ctxt = hir.ty_ctxt();
    if let Some(adt) = hir.adt(def) {
        let data = ctxt.adt(adt);
        for field in &data.fields {
            if let Some(facts) =
                member_facts(hir, results, field.def, keys, Some(field.ty), interner)
            {
                members.push(facts);
            }
        }
        for variant in &data.variants {
            if let Some(facts) = member_facts(hir, results, variant.def, keys, None, interner) {
                members.push(facts);
            }
        }
        for implementation in hir.inherent_impls() {
            if adt_def_of(ctxt, implementation.self_ty) != Some(def) {
                continue;
            }
            for (_, method) in &implementation.methods {
                if let Some(facts) = member_facts(hir, results, *method, keys, None, interner) {
                    members.push(facts);
                }
            }
        }
        for implementation in ctxt.trait_impls() {
            if adt_def_of(ctxt, implementation.trait_ref.self_ty) != Some(def) {
                continue;
            }
            if let Some(trait_facts) = trait_name(hir, &implementation, interner) {
                traits.push(trait_facts);
            }
            for (_, method) in &implementation.methods {
                if let Some(facts) = member_facts(hir, results, *method, keys, None, interner) {
                    members.push(facts);
                }
            }
            for (assoc, ty) in &implementation.assoc_types {
                if let Some(facts) = member_facts(hir, results, *assoc, keys, Some(*ty), interner) {
                    members.push(facts);
                }
            }
        }
    }
    if let Some(trait_data) = hir.trait_definition(def) {
        for reference in &trait_data.supertraits {
            if let Some(text) = render_trait_ref(hir, reference, interner) {
                supertraits.push(text);
            }
        }
        for method in &trait_data.methods {
            if let Some(facts) = member_facts(hir, results, method.def, keys, None, interner) {
                members.push(facts);
            }
        }
        for assoc in &trait_data.assoc_types {
            if let Some(facts) = member_facts(hir, results, assoc.def, keys, None, interner) {
                members.push(facts);
            }
        }
    }
    (members, traits, supertraits)
}

fn member_facts(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    keys: &DeclarationKeys,
    ty: Option<TyId>,
    interner: &Interner,
) -> Option<MemberFacts> {
    let key = *keys.get(&def)?;
    let data = hir.definitions().get(def);
    let name = hir_display_name(interner, data.name);
    let kind = match key.kind {
        super::declaration::DeclKind::Member(kind) => kind,
        super::declaration::DeclKind::Item(_) => return None,
    };
    Some(MemberFacts {
        key,
        name: name.clone(),
        kind,
        visibility: data.visibility,
        deprecation: deprecation_facts(data.deprecated, interner),
        cfg: data.cfg.map(|cfg| hir_display_name(interner, cfg)),
        ty: ty.map(|ty| display(interner, hir.ty_ctxt(), ty)),
        signature: semantic_signature(hir, results, def, &name, data.kind, interner),
        has_body: hir.body_of(def).is_some(),
    })
}

fn item_type(hir: &Hir, def: DefId, interner: &Interner, ctxt: &TyCtxt) -> Option<String> {
    let data = hir.definitions().get(def);
    if let Some(adt) = hir.adt(def) {
        // `adt_ty` requires exactly the aggregate's declared arguments.
        // A generic declaration has no concrete argument list at the
        // declaration site, so it gets no `Type` fact instead of a panic.
        if ctxt.adt(adt).generic_count != 0 {
            return None;
        }
        return Some(display(interner, ctxt, ctxt.adt_ty(adt)));
    }
    if data.kind == DefKind::TypeAlias {
        return hir
            .type_alias_target(def)
            .map(|ty| display(interner, ctxt, ty));
    }
    if matches!(
        data.kind,
        DefKind::Const | DefKind::Static | DefKind::ExternStatic
    ) {
        return hir
            .body_of(def)
            .and_then(|body| body.ret)
            .map(|ty| display(interner, ctxt, ty));
    }
    if data.kind == DefKind::Field {
        let parent = data.parent.and_then(|parent| hir.adt(parent))?;
        let adt = ctxt.adt(parent);
        return adt
            .fields
            .iter()
            .find(|field| field.def == def)
            .map(|field| display(interner, ctxt, field.ty));
    }
    None
}

fn item_layout(hir: &Hir, def: DefId, ctxt: &TyCtxt) -> Option<LayoutFacts> {
    let adt = hir.adt(def)?;
    let data = ctxt.adt(adt);
    if data.generic_count != 0 {
        return None;
    }
    layout_of_ty(ctxt, ctxt.adt_ty(adt))
}

fn deprecation_facts(
    deprecation: Option<seal_def::Deprecation>,
    interner: &Interner,
) -> Option<DeprecationFacts> {
    let deprecation = deprecation?;
    Some(DeprecationFacts {
        since: hir_display_name(interner, deprecation.since),
        note: deprecation
            .note
            .map(|note| hir_display_name(interner, note)),
        replacement: deprecation
            .replacement
            .map(|replacement| hir_display_name(interner, replacement)),
    })
}

fn semantic_signature(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    name: &str,
    kind: DefKind,
    interner: &Interner,
) -> Option<String> {
    let data = hir.definitions().get(def);
    let ctxt = hir.ty_ctxt();
    let signature = results.signature(def);
    let mut prefix = String::new();
    if data.visibility != Visibility::Private
        && !matches!(
            kind,
            DefKind::Impl | DefKind::TraitMethod | DefKind::AssocType
        )
    {
        prefix.push_str(data.visibility.as_str());
        prefix.push(' ');
    }
    if let Some(body) = hir.body_of(def) {
        if body.is_const {
            prefix.push_str("const ");
        }
    }
    if hir.is_unsafe_function(def) {
        prefix.push_str("unsafe ");
    }
    if hir.is_extern_function(def) {
        prefix.push_str("extern \"c\" ");
    }
    let generics = render_generics(ctxt, hir, def, interner);
    let generic_suffix = if generics.is_empty() {
        String::new()
    } else {
        format!("<{}>", generics.join(", "))
    };
    if matches!(
        kind,
        DefKind::Const | DefKind::Static | DefKind::ExternStatic
    ) {
        let ty = item_type(hir, def, interner, ctxt).unwrap_or_else(|| "<error>".to_owned());
        let keyword = match kind {
            DefKind::Const => "const",
            DefKind::Static if data.mutable => "static mut",
            _ => "static",
        };
        return Some(format!("{prefix}{keyword} {name}{generic_suffix}: {ty}"));
    }
    if let Some(signature) = signature {
        let body = hir.body_of(def);
        let mut params = Vec::with_capacity(signature.params.len());
        for (index, ty) in signature.params.iter().enumerate() {
            let param_name = body
                .and_then(|body| body.params.get(index))
                .map(|param| hir_display_name(interner, hir.definitions().get(param.def).name))
                .unwrap_or_else(|| "self".to_owned());
            if index == 0 && hir.receiver(def).is_some() {
                params.push(format!("self: {}", display(interner, ctxt, *ty)));
            } else {
                params.push(format!("{param_name}: {}", display(interner, ctxt, *ty)));
            }
        }
        let ret = display(interner, ctxt, signature.ret);
        let ret = if ret == "()" {
            String::new()
        } else {
            format!(" -> {ret}")
        };
        return Some(format!(
            "{prefix}func {name}{generic_suffix}({}){ret}",
            params.join(", ")
        ));
    }
    match kind {
        DefKind::Struct | DefKind::Enum | DefKind::Union | DefKind::OpaqueType => Some(format!(
            "{prefix}{} {name}{generic_suffix}",
            kind.description()
        )),
        DefKind::TypeAlias => Some(format!("{prefix}type {name}{generic_suffix}")),
        _ => None,
    }
}

fn render_generics(ctxt: &TyCtxt, hir: &Hir, def: DefId, interner: &Interner) -> Vec<String> {
    let Some(generics) = ctxt.generics(def) else {
        return Vec::new();
    };
    generics
        .params
        .iter()
        .map(|param| render_generic(ctxt, hir, param, interner))
        .collect()
}

fn render_generic(
    ctxt: &TyCtxt,
    hir: &Hir,
    param: &GenericParamDef,
    interner: &Interner,
) -> String {
    let name = hir_display_name(interner, param.name);
    if param.bounds.is_empty() {
        return name;
    }
    let bounds: Vec<String> = param
        .bounds
        .iter()
        .map(|bound| match bound {
            seal_ty::Bound::Copy => "Copy".to_owned(),
            seal_ty::Bound::Sized { relaxed: true } => "?Sized".to_owned(),
            seal_ty::Bound::Sized { relaxed: false } => "Sized".to_owned(),
            seal_ty::Bound::Trait(reference) => {
                let trait_name = hir.definitions().get(reference.trait_def).name;
                hir_display_name(interner, trait_name)
            }
        })
        .collect();
    let _ = ctxt;
    format!("{name}: {}", bounds.join(" + "))
}

fn trait_name(hir: &Hir, implementation: &TraitImplDef, interner: &Interner) -> Option<String> {
    let data = hir.definitions().get(implementation.trait_ref.trait_def);
    Some(hir_display_name(interner, data.name))
}

/// Renders a trait reference with its arguments and associated bindings.
fn render_trait_ref(hir: &Hir, reference: &TraitRef, interner: &Interner) -> Option<String> {
    let ctxt = hir.ty_ctxt();
    let data = hir.definitions().get(reference.trait_def);
    let name = hir_display_name(interner, data.name);
    let mut arguments: Vec<String> = ctxt
        .substs_args(reference.args)
        .into_iter()
        .map(|ty| display(interner, ctxt, ty))
        .collect();
    for (assoc, ty) in ctxt.bindings_entries(reference.bindings) {
        let assoc = hir_display_name(interner, hir.definitions().get(assoc).name);
        arguments.push(format!("{assoc} = {}", display(interner, ctxt, ty)));
    }
    if arguments.is_empty() {
        Some(name)
    } else {
        Some(format!("{name}<{}>", arguments.join(", ")))
    }
}

fn adt_def_of(ctxt: &TyCtxt, ty: TyId) -> Option<DefId> {
    match ctxt.kind(ty) {
        TyKind::Adt { adt, .. } => Some(ctxt.adt(adt).def),
        _ => None,
    }
}

fn display(interner: &Interner, ctxt: &TyCtxt, ty: TyId) -> String {
    ctxt.display_with(ty, interner).to_string()
}

/// Renders a type, or returns `None` for an error or unresolved type.
pub(super) fn display_ty(interner: &Interner, ctxt: &TyCtxt, ty: TyId) -> Option<String> {
    match ctxt.kind(ty) {
        TyKind::Error | TyKind::Infer(_) => None,
        _ => Some(display(interner, ctxt, ty)),
    }
}

pub(super) fn hir_display_name(interner: &Interner, symbol: Symbol) -> String {
    interner.resolve(symbol).to_owned()
}

fn build_file(
    hir: &Hir,
    files: &SpanFiles,
    results: &TypeckResults,
    file: FileId,
    keys: &DeclarationKeys,
    model: &crate::Project,
    interner: &Interner,
) -> FileSemantics {
    let mut methods = Vec::new();
    let mut fields = Vec::new();
    let mut variants = Vec::new();
    let mut calls = Vec::new();
    for (owner, data) in hir.definitions().iter_enumerated() {
        if files.get(data.span.file()) != file {
            continue;
        }
        let Some(body_id) = hir.body_id_of(owner) else {
            continue;
        };
        let body = hir.body(body_id);
        if body.kind == BodyKind::Closure {
            continue;
        }
        for (expr_id, expr) in body.exprs().iter_enumerated() {
            match &expr.kind {
                ExprKind::MethodCall {
                    name,
                    name_span,
                    receiver,
                    ..
                } => {
                    let Some(resolved) = results.method(body, expr_id) else {
                        continue;
                    };
                    let target = method_target(hir, resolved, keys);
                    let receiver_ty = results.expr_ty(body, *receiver);
                    let Some(target) = target else {
                        if matches!(resolved.kind, MethodKind::Intrinsic(_)) {
                            methods.push(MethodFacts {
                                range: span_range(*name_span),
                                target: None,
                                name: hir_display_name(interner, *name),
                                receiver: receiver_ty
                                    .map(|ty| display(interner, hir.ty_ctxt(), ty)),
                                arguments: resolved
                                    .arg_tys
                                    .iter()
                                    .map(|ty| display(interner, hir.ty_ctxt(), *ty))
                                    .collect(),
                                return_ty: Some(display(interner, hir.ty_ctxt(), resolved.ret_ty)),
                                substitutions: instance_arguments(
                                    hir,
                                    interner,
                                    results.instantiation(body, expr_id),
                                ),
                                origin: Origin::Intrinsic,
                                intrinsic: true,
                                dispatch: Dispatch::Intrinsic,
                            });
                        }
                        continue;
                    };
                    methods.push(MethodFacts {
                        range: span_range(*name_span),
                        target: Some(target),
                        name: hir_display_name(interner, *name),
                        receiver: receiver_ty.map(|ty| display(interner, hir.ty_ctxt(), ty)),
                        arguments: resolved
                            .arg_tys
                            .iter()
                            .map(|ty| display(interner, hir.ty_ctxt(), *ty))
                            .collect(),
                        return_ty: Some(display(interner, hir.ty_ctxt(), resolved.ret_ty)),
                        substitutions: instance_arguments(
                            hir,
                            interner,
                            results.instantiation(body, expr_id),
                        ),
                        origin: origin_of(hir, model, target),
                        intrinsic: false,
                        dispatch: dispatch_of(hir, resolved, receiver_ty),
                    });
                }
                ExprKind::Field {
                    name,
                    name_span,
                    base,
                } => {
                    let Some(base_ty) = results.expr_ty(body, *base) else {
                        continue;
                    };
                    let Some((def, ty, owner_name, owner_ty)) =
                        field_target(hir, interner, base_ty, *name)
                    else {
                        continue;
                    };
                    let Some(&target) = keys.get(&def) else {
                        continue;
                    };
                    let owner_layout = layout_of_ty(hir.ty_ctxt(), owner_ty);
                    fields.push(FieldFacts {
                        range: span_range(*name_span),
                        target,
                        name: hir_display_name(interner, *name),
                        owner: owner_name,
                        ty: display(interner, hir.ty_ctxt(), ty),
                        owner_layout,
                    });
                }
                ExprKind::Path {
                    res: Res::Variant { def, .. },
                    ..
                } => {
                    let Some(&target) = keys.get(def) else {
                        continue;
                    };
                    let name = hir_display_name(interner, hir.definitions().get(*def).name);
                    variants.push(VariantFacts {
                        range: name_range(expr.span, &name),
                        target,
                        name,
                    });
                }
                ExprKind::Variant { adt, variant, .. } => {
                    let Some(adt) = hir.adt(*adt) else {
                        continue;
                    };
                    let definition = hir.ty_ctxt().adt(adt);
                    let Some(variant) = definition.variant(*variant) else {
                        continue;
                    };
                    let Some(&target) = keys.get(&variant.def) else {
                        continue;
                    };
                    let name = hir_display_name(interner, variant.name);
                    variants.push(VariantFacts {
                        range: name_range(expr.span, &name),
                        target,
                        name,
                    });
                }
                ExprKind::Call { callee, .. } => {
                    let callee_expr = body.expr(*callee);
                    let ExprKind::Path {
                        res: Res::Function(def) | Res::TraitFunction { function: def, .. },
                        ..
                    } = &callee_expr.kind
                    else {
                        continue;
                    };
                    let Some(&target) = keys.get(def) else {
                        continue;
                    };
                    let instance = results.instantiation(body, expr_id);
                    let name = hir.definitions().get(*def).name;
                    calls.push(CallFacts {
                        range: span_range(callee_expr.span),
                        target,
                        name: hir_display_name(interner, name),
                        arguments: instance
                            .map(|instance| {
                                hir.ty_ctxt()
                                    .substs_args(instance.args)
                                    .into_iter()
                                    .map(|ty| display(interner, hir.ty_ctxt(), ty))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        return_ty: results
                            .expr_ty(body, expr_id)
                            .map(|ty| display(interner, hir.ty_ctxt(), ty)),
                        substitutions: instance_arguments(hir, interner, instance),
                        origin: origin_of(hir, model, target),
                    });
                }
                _ => {}
            }
        }
    }
    let mut expansions = Vec::new();
    for record in hir.expansions() {
        if files.get(record.call_path.file()) != file {
            continue;
        }
        let Some(&target) = keys.get(&record.definition) else {
            continue;
        };
        let Some(macro_def) = hir.macro_def(record.definition) else {
            continue;
        };
        let Some(rule) = macro_def.rules.get(record.rule_index) else {
            continue;
        };
        let data = hir.definitions().get(record.definition);
        expansions.push(CallExpansionFacts {
            range: span_range(record.call_path),
            call_range: span_range(record.call_span),
            target,
            macro_name: hir_display_name(interner, data.name),
            output: record.kind.as_str().to_owned(),
            rule_index: record.rule_index,
            rule: format!(
                "{} => {}",
                one_line(&rule.matcher),
                one_line(&rule.template)
            ),
            chain: expansion_chain(hir, record.trace.as_u32(), interner),
        });
    }
    methods.sort_by_key(|fact| (fact.range.start, fact.range.end));
    fields.sort_by_key(|fact| (fact.range.start, fact.range.end));
    calls.sort_by_key(|fact| (fact.range.start, fact.range.end));
    expansions.sort_by_key(|fact| (fact.range.start, fact.range.end));
    let locals = locals::collect(hir, files, results, file, interner);
    let expressions = expressions::collect(hir, files, results, file, interner);
    FileSemantics {
        methods,
        fields,
        variants,
        calls,
        locals,
        expressions,
        expansions,
    }
}

fn dispatch_of(hir: &Hir, method: &ResolvedMethod, receiver: Option<TyId>) -> Dispatch {
    let def = match method.kind {
        MethodKind::Intrinsic(_) => return Dispatch::Intrinsic,
        MethodKind::User { .. } => return Dispatch::Inherent,
        MethodKind::Trait { function, .. } => function,
        MethodKind::TraitBound { .. } => {
            return if receiver.is_some_and(|receiver| is_concrete(hir, receiver)) {
                Dispatch::DefaultTrait
            } else {
                Dispatch::TraitBound
            };
        }
        MethodKind::Dynamic { .. } => return Dispatch::Dynamic,
    };
    if hir.definitions().get(def).kind == DefKind::TraitMethod {
        Dispatch::DefaultTrait
    } else {
        Dispatch::TraitImpl
    }
}

/// Returns whether a receiver type contains no type parameter or inference
/// variable, so a missing impl function can only be the trait's default body.
fn is_concrete(hir: &Hir, ty: TyId) -> bool {
    let ctxt = hir.ty_ctxt();
    match ctxt.kind(ty) {
        TyKind::Param(_) | TyKind::Infer(_) => false,
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => is_concrete(hir, pointee),
        TyKind::Array { element, .. } => is_concrete(hir, element),
        TyKind::Adt { args, .. } => ctxt
            .substs_args(args)
            .into_iter()
            .all(|argument| is_concrete(hir, argument)),
        _ => true,
    }
}

/// Returns the compact layout of a concrete type.
pub(super) fn layout_of_ty(ctxt: &TyCtxt, ty: TyId) -> Option<LayoutFacts> {
    let layout = LayoutCtxt::new(ctxt, POINTER_WIDTH).layout_of(ty).ok()?;
    Some(LayoutFacts {
        size: layout.size(),
        align: layout.align(),
    })
}

fn method_target(hir: &Hir, method: &ResolvedMethod, keys: &DeclarationKeys) -> Option<DeclKey> {
    let def = match method.kind {
        MethodKind::Intrinsic(_) => return None,
        MethodKind::User { function, .. } | MethodKind::Trait { function, .. } => function,
        MethodKind::TraitBound { method, .. } | MethodKind::Dynamic { method, .. } => method,
    };
    let _ = hir;
    keys.get(&def).copied()
}

fn instance_arguments(hir: &Hir, interner: &Interner, instance: Option<Instance>) -> Vec<String> {
    instance
        .map(|instance| {
            hir.ty_ctxt()
                .substs_args(instance.args)
                .into_iter()
                .map(|ty| display(interner, hir.ty_ctxt(), ty))
                .collect()
        })
        .unwrap_or_default()
}

fn field_target(
    hir: &Hir,
    interner: &Interner,
    mut ty: TyId,
    name: Symbol,
) -> Option<(DefId, TyId, String, TyId)> {
    let ctxt = hir.ty_ctxt();
    loop {
        match ctxt.kind(ty) {
            TyKind::Adt { adt, args } => {
                let definition = ctxt.adt(adt);
                if let Some(field) = definition.field_by_name(name) {
                    let field_ty = ctxt.substitute(field.ty, args);
                    return Some((field.def, field_ty, display(interner, ctxt, ty), ty));
                }
                for variant in &definition.variants {
                    if let Some(field) = variant.field_by_name(name) {
                        let field_ty = ctxt.substitute(field.ty, args);
                        return Some((
                            field.def,
                            field_ty,
                            format!(
                                "{}::{}",
                                display(interner, ctxt, ty),
                                hir_display_name(interner, variant.name)
                            ),
                            ty,
                        ));
                    }
                }
                return None;
            }
            TyKind::Ref { pointee, .. } => ty = pointee,
            TyKind::RawPtr { pointee, .. } => ty = pointee,
            _ => return None,
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("$ ", "$")
}

fn origin_of(_hir: &Hir, model: &crate::Project, key: DeclKey) -> Origin {
    let Some(package) = model.package_of_file(key.file) else {
        return Origin::Dependency;
    };
    let Some(data) = model.packages.get(package) else {
        return Origin::Dependency;
    };
    if data.stdlib {
        Origin::Stdlib
    } else if package == model.primary {
        Origin::Workspace
    } else {
        Origin::Dependency
    }
}

fn name_range(span: seal_span::Span, name: &str) -> TextRange {
    let range = span_range(span);
    let length = u32::try_from(name.len()).unwrap_or(0);
    TextRange::new(range.end.saturating_sub(length), range.end)
}

pub(super) fn span_range(span: seal_span::Span) -> TextRange {
    TextRange::new(span.lo().to_u32(), span.hi().to_u32())
}
