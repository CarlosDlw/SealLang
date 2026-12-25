//! Block and statement checking.

use seal_error_codes as codes;
use seal_hir::{HirBlockId, HirStmtId, StmtKind};
use seal_ty::TyId;

use super::Checker;
use super::exhaustive::PatternIrrefutability;
use super::flow::Flow;

pub(crate) struct BlockOutcome {
    pub(crate) ty: TyId,
    pub(crate) flow: Flow,
}

pub(super) fn check_block(
    checker: &mut Checker<'_>,
    block: HirBlockId,
    expected: Option<TyId>,
    mut flow: Flow,
) -> BlockOutcome {
    let statement_count = checker.body().block(block).statements.len();
    for index in 0..statement_count {
        seal_cancel::checkpoint();
        let statement = checker.body().block(block).statements[index];
        flow = check_stmt(checker, statement, flow);
    }

    let tail = checker.body().block(block).tail;
    let ty = match tail {
        Some(tail) => {
            if let Some(expected) = expected {
                let found = checker.check_expr_against(tail, expected, &mut flow);
                // Checking the tail may bind inference variables inside the
                // expected type. Compare the resolved forms so a field such as
                // `*raw mut ?T` accepts a tail whose concrete type is
                // `*raw mut i32` after unification.
                let expected = checker.resolve_deep(expected);
                let found = checker.resolve_deep(found);
                if !checker.is_compatible(expected, found) {
                    checker.error_ty()
                } else {
                    found
                }
            } else {
                checker.infer_expr(tail, None, &mut flow)
            }
        }
        None if flow.diverges => checker.never(),
        None => checker.unit(),
    };

    if tail.is_none()
        && let Some(expected) = expected
        && ty != expected
    {
        checker.mismatch(checker.body().block(block).span, expected, ty);
        let ty = if checker.is_compatible(expected, ty) {
            ty
        } else {
            checker.error_ty()
        };
        return BlockOutcome { ty, flow };
    }

    BlockOutcome { ty, flow }
}

fn check_stmt(checker: &mut Checker<'_>, statement: HirStmtId, mut flow: Flow) -> Flow {
    seal_cancel::checkpoint();
    let (span, kind) = {
        let statement = checker.body().stmt(statement);
        (statement.span, statement.kind.clone())
    };

    match kind {
        StmtKind::Let {
            pattern,
            ty,
            init,
            else_block,
        } => {
            let pattern_span = checker.body().pattern(pattern).span;
            let declared = ty.map(|ty| {
                let normalized = checker.normalize_deep(ty);
                checker.storage_ty(normalized, span, "binding")
            });
            // Capture the active-field facts before the initializer is checked:
            // checking it may move the local those facts describe.
            let facts = init.map(|init| checker.active_facts(init, &flow));
            if let Some(init) = init {
                let init_ty = match declared {
                    Some(declared) => {
                        checker.check_expr(init, declared, &mut flow);
                        let resolved = checker.normalize_deep(declared);
                        checker.storage_ty(resolved, span, "binding")
                    }
                    None => {
                        let inferred = checker.infer_expr(init, None, &mut flow);
                        checker.storage_ty(inferred, span, "binding")
                    }
                };
                let post_init = flow.clone();
                let place = checker.results.place(checker.body(), init).cloned();
                let mut matched = post_init.clone();
                let match_ty = if checker.is_never(init_ty) {
                    checker.pattern_expected_for_never(pattern)
                } else {
                    init_ty
                };
                let moves = checker.check_pattern(pattern, match_ty, &mut matched, place.as_ref());
                checker.apply_pattern_moves(&mut matched, &moves);
                if let Some(else_block) = else_block {
                    // The failure block starts from the flow before pattern
                    // bindings and moves, so it observes the intact subject.
                    // Its divergence is its own: a diverging initializer must
                    // not turn an empty `else {}` into a diverging block.
                    let mut else_flow = post_init;
                    else_flow.diverges = false;
                    let outcome = checker.check_block(else_block, None, else_flow);
                    if !outcome.flow.diverges && !checker.is_never(outcome.ty) {
                        let else_span = checker.body().block(else_block).span;
                        checker
                            .error(
                                codes::E3164,
                                else_span,
                                "the `else` block of a `let` binding must diverge",
                            )
                            .help(
                                "end the block with `return`, `break`, or `continue`, call `panic(...)`, or call a function that returns `never`",
                            )
                            .emit();
                    }
                } else if let PatternIrrefutability::Refutable(witness) =
                    checker.pattern_irrefutability(pattern, match_ty)
                {
                    let message = match witness {
                        Some(witness) => {
                            format!("refutable pattern in `let` binding: {witness}")
                        }
                        None => "refutable pattern in `let` binding".to_owned(),
                    };
                    checker
                        .error(codes::E3161, pattern_span, message)
                        .help(
                            "write an irrefutable pattern, or use `let ... else { ... }` to handle the other values",
                        )
                        .emit();
                }
                flow = matched;
                if let (Some(facts), Some(def)) = (facts, checker.single_binding(pattern)) {
                    checker.apply_active_facts(&mut flow, def, &[], facts);
                }
            } else {
                let declared_ty = declared.unwrap_or_else(|| checker.error_ty());
                if let Some(def) = checker.single_binding(pattern) {
                    checker.record_plain_binding(def, declared_ty);
                } else {
                    if declared.is_some() && !checker.is_error(declared_ty) {
                        checker
                            .error(
                                codes::E3165,
                                pattern_span,
                                "a `let` without an initializer must bind one name",
                            )
                            .help(
                                "add an initializer, or write one binding such as `let x: Type;` and assign to it later",
                            )
                            .emit();
                    }
                    // Record binding types and modes for tooling without
                    // marking any storage initialized: the statement carries
                    // no value to destructure.
                    let mut scratch = flow.clone();
                    let _ = checker.check_pattern(pattern, declared_ty, &mut scratch, None);
                }
            }
        }
        StmtKind::Return(value) => checker.check_return_value(value, span, &mut flow),
        StmtKind::While { condition, body } => {
            checker.check_condition(condition, &mut flow);
            let outcome = checker.check_block(body, None, flow.clone());
            // The loop may run zero times, so only facts the body preserves
            // stay proven after it.
            flow.keep_agreed_union_facts(&outcome.flow);
        }
        StmtKind::WhileLet {
            pattern,
            scrutinee,
            body,
        } => {
            let scrutinee_ty = checker.infer_expr(scrutinee, None, &mut flow);
            let mut body_flow = flow.clone();
            let place = checker.results.place(checker.body(), scrutinee).cloned();
            let moves =
                checker.check_pattern(pattern, scrutinee_ty, &mut body_flow, place.as_ref());
            checker.apply_pattern_moves(&mut body_flow, &moves);
            let outcome = checker.check_block(body, None, body_flow);
            flow.keep_agreed_union_facts(&outcome.flow);
        }
        StmtKind::For {
            pattern,
            source,
            body,
        } => {
            flow = checker.check_for(pattern, source, body, span, flow);
        }
        StmtKind::Const { .. } | StmtKind::Static { .. } => {
            // The initializer is its own body, checked by the global-data phase.
        }
        StmtKind::Break | StmtKind::Continue => {
            flow.diverges = true;
        }
        StmtKind::Expr(expr) => {
            let ty = checker.infer_expr(expr, None, &mut flow);
            if checker.is_never(ty) {
                flow.diverges = true;
            }
        }
        StmtKind::Error => {}
    }

    flow
}
