//! Compact facts about local bindings and block-scoped values.
//!
//! A local is identified by its source range, never by a compiler `DefId`. The
//! extraction walks one file's bodies in two passes: declarations first, then
//! every use that resolves to one of them and the capture slots a closure reads
//! it through. The value is revision-bound: a `DefId` keys the collection only
//! inside this function and never leaves the module.

use std::collections::HashMap;

use seal_def::{DefId, DefKind};
use seal_hir::{
    Body as HirBody, BodyKind, ExprKind, Hir, HirPatternId, PatternKind, Res, StmtKind,
};
use seal_symbol::Interner;
use seal_ty::RefKind;
use seal_typeck::{BindingMode, CaptureStorage, TypeckResults};
use seal_vfs::{FileId, TextRange};

use super::declaration::DeclKey;
use super::facts::SpanFiles;
use super::snapshot::{
    DeclarationKeys, LayoutFacts, SignatureFacts, display_ty, hir_display_name, layout_of_ty,
    nominal_ty_key, span_range, value_callable,
};

/// What introduced a local binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalKind {
    /// A function or closure parameter.
    Parameter,
    /// A `let` binding or pattern binding.
    Binding,
    /// A value stored in a closure environment.
    Capture,
    /// A block-scope constant.
    Const,
    /// A block-scope static.
    Static,
    /// A const generic parameter.
    ConstParameter,
}

/// How a pattern binding receives its payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalBindingMode {
    /// The binding owns the payload or copies a `Copy` payload.
    Value,
    /// The binding holds a shared reference to the payload.
    Shared,
    /// The binding holds an exclusive reference to the payload.
    Exclusive,
}

impl LocalBindingMode {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Value => "by value",
            Self::Shared => "by shared borrow",
            Self::Exclusive => "by exclusive borrow",
        }
    }
}

/// How a closure environment stores one captured value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalCaptureStorage {
    /// The environment owns the value.
    Value,
    /// The environment stores a shared borrow.
    Shared,
    /// The environment stores an exclusive borrow.
    Exclusive,
}

impl LocalCaptureStorage {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Value => "by value",
            Self::Shared => "by shared borrow",
            Self::Exclusive => "by exclusive borrow",
        }
    }
}

/// One trailing type hint for an unannotated closure parameter pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternHintFacts {
    /// The parameter pattern whose end anchors the hint.
    pub range: TextRange,
    /// The checked type of the whole parameter.
    pub ty: String,
}

/// One local binding and every source range that names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalFacts {
    /// The range of the declaration name.
    pub range: TextRange,
    /// Every use of the binding in the file, in source order.
    pub uses: Vec<TextRange>,
    /// The declared name.
    pub name: String,
    /// What introduced the binding.
    pub kind: LocalKind,
    /// The checked type, or the declared type when checking did not run.
    pub ty: Option<String>,
    /// The nominal identity of `ty` after references and raw pointers.
    pub ty_key: Option<DeclKey>,
    /// The signature of a callable value: a function pointer or a closure.
    pub callable: Option<SignatureFacts>,
    /// The type annotation written at the declaration, when present.
    pub declared_ty: Option<String>,
    /// Whether the binding may be assigned to.
    pub mutable: bool,
    /// The initializer expression, when the declaration has one.
    pub initializer: Option<TextRange>,
    /// The function or closure the binding belongs to.
    pub scope: String,
    /// How a pattern binding receives its payload, when recorded.
    pub binding_mode: Option<LocalBindingMode>,
    /// How a closure environment stores the captured value.
    pub capture_storage: Option<LocalCaptureStorage>,
    /// The layout of the checked type, when it is concrete.
    pub layout: Option<LayoutFacts>,
    /// Whether this binding comes from a structural parameter pattern.
    pub parameter_pattern: bool,
    /// Whether a macro expansion generated this binding.
    pub generated: bool,
}

impl LocalFacts {
    /// Returns the declaration or use range that covers `offset`.
    pub fn range_at(&self, offset: u32) -> Option<TextRange> {
        if self.range.contains(offset) {
            return Some(self.range);
        }
        self.uses
            .iter()
            .copied()
            .find(|range| range.contains(offset))
    }
}

/// Collects every local fact declared or used in `file`.
pub(crate) fn collect(
    hir: &Hir,
    files: &SpanFiles,
    results: &TypeckResults,
    file: FileId,
    keys: &DeclarationKeys,
    interner: &Interner,
) -> (Vec<LocalFacts>, Vec<PatternHintFacts>) {
    let mut locals: HashMap<DefId, LocalFacts> = HashMap::new();
    let mut pattern_hints: Vec<PatternHintFacts> = Vec::new();
    for (def, data) in hir.definitions().iter_enumerated() {
        if data.file.is_none() {
            continue;
        }
        if hir.is_synthetic_param(def) {
            continue;
        }
        if files.get(data.span.file()) != file {
            continue;
        }
        let (kind, const_ty) = match data.kind {
            DefKind::Param => (LocalKind::Parameter, None),
            DefKind::Binding => (LocalKind::Binding, None),
            DefKind::GenericParam => match const_param_type(hir, def, data.parent) {
                Some(ty) => (LocalKind::ConstParameter, Some(ty)),
                None => continue,
            },
            _ => continue,
        };
        let checked = results.local_ty(def).or(const_ty);
        let ty = checked.and_then(|ty| rendered_ty(hir, interner, ty));
        let declared_ty = (kind == LocalKind::ConstParameter)
            .then(|| ty.clone())
            .flatten();
        locals.insert(
            def,
            LocalFacts {
                range: span_range(data.name_span),
                uses: Vec::new(),
                name: hir_display_name(interner, data.name),
                kind,
                ty,
                ty_key: checked.and_then(|ty| nominal_ty_key(hir, keys, ty)),
                callable: checked.and_then(|ty| value_callable(hir, results, ty, interner)),
                declared_ty,
                mutable: data.mutable,
                initializer: None,
                scope: scope_label(hir, interner, data.parent),
                binding_mode: results.binding_mode(def).map(binding_mode),
                capture_storage: None,
                layout: checked.and_then(|ty| layout_of_ty(hir.ty_ctxt(), ty)),
                parameter_pattern: false,
                generated: data.expansion.is_some(),
            },
        );
    }

    let mut captures: HashMap<(DefId, u32), LocalFacts> = HashMap::new();
    for (owner, data) in hir.definitions().iter_enumerated() {
        if data.file.is_none() {
            continue;
        }
        if files.get(data.span.file()) != file
            && !(file.is_synthetic() && super::body_touches_file(hir, files, owner, file))
        {
            continue;
        }
        let Some(body_id) = hir.body_id_of(owner) else {
            continue;
        };
        let body = hir.body(body_id);
        for param in &body.params {
            let declared = rendered_ty(hir, interner, param.ty);
            if let Some(facts) = locals.get_mut(&param.def) {
                if facts.ty.is_none() {
                    facts.ty.clone_from(&declared);
                }
                facts.declared_ty = declared;
                continue;
            }
            let Some(pattern) = param.pattern else {
                continue;
            };
            let mut definitions = Vec::new();
            collect_pattern_bindings(body, pattern, &mut definitions);
            for definition in &definitions {
                if let Some(facts) = locals.get_mut(definition) {
                    facts.parameter_pattern = true;
                    if let Some(declared) = &declared {
                        facts.declared_ty = Some(declared.clone());
                    }
                }
            }
            if declared.is_some() || body.kind != BodyKind::Closure || data.expansion.is_some() {
                continue;
            }
            let span = body.pattern(pattern).span;
            if files.get(span.file()) != file {
                continue;
            }
            let Some(ty) = results
                .local_ty(param.def)
                .and_then(|ty| rendered_ty(hir, interner, ty))
            else {
                continue;
            };
            pattern_hints.push(PatternHintFacts {
                range: span_range(span),
                ty,
            });
        }
        for stmt in body.stmts().iter() {
            if files.get(stmt.span.file()) != file {
                continue;
            }
            match &stmt.kind {
                StmtKind::Let {
                    pattern, ty, init, ..
                } => {
                    let mut definitions = Vec::new();
                    collect_pattern_bindings(body, *pattern, &mut definitions);
                    let initializer = init.map(|init| span_range(body.expr(init).span));
                    let declared = ty.and_then(|ty| rendered_ty(hir, interner, ty));
                    for definition in definitions {
                        let Some(facts) = locals.get_mut(&definition) else {
                            continue;
                        };
                        facts.initializer.clone_from(&initializer);
                        if ty.is_some() {
                            if facts.ty.is_none() {
                                facts.ty.clone_from(&declared);
                            }
                            facts.declared_ty.clone_from(&declared);
                        }
                    }
                }
                StmtKind::Const { def } | StmtKind::Static { def } => {
                    let Some(facts) = block_value(hir, keys, interner, *def) else {
                        continue;
                    };
                    locals.insert(*def, facts);
                }
                _ => {}
            }
        }
    }

    // Direct type-level const parameter uses have no expression body, so the
    // lowering records their spans separately.
    for usage in hir.const_param_uses() {
        if files.get(usage.span.file()) != file {
            continue;
        }
        if let Some(facts) = locals.get_mut(&usage.def) {
            facts.uses.push(span_range(usage.span));
        }
    }

    // Uses run after every declaration exists, so a binding declared later in
    // arena order still resolves to its use in an earlier body.
    for (owner, data) in hir.definitions().iter_enumerated() {
        if data.file.is_none() {
            continue;
        }
        if files.get(data.span.file()) != file
            && !(file.is_synthetic() && super::body_touches_file(hir, files, owner, file))
        {
            continue;
        }
        let Some(body_id) = hir.body_id_of(owner) else {
            continue;
        };
        let body = hir.body(body_id);
        for (expr_id, expr) in body.exprs().iter_enumerated() {
            if files.get(expr.span.file()) != file {
                continue;
            }
            match &expr.kind {
                ExprKind::Path {
                    res: Res::Local(def) | Res::Const(def) | Res::Static(def),
                    ..
                }
                | ExprKind::Path {
                    res: Res::ConstParam { def, .. },
                    ..
                } => {
                    if let Some(facts) = locals.get_mut(def) {
                        facts.uses.push(span_range(expr.span));
                    }
                }
                ExprKind::Capture { closure, index } => {
                    let Some(definition) = hir.closure(*closure) else {
                        continue;
                    };
                    let Some(capture) = definition.captures.get(*index as usize) else {
                        continue;
                    };
                    let Some(origin) = locals.get(&capture.origin) else {
                        continue;
                    };
                    let info = results
                        .closure_info(*closure)
                        .and_then(|info| info.captures.get(*index as usize));
                    let checked = info
                        .map(|capture| capture.value_ty)
                        .or_else(|| results.expr_ty(body, expr_id));
                    let ty = checked.and_then(|ty| rendered_ty(hir, interner, ty));
                    let storage = info.map(|capture| capture_storage(capture.storage));
                    let facts = captures
                        .entry((*closure, *index))
                        .or_insert_with(|| LocalFacts {
                            range: span_range(expr.span),
                            uses: Vec::new(),
                            name: origin.name.clone(),
                            kind: LocalKind::Capture,
                            ty,
                            ty_key: checked.and_then(|ty| nominal_ty_key(hir, keys, ty)),
                            callable: checked
                                .and_then(|ty| value_callable(hir, results, ty, interner)),
                            declared_ty: None,
                            mutable: origin.mutable,
                            initializer: None,
                            scope: origin.scope.clone(),
                            binding_mode: None,
                            capture_storage: storage,
                            layout: checked.and_then(|ty| layout_of_ty(hir.ty_ctxt(), ty)),
                            parameter_pattern: false,
                            generated: hir.definitions().get(*closure).expansion.is_some(),
                        });
                    facts.uses.push(span_range(expr.span));
                }
                _ => {}
            }
        }
    }

    let mut facts: Vec<LocalFacts> = locals.into_values().chain(captures.into_values()).collect();
    for local in &mut facts {
        local.uses.sort_by_key(|range| (range.start, range.end));
        local.uses.dedup();
    }
    facts.sort_by_key(|local| (local.range.start, local.range.end, local.name.clone()));
    pattern_hints.sort_by_key(|hint| (hint.range.start, hint.range.end));
    (facts, pattern_hints)
}

/// Appends every binding definition introduced by a pattern.
fn collect_pattern_bindings(body: &HirBody, pattern: HirPatternId, out: &mut Vec<DefId>) {
    match &body.pattern(pattern).kind {
        PatternKind::Binding { def, pattern, .. } => {
            out.push(*def);
            if let Some(pattern) = pattern {
                collect_pattern_bindings(body, *pattern, out);
            }
        }
        PatternKind::Reference { pattern, .. } => {
            collect_pattern_bindings(body, *pattern, out);
        }
        PatternKind::Variant { fields, .. } | PatternKind::Struct { fields, .. } => {
            for (_, field) in fields {
                collect_pattern_bindings(body, *field, out);
            }
        }
        PatternKind::Tuple(elements) => {
            for element in elements {
                collect_pattern_bindings(body, *element, out);
            }
        }
        PatternKind::Array { prefix, suffix, .. } => {
            for element in prefix.iter().chain(suffix) {
                collect_pattern_bindings(body, *element, out);
            }
        }
        PatternKind::Or(alternatives) => {
            for alternative in alternatives {
                collect_pattern_bindings(body, *alternative, out);
            }
        }
        PatternKind::Wildcard
        | PatternKind::Literal(_)
        | PatternKind::Range { .. }
        | PatternKind::Error => {}
    }
}

/// Builds the facts of a block-scope constant or static.
///
/// A declaration without a parent function belongs to a module and is answered
/// by the declaration path, not by the body facts.
fn block_value(
    hir: &Hir,
    keys: &DeclarationKeys,
    interner: &Interner,
    def: DefId,
) -> Option<LocalFacts> {
    let data = hir.definitions().get(def);
    let parent = data.parent?;
    let body = hir.body_of(def)?;
    let initializer = body
        .block(body.root)
        .tail
        .map(|expr| span_range(body.expr(expr).span));
    let ty = body.ret.and_then(|ty| rendered_ty(hir, interner, ty));
    let ty_key = body.ret.and_then(|ty| nominal_ty_key(hir, keys, ty));
    let layout = body.ret.and_then(|ty| layout_of_ty(hir.ty_ctxt(), ty));
    Some(LocalFacts {
        range: span_range(data.name_span),
        uses: Vec::new(),
        name: hir_display_name(interner, data.name),
        kind: match data.kind {
            DefKind::Static => LocalKind::Static,
            _ => LocalKind::Const,
        },
        ty,
        ty_key,
        // A module-level constant or static that holds a function pointer or
        // a closure is not callable: the language rejects the call.
        callable: None,
        declared_ty: None,
        mutable: data.mutable,
        initializer,
        scope: scope_label(hir, interner, Some(parent)),
        binding_mode: None,
        capture_storage: None,
        layout,
        parameter_pattern: false,
        generated: data.expansion.is_some(),
    })
}

/// Returns the scalar type of a const generic parameter definition.
///
/// A type parameter uses the same definition kind, so the owner's generic
/// declaration decides whether the parameter is a const and which scalar type
/// it declares.
fn const_param_type(hir: &Hir, def: DefId, parent: Option<DefId>) -> Option<seal_ty::TyId> {
    let owner = parent?;
    let generics = hir.generics(owner)?;
    let parameter = generics.params.iter().find(|param| param.def == def)?;
    match parameter.kind {
        seal_ty::GenericParamKind::Const { ty, .. } => Some(ty),
        seal_ty::GenericParamKind::Type(_) => None,
    }
}

/// Returns a rendered type, or `None` when it names an unresolved type.
///
/// The compiler renders an unresolved type as `<error>`, which no editor should
/// show: a consumer falls back to what the source spells instead.
fn rendered_ty(hir: &Hir, interner: &Interner, ty: seal_ty::TyId) -> Option<String> {
    let rendered = display_ty(interner, hir.ty_ctxt(), ty)?;
    (!rendered.contains("<error>")).then_some(rendered)
}

fn binding_mode(mode: BindingMode) -> LocalBindingMode {
    match mode {
        BindingMode::Value => LocalBindingMode::Value,
        BindingMode::Ref(RefKind::Shared) => LocalBindingMode::Shared,
        BindingMode::Ref(RefKind::Exclusive) => LocalBindingMode::Exclusive,
    }
}

fn capture_storage(storage: CaptureStorage) -> LocalCaptureStorage {
    match storage {
        CaptureStorage::Value => LocalCaptureStorage::Value,
        CaptureStorage::Shared => LocalCaptureStorage::Shared,
        CaptureStorage::Exclusive => LocalCaptureStorage::Exclusive,
    }
}

/// Returns the function label a local belongs to.
///
/// Lowering parents a parameter or binding to the nearest function or closure.
/// A closure is named after the function that creates it, with a stable depth
/// suffix, so two closures in one function stay distinguishable without a
/// compiler identity.
fn scope_label(hir: &Hir, interner: &Interner, mut owner: Option<DefId>) -> String {
    let mut closures = 0u32;
    while let Some(def) = owner {
        let data = hir.definitions().get(def);
        if data.kind == DefKind::Closure {
            closures += 1;
            owner = data.parent;
            continue;
        }
        let name = hir_display_name(interner, data.name);
        return match closures {
            0 => name,
            1 => format!("{name} closure"),
            depth => format!("{name} closure{depth}"),
        };
    }
    String::new()
}
