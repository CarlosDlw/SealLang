//! The compiler-owned attribute table.

use seal_ast::{Attribute as AstAttribute, AttributeArg, AttributeValueKind, Literal};
use seal_def::Deprecation;
use semver::Version;

use crate::kind::AttributeKind;
use crate::spec::{
    ArgumentSpec, AttributePhase, AttributeSpec, AttributeTarget, ConfigGate, DuplicatePolicy,
    NamedArgument, StructuredOutcome, StructuredSpec, ValueKind,
};
use crate::{ArgumentError, ValueProblem};

const TEST_TARGETS: &[AttributeTarget] = &[AttributeTarget::FreeFunction];
const BENCH_TARGETS: &[AttributeTarget] = &[AttributeTarget::FreeFunction];
const CFG_TARGETS: &[AttributeTarget] = &[
    AttributeTarget::Module,
    AttributeTarget::Import,
    AttributeTarget::FreeFunction,
    AttributeTarget::ImplFunction,
    AttributeTarget::Struct,
    AttributeTarget::Union,
    AttributeTarget::Enum,
    AttributeTarget::Trait,
    AttributeTarget::AssociatedType,
    AttributeTarget::AssociatedConst,
    AttributeTarget::Impl,
    AttributeTarget::Const,
    AttributeTarget::Static,
    AttributeTarget::TypeAlias,
    AttributeTarget::OpaqueType,
    AttributeTarget::ExternBlock,
    AttributeTarget::ExternFunction,
    AttributeTarget::ExternStatic,
    AttributeTarget::Macro,
    AttributeTarget::MacroCall,
];
const DEPRECATED_TARGETS: &[AttributeTarget] = &[
    AttributeTarget::FreeFunction,
    AttributeTarget::ImplFunction,
    AttributeTarget::TraitMethod,
    AttributeTarget::Struct,
    AttributeTarget::Union,
    AttributeTarget::Enum,
    AttributeTarget::Variant,
    AttributeTarget::Field,
    AttributeTarget::Trait,
    AttributeTarget::AssociatedType,
    AttributeTarget::AssociatedConst,
    AttributeTarget::Const,
    AttributeTarget::Static,
    AttributeTarget::TypeAlias,
    AttributeTarget::OpaqueType,
    AttributeTarget::ExternFunction,
    AttributeTarget::ExternStatic,
    AttributeTarget::ExternBlockMember,
    AttributeTarget::Macro,
];
const TRACK_CALLER_TARGETS: &[AttributeTarget] =
    &[AttributeTarget::FreeFunction, AttributeTarget::ImplFunction];
const SUPERMACRO_TARGETS: &[AttributeTarget] = &[AttributeTarget::FreeFunction];
const HOST_TARGETS: &[AttributeTarget] = &[AttributeTarget::FreeFunction];
const MACRO_HELPER_TARGETS: &[AttributeTarget] =
    &[AttributeTarget::FreeFunction, AttributeTarget::ImplFunction];
const DERIVE_TARGETS: &[AttributeTarget] = &[
    AttributeTarget::Struct,
    AttributeTarget::Union,
    AttributeTarget::Enum,
];
const SUPERMACRO_ARGUMENTS: StructuredSpec = StructuredSpec {
    parse: crate::supermacro::parse_supermacro,
};
const DERIVE_ARGUMENTS: StructuredSpec = StructuredSpec {
    parse: crate::supermacro::parse_derive,
};
const DEPRECATED_ARGUMENTS: &[NamedArgument] = &[
    NamedArgument {
        name: "since",
        kind: ValueKind::String,
        required: true,
    },
    NamedArgument {
        name: "note",
        kind: ValueKind::String,
        required: false,
    },
    NamedArgument {
        name: "replacement",
        kind: ValueKind::String,
        required: false,
    },
];

/// The compiler-owned declaration attributes.
pub static BUILTIN_ATTRIBUTES: &[AttributeSpec] = &[
    AttributeSpec {
        name: "test",
        targets: TEST_TARGETS,
        arguments: ArgumentSpec::None,
        duplicate: DuplicatePolicy::Error,
        gate: Some(ConfigGate::Test),
        phase: AttributePhase::Inert,
        lower: lower_test,
    },
    AttributeSpec {
        name: "bench",
        targets: BENCH_TARGETS,
        arguments: ArgumentSpec::None,
        duplicate: DuplicatePolicy::Error,
        gate: Some(ConfigGate::Bench),
        phase: AttributePhase::Inert,
        lower: lower_bench,
    },
    AttributeSpec {
        name: "cfg",
        targets: CFG_TARGETS,
        arguments: ArgumentSpec::Positional(&[ValueKind::Cfg]),
        duplicate: DuplicatePolicy::Error,
        gate: None,
        phase: AttributePhase::Inert,
        lower: lower_cfg,
    },
    AttributeSpec {
        name: "track_caller",
        targets: TRACK_CALLER_TARGETS,
        arguments: ArgumentSpec::None,
        duplicate: DuplicatePolicy::Error,
        gate: None,
        phase: AttributePhase::Inert,
        lower: lower_track_caller,
    },
    AttributeSpec {
        name: "deprecated",
        targets: DEPRECATED_TARGETS,
        arguments: ArgumentSpec::Named(DEPRECATED_ARGUMENTS),
        duplicate: DuplicatePolicy::Error,
        gate: None,
        phase: AttributePhase::Inert,
        lower: lower_deprecated,
    },
    AttributeSpec {
        name: "supermacro",
        targets: SUPERMACRO_TARGETS,
        arguments: ArgumentSpec::Structured(&SUPERMACRO_ARGUMENTS),
        duplicate: DuplicatePolicy::Error,
        gate: None,
        phase: AttributePhase::Expand,
        lower: lower_supermacro,
    },
    AttributeSpec {
        name: "host",
        targets: HOST_TARGETS,
        arguments: ArgumentSpec::Positional(&[ValueKind::String]),
        duplicate: DuplicatePolicy::Error,
        gate: None,
        phase: AttributePhase::Expand,
        lower: lower_host,
    },
    AttributeSpec {
        name: "macro_helper",
        targets: MACRO_HELPER_TARGETS,
        arguments: ArgumentSpec::None,
        duplicate: DuplicatePolicy::Error,
        gate: None,
        phase: AttributePhase::Inert,
        lower: lower_macro_helper,
    },
    AttributeSpec {
        name: "derive",
        targets: DERIVE_TARGETS,
        arguments: ArgumentSpec::Structured(&DERIVE_ARGUMENTS),
        duplicate: DuplicatePolicy::Combine,
        gate: None,
        phase: AttributePhase::Expand,
        lower: lower_derive,
    },
];

/// Looks up a built-in attribute by its source name.
pub fn lookup(name: &str) -> Option<&'static AttributeSpec> {
    BUILTIN_ATTRIBUTES
        .iter()
        .find(|attribute| attribute.name == name)
}

/// Lowers a validated `@test` attribute.
pub fn lower_test(
    _context: &crate::LowerContext<'_>,
    _attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    Ok(AttributeKind::Test)
}

/// Lowers a validated `@bench` attribute.
pub fn lower_bench(
    _context: &crate::LowerContext<'_>,
    _attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    Ok(AttributeKind::Bench)
}

/// Lowers a validated `@supermacro(...)` attribute.
///
/// The registry calls the structured parser directly; this entry point exists
/// so every registry entry has the same shape and so a caller that holds only
/// the spec still gets the same contract.
pub fn lower_supermacro(
    context: &crate::LowerContext<'_>,
    attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    collapse(crate::supermacro::parse_supermacro(context, attribute))
}

/// Lowers a validated `@derive(...)` attribute.
pub fn lower_derive(
    context: &crate::LowerContext<'_>,
    attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    collapse(crate::supermacro::parse_derive(context, attribute))
}

/// Lowers a validated `@macro_helper` attribute.
pub(crate) fn lower_macro_helper(
    _context: &crate::LowerContext<'_>,
    _attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    Ok(AttributeKind::MacroHelper)
}

/// Lowers a validated `@host("namespace.op")` attribute.
pub fn lower_host(
    context: &crate::LowerContext<'_>,
    attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    crate::supermacro::lower_host(context, attribute)
}

/// Collapses a structured outcome into the registry's single-result shape.
///
/// The structured parser returns a value exactly when it reports no error, so
/// the errorless-empty case cannot happen; it is mapped instead of asserted so
/// a registry mistake can never panic a compiler run.
fn collapse(outcome: StructuredOutcome) -> Result<AttributeKind, ArgumentError> {
    match (outcome.attribute, outcome.errors.into_iter().next()) {
        (Some(kind), _) => Ok(kind),
        (None, Some(error)) => Err(error),
        (None, None) => Err(ArgumentError::UnexpectedArguments {
            expected: 1,
            found: 0,
        }),
    }
}

/// Lowers a validated `@track_caller` attribute.
pub fn lower_track_caller(
    _context: &crate::LowerContext<'_>,
    _attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    Ok(AttributeKind::TrackCaller)
}

/// Lowers a validated `@cfg(...)` attribute.
pub fn lower_cfg(
    _context: &crate::LowerContext<'_>,
    attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    attribute
        .cfg_expression()
        .map(AttributeKind::Cfg)
        .ok_or(ArgumentError::WrongValueKind {
            expected: ValueKind::Cfg,
            found: "an attribute value",
        })
}

/// Lowers a validated `@deprecated(...)` attribute.
pub fn lower_deprecated(
    context: &crate::LowerContext<'_>,
    attribute: &AstAttribute,
) -> Result<AttributeKind, ArgumentError> {
    let Some(args) = attribute.args.as_ref() else {
        return Err(ArgumentError::MissingNamedArgument { name: "since" });
    };
    let mut since = None;
    let mut note = None;
    let mut replacement = None;

    for arg in &args.args {
        let AttributeArg::Named { name, value, .. } = arg else {
            return Err(ArgumentError::UnexpectedPositionalArgument);
        };
        let key = context.interner.resolve(*name);
        let AttributeValueKind::Literal(Literal::Str(value)) = value.kind else {
            return Err(ArgumentError::WrongValueKind {
                expected: ValueKind::String,
                found: "an attribute value",
            });
        };
        validate_deprecation_value(key, value, context)?;
        match key {
            "since" => since = Some(value),
            "note" => note = Some(value),
            "replacement" => replacement = Some(value),
            _ => {
                return Err(ArgumentError::UnknownNamedArgument { name: *name });
            }
        }
    }

    let Some(since) = since else {
        return Err(ArgumentError::MissingNamedArgument { name: "since" });
    };
    Ok(AttributeKind::Deprecated(Deprecation {
        since,
        note,
        replacement,
        span: attribute.span,
    }))
}

/// Validates the source text accepted by one deprecation entry.
fn validate_deprecation_value(
    key: &'static str,
    value: seal_symbol::Symbol,
    context: &crate::LowerContext<'_>,
) -> Result<(), ArgumentError> {
    let text = context.interner.resolve(value);
    if text.is_empty() {
        return Err(ArgumentError::InvalidValue {
            detail: ValueProblem::Empty { name: key },
        });
    }
    if text.len() > 256 {
        return Err(ArgumentError::InvalidValue {
            detail: ValueProblem::TooLong {
                name: key,
                max: 256,
            },
        });
    }
    if text.chars().any(char::is_control) {
        return Err(ArgumentError::InvalidValue {
            detail: ValueProblem::ControlCharacter { name: key },
        });
    }
    if key == "since" && Version::parse(text).is_err() {
        return Err(ArgumentError::InvalidValue {
            detail: ValueProblem::InvalidVersion { name: key, value },
        });
    }
    Ok(())
}
