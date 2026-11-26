//! Registry validation, duplicate policy, and lowering tests.

use seal_ast::{
    Attribute as AstAttribute, AttributeArg, AttributeArgs, AttributePath, AttributePathSegment,
    AttributeValue, AttributeValueKind, Literal,
};
use seal_span::Span;
use seal_symbol::{Interner, Symbol};

use super::{
    ArgumentError, ArgumentSpec, AttributeError, AttributeKind, AttributePhase, AttributeTarget,
    BUILTIN_ATTRIBUTES, ConfigGate, DuplicatePolicy, LowerContext, lookup, validate,
};

fn attribute(interner: &Interner, name: &str, args: Option<AttributeArgs>) -> AstAttribute {
    AstAttribute {
        name: interner.intern(name),
        name_span: Span::default(),
        args,
        span: Span::default(),
    }
}

fn path_value(interner: &Interner, name: &str) -> AttributeValue {
    AttributeValue {
        kind: AttributeValueKind::Path(AttributePath {
            segments: vec![AttributePathSegment {
                name: interner.intern(name),
                name_span: Span::default(),
            }],
            span: Span::default(),
        }),
        span: Span::default(),
    }
}

fn args(values: Vec<AttributeArg>) -> AttributeArgs {
    AttributeArgs {
        args: values,
        span: Span::default(),
    }
}

#[test]
fn the_builtin_table_is_unique_and_every_entry_has_a_target() {
    let mut names = std::collections::BTreeSet::new();
    for spec in BUILTIN_ATTRIBUTES {
        assert!(names.insert(spec.name), "duplicate attribute {}", spec.name);
        assert!(!spec.targets.is_empty(), "{} has no targets", spec.name);
        assert!(
            lookup(spec.name).is_some(),
            "{} is not reachable by lookup",
            spec.name
        );
    }
}

#[test]
fn the_builtin_table_contains_only_the_test_attribute() {
    assert_eq!(BUILTIN_ATTRIBUTES.len(), 1);
    let spec = lookup("test").expect("test is registered");
    assert_eq!(spec.name, "test");
    assert_eq!(spec.targets, [AttributeTarget::FreeFunction]);
    assert_eq!(spec.arguments, ArgumentSpec::None);
    assert_eq!(spec.duplicate, DuplicatePolicy::Error);
    assert_eq!(spec.gate, Some(ConfigGate::Test));
    assert_eq!(spec.phase, AttributePhase::Inert);
    assert!(lookup("derive").is_none());
    assert!(lookup("bench").is_none());
    assert!(lookup("Test").is_none());
}

#[test]
fn a_bare_test_attribute_is_valid() {
    let interner = Interner::new();
    let result = validate(
        &[attribute(&interner, "test", None)],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(result.errors.is_empty());
    assert_eq!(result.attributes.len(), 1);
    assert_eq!(result.attributes[0].kind, AttributeKind::Test);
}

#[test]
fn an_unknown_attribute_is_rejected_without_lowering() {
    let interner = Interner::new();
    let name = interner.intern("derive");
    let result = validate(
        &[AstAttribute {
            name,
            name_span: Span::default(),
            args: None,
            span: Span::default(),
        }],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(result.attributes.is_empty());
    assert!(matches!(
        result.errors.as_slice(),
        [AttributeError::Unknown { name: reported, .. }] if *reported == name
    ));
}

#[test]
fn test_is_rejected_outside_free_functions() {
    let interner = Interner::new();
    for target in [
        AttributeTarget::Module,
        AttributeTarget::Import,
        AttributeTarget::ImplFunction,
        AttributeTarget::TraitMethod,
        AttributeTarget::Struct,
        AttributeTarget::Union,
        AttributeTarget::Enum,
        AttributeTarget::Variant,
        AttributeTarget::Field,
        AttributeTarget::Trait,
        AttributeTarget::Impl,
        AttributeTarget::Const,
        AttributeTarget::Static,
        AttributeTarget::TypeAlias,
        AttributeTarget::OpaqueType,
        AttributeTarget::ExternBlock,
        AttributeTarget::ExternFunction,
        AttributeTarget::ExternStatic,
    ] {
        let result = validate(
            &[attribute(&interner, "test", None)],
            target,
            &LowerContext::new(&interner),
        );
        assert!(result.attributes.is_empty(), "target {target:?}");
        assert!(matches!(
            result.errors.as_slice(),
            [AttributeError::WrongTarget { target: reported, .. }] if *reported == target
        ));
    }
}

#[test]
fn test_accepts_no_arguments() {
    let interner = Interner::new();
    let result = validate(
        &[attribute(&interner, "test", Some(args(Vec::new())))],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(result.attributes.is_empty());
    assert!(matches!(
        result.errors.as_slice(),
        [AttributeError::InvalidArguments {
            detail: ArgumentError::UnexpectedArguments {
                expected: 0,
                found: 0
            },
            ..
        }]
    ));
}

#[test]
fn test_rejects_positional_and_named_arguments() {
    let interner = Interner::new();
    let positional = validate(
        &[attribute(
            &interner,
            "test",
            Some(args(vec![AttributeArg::Positional(path_value(
                &interner, "Copy",
            ))])),
        )],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(positional.attributes.is_empty());
    assert!(matches!(
        positional.errors.as_slice(),
        [AttributeError::InvalidArguments {
            detail: ArgumentError::UnexpectedArguments {
                expected: 0,
                found: 1
            },
            ..
        }]
    ));

    let named = validate(
        &[attribute(
            &interner,
            "test",
            Some(args(vec![AttributeArg::Named {
                name: interner.intern("reason"),
                name_span: Span::default(),
                value: AttributeValue {
                    kind: AttributeValueKind::Literal(Literal::Str(Symbol::EMPTY)),
                    span: Span::default(),
                },
            }])),
        )],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(named.attributes.is_empty());
    assert!(matches!(
        named.errors.as_slice(),
        [AttributeError::InvalidArguments {
            detail: ArgumentError::UnexpectedArguments {
                expected: 0,
                found: 1
            },
            ..
        }]
    ));
}

#[test]
fn a_duplicate_is_reported_and_the_first_occurrence_stays() {
    let interner = Interner::new();
    let result = validate(
        &[
            attribute(&interner, "test", None),
            attribute(&interner, "test", None),
        ],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert_eq!(result.attributes.len(), 1);
    assert_eq!(result.attributes[0].kind, AttributeKind::Test);
    assert!(matches!(
        result.errors.as_slice(),
        [AttributeError::Duplicate { .. }]
    ));
}

#[test]
fn an_invalid_occurrence_does_not_hide_a_later_valid_one() {
    let interner = Interner::new();
    let result = validate(
        &[
            attribute(&interner, "test", Some(args(Vec::new()))),
            attribute(&interner, "test", None),
        ],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert_eq!(result.attributes.len(), 1);
    assert_eq!(result.attributes[0].kind, AttributeKind::Test);
    assert!(matches!(
        result.errors.as_slice(),
        [AttributeError::InvalidArguments { .. }]
    ));
}

#[test]
fn an_unknown_attribute_does_not_hide_a_valid_one() {
    let interner = Interner::new();
    let result = validate(
        &[
            attribute(&interner, "unknown", None),
            attribute(&interner, "test", None),
        ],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert_eq!(result.attributes.len(), 1);
    assert_eq!(result.attributes[0].kind, AttributeKind::Test);
    assert_eq!(result.errors.len(), 1);
}
