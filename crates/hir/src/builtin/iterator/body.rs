//! Programmatic HIR bodies for iterator methods that return `Option`.
//!
//! Every body uses ordinary HIR nodes so type checking, borrow checking, MIR
//! lowering, monomorphization, and code generation handle it through the same
//! paths as a source trait default.

use seal_ast::{AssignOp, BinaryOp};
use seal_def::DefId;
use seal_span::Span;
use seal_ty::{RefKind, UintTy};

use super::BodyBuilder;
use crate::body::StmtKind;
use crate::expr::ExprKind;
use crate::id::{HirExprId, HirPatternId, HirStmtId};
use crate::pattern::{MatchArm, Pattern, PatternKind};

impl<'a> BodyBuilder<'a> {
    pub(super) fn build_find(&mut self) -> Option<HirExprId> {
        let predicate_param = self.params[0];
        let predicate = self.local("predicate", true);
        let init = self.path(predicate_param);
        let init_stmt = self.let_stmt(predicate, None, init);
        self.root_statements.push(init_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let item = builder.local("item", false);
            let item_stmt = builder.let_stmt(item, None, next);
            let item_path = builder.path(item);
            let borrowed = builder.borrow_shared(item_path);
            let call = builder.call_local(predicate, vec![borrowed]);
            let found = builder.path(item);
            let some = builder.option_some(found);
            let ret = builder.stmt(StmtKind::Return(Some(some)));
            let then_block = builder.block(vec![ret], None);
            let if_expr = builder.expr(ExprKind::If {
                condition: call,
                then_branch: then_block,
                else_branch: None,
            });
            let if_stmt = builder.expr_stmt(if_expr);
            builder.block(vec![item_stmt, if_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.option_none())
    }

    pub(super) fn build_find_map(&mut self) -> Option<HirExprId> {
        let f_param = self.params[0];
        let f = self.local("f", true);
        let init = self.path(f_param);
        let init_stmt = self.let_stmt(f, None, init);
        self.root_statements.push(init_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let call = builder.call_local(f, vec![next]);
            let mapped = builder.local("mapped", false);
            let mapped_stmt = builder.let_stmt(mapped, None, call);
            let match_stmt = builder.match_option_some(mapped);
            builder.block(vec![mapped_stmt, match_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.option_none())
    }

    pub(super) fn build_position(&mut self) -> Option<HirExprId> {
        let predicate_param = self.params[0];
        let predicate = self.local("predicate", true);
        let init = self.path(predicate_param);
        let init_stmt = self.let_stmt(predicate, None, init);
        self.root_statements.push(init_stmt);
        let usize_ty = self.hir.ty_ctxt().uint_ty(UintTy::Usize);
        let index = self.local("index", true);
        let zero = self.lit_usize(0);
        let index_stmt = self.stmt(StmtKind::Let {
            local: index,
            ty: Some(usize_ty),
            init: Some(zero),
        });
        self.root_statements.push(index_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let item = builder.local("item", false);
            let item_stmt = builder.let_stmt(item, None, next);
            let item_path = builder.path(item);
            let borrowed = builder.borrow_shared(item_path);
            let call = builder.call_local(predicate, vec![borrowed]);
            let index_value = builder.path(index);
            let found = builder.option_some(index_value);
            let ret = builder.stmt(StmtKind::Return(Some(found)));
            let then_block = builder.block(vec![ret], None);
            let if_expr = builder.expr(ExprKind::If {
                condition: call,
                then_branch: then_block,
                else_branch: None,
            });
            let if_stmt = builder.expr_stmt(if_expr);
            let one = builder.lit_usize(1);
            let target = builder.path(index);
            let increment = builder.expr(ExprKind::Assign {
                op: AssignOp::AddAssign,
                target,
                value: one,
            });
            let inc_stmt = builder.expr_stmt(increment);
            builder.block(vec![item_stmt, if_stmt, inc_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.option_none())
    }

    pub(super) fn build_last(&mut self) -> Option<HirExprId> {
        let last = self.local("last", true);
        let none = self.option_none();
        let last_stmt = self.let_stmt(last, None, none);
        self.root_statements.push(last_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let item = builder.local("item", false);
            let item_stmt = builder.let_stmt(item, None, next);
            let item_value = builder.path(item);
            let some = builder.option_some(item_value);
            let target = builder.path(last);
            let assign = builder.expr(ExprKind::Assign {
                op: AssignOp::Assign,
                target,
                value: some,
            });
            let assign_stmt = builder.expr_stmt(assign);
            builder.block(vec![item_stmt, assign_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.path(last))
    }

    pub(super) fn build_nth(&mut self) -> Option<HirExprId> {
        let n_param = self.params[0];
        let remaining = self.local("remaining", true);
        let init = self.path(n_param);
        let init_stmt = self.let_stmt(remaining, None, init);
        self.root_statements.push(init_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let item = builder.local("item", false);
            let item_stmt = builder.let_stmt(item, None, next);
            let remaining_path = builder.path(remaining);
            let zero = builder.lit_usize(0);
            let is_zero = builder.expr(ExprKind::Binary {
                op: BinaryOp::Eq,
                lhs: remaining_path,
                rhs: zero,
            });
            let item_value = builder.path(item);
            let some = builder.option_some(item_value);
            let ret = builder.stmt(StmtKind::Return(Some(some)));
            let then_block = builder.block(vec![ret], None);
            let if_expr = builder.expr(ExprKind::If {
                condition: is_zero,
                then_branch: then_block,
                else_branch: None,
            });
            let if_stmt = builder.expr_stmt(if_expr);
            let one = builder.lit_usize(1);
            let target = builder.path(remaining);
            let decrement = builder.expr(ExprKind::Assign {
                op: AssignOp::SubAssign,
                target,
                value: one,
            });
            let dec_stmt = builder.expr_stmt(decrement);
            builder.block(vec![item_stmt, if_stmt, dec_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.option_none())
    }

    pub(super) fn build_reduce(&mut self) -> Option<HirExprId> {
        let f_param = self.params[0];
        let f = self.local("f", true);
        let init = self.path(f_param);
        let f_stmt = self.let_stmt(f, None, init);
        self.root_statements.push(f_stmt);
        let empty_check = self.has_next_call();
        let empty = self.not(empty_check);
        let none = self.option_none();
        let empty_ret = self.stmt(StmtKind::Return(Some(none)));
        let empty_block = self.block(vec![empty_ret], None);
        let empty_if = self.expr(ExprKind::If {
            condition: empty,
            then_branch: empty_block,
            else_branch: None,
        });
        let empty_stmt = self.expr_stmt(empty_if);
        self.root_statements.push(empty_stmt);
        let acc = self.local("acc", true);
        let first = self.next_call();
        let acc_stmt = self.let_stmt(acc, None, first);
        self.root_statements.push(acc_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let item = builder.local("item", false);
            let item_stmt = builder.let_stmt(item, None, next);
            let acc_path = builder.path(acc);
            let item_path = builder.path(item);
            let call = builder.call_local(f, vec![acc_path, item_path]);
            let next_acc = builder.local("next_acc", false);
            let let_next = builder.let_stmt(next_acc, None, call);
            let target = builder.path(acc);
            let value = builder.path(next_acc);
            let assign = builder.expr(ExprKind::Assign {
                op: AssignOp::Assign,
                target,
                value,
            });
            let assign_stmt = builder.expr_stmt(assign);
            builder.block(vec![item_stmt, let_next, assign_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        let acc_value = self.path(acc);
        Some(self.option_some(acc_value))
    }

    fn match_option_some(&mut self, mapped: DefId) -> HirStmtId {
        let option = self
            .option
            .expect("Option default method requires the core Option interface")
            .0;
        let value_def = self.local("value", false);
        let value_name = self.interner.intern("value");
        let binding = self.pattern(PatternKind::Binding {
            name: value_name,
            def: value_def,
            by_ref: None,
            pattern: None,
        });
        let some_pattern = self.pattern(PatternKind::Variant {
            adt: option.def,
            variant: option.some_variant,
            fields: vec![(option.some_field, binding)],
        });
        let value_path = self.path(value_def);
        let some = self.option_some(value_path);
        let ret = self.stmt(StmtKind::Return(Some(some)));
        let some_block = self.block(vec![ret], None);
        let some_body = self.expr(ExprKind::Block(some_block));
        let some_arm = MatchArm {
            pattern: some_pattern,
            guard: None,
            body: some_body,
            span: Span::default(),
        };
        let none_pattern = self.pattern(PatternKind::Variant {
            adt: option.def,
            variant: option.none_variant,
            fields: Vec::new(),
        });
        let none_block = self.block(Vec::new(), None);
        let none_body = self.expr(ExprKind::Block(none_block));
        let none_arm = MatchArm {
            pattern: none_pattern,
            guard: None,
            body: none_body,
            span: Span::default(),
        };
        let scrutinee = self.path(mapped);
        let match_expr = self.expr(ExprKind::Match {
            scrutinee,
            arms: vec![some_arm, none_arm],
        });
        self.expr_stmt(match_expr)
    }

    fn borrow_shared(&mut self, operand: HirExprId) -> HirExprId {
        self.expr(ExprKind::Borrow {
            operand,
            kind: RefKind::Shared,
        })
    }

    fn option_some(&mut self, value: HirExprId) -> HirExprId {
        let (option, payload) = self
            .option
            .expect("Option default method requires the core Option interface");
        let args = self.hir.ty_ctxt().substs(&[payload]);
        self.expr(ExprKind::Variant {
            adt: option.def,
            variant: option.some_variant,
            args: Some(args),
            regions: None,
            fields: vec![(option.some_field, value)],
        })
    }

    fn option_none(&mut self) -> HirExprId {
        let (option, payload) = self
            .option
            .expect("Option default method requires the core Option interface");
        let args = self.hir.ty_ctxt().substs(&[payload]);
        self.expr(ExprKind::Variant {
            adt: option.def,
            variant: option.none_variant,
            args: Some(args),
            regions: None,
            fields: Vec::new(),
        })
    }

    fn pattern(&mut self, kind: PatternKind) -> HirPatternId {
        self.body.push_pattern(Pattern {
            kind,
            span: Span::default(),
        })
    }
}
