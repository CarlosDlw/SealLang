//! Expansion of HIR patterns into flat alternatives.

use seal_def::DefId;
use seal_hir::{HirPatternId, PatternKind};

use super::super::BodyLowering;
use super::{FlatPattern, FlatPatternKind};

impl BodyLowering<'_> {
    /// Expands or-patterns into one flat pattern per alternative combination.
    ///
    /// `@` wraps every alternative of its subpattern, so a binding over an
    /// or-pattern receives the matched value on every branch. An error node or
    /// an unresolved aggregate has no alternative: the type checker already
    /// reported the error, and lowering must not turn it into a wildcard that
    /// matches every value.
    pub(in crate::lower) fn expand_pattern(&self, pattern: HirPatternId) -> Vec<FlatPattern> {
        let span = self.body.pattern(pattern).span;
        match &self.body.pattern(pattern).kind {
            PatternKind::Wildcard => vec![FlatPattern {
                kind: FlatPatternKind::Wildcard,
                span,
            }],
            PatternKind::Error => Vec::new(),
            PatternKind::Binding { def, pattern, .. } => match pattern {
                None => vec![FlatPattern {
                    kind: FlatPatternKind::Binding {
                        def: *def,
                        pattern: None,
                    },
                    span,
                }],
                Some(subpattern) => self
                    .expand_pattern(*subpattern)
                    .into_iter()
                    .map(|inner| FlatPattern {
                        kind: FlatPatternKind::Binding {
                            def: *def,
                            pattern: Some(Box::new(inner)),
                        },
                        span,
                    })
                    .collect(),
            },
            PatternKind::Reference { pattern, .. } => self
                .expand_pattern(*pattern)
                .into_iter()
                .map(|inner| FlatPattern {
                    kind: FlatPatternKind::Reference {
                        pattern: Box::new(inner),
                    },
                    span,
                })
                .collect(),
            PatternKind::Literal(literal) => vec![FlatPattern {
                kind: FlatPatternKind::Literal(*literal),
                span,
            }],
            PatternKind::Range {
                start,
                end,
                inclusive,
            } => vec![FlatPattern {
                kind: FlatPatternKind::Range {
                    start: *start,
                    end: *end,
                    inclusive: *inclusive,
                },
                span,
            }],
            PatternKind::Struct { adt, fields } => {
                let Some(adt_id) = self.hir.adt(*adt) else {
                    return Vec::new();
                };
                let mut combinations: Vec<Vec<(DefId, FlatPattern)>> = vec![Vec::new()];
                for (field, child) in fields {
                    let options = self.expand_pattern(*child);
                    let mut next = Vec::new();
                    for prefix in &combinations {
                        for option in &options {
                            let mut combination = prefix.clone();
                            combination.push((*field, option.clone()));
                            next.push(combination);
                        }
                    }
                    combinations = next;
                }
                combinations
                    .into_iter()
                    .map(|fields| FlatPattern {
                        kind: FlatPatternKind::Struct {
                            adt: adt_id,
                            fields,
                        },
                        span,
                    })
                    .collect()
            }
            PatternKind::Tuple(elements) => self
                .expand_sequence(elements)
                .into_iter()
                .map(|fields| FlatPattern {
                    kind: FlatPatternKind::Tuple(fields),
                    span,
                })
                .collect(),
            PatternKind::Array {
                prefix,
                suffix,
                has_rest,
            } => {
                let prefixes = self.expand_sequence(prefix);
                let suffixes = self.expand_sequence(suffix);
                let mut combinations = Vec::new();
                for prefix in &prefixes {
                    for suffix in &suffixes {
                        combinations.push((prefix.clone(), suffix.clone()));
                    }
                }
                combinations
                    .into_iter()
                    .map(|(prefix, suffix)| FlatPattern {
                        kind: FlatPatternKind::Array {
                            prefix,
                            suffix,
                            has_rest: *has_rest,
                        },
                        span,
                    })
                    .collect()
            }
            PatternKind::Variant {
                adt,
                variant,
                fields,
            } => {
                let Some(adt) = self.hir.adt(*adt) else {
                    return Vec::new();
                };
                let mut combinations: Vec<Vec<(DefId, FlatPattern)>> = vec![Vec::new()];
                for (field, child) in fields {
                    let options = self.expand_pattern(*child);
                    let mut next = Vec::new();
                    for prefix in &combinations {
                        for option in &options {
                            let mut combination = prefix.clone();
                            combination.push((*field, option.clone()));
                            next.push(combination);
                        }
                    }
                    combinations = next;
                }
                combinations
                    .into_iter()
                    .map(|fields| FlatPattern {
                        kind: FlatPatternKind::Variant {
                            adt,
                            variant: *variant,
                            fields,
                        },
                        span,
                    })
                    .collect()
            }
            PatternKind::Or(alternatives) => alternatives
                .iter()
                .flat_map(|alternative| self.expand_pattern(*alternative))
                .collect(),
        }
    }

    /// Expands a sequence of patterns into every alternative combination.
    fn expand_sequence(&self, patterns: &[HirPatternId]) -> Vec<Vec<FlatPattern>> {
        let mut combinations: Vec<Vec<FlatPattern>> = vec![Vec::new()];
        for pattern in patterns {
            let options = self.expand_pattern(*pattern);
            let mut next = Vec::new();
            for prefix in &combinations {
                for option in &options {
                    let mut combination = prefix.clone();
                    combination.push(option.clone());
                    next.push(combination);
                }
            }
            combinations = next;
        }
        combinations
    }
}
