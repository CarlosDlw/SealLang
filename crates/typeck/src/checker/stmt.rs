//! Block and statement checking.

use seal_hir::{HirBlockId, HirStmtId, StmtKind};
use seal_ty::TyId;

use super::Checker;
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
        StmtKind::Let { local, ty, init } => {
            let declared = ty.map(|ty| {
                let normalized = checker.normalize_deep(ty);
                checker.storage_ty(normalized, span, "binding")
            });
            // Capture the active-field facts before the initializer is checked:
            // checking it may move the local those facts describe.
            let facts = init.map(|init| checker.active_facts(init, &flow));
            let local_ty = match (declared, init) {
                (Some(declared), Some(init)) => {
                    checker.check_expr(init, declared, &mut flow);
                    let resolved = checker.normalize_deep(declared);
                    checker.storage_ty(resolved, span, "binding")
                }
                (Some(declared), None) => declared,
                (None, Some(init)) => {
                    let inferred = checker.infer_expr(init, None, &mut flow);
                    checker.storage_ty(inferred, span, "binding")
                }
                (None, None) => checker.error_ty(),
            };
            checker.results.record_local(local, local_ty);
            if init.is_some() || declared.is_none() {
                flow.assign(local, &[]);
                if let Some(facts) = facts {
                    checker.apply_active_facts(&mut flow, local, &[], facts);
                }
            }
        }
        StmtKind::Return(value) => {
            match value {
                Some(value) => checker.check_expr(value, checker.ret, &mut flow),
                None if checker.ret != checker.unit() && !checker.is_error(checker.ret) => {
                    checker
                        .dcx
                        .error("mismatched types")
                        .code(seal_error_codes::E3001.diag_code())
                        .primary(
                            span,
                            format!("expected `{}`, found `()`", checker.ty_text(checker.ret)),
                        )
                        .help("return a value of the declared type")
                        .emit();
                }
                None => {}
            }
            flow.diverges = true;
        }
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
            checker.infer_expr(expr, None, &mut flow);
        }
        StmtKind::Error => {}
    }

    flow
}
