use seal_ast::{PatternId, PatternKind};

use super::Collector;
use crate::kind::NodeKind;

impl Collector<'_> {
    pub(super) fn walk_pattern(&mut self, id: PatternId) {
        let pattern = self.ast.pattern(id);
        let detail = match &pattern.kind {
            PatternKind::Wildcard => "wildcard",
            PatternKind::Binding { .. } => "binding",
            PatternKind::Reference { .. } => "reference",
            PatternKind::Path { .. } => "path",
            PatternKind::Literal(_) => "literal",
            PatternKind::Range { .. } => "range",
            PatternKind::Variant { .. } => "variant",
            PatternKind::Struct { .. } => "struct",
            PatternKind::Tuple(_) => "tuple",
            PatternKind::Array { .. } => "array",
            PatternKind::Or(_) => "or",
            PatternKind::MacroCall(_) => "macro call",
            PatternKind::Error => "error",
        };
        let detail = self.detail(detail);
        self.push(
            Some(seal_ast::ExtentKey::Pattern(id)),
            NodeKind::Pattern,
            detail,
            pattern.span,
            false,
        );
        match &pattern.kind {
            PatternKind::Binding {
                pattern: Some(inner),
                ..
            } => self.walk_pattern(*inner),
            PatternKind::Reference { pattern, .. } => self.walk_pattern(*pattern),
            PatternKind::Path { fields, .. } | PatternKind::Variant { fields, .. } => {
                match fields {
                    seal_ast::VariantPatternFields::Unit => {}
                    seal_ast::VariantPatternFields::Positional(patterns) => {
                        for pattern in patterns {
                            self.walk_pattern(*pattern);
                        }
                    }
                    seal_ast::VariantPatternFields::Named { fields, .. } => {
                        for field in fields {
                            self.walk_pattern(field.pattern);
                        }
                    }
                }
            }
            PatternKind::Struct { fields, .. } => {
                for field in fields {
                    self.walk_pattern(field.pattern);
                }
            }
            PatternKind::Tuple(elements) | PatternKind::Or(elements) => {
                for element in elements {
                    self.walk_pattern(*element);
                }
            }
            PatternKind::Array { prefix, suffix, .. } => {
                for element in prefix.iter().chain(suffix.iter()) {
                    self.walk_pattern(*element);
                }
            }
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::Binding { pattern: None, .. }
            | PatternKind::MacroCall(_)
            | PatternKind::Error => {}
        }
    }
}
