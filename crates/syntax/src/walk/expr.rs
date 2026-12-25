use seal_ast::{ExprId, ExprKind};

use super::Collector;
use crate::kind::NodeKind;

impl Collector<'_> {
    pub(super) fn walk_expr(&mut self, id: ExprId) {
        let expr = self.ast.expr(id);
        let detail = match &expr.kind {
            ExprKind::Lit(_) => "literal",
            ExprKind::Path { .. } => "path",
            ExprKind::PathQualified { .. } => "qualified path",
            ExprKind::QualifiedPath { .. } => "projection",
            ExprKind::PathMulti { .. } => "multi path",
            ExprKind::Borrow { .. } => "borrow",
            ExprKind::Deref { .. } => "deref",
            ExprKind::Field { .. } => "field",
            ExprKind::TupleField { .. } => "tuple field",
            ExprKind::Tuple { .. } => "tuple",
            ExprKind::Struct { .. } => "struct",
            ExprKind::StructMulti { .. } => "struct multi",
            ExprKind::Variant { .. } => "variant",
            ExprKind::Array { .. } => "array",
            ExprKind::ArrayRepeat { .. } => "array repeat",
            ExprKind::Index { .. } => "index",
            ExprKind::Slice { .. } => "slice",
            ExprKind::Unary { .. } => "unary",
            ExprKind::Binary { .. } => "binary",
            ExprKind::Cast { .. } => "cast",
            ExprKind::Try { .. } => "try",
            ExprKind::Assign { .. } => "assign",
            ExprKind::Update { .. } => "update",
            ExprKind::Call { .. } => "call",
            ExprKind::MethodCall { .. } => "method call",
            ExprKind::Paren(_) => "paren",
            ExprKind::Closure { .. } => "closure",
            ExprKind::Match { .. } => "match",
            ExprKind::Block(_) => "block",
            ExprKind::Unsafe(_) => "unsafe block",
            ExprKind::If { .. } => "if",
            ExprKind::IfLet { .. } => "if let",
            ExprKind::Return(_) => "return",
            ExprKind::Break => "break",
            ExprKind::Continue => "continue",
            ExprKind::MacroCall(_) => "macro call",
            ExprKind::Error => "error",
        };
        let detail = self.detail(detail);
        self.push(
            Some(seal_ast::ExtentKey::Expr(id)),
            NodeKind::Expr,
            detail,
            expr.span,
            false,
        );
        match &expr.kind {
            ExprKind::Borrow { operand, .. }
            | ExprKind::Deref { operand }
            | ExprKind::Unary { operand, .. }
            | ExprKind::Try { operand, .. }
            | ExprKind::Update { operand, .. } => self.walk_expr(*operand),
            ExprKind::Field { base, .. } => self.walk_expr(*base),
            ExprKind::TupleField { base, .. } => self.walk_expr(*base),
            ExprKind::Tuple { elements } | ExprKind::Array { elements } => {
                for element in elements {
                    self.walk_expr(*element);
                }
            }
            ExprKind::Struct {
                type_args, fields, ..
            } => {
                if let Some(args) = type_args {
                    self.walk_generic_args(args);
                }
                for field in fields {
                    self.walk_expr(field.value);
                }
            }
            ExprKind::Variant {
                type_args, fields, ..
            } => {
                if let Some(args) = type_args {
                    self.walk_generic_args(args);
                }
                for field in fields {
                    self.walk_expr(field.value);
                }
            }
            ExprKind::StructMulti {
                args,
                segments,
                fields,
                ..
            } => {
                if let Some(args) = args {
                    self.walk_generic_args(args);
                }
                for segment in segments {
                    if let Some(args) = &segment.args {
                        self.walk_generic_args(args);
                    }
                }
                for field in fields {
                    self.walk_expr(field.value);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => self.walk_expr(*value),
            ExprKind::Index { base, index } => {
                self.walk_expr(*base);
                self.walk_expr(*index);
            }
            ExprKind::Slice { base, start, end } => {
                self.walk_expr(*base);
                if let Some(start) = start {
                    self.walk_expr(*start);
                }
                if let Some(end) = end {
                    self.walk_expr(*end);
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.walk_expr(*lhs);
                self.walk_expr(*rhs);
            }
            ExprKind::Cast { operand, ty, .. } => {
                self.walk_expr(*operand);
                self.walk_type(*ty);
            }
            ExprKind::Assign { target, value, .. } => {
                self.walk_expr(*target);
                self.walk_expr(*value);
            }
            ExprKind::Call { callee, args } => {
                self.walk_expr(*callee);
                for arg in args {
                    self.walk_expr(*arg);
                }
            }
            ExprKind::MethodCall {
                receiver,
                generic_args,
                args,
                ..
            } => {
                if let Some(args) = generic_args {
                    self.walk_generic_args(args);
                }
                self.walk_expr(*receiver);
                for arg in args {
                    self.walk_expr(*arg);
                }
            }
            ExprKind::Paren(inner) => self.walk_expr(*inner),
            ExprKind::Closure {
                params, ret, body, ..
            } => {
                for param in params {
                    self.walk_pattern(param.pattern);
                    if let Some(ty) = param.ty {
                        self.walk_type(ty);
                    }
                }
                if let Some(ret) = ret {
                    self.walk_type(*ret);
                }
                self.walk_expr(*body);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(*scrutinee);
                for arm in arms {
                    self.walk_pattern(arm.pattern);
                    if let Some(guard) = arm.guard {
                        self.walk_expr(guard);
                    }
                    self.walk_expr(arm.body);
                }
            }
            ExprKind::Block(block) | ExprKind::Unsafe(block) => self.walk_block(*block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.walk_expr(*condition);
                self.walk_block(*then_branch);
                if let Some(branch) = else_branch {
                    self.walk_block(*branch);
                }
            }
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.walk_pattern(*pattern);
                self.walk_expr(*scrutinee);
                self.walk_block(*then_branch);
                if let Some(branch) = else_branch {
                    self.walk_block(*branch);
                }
            }
            ExprKind::QualifiedPath {
                self_ty,
                trait_path,
                ..
            } => {
                self.walk_type(*self_ty);
                self.walk_trait_path(trait_path);
            }
            ExprKind::PathQualified { type_args, .. } => {
                if let Some(args) = type_args {
                    self.walk_generic_args(args);
                }
            }
            ExprKind::Path { args, .. } => {
                if let Some(args) = args {
                    self.walk_generic_args(args);
                }
            }
            ExprKind::PathMulti { args, segments, .. } => {
                if let Some(args) = args {
                    self.walk_generic_args(args);
                }
                for segment in segments {
                    if let Some(args) = &segment.args {
                        self.walk_generic_args(args);
                    }
                }
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.walk_expr(*value);
                }
            }
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::Lit(_) | ExprKind::MacroCall(_) | ExprKind::Error => {}
        }
    }
}
