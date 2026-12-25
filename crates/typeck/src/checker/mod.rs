//! The checker context and per-body driver.

mod aggregate_regions;
mod bindings;
mod borrow;
mod builtins;
mod call;
mod callable;
mod cast;
mod closure;
mod coerce;
mod const_context;
mod deref;
mod drop;
mod drop_in_place;
mod dynamic;
mod entry;

pub(crate) use entry::check_entry_return;
mod equality;
mod exhaustive;
mod expr;
mod ffi;
mod flow;
mod fn_traits;
mod for_loop;
mod forget;
mod generics;
mod guard;
mod iteration;
mod literal;
mod method;
mod normalize;
mod offset_of;
mod operators;
mod pattern;
mod place;
mod pointee_metadata;
mod protocol;
mod raw_contract;
mod raw_view;
mod results;

#[cfg(test)]
pub(crate) use raw_view::raw_view_pointee_supported;
mod slice;
mod slice_patterns;
mod stmt;

use seal_hir::projection;
use seal_hir::trait_solver;
pub(crate) use seal_hir::trait_solver::Proof;

mod try_expr;
mod types;
mod union_state;
mod values;
mod view;
mod visibility;

use seal_def::DefId;
use seal_diagnostics::{DiagCtxt, ErrorBuilder};
use seal_error_codes as codes;
use seal_error_codes::ErrorCode;
use seal_hash::{FxHashMap, FxHashSet};
use seal_hir::{Body, BodyId, BodyKind, Hir, HirBlockId};
use seal_span::Span;
use seal_symbol::{Interner, Symbol};
use seal_ty::{ConstEvaluator, InferCtxt, ParamEnv, TraitRef, TyId, TyKind};

use crate::results::{Signature, TypeckResults};
use flow::Flow;

/// Proves one trait goal from outside a body check.
///
/// The macro query surface asks the same question the checker asks for a
/// bound, so it calls the same solver through this entry instead of keeping a
/// second implementation of the rules. The caller supplies the environment the
/// goal is proved under; an expansion supplies the enclosing item's.
pub(crate) fn prove_goal(hir: &Hir, env: &ParamEnv, goal: TraitRef) -> Proof {
    seal_cancel::checkpoint();
    let mut cache = FxHashMap::default();
    trait_solver::Solver::new(hir, env, None, &mut cache).prove(goal, 0)
}

/// How a place expression is being used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlaceMode {
    /// The place's value is read, so it must be initialized. Reading a
    /// non-`Copy` pointee through a reference moves it and is rejected.
    Read,
    /// The place is an assignment target, so it need not be initialized yet.
    Write,
    /// The place is borrowed, so it must be initialized, but its value is not
    /// read: borrowing a non-`Copy` pointee does not move it.
    Borrow,
    /// The place is borrowed exclusively, so it must be initialized and the
    /// borrow must be writable. Like [`Self::Borrow`], this does not move the
    /// place's value. Custom indexing selects `IndexMut` for this mode.
    BorrowExclusive,
}

impl PlaceMode {
    /// Returns whether the mode reads the selected storage, and therefore
    /// requires it to be initialized.
    pub(super) fn requires_initialized(self) -> bool {
        !matches!(self, Self::Write)
    }
}

/// One type-checking pass over a lowered file.
pub(crate) struct Checker<'a> {
    pub(super) hir: &'a Hir,
    pub(super) dcx: &'a DiagCtxt,
    pub(super) interner: &'a Interner,
    pub(super) pointer_width: u8,
    /// Evaluates closed const expressions during normalization.
    pub(super) evaluator: Option<&'a dyn ConstEvaluator>,
    /// Signatures and declarations shared by every body check.
    ///
    /// `None` while checking the whole file: the checker builds its own table.
    /// A body query points at the table produced by the declarations pass.
    pub(super) declarations: Option<&'a TypeckResults>,
    pub(super) results: TypeckResults,
    pub(super) infer: InferCtxt,
    pub(super) env: ParamEnv,
    /// Function-trait bounds attached to inference variables created by
    /// instantiating generic parameters. `InferCtxt` itself does not retain
    /// bounds, so the checker records them at the instantiation site.
    pub(super) inferred_bounds: fn_traits::InferredBounds,
    pub(super) proof_cache: FxHashMap<TraitRef, trait_solver::Proof>,
    /// Trait references whose own type arguments have been checked for
    /// `Sized` storage. Impl methods share their impl's parameters, so a
    /// reference may be validated more than once without repeating errors.
    pub(super) validated_trait_arguments: FxHashSet<TraitRef>,
    /// The body under check, which owns the nodes being read.
    ///
    /// `None` during the declarations pass, which reads signatures only. Every
    /// node read goes through [`Checker::body`], so reading one there is an
    /// internal bug rather than a missing lookup.
    pub(super) body: Option<&'a Body>,
    /// The id of [`Checker::body`], which every recorded expression result is
    /// keyed by.
    /// The definition whose body is being checked, for its generic scope.
    pub(super) owner: Option<DefId>,
    /// The closure whose body is being checked, when inside one.
    pub(super) current_closure: Option<DefId>,
    /// Closures whose body has already been checked.
    pub(super) checked_closures: FxHashSet<DefId>,
    pub(super) ret: TyId,
    /// Pattern bindings of the guard currently being checked.
    ///
    /// A guard runs before the arm commits. Reads and shared borrows are
    /// allowed because the source place stays intact when the guard fails;
    /// moves, writes, exclusive borrows, and consuming calls are rejected.
    pub(super) guard_bindings: Option<guard::GuardBindings>,
    /// Collector for the bindings of the pattern whose guard will be checked.
    ///
    /// `None` outside a guarded arm pattern. The pattern checker inserts one
    /// entry per binding, including its source place, matched type, and mode.
    pub(super) pattern_guard_bindings: Option<guard::GuardBindings>,
    /// Whether the current expression is the base of a field or tuple-field
    /// projection. The base is not required to be initialized as a whole:
    /// only the selected sub-place is read or written.
    pub(super) checking_place_base: bool,
    /// Whether the body is a `const` or `static` initializer.
    pub(super) const_initializer: bool,
    /// Whether the body is a `const func`.
    pub(super) const_fn: bool,
    /// The number of enclosing `unsafe` blocks.
    pub(super) unsafe_depth: usize,
    /// Whether this body already reported a forbidden `*mut` type.
    pub(super) mut_ref_reported: bool,
    /// The tail expression and expected type of an anonymous const
    /// expression body, so a top-level type mismatch reports `E3155`.
    pub(super) const_expr_root: Option<(seal_hir::HirExprId, TyId)>,
}

impl<'a> Checker<'a> {
    pub(crate) fn new(
        hir: &'a Hir,
        dcx: &'a DiagCtxt,
        interner: &'a Interner,
        pointer_width: u8,
    ) -> Self {
        Self::new_with_evaluator(hir, dcx, interner, pointer_width, None)
    }

    pub(crate) fn new_with_evaluator(
        hir: &'a Hir,
        dcx: &'a DiagCtxt,
        interner: &'a Interner,
        pointer_width: u8,
        evaluator: Option<&'a dyn ConstEvaluator>,
    ) -> Self {
        let unit = hir
            .ty_ctxt()
            .lookup(TyKind::Unit)
            .expect("HIR lowering interns the unit type");
        Self {
            hir,
            dcx,
            interner,
            pointer_width,
            evaluator,
            declarations: None,
            results: TypeckResults::new(),
            infer: InferCtxt::new(),
            env: ParamEnv::new(),
            inferred_bounds: fn_traits::InferredBounds::default(),
            proof_cache: FxHashMap::default(),
            validated_trait_arguments: FxHashSet::default(),
            body: None,
            owner: None,
            current_closure: None,
            checked_closures: FxHashSet::default(),
            ret: unit,
            guard_bindings: None,
            pattern_guard_bindings: None,
            checking_place_base: false,
            const_initializer: false,
            const_fn: false,
            unsafe_depth: 0,
            mut_ref_reported: false,
            const_expr_root: None,
        }
    }

    /// Creates a checker that reuses declarations produced by another pass.
    pub(crate) fn for_body(
        hir: &'a Hir,
        dcx: &'a DiagCtxt,
        interner: &'a Interner,
        pointer_width: u8,
        declarations: &'a TypeckResults,
    ) -> Self {
        Self::for_body_with_evaluator(hir, dcx, interner, pointer_width, declarations, None)
    }

    pub(crate) fn for_body_with_evaluator(
        hir: &'a Hir,
        dcx: &'a DiagCtxt,
        interner: &'a Interner,
        pointer_width: u8,
        declarations: &'a TypeckResults,
        evaluator: Option<&'a dyn ConstEvaluator>,
    ) -> Self {
        let mut checker = Self::new_with_evaluator(hir, dcx, interner, pointer_width, evaluator);
        checker.declarations = Some(declarations);
        checker
    }

    /// Builds signatures, extern declarations, and bound diagnostics once.
    pub(crate) fn prepare(mut self) -> Self {
        seal_cancel::checkpoint();
        self.normalize_impl_headers();
        self.normalize_aggregate_fields();
        self.validate_bound_arguments();
        self.validate_impl_const_args();
        self.validate_impl_supertraits();
        self.validate_generic_defaults();
        self.check_impl_assoc_types();
        self.check_impl_assoc_consts();
        self.build_signatures();
        self.build_externs();
        self
    }

    /// Builds the structural declaration table without semantic validation.
    ///
    /// Const evaluation of a type-level expression may need checked signatures
    /// before the full declarations pass can normalize its own signature. This
    /// pass produces those signatures without emitting semantic diagnostics,
    /// which the full pass then reports once.
    pub(crate) fn prepare_structural(mut self) -> Self {
        self.build_signatures();
        self.build_externs();
        self
    }

    pub(crate) fn run(mut self) -> TypeckResults {
        seal_cancel::checkpoint();
        let hir = self.hir;
        for body in hir.bodies().iter() {
            seal_cancel::checkpoint();
            // A closure body is checked from its creating expression, where the
            // expected signature is known. Checking it here would run it twice.
            // A deferred const body waits for its method parameter type; the
            // enclosing body that resolves it runs first. If that body failed
            // before resolving the argument, check the anonymous body with the
            // error type so every expression still receives a type.
            if body.kind == BodyKind::Closure {
                continue;
            }
            if self.hir.is_deferred_const_body(body.owner) {
                self.hir
                    .ty_ctxt()
                    .resolve_deferred_const_body(body.owner, self.error_ty());
            }
            self.body = Some(body);
            self.check_body(body);
        }
        self.results
    }

    /// Returns the declarations pass without checking any body.
    pub(crate) fn run_declarations(self) -> TypeckResults {
        self.results
    }

    /// Runs exactly one non-closure body.
    pub(crate) fn run_body(mut self, body_id: BodyId) -> TypeckResults {
        seal_cancel::checkpoint();
        let body = &self.hir.bodies()[body_id];
        if body.kind != BodyKind::Closure && self.hir.is_deferred_const_body(body.owner) {
            self.hir
                .ty_ctxt()
                .resolve_deferred_const_body(body.owner, self.error_ty());
        }
        self.body = Some(body);
        self.check_body(body);
        self.results
    }

    /// Returns the body whose nodes are being checked.
    ///
    /// # Panics
    ///
    /// Panics during the declarations pass, which never reads a body node.
    pub(super) fn body(&self) -> &'a Body {
        self.body
            .expect("body nodes are read while checking a body")
    }

    /// Returns the id of the body whose nodes are being checked.
    ///
    /// # Panics
    ///
    /// Panics during the declarations pass, which never records an expression.
    pub(super) fn body_id(&self) -> BodyId {
        self.body().id()
    }

    /// Emits the shared use-site deprecation warning for a resolved definition.
    ///
    /// A use inside the body of a deprecated function is suppressed, including
    /// bodies of closures nested in it.
    pub(super) fn warn_deprecated(&self, definition: DefId, use_span: Span) {
        let mut next = self.owner;
        while let Some(owner) = next {
            let data = self.hir.definitions().get(owner);
            if data.deprecated.is_some() {
                return;
            }
            next = data.parent;
        }
        seal_hir::warn_deprecated(self.hir, self.dcx, self.interner, definition, use_span);
    }

    /// Returns a signature from the body-local table or the declarations pass.
    pub(super) fn signature(&self, function: DefId) -> Option<&Signature> {
        self.results.signature(function).or_else(|| {
            self.declarations
                .and_then(|table| table.signature(function))
        })
    }

    /// Builds every signature before any body is checked, so callers see the
    /// declared types regardless of declaration order.
    fn build_signatures(&mut self) {
        // A host declaration has no body, so its signature comes from the
        // declaration alone. Callers must still see the declared types: a macro
        // body calls these the way it calls any other function, and the boundary
        // converts arguments by exactly these types.
        //
        // The loop walks every host definition, not only the registered ones. A
        // declaration the front end rejected has no record, and the reason is
        // already reported; its signature is the error signature so a call to it
        // cascades no further instead of failing an invariant that only holds for
        // accepted declarations.
        let hosts: Vec<seal_def::DefId> = self
            .hir
            .definitions()
            .iter_enumerated()
            .filter(|(_, definition)| definition.kind == seal_def::DefKind::HostFunction)
            .map(|(id, _)| id)
            .collect();
        for function in hosts {
            if self.results.signature(function).is_some() {
                continue;
            }
            let span = self.hir.definitions().get(function).span;
            let declaration = self.hir.host_function(function).cloned();
            let (params, ret) = match declaration {
                Some(declaration) => {
                    self.env = self.hir.param_env(function);
                    let ret = match declaration.ret {
                        Some(ty) => {
                            let ty = self.normalize(ty);
                            self.storage_ty(ty, span, "return type")
                        }
                        None => self.unit(),
                    };
                    let mut params = Vec::with_capacity(declaration.params.len());
                    for ty in &declaration.params {
                        let ty = self.normalize(*ty);
                        params.push(self.storage_ty(ty, span, "parameter"));
                    }
                    (params, ret)
                }
                None => {
                    let arity = self
                        .hir
                        .definitions()
                        .iter_enumerated()
                        .filter(|(_, definition)| {
                            definition.kind == seal_def::DefKind::Param
                                && definition.parent == Some(function)
                        })
                        .count();
                    let error = self.error_ty();
                    (vec![error; arity], error)
                }
            };
            self.results.insert_signature(
                function,
                Signature {
                    params,
                    ret,
                    // A host operation has no body that could require `unsafe`,
                    // and its authority is a capability, not an unsafe contract.
                    is_unsafe: false,
                    generics: Vec::new(),
                },
            );
        }
        let bodies: Vec<Body> = self.hir.bodies().iter().cloned().collect();
        for body in bodies {
            // Closure signatures come from the expected type at the creating
            // expression, not from the body list. A deferred const body has no
            // signature until method resolution supplies its return type.
            if body.kind == BodyKind::Closure || self.hir.is_deferred_const_body(body.owner) {
                continue;
            }
            self.mut_ref_reported = false;
            let owner_span = self.hir.definitions().get(body.owner).span;
            let is_value = !matches!(body.kind, BodyKind::Function);
            // The declaration is the source of truth for a function's types: the
            // same signature is read by the macro definition check, which runs
            // before this body exists.
            let declared = self.hir.declared_signature(body.owner).cloned();
            // A signature is normalized once, in its own environment, so every
            // body and every call site observes the type the implementation or
            // the bound chooses instead of the projection the source wrote. A
            // parameter-rooted projection without a binding stays rigid, which is
            // its correct meaning in a generic body.
            self.env = self.hir.param_env(body.owner);
            let declared_ret = declared
                .as_ref()
                .map_or_else(|| self.hir.body_ret(body.owner), |signature| signature.ret);
            let ret = match declared_ret {
                Some(ty) => {
                    let ty = if is_value {
                        self.value_decl_ty(ty, owner_span, body.kind)
                    } else {
                        let ty = self.normalize(ty);
                        self.storage_ty(ty, owner_span, "return type")
                    };
                    if body.is_const || is_value {
                        self.note_declared_mut_ref(ty, owner_span, body.is_const);
                    }
                    ty
                }
                None => self.unit(),
            };
            let mut params = Vec::with_capacity(body.params.len());
            for (index, param) in body.params.iter().enumerate() {
                let span = self.hir.definitions().get(param.def).span;
                let declared = declared.as_ref().map(|signature| signature.params[index]);
                let ty = self.normalize(declared.unwrap_or(param.ty));
                let ty = self.storage_ty(ty, span, "parameter");
                if body.is_const {
                    self.note_declared_mut_ref(ty, span, true);
                }
                params.push(ty);
            }
            self.hir.ty_ctxt().record_declared_ret(body.owner, ret);
            self.results.insert_signature(
                body.owner,
                Signature {
                    params,
                    ret,
                    is_unsafe: body.is_unsafe,
                    generics: self.hir.flattened_generics(body.owner),
                },
            );
            if body.is_unsafe
                && matches!(body.kind, BodyKind::Function)
                && self.hir.definitions().get(body.owner).parent.is_none()
                && self
                    .interner
                    .resolve(self.hir.definitions().name(body.owner))
                    == "main"
            {
                let definition = self.hir.definitions().get(body.owner);
                self.error(
                    codes::E3073,
                    definition.name_span,
                    "the entry point `main` cannot be `unsafe`",
                )
                .help("make `main` safe and call an `unsafe func` inside an `unsafe { ... }` block")
                .emit();
            }
        }
        // A declaration whose body is lowered later still answers a call: a
        // macro definition is checked between the header phase and the body
        // phase, and a callee's body may not exist yet.
        let declared: Vec<(seal_def::DefId, seal_hir::FunctionSignature)> = self
            .hir
            .declared_signatures()
            .map(|(owner, signature)| (owner, signature.clone()))
            .collect();
        for (owner, declaration) in declared {
            if self.results.signature(owner).is_some() {
                continue;
            }
            let span = self.hir.definitions().get(owner).span;
            self.env = self.hir.param_env(owner);
            let ret = match declaration.ret {
                Some(ty) => {
                    let ty = self.normalize(ty);
                    self.storage_ty(ty, span, "return type")
                }
                None => self.unit(),
            };
            // A parameter's own declaration is where the reader looks, so the
            // diagnostic points at it rather than at the whole function.
            let mut params = Vec::with_capacity(declaration.params.len());
            for (index, ty) in declaration.params.iter().enumerate() {
                let ty = self.normalize(*ty);
                let span = declaration.param_spans.get(index).copied().unwrap_or(span);
                params.push(self.storage_ty(ty, span, "parameter"));
            }
            self.hir.ty_ctxt().record_declared_ret(owner, ret);
            self.results.insert_signature(
                owner,
                Signature {
                    params,
                    ret,
                    is_unsafe: declaration.is_unsafe,
                    generics: self.hir.flattened_generics(owner),
                },
            );
        }
    }

    fn check_body(&mut self, body: &Body) {
        seal_cancel::checkpoint();
        let signature = match self.signature(body.owner) {
            Some(signature) => signature.clone(),
            // A value body read on demand -- a constant initializer in a
            // macro unit, for example -- has no declaration signature in the
            // shared table. Its own body carries the declared type, so build
            // the same signature the full pass builds instead of asking the
            // caller to pre-populate it.
            None if !matches!(body.kind, BodyKind::Function) => self.value_body_signature(body),
            None => self.dcx.bug(format!(
                "the body of `{}` is checked before its signature was built",
                self.interner
                    .resolve(self.hir.definitions().name(body.owner))
            )),
        };
        self.ret = signature.ret;
        self.infer = InferCtxt::new();
        self.env = self.hir.param_env(body.owner);
        self.inferred_bounds.clear();
        self.proof_cache.clear();
        self.owner = Some(body.owner);
        self.const_fn = body.is_const;
        self.const_initializer = !matches!(body.kind, BodyKind::Function);
        self.unsafe_depth = 0;
        self.mut_ref_reported = (self.const_fn || self.const_initializer)
            && signature
                .params
                .iter()
                .chain(std::iter::once(&signature.ret))
                .any(|ty| self.contains_mut_ref(*ty));

        self.const_expr_root = None;
        if body.kind == BodyKind::ConstExpr {
            let root = self.hir.body(body.id()).block(body.root);
            let mut tail = root.tail;
            while let Some(expr) = tail {
                let seal_hir::ExprKind::Block(block_id) = self.hir.body(body.id()).expr(expr).kind
                else {
                    break;
                };
                let block = self.hir.body(body.id()).block(block_id);
                if block.statements.is_empty() {
                    tail = block.tail;
                } else {
                    break;
                }
            }
            if let Some(tail) = tail {
                self.const_expr_root = Some((tail, self.ret));
            }
        }
        let mut flow = Flow::new();
        for (param, ty) in body.params.iter().zip(&signature.params) {
            self.results.record_local(param.def, *ty);
            flow.assign(param.def, &[]);
            self.check_parameter_pattern(param, *ty, &mut flow, false);
        }
        let _outcome = self.check_block(body.root, Some(self.ret), flow);
        self.const_expr_root = None;
    }

    /// Builds and records the signature of a value body on demand.
    ///
    /// The full pass builds every signature before any body runs; an on-demand
    /// check receives only the declaration table and the body. A constant or
    /// static has no parameters and its declared type is on the body, so the
    /// same validation and storage rules produce the missing entry.
    fn value_body_signature(&mut self, body: &Body) -> Signature {
        let owner_span = self.hir.definitions().get(body.owner).span;
        self.env = self.hir.param_env(body.owner);
        let declared_ret = self
            .hir
            .declared_signature(body.owner)
            .map_or_else(|| self.hir.body_ret(body.owner), |signature| signature.ret);
        let ret = match declared_ret {
            Some(ty) => {
                let ty = self.value_decl_ty(ty, owner_span, body.kind);
                self.note_declared_mut_ref(ty, owner_span, body.is_const);
                ty
            }
            None => self.unit(),
        };
        let signature = Signature {
            params: Vec::new(),
            ret,
            is_unsafe: body.is_unsafe,
            generics: self.hir.flattened_generics(body.owner),
        };
        self.hir.ty_ctxt().record_declared_ret(body.owner, ret);
        self.results.insert_signature(body.owner, signature.clone());
        signature
    }

    /// Reports a call that needs an enclosing `unsafe` block.
    ///
    /// The unsafe marker is part of the callee's signature, not of its body.
    /// Receiving the flag from the resolved call keeps every dispatch path
    /// (direct, inherent, trait, and dynamic) on the same rule.
    pub(super) fn require_unsafe_call(&mut self, span: Span, is_unsafe: bool, name: Symbol) {
        if !is_unsafe || self.unsafe_depth > 0 {
            return;
        }
        self.error(
            codes::E3070,
            span,
            format!(
                "calling `{}` requires an `unsafe` block",
                self.interner.resolve(name)
            ),
        )
        .help("wrap the call in `unsafe { ... }` and establish its preconditions")
        .emit();
    }

    /// Reports a call to an external function outside `unsafe`.
    ///
    /// The declaration, not only the signature, is what makes the call unsafe,
    /// so the diagnostic names the `extern` block explicitly.
    pub(super) fn require_unsafe_extern_call(&mut self, span: Span, is_unsafe: bool, name: Symbol) {
        if !is_unsafe || self.unsafe_depth > 0 {
            return;
        }
        self.error(
            codes::E3070,
            span,
            format!(
                "calling `{}` requires an `unsafe` block",
                self.interner.resolve(name)
            ),
        )
        .note("functions declared in an `extern` block are unsafe to call")
        .help("wrap the call in `unsafe { ... }` and establish its preconditions")
        .emit();
    }

    /// Reports a use of a C function pointer outside `unsafe`.
    ///
    /// Taking the address of a Seal function and converting an arbitrary raw
    /// pointer to a callable C pointer both cross the FFI boundary: the caller
    /// must establish that the resulting address is callable with the declared
    /// signature. Calling through the pointer is checked separately.
    pub(super) fn require_unsafe_function_pointer(&mut self, span: Span) {
        if self.unsafe_depth > 0 {
            return;
        }
        self.error(
            codes::E3089,
            span,
            "using a C function pointer requires an `unsafe` block",
        )
        .help("wrap the cast in `unsafe { ... }` and establish that the address is callable")
        .emit();
    }

    pub(super) fn error(
        &self,
        code: ErrorCode,
        span: Span,
        message: impl Into<String>,
    ) -> ErrorBuilder<'_> {
        self.dcx
            .error(message)
            .code(code.diag_code())
            .primary(span, "")
    }

    /// Reports a type mismatch unless unification can make the types equal.
    ///
    /// A failed unification leaves the inference table unchanged, so the error
    /// reports the original types rather than a partially bound variable.
    pub(super) fn mismatch(&mut self, span: Span, expected: TyId, found: TyId) {
        if self.is_compatible(expected, found) {
            return;
        }
        if self
            .infer
            .unify(self.hir.ty_ctxt(), expected, found)
            .is_ok()
        {
            return;
        }
        let expected = self.resolve(expected);
        let found = self.resolve(found);
        let mut diagnostic = self
            .dcx
            .error("mismatched types")
            .code(codes::E3001.diag_code())
            .primary(
                span,
                format!(
                    "expected `{}`, found `{}`",
                    self.ty_text(expected),
                    self.ty_text(found)
                ),
            );
        if let Some(help) = self.mismatch_help(expected, found) {
            diagnostic = diagnostic.help(help);
        }
        diagnostic.emit();
    }

    /// Returns the conversion hint for a scalar mismatch, when one applies.
    ///
    /// `char` is a Unicode scalar value with its own type, so assigning a
    /// character literal to an integer is a type error rather than an implicit
    /// conversion. Naming the explicit cast is what makes the error actionable.
    fn mismatch_help(&self, expected: TyId, found: TyId) -> Option<String> {
        if self.type_has_unevaluated_const(expected) || self.type_has_unevaluated_const(found) {
            return Some(
                "the const expressions are not structurally equal; use the same expression on both sides or make the const argument concrete"
                    .to_owned(),
            );
        }
        let expected = self.hir.ty_ctxt().kind(expected);
        let found = self.hir.ty_ctxt().kind(found);
        let integer = |kind: &seal_ty::TyKind| {
            matches!(kind, seal_ty::TyKind::Int(_) | seal_ty::TyKind::Uint(_))
        };
        match (&expected, &found) {
            (kind, seal_ty::TyKind::Char) if integer(kind) => Some(
                "a `char` is a Unicode scalar value, not an integer; write `'c' as i32` to convert it explicitly"
                    .to_owned(),
            ),
            (seal_ty::TyKind::Char, kind) if integer(kind) => Some(
                "an integer is not a `char`; convert the character with `as`, as in `'c'`".to_owned(),
            ),
            _ => None,
        }
    }

    pub(super) fn report_unsized(&self, span: Span, ty: TyId, what: &str) {
        self.error(
            codes::E3010,
            span,
            format!("{what} cannot have the unsized type `{}`", self.ty_text(ty)),
        )
        .help(
            "use a reference, such as `*str`, `*[T]`, `*dyn Trait`, or `*CustomDst`, to store the value indirectly",
        )
        .emit();
    }

    /// Returns the declared type of a local definition.
    pub(super) fn local_type(&self, local: DefId) -> TyId {
        self.results.local_ty(local).unwrap_or_else(|| {
            panic!("local definition {local:?} reached type checking without a type")
        })
    }

    /// Proves `goal` under the current body's parameter environment.
    pub(super) fn prove_trait(&mut self, goal: TraitRef) -> trait_solver::Proof {
        if let Some(proof) = self.prove_builtin_trait(goal) {
            return proof;
        }
        let mut solver =
            trait_solver::Solver::new(self.hir, &self.env, self.evaluator, &mut self.proof_cache);
        solver.prove(goal, 0)
    }

    /// Returns the display name of a definition, for diagnostics.
    pub(super) fn def_name(&self, definition: DefId) -> &str {
        self.interner
            .resolve(self.hir.definitions().name(definition))
    }

    /// Checks a block as a value of `expected`, when given.
    pub(super) fn check_block(
        &mut self,
        block: HirBlockId,
        expected: Option<TyId>,
        flow: Flow,
    ) -> stmt::BlockOutcome {
        stmt::check_block(self, block, expected, flow)
    }
}
