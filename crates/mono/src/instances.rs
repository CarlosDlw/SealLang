//! Collection and constant evaluation run against each other until stable.
//!
//! A reachable body can read an associated constant, and the initializer of that
//! constant can read another one. Collection discovers which constant instances
//! the bodies read; evaluation produces their values; a value can name further
//! items (a function address, an allocation, another constant), which reveals
//! further bodies. One pass is therefore not enough.
//!
//! The loop stops at the first diagnostic. A failed initializer leaves the
//! program without the instance's value, so continuing would only report the
//! same failure again from a later phase.

use seal_const_eval::ConstProgram;
use seal_diagnostics::DiagCtxt;
use seal_hir::Hir;
use seal_mir::Mir;
use seal_symbol::Interner;

use crate::{Instance, MonoProgram};

/// Collects instances and evaluates every constant instance they read.
///
/// `collect` is the caller's collector — with or without a specializer — and
/// must collect from the program it is given, including its roots. It runs once
/// per pass; every constant instance it discovered that has no value yet is
/// evaluated from its instantiated body before the next pass.
///
/// # Termination
///
/// Each pass either files a value for at least one instance or reports a
/// diagnostic, and the collector's instance budget bounds the instances a
/// program can name. A pass that discovers nothing pending ends the loop, so a
/// program that keeps producing new instances fails with the budget diagnostic
/// instead of looping.
pub fn collect_evaluating_instances<F>(
    hir: &Hir,
    mir: &Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    program: &mut ConstProgram,
    collect: F,
) -> MonoProgram
where
    F: FnMut(&ConstProgram) -> MonoProgram,
{
    collect_evaluating_instances_with_evaluator(
        hir,
        mir,
        dcx,
        interner,
        pointer_width,
        program,
        None,
        collect,
    )
}

/// Collects instances and evaluates constants with an optional type-level
/// const evaluator, which resolves closed expressions while instantiating.
#[allow(clippy::too_many_arguments)]
pub fn collect_evaluating_instances_with_evaluator<F>(
    hir: &Hir,
    mir: &Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    program: &mut ConstProgram,
    evaluator: Option<&dyn seal_ty::ConstEvaluator>,
    mut collect: F,
) -> MonoProgram
where
    F: FnMut(&ConstProgram) -> MonoProgram,
{
    loop {
        let errors = dcx.error_count();
        let mono = collect(program);
        if dcx.error_count() != errors {
            return mono;
        }
        let pending: Vec<Instance> = mono
            .const_instances()
            .iter()
            .copied()
            .filter(|instance| program.instance_value(*instance).is_none())
            .collect();
        if pending.is_empty() {
            return mono;
        }
        let evaluated = std::mem::take(program);
        *program = seal_const_eval::evaluate_instances_with_evaluator(
            hir,
            mir,
            dcx,
            interner,
            pointer_width,
            evaluated,
            &pending,
            evaluator,
        );
        if dcx.error_count() != errors {
            return mono;
        }
    }
}
