//! HIR lowering and name resolution for pattern-based bindings.

use seal_def::DefKind;

use crate::{ExprKind, PatternKind, Res, StmtKind};

use super::support::{
    Fixture, assert_invariants, function, let_binding, lower_clean, path_res, tail,
};

#[test]
fn let_pattern_bindings_resolve_as_bindings() {
    let (fixture, hir) = lower_clean(
        "struct Point { x: i32, y: i32 } \
         func main(point: Point) -> i32 { \
             let Point { x, y } = point; \
             x + y \
         }",
    );
    assert_invariants(&fixture, &hir);
    let (function, body) = function(&fixture, &hir, "main");
    let statement = body.block(body.root).statements[0];
    let StmtKind::Let { pattern, .. } = body.stmt(statement).kind else {
        panic!("expected a let statement");
    };
    let PatternKind::Struct { fields, .. } = &body.pattern(pattern).kind else {
        panic!("expected a struct pattern");
    };
    assert_eq!(fields.len(), 2);
    for (_, field) in fields {
        let PatternKind::Binding { def, .. } = &body.pattern(*field).kind else {
            panic!("expected a binding field");
        };
        let data = hir.definitions().get(*def);
        assert_eq!(data.kind, DefKind::Binding);
        assert_eq!(data.parent, Some(function));
    }
    let ExprKind::Binary { lhs, rhs, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected an addition");
    };
    for operand in [lhs, rhs] {
        let Res::Local(local) = path_res(body, operand) else {
            panic!("the field binding must resolve as a local");
        };
        assert_eq!(hir.definitions().get(local).kind, DefKind::Binding);
    }
}

#[test]
fn let_else_else_block_cannot_see_new_bindings_and_sees_outer_names() {
    let (fixture, hir) = lower_clean(
        "enum Option { Some(i32), None } \
         func main(option: Option) -> i32 { \
             let x = 10; \
             let Option::Some(x) = option else { let y = x; return y; }; \
             x \
         }",
    );
    assert_invariants(&fixture, &hir);
    let (_, body) = function(&fixture, &hir, "main");
    let statements = body.block(body.root).statements.clone();
    assert_eq!(statements.len(), 2);

    let outer = let_binding(body, statements[0]);
    let StmtKind::Let {
        pattern,
        else_block: Some(else_block),
        ..
    } = body.stmt(statements[1]).kind
    else {
        panic!("expected a let-else statement");
    };
    let PatternKind::Variant { fields, .. } = &body.pattern(pattern).kind else {
        panic!("expected a variant pattern");
    };
    let (_, inner_pattern) = fields[0];
    let PatternKind::Binding { def: inner, .. } = &body.pattern(inner_pattern).kind else {
        panic!("expected the variant field binding");
    };
    assert_ne!(*inner, outer);

    let else_statements = body.block(else_block).statements.clone();
    let StmtKind::Let {
        init: Some(init), ..
    } = body.stmt(else_statements[0]).kind.clone()
    else {
        panic!("expected a let in the else block");
    };
    let Res::Local(resolved) = path_res(body, init) else {
        panic!("the else block must resolve the outer binding");
    };
    assert_eq!(resolved, outer);

    let Res::Local(resolved) = path_res(body, tail(body)) else {
        panic!("the tail must resolve the new binding");
    };
    assert_eq!(resolved, *inner);
}

#[test]
fn let_initializer_reads_the_outer_binding() {
    let (fixture, hir) = lower_clean(
        "struct Point { x: i32 } func wrap(value: i32) -> Point { Point { x: value } } \
         func main() -> i32 { let x = 1; let Point { x } = wrap(x); x }",
    );
    assert_invariants(&fixture, &hir);
    let (_, body) = function(&fixture, &hir, "main");
    let statements = body.block(body.root).statements.clone();
    let outer = let_binding(body, statements[0]);
    let StmtKind::Let {
        init: Some(init), ..
    } = body.stmt(statements[1]).kind.clone()
    else {
        panic!("expected a let");
    };
    let ExprKind::Call { args, .. } = body.expr(init).kind.clone() else {
        panic!("expected a call initializer");
    };
    let Res::Local(resolved) = path_res(body, args[0]) else {
        panic!("the argument must resolve to the outer binding");
    };
    assert_eq!(resolved, outer);
    let Res::Local(inner) = path_res(body, tail(body)) else {
        panic!("the tail must resolve to the new binding");
    };
    assert_ne!(inner, outer);
}

#[test]
fn parameter_patterns_use_hidden_synthetic_parameters_and_visible_bindings() {
    let (fixture, hir) = lower_clean(
        "struct Point { x: i32, y: i32 } \
         func work(Point { x, y }: Point, plain: i32, mut changed: i32, (a, b): (i32, i32)) -> i32 { \
             x + y + plain + changed + a + b \
         }",
    );
    assert_invariants(&fixture, &hir);
    let (function, body) = function(&fixture, &hir, "work");
    assert_eq!(body.params.len(), 4);

    let structural = body.params[0];
    let synthetic = hir.definitions().get(structural.def);
    assert_eq!(synthetic.kind, DefKind::Param);
    assert_eq!(fixture.symbol(synthetic.name), "_");
    assert!(hir.is_synthetic_param(structural.def));
    let Some(pattern) = structural.pattern else {
        panic!("the structural parameter keeps its pattern");
    };
    assert!(matches!(
        body.pattern(pattern).kind,
        PatternKind::Struct { .. }
    ));

    let plain = body.params[1];
    assert_eq!(plain.pattern, None);
    assert_eq!(hir.definitions().get(plain.def).kind, DefKind::Param);
    assert!(!hir.is_synthetic_param(plain.def));

    let changed = body.params[2];
    assert_eq!(changed.pattern, None);
    assert!(hir.definitions().get(changed.def).mutable);

    let tuple = body.params[3];
    assert!(tuple.pattern.is_some());
    assert!(hir.is_synthetic_param(tuple.def));

    let mut locals = Vec::new();
    collect_local_paths(body, tail(body), &mut locals);
    assert_eq!(locals.len(), 6);
    let mut saw_plain = false;
    for local in locals {
        if local == plain.def {
            saw_plain = true;
            continue;
        }
        if local == changed.def {
            assert_eq!(hir.definitions().get(local).kind, DefKind::Param);
            continue;
        }
        let data = hir.definitions().get(local);
        assert_eq!(data.kind, DefKind::Binding);
        assert_ne!(local, structural.def);
        assert_ne!(local, tuple.def);
    }
    assert!(saw_plain);
}

fn collect_local_paths(body: &crate::Body, expr: crate::HirExprId, out: &mut Vec<seal_def::DefId>) {
    match body.expr(expr).kind.clone() {
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_local_paths(body, lhs, out);
            collect_local_paths(body, rhs, out);
        }
        _ => {
            if let Res::Local(local) = path_res(body, expr) {
                out.push(local);
            }
        }
    }
}

#[test]
fn receiver_shorthand_keeps_a_plain_parameter_without_a_pattern() {
    let (fixture, hir) = lower_clean(
        "struct Cursor { pos: i32 } \
         impl Cursor { func get(self: *Cursor) -> i32 { (*self).pos } }",
    );
    assert_invariants(&fixture, &hir);
    let method = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| fixture.symbol(data.name) == "get")
        .map(|(def, _)| def)
        .expect("the method exists");
    let body = hir.body_of(method).expect("the method has a body");
    assert_eq!(body.params.len(), 1);
    assert_eq!(body.params[0].pattern, None);
    assert!(!hir.is_synthetic_param(body.params[0].def));
    let Res::Local(resolved) = path_res(body, {
        let ExprKind::Field { base, .. } = body.expr(tail(body)).kind.clone() else {
            panic!("expected a field access");
        };
        let ExprKind::Deref { operand } = body.expr(base).kind.clone() else {
            panic!("expected a dereference");
        };
        operand
    }) else {
        panic!("self must resolve to the parameter");
    };
    assert_eq!(resolved, body.params[0].def);
}

#[test]
fn duplicate_names_in_patterns_and_parameters_are_reported() {
    let fixture = Fixture::new("func f((a, a): (i32, i32)) {}");
    let hir = fixture.lower();
    fixture.expect("E2040", "bound twice in one pattern");
    assert_invariants(&fixture, &hir);

    let fixture = Fixture::new("func f((a, b): (i32, i32), a: i32) {}");
    let hir = fixture.lower();
    fixture.expect("E2001", "declared twice");
    assert_invariants(&fixture, &hir);

    let fixture = Fixture::new("func f(a: i32, (a, b): (i32, i32)) {}");
    let hir = fixture.lower();
    fixture.expect("E2001", "declared twice");
    assert_invariants(&fixture, &hir);
}

#[test]
fn closure_pattern_bindings_are_locals_not_captures() {
    let (fixture, hir) = lower_clean(
        "struct Point { x: i32, y: i32 } \
         func main(point: Point) -> i32 { \
             let closure = |Point { x, y }: Point| x + y; \
             closure(point) \
         }",
    );
    assert_invariants(&fixture, &hir);
    let (_, body) = function(&fixture, &hir, "main");
    let statement = body.block(body.root).statements[0];
    let StmtKind::Let {
        init: Some(init), ..
    } = body.stmt(statement).kind.clone()
    else {
        panic!("expected the closure binding");
    };
    let ExprKind::Closure { closure, .. } = body.expr(init).kind.clone() else {
        panic!("expected a closure");
    };
    let closure_body = hir.body_of(closure).expect("the closure has a body");
    assert_eq!(closure_body.params.len(), 1);
    let param = closure_body.params[0];
    assert!(param.pattern.is_some());
    assert!(hir.is_synthetic_param(param.def));
    let PatternKind::Struct { fields, .. } = &closure_body
        .pattern(param.pattern.expect("the pattern is present"))
        .kind
    else {
        panic!("expected a struct pattern");
    };
    for (_, field) in fields {
        let PatternKind::Binding { def, .. } = &closure_body.pattern(*field).kind else {
            panic!("expected a binding field");
        };
        assert_eq!(hir.definitions().get(*def).kind, DefKind::Binding);
        assert_eq!(hir.definitions().get(*def).parent, Some(closure));
    }
}

#[test]
fn structural_closure_parameter_has_a_pattern_and_bindings() {
    let (fixture, hir) = lower_clean(
        "func main() -> i32 { let closure = |(a, b): (i32, i32)| a + b; closure((1, 2)) }",
    );
    assert_invariants(&fixture, &hir);
    let (_, body) = function(&fixture, &hir, "main");
    let statement = body.block(body.root).statements[0];
    let StmtKind::Let {
        init: Some(init), ..
    } = body.stmt(statement).kind.clone()
    else {
        panic!("expected the closure binding");
    };
    let ExprKind::Closure { closure, .. } = body.expr(init).kind.clone() else {
        panic!("expected a closure");
    };
    let closure_body = hir.body_of(closure).expect("the closure has a body");
    assert_eq!(closure_body.params.len(), 1);
    let param = closure_body.params[0];
    assert!(param.pattern.is_some());
    assert!(hir.is_synthetic_param(param.def));
    let PatternKind::Tuple(elements) = &closure_body
        .pattern(param.pattern.expect("the pattern is present"))
        .kind
    else {
        panic!("expected a tuple pattern");
    };
    for element in elements {
        let PatternKind::Binding { def, .. } = &closure_body.pattern(*element).kind else {
            panic!("expected a binding element");
        };
        assert_eq!(hir.definitions().get(*def).kind, DefKind::Binding);
        assert_eq!(hir.definitions().get(*def).parent, Some(closure));
    }
}

#[test]
fn generic_alias_and_self_patterns_lower_without_orphans() {
    let (fixture, hir) = lower_clean(
        "struct Pair<A, B> { first: A, second: B } \
         type IntPair = Pair<i32, i32>; \
         impl Pair<i32, i32> { \
             func take(self: *Self, pair: IntPair) -> i32 { \
                 let Pair { first, second } = pair; \
                 first + second + (*self).first \
             } \
         }",
    );
    assert_invariants(&fixture, &hir);
    let _ = fixture;
}

#[test]
fn malformed_pattern_recovery_keeps_the_tree_reachable() {
    let fixture =
        Fixture::new("func f((a, a): (i32, i32)) {} func g((x, y): (i32, i32)) -> i32 { x + y }");
    let hir = fixture.lower();
    fixture.expect("E2040", "bound twice in one pattern");
    assert_invariants(&fixture, &hir);
}
