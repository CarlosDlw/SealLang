//! The compiler-owned attribute table.

use seal_ast::{Attribute as AstAttribute, AttributeArg, AttributeValueKind, Literal};
use seal_def::Deprecation;
use semver::Version;

use crate::kind::AttributeKind;
use crate::spec::{
    ArgumentSpec, AttributePhase, AttributeSpec, AttributeTarget, ConfigGate, DuplicatePolicy,
    NamedArgument, ValueKind,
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
