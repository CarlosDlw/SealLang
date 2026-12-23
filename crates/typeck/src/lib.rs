//! The Seal type checker.
//!
//! Type checking consumes the [`Hir`](seal_hir::Hir) after name resolution and
//! computes a [`TyId`](seal_ty::TyId) for every value expression, every
//! parameter, and every binding. It also builds a [`Signature`] for each
//! function so calls do not re-read the body.
//!
//! # Rules
//!
//! Checking is bidirectional: `check` gives an expression the type its context
//! requires, while `synth` computes the type of an expression that has no
//! expected type. Integer and float literals take the expected type when it is
//! compatible; otherwise they fall back to `i32` and `f64`. Suffixed literals
//! take their suffix, and an out-of-range literal is `E3009`.
//!
//! Implicit conversions at a coercion site are pointer unsizing (trait objects
//! and custom DSTs), reference deref coercions, a safe function pointer to an
//! `unsafe` one, and a closure without captures to a function pointer. Two
//! distinct scalar types never match (decision D12 of the memory model), and
//! `!` is the only type that fits any expected type because an expression of
//! type `!` never produces a value. Conditions must be `bool`, values stored in
//! locals, parameters, and return positions must be `Sized`, and assignments
//! require a mutable local.
//!
//! # Definite initialization
//!
//! The checker tracks which locals are initialized at every point. A `let`
//! without an initializer starts uninitialized; an assignment initializes it; an
//! `if` initializes a local only when both branches do, or when the branch that
//! does not initialize it diverges. A `while` restores the state from before the
//! loop, because the body may run zero times. Reading a possibly-uninitialized
//! local is `E3011`.
//!
//! # Determinism
//!
//! The checker emits diagnostics in source order. It never reads the host; the
//! pointer width used for `isize`/`usize` literal ranges comes from the
//! [`TargetSpec`](seal_target::TargetSpec) passed by the driver.

#![warn(missing_docs)]

mod checker;
mod results;

#[cfg(test)]
mod tests;

pub use results::{
    BindingMode, CaptureInfo, CaptureStorage, ClosureInfo, Coercion, DerefCoercion, DerefStep,
    EntryReturn, EqualityCall, IndexProtocol, IterationProtocol, MethodKind, PlaceProjection,
    PlaceRoot, ProtocolCall, ReceiverAdjust, ReceiverForm, ResolvedCall, ResolvedMethod,
    ResolvedPlace, Signature, TryCall, TryExpression, TypeckResults,
};

use seal_def::DefId;
use seal_diagnostics::DiagCtxt;
use seal_hir::{BodyId, Hir};
use seal_symbol::Interner;
use seal_ty::{ParamEnv, TraitRef};

/// The result of proving one trait goal outside a body check.
///
/// The variants are the checker's own outcomes: a goal is proven by exactly one
/// implementation, by none, by more than one (ambiguous), or the proof depends
/// on itself. A macro query maps them to a value or a typed refusal; it never
/// turns a recursive or ambiguous proof into a silent `false`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraitProof {
    /// Exactly one implementation satisfies the goal.
    Proven,
    /// No implementation and no bound satisfies the goal.
    Missing,
    /// More than one implementation satisfies the goal.
    Ambiguous,
    /// The proof depends on itself or exceeded the depth limit.
    Recursive,
}

/// Proves `goal` under `env` using the checker's trait solver.
///
/// This is the public entry the macro query surface calls. It reads only the
/// HIR's declared implementations and the supplied parameter environment, so it
/// answers before body checking has run; an inferred type is not a valid goal
/// and belongs to a later phase.
pub fn prove_trait(hir: &Hir, env: &ParamEnv, goal: TraitRef) -> TraitProof {
    match checker::prove_goal(hir, env, goal) {
        checker::Proof::Proven => TraitProof::Proven,
        checker::Proof::Missing => TraitProof::Missing,
        checker::Proof::Ambiguous => TraitProof::Ambiguous,
        checker::Proof::Recursive => TraitProof::Recursive,
    }
}

/// Type-checks `hir`, reporting errors through `dcx`.
///
/// `pointer_width` is the width of `isize`/`usize` in bits; the driver takes it
/// from the target specification. The returned results are complete even when
/// errors were reported: an expression that failed to check has the `Error`
/// type, which suppresses cascading diagnostics.
pub fn check(hir: &Hir, dcx: &DiagCtxt, interner: &Interner, pointer_width: u8) -> TypeckResults {
    checker::Checker::new(hir, dcx, interner, pointer_width)
        .prepare()
        .run()
}

/// Type-checks `hir` with a const-expression evaluator.
///
/// Closed type-level const expressions are evaluated through `evaluator`
/// during normalization; symbolic expressions stay structural.
pub fn check_with_evaluator(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    evaluator: &dyn seal_ty::ConstEvaluator,
) -> TypeckResults {
    checker::Checker::new_with_evaluator(hir, dcx, interner, pointer_width, Some(evaluator))
        .prepare()
        .run()
}

/// Builds the structural declarations shared by const evaluation and the full
/// declarations pass.
pub fn check_declarations_structural(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
) -> TypeckResults {
    checker::Checker::new(hir, dcx, interner, pointer_width)
        .prepare_structural()
        .run_declarations()
}

/// Builds declarations with a const-expression evaluator.
pub fn check_declarations_with_evaluator(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    evaluator: &dyn seal_ty::ConstEvaluator,
) -> TypeckResults {
    checker::Checker::new_with_evaluator(hir, dcx, interner, pointer_width, Some(evaluator))
        .prepare()
        .run_declarations()
}

/// Builds the declarations shared by every body check.
///
/// The result contains every function signature, every extern declaration, and
/// the diagnostics for declaration-level rules. An incremental caller checks
/// this once, then calls [`check_body`] for each executable body. `check` is
/// exactly this pass followed by all body checks.
pub fn check_declarations(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
) -> TypeckResults {
    checker::Checker::new(hir, dcx, interner, pointer_width)
        .prepare()
        .run_declarations()
}

/// Normalizes every declared aggregate field against cached declarations.
///
/// A persistent session reuses the type arena while HIR lowering rebuilds
/// aggregate fields from syntax. When the declarations query is reused from
/// the cache its `prepare` pass does not run, so this restores evaluated array
/// lengths and normalized field types before MIR or monomorphization reads
/// them. Normalization reports nothing; the evaluator resolves closed
/// expressions from the cached body and constant query.
///
pub fn normalize_aggregate_fields(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    declarations: &TypeckResults,
    evaluator: &dyn seal_ty::ConstEvaluator,
) {
    checker::Checker::for_body_with_evaluator(
        hir,
        dcx,
        interner,
        pointer_width,
        declarations,
        Some(evaluator),
    )
    .normalize_aggregate_fields();
}

/// Type-checks one non-closure body against previously built declarations.
///
/// The returned table contains only body-local results. Merge it with
/// [`TypeckResults::merge`] before lowering MIR. Closure bodies are checked from
/// their creating expression and must not be passed here.
pub fn check_body(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    declarations: &TypeckResults,
    body: BodyId,
) -> TypeckResults {
    checker::Checker::for_body(hir, dcx, interner, pointer_width, declarations).run_body(body)
}

/// Type-checks one body lowered against a frozen header snapshot.
///
/// `declarations` must be built once from [`HeaderSnapshot::hir`](seal_hir::HeaderSnapshot::hir)
/// and shared by every body check of that snapshot. `hir` is the tree returned
/// by [`seal_hir::HeaderSnapshot::lower_body_from_header`](seal_hir::HeaderSnapshot::lower_body_from_header),
/// which contains the same header definitions plus the one requested body.
/// The header parameter ties the call to that frozen image; in debug builds the
/// definitions are checked to match the header before the body runs.
pub fn check_body_against(
    header: &seal_hir::HeaderSnapshot,
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    declarations: &TypeckResults,
    body: BodyId,
) -> TypeckResults {
    debug_assert!(
        header
            .hir()
            .definitions()
            .iter_enumerated()
            .all(|(id, data)| {
                let body_data = hir.definitions().get(id);
                body_data.kind == data.kind && body_data.name == data.name
            }),
        "a body tree lowered from the header shares every header definition"
    );
    check_body(hir, dcx, interner, pointer_width, declarations, body)
}

/// Type-checks one body with a const-expression evaluator.
pub fn check_body_with_evaluator(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    declarations: &TypeckResults,
    body: BodyId,
    evaluator: &dyn seal_ty::ConstEvaluator,
) -> TypeckResults {
    checker::Checker::for_body_with_evaluator(
        hir,
        dcx,
        interner,
        pointer_width,
        declarations,
        Some(evaluator),
    )
    .run_body(body)
}

/// Resolves the exit-status contract of the entry point `definition`.
///
/// Returns [`EntryReturn::Unit`] for `()`, [`EntryReturn::I32`] for `i32`, and
/// [`EntryReturn::Convert`] for a type with exactly one applicable
/// `EntryReturn` implementation. A return type with no usable conversion is
/// reported as `E6001` at the definition and yields `None`; a type that already
/// produced a diagnostic yields `None` without a second error.
///
/// `results` must be the merged table of a fully checked file. The query reads
/// the checked signature and never checks a body or re-infers a type, so the
/// driver calls it after body checking and before MIR lowering.
pub fn check_entry_return(
    hir: &Hir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    results: &TypeckResults,
    definition: DefId,
) -> Option<EntryReturn> {
    checker::check_entry_return(hir, dcx, interner, pointer_width, results, definition)
}

/// Returns the stable fingerprint of a declarations table.
///
/// The fingerprint covers signatures only. Body results are fingerprinted by
/// their own query, so a body edit cannot invalidate an unrelated body.
pub fn declarations_fingerprint(results: &TypeckResults) -> seal_hash::Fingerprint {
    results.declarations_fingerprint()
}
