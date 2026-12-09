//! Compiler-owned declaration attributes.
//!
//! The parser records attribute syntax only. This crate owns the built-in table,
//! target and argument validation, duplicate policy, configuration gates, and
//! the typed value used by HIR. Diagnostic codes and rendering stay in HIR so
//! the registry remains a pure, testable metadata component.

#![warn(missing_docs)]

mod builtin;
mod error;
mod kind;
mod signature;
pub mod signature_match;
mod spec;
mod supermacro;

#[cfg(test)]
mod tests;

pub use builtin::{
    BUILTIN_ATTRIBUTES, lookup, lower_bench, lower_cfg, lower_deprecated, lower_derive, lower_host,
    lower_supermacro, lower_test, lower_track_caller,
};
pub use error::{ArgumentError, AttributeError, StructuredProblem, ValueProblem};
pub use kind::{Attribute, AttributeKind};
pub use signature::{Signature, SignatureKind, SignatureMarker, SignatureParameter};
pub use signature_match::{
    accepts, argument_index, arguments, assignment, consumptions, matches, parameter_at,
};
pub use spec::{
    ArgumentSpec, AttributePhase, AttributeSpec, AttributeTarget, ConfigGate, DuplicatePolicy,
    NamedArgument, StructuredOutcome, StructuredSpec, ValueKind,
};
pub use supermacro::{
    Budget, BudgetArgument, Capability, DEFAULT_HEAP_BYTES, DEFAULT_STEPS, HelperDeclaration,
    Helpers, MAX_HEAP_BYTES, MAX_STEPS, MacroForm, SupermacroArgument, SupermacroSpec,
};

use seal_ast as ast;
use seal_span::Span;
use seal_symbol::{Interner, Symbol};

/// Context available while lowering a validated attribute.
pub struct LowerContext<'a> {
    /// The compiler's symbol interner.
    pub interner: &'a Interner,
}

impl<'a> LowerContext<'a> {
    /// Creates a lowering context.
    pub fn new(interner: &'a Interner) -> Self {
        Self { interner }
    }
}

/// The result of validating one declaration's attribute list.
#[derive(Debug, Default)]
pub struct Validation {
    /// Typed attributes that passed validation, in source order.
    pub attributes: Vec<Attribute>,
    /// Errors in source order.
    pub errors: Vec<AttributeError>,
}

/// Validates every attribute attached to one declaration target.
///
/// Validation order is deterministic: unknown name, target, arguments, then
/// duplicates. The first occurrence is kept for an error-on-duplicate
/// attribute; the duplicate is reported and skipped. A declaration with an
/// invalid attribute keeps its other valid attributes.
pub fn validate(
    attributes: &[ast::Attribute],
    target: AttributeTarget,
    context: &LowerContext<'_>,
) -> Validation {
    let mut result = Validation::default();
    let mut seen: Vec<(Symbol, Span)> = Vec::new();

    for attribute in attributes {
        let Some(spec) = lookup(context.interner.resolve(attribute.name)) else {
            result.errors.push(AttributeError::Unknown {
                name: attribute.name,
                span: attribute.span,
            });
            continue;
        };
        if !spec.targets.contains(&target) {
            result.errors.push(AttributeError::WrongTarget {
                name: attribute.name,
                target,
                allowed: spec.targets,
                span: attribute.span,
            });
            continue;
        }
        // A structured attribute owns its argument grammar and reports every
        // offending argument, so the registry never sees a partial payload.
        let kind = match spec.arguments {
            ArgumentSpec::Structured(structured) => {
                let outcome = (structured.parse)(context, attribute);
                if !outcome.errors.is_empty() {
                    result
                        .errors
                        .extend(outcome.errors.into_iter().map(|detail| {
                            AttributeError::InvalidArguments {
                                name: attribute.name,
                                span: attribute.span,
                                detail,
                            }
                        }));
                    continue;
                }
                // The parser returns a value exactly when it reports no error.
                debug_assert!(outcome.attribute.is_some());
                outcome.attribute
            }
            _ => {
                if let Err(detail) =
                    validate_arguments(spec.arguments, attribute.args.as_ref(), context.interner)
                {
                    result.errors.push(AttributeError::InvalidArguments {
                        name: attribute.name,
                        span: attribute.span,
                        detail,
                    });
                    continue;
                }
                match (spec.lower)(context, attribute) {
                    Ok(kind) => Some(kind),
                    Err(detail) => {
                        result.errors.push(AttributeError::InvalidArguments {
                            name: attribute.name,
                            span: attribute.span,
                            detail,
                        });
                        continue;
                    }
                }
            }
        };
        if let Some((_, first)) = seen.iter().find(|(name, _)| *name == attribute.name) {
            if spec.duplicate == DuplicatePolicy::Error {
                result.errors.push(AttributeError::Duplicate {
                    name: attribute.name,
                    first: *first,
                    second: attribute.span,
                });
                continue;
            }
        } else {
            seen.push((attribute.name, attribute.span));
        }
        if let Some(kind) = kind {
            result.attributes.push(Attribute {
                kind,
                span: attribute.span,
            });
        }
    }

    result
}

/// Validates one attribute argument list against its declared shape.
fn validate_arguments(
    spec: ArgumentSpec,
    args: Option<&ast::AttributeArgs>,
    interner: &Interner,
) -> Result<(), ArgumentError> {
    let Some(args) = args else {
        return match spec {
            ArgumentSpec::None => Ok(()),
            ArgumentSpec::Positional([]) => Ok(()),
            ArgumentSpec::Named(expected) if expected.iter().all(|entry| !entry.required) => Ok(()),
            ArgumentSpec::Positional(expected) => Err(ArgumentError::UnexpectedArguments {
                expected: expected.len(),
                found: 0,
            }),
            ArgumentSpec::Named(expected) => {
                let Some(required) = expected.iter().find(|entry| entry.required) else {
                    return Ok(());
                };
                Err(ArgumentError::MissingNamedArgument {
                    name: required.name,
                })
            }
            ArgumentSpec::OneOf(options) => options
                .iter()
                .find_map(|option| validate_arguments(*option, None, interner).ok())
                .ok_or(ArgumentError::UnexpectedArguments {
                    expected: 0,
                    found: 0,
                }),
            // A structured attribute reports its own missing arguments.
            ArgumentSpec::Structured(_) => Ok(()),
        };
    };

    match spec {
        ArgumentSpec::None => Err(ArgumentError::UnexpectedArguments {
            expected: 0,
            found: args.args.len(),
        }),
        ArgumentSpec::Positional(expected) => {
            if let Some(ast::AttributeArg::Named { name, .. }) = args.args.first() {
                return Err(ArgumentError::UnexpectedNamedArgument { name: *name });
            }
            let positional: Vec<&ast::AttributeValue> = args
                .args
                .iter()
                .filter_map(|arg| match arg {
                    ast::AttributeArg::Positional(value) => Some(value),
                    ast::AttributeArg::Named { .. } => None,
                })
                .collect();
            if positional.len() != expected.len() {
                return Err(ArgumentError::UnexpectedArguments {
                    expected: expected.len(),
                    found: positional.len(),
                });
            }
            for (value, expected) in positional.into_iter().zip(expected) {
                check_value(value, *expected)?;
            }
            Ok(())
        }
        ArgumentSpec::Named(expected) => {
            let mut seen: Vec<Symbol> = Vec::new();
            for arg in &args.args {
                let ast::AttributeArg::Named { name, value, .. } = arg else {
                    return Err(ArgumentError::UnexpectedPositionalArgument);
                };
                let Some(entry) = expected
                    .iter()
                    .find(|entry| interner.resolve(*name) == entry.name)
                else {
                    return Err(ArgumentError::UnknownNamedArgument { name: *name });
                };
                if seen.contains(name) {
                    return Err(ArgumentError::DuplicateNamedArgument { name: *name });
                }
                seen.push(*name);
                check_value(value, entry.kind)?;
            }
            if let Some(missing) = expected
                .iter()
                .find(|entry| entry.required && !seen.contains(&interner.intern(entry.name)))
            {
                return Err(ArgumentError::MissingNamedArgument { name: missing.name });
            }
            Ok(())
        }
        ArgumentSpec::OneOf(options) => {
            for option in options {
                if validate_arguments(*option, Some(args), interner).is_ok() {
                    return Ok(());
                }
            }
            Err(ArgumentError::UnexpectedArguments {
                expected: 0,
                found: args.args.len(),
            })
        }
        // A structured attribute parses its own arguments.
        ArgumentSpec::Structured(_) => Ok(()),
    }
}

/// Checks that a value has the requested kind.
fn check_value(value: &ast::AttributeValue, expected: ValueKind) -> Result<(), ArgumentError> {
    if value_kind(value) == Some(expected) {
        return Ok(());
    }
    Err(ArgumentError::WrongValueKind {
        expected,
        found: value_description(value),
    })
}

/// Returns the semantic kind of an AST attribute value.
fn value_kind(value: &ast::AttributeValue) -> Option<ValueKind> {
    match &value.kind {
        ast::AttributeValueKind::Literal(ast::Literal::Str(_)) => Some(ValueKind::String),
        ast::AttributeValueKind::Literal(ast::Literal::Int { .. }) => Some(ValueKind::Integer),
        ast::AttributeValueKind::Literal(ast::Literal::Bool(_)) => Some(ValueKind::Boolean),
        ast::AttributeValueKind::Path(_) => Some(ValueKind::Path),
        ast::AttributeValueKind::Cfg(_) => Some(ValueKind::Cfg),
        ast::AttributeValueKind::Call(_) => Some(ValueKind::Call),
        // A signature list is written as a call, and only the structured
        // parser of `@supermacro` reads it, so it reports the call kind.
        ast::AttributeValueKind::Signature(_) => Some(ValueKind::Call),
        ast::AttributeValueKind::Attribute(_) => Some(ValueKind::AttributeName),
        ast::AttributeValueKind::Literal(
            ast::Literal::Float { .. } | ast::Literal::CStr(_) | ast::Literal::Char(_),
        ) => None,
    }
}

/// Returns a short description of an argument value for diagnostics.
fn value_description(value: &ast::AttributeValue) -> &'static str {
    match &value.kind {
        ast::AttributeValueKind::Literal(ast::Literal::Str(_)) => "a string",
        ast::AttributeValueKind::Literal(ast::Literal::Int { .. }) => "an integer",
        ast::AttributeValueKind::Literal(ast::Literal::Bool(_)) => "a boolean",
        ast::AttributeValueKind::Literal(ast::Literal::Float { .. }) => "a floating-point literal",
        ast::AttributeValueKind::Literal(ast::Literal::CStr(_)) => "a C string",
        ast::AttributeValueKind::Literal(ast::Literal::Char(_)) => "a character",
        ast::AttributeValueKind::Path(_) => "a path",
        ast::AttributeValueKind::Cfg(_) => "a configuration expression",
        ast::AttributeValueKind::Call(_) => "a call",
        ast::AttributeValueKind::Signature(_) => "a signature list",
        ast::AttributeValueKind::Attribute(_) => "an `@name` value",
    }
}
