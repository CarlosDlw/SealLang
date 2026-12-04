//! Registry validation, duplicate policy, and lowering tests.

use seal_ast::{
    Attribute as AstAttribute, AttributeArg, AttributeArgs, AttributePath, AttributePathSegment,
    AttributeValue, AttributeValueKind, Literal,
};
use seal_span::Span;
use seal_symbol::{Interner, Symbol};

use super::{
    ArgumentError, ArgumentSpec, AttributeError, AttributeKind, AttributePhase, AttributeTarget,
    BUILTIN_ATTRIBUTES, ConfigGate, DuplicatePolicy, LowerContext, ValueKind, ValueProblem, lookup,
    validate,
};

#[cfg(test)]
mod supermacro;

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

fn named_str(interner: &Interner, name: &str, value: &str) -> AttributeArg {
    AttributeArg::Named {
        name: interner.intern(name),
        name_span: Span::default(),
        value: AttributeValue {
            kind: AttributeValueKind::Literal(Literal::Str(interner.intern(value))),
            span: Span::default(),
        },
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
fn the_builtin_table_contains_the_declaration_attributes() {
    assert_eq!(BUILTIN_ATTRIBUTES.len(), 9);
    let spec = lookup("test").expect("test is registered");
    assert_eq!(spec.name, "test");
    assert_eq!(spec.targets, [AttributeTarget::FreeFunction]);
    assert_eq!(spec.arguments, ArgumentSpec::None);
    assert_eq!(spec.duplicate, DuplicatePolicy::Error);
    assert_eq!(spec.gate, Some(ConfigGate::Test));
    assert_eq!(spec.phase, AttributePhase::Inert);

    let bench = lookup("bench").expect("bench is registered");
    assert_eq!(bench.targets, [AttributeTarget::FreeFunction]);
    assert_eq!(bench.arguments, ArgumentSpec::None);
    assert_eq!(bench.gate, Some(ConfigGate::Bench));

    let cfg = lookup("cfg").expect("cfg is registered");
    assert_eq!(cfg.arguments, ArgumentSpec::Positional(&[ValueKind::Cfg]));
    assert!(cfg.targets.contains(&AttributeTarget::Module));
    assert!(!cfg.targets.contains(&AttributeTarget::Variant));
    assert!(!cfg.targets.contains(&AttributeTarget::Field));

    let deprecated = lookup("deprecated").expect("deprecated is registered");
    assert!(matches!(deprecated.arguments, ArgumentSpec::Named(_)));
    assert!(deprecated.targets.contains(&AttributeTarget::Field));
    assert!(!deprecated.targets.contains(&AttributeTarget::Import));

    let track_caller = lookup("track_caller").expect("track_caller is registered");
    assert_eq!(
        track_caller.targets,
        [AttributeTarget::FreeFunction, AttributeTarget::ImplFunction]
    );
    assert_eq!(track_caller.arguments, ArgumentSpec::None);
    assert_eq!(track_caller.duplicate, DuplicatePolicy::Error);
    assert_eq!(track_caller.gate, None);
    assert_eq!(track_caller.phase, AttributePhase::Inert);

    let supermacro = lookup("supermacro").expect("supermacro is registered");
    assert_eq!(supermacro.targets, [AttributeTarget::FreeFunction]);
    assert!(matches!(supermacro.arguments, ArgumentSpec::Structured(_)));
    assert_eq!(supermacro.duplicate, DuplicatePolicy::Error);
    assert_eq!(supermacro.phase, AttributePhase::Expand);

    let host = lookup("host").expect("host is registered");
    assert_eq!(host.targets, [AttributeTarget::FreeFunction]);
    assert_eq!(
        host.arguments,
        ArgumentSpec::Positional(&[ValueKind::String])
    );
    assert_eq!(host.phase, AttributePhase::Expand);

    let derive = lookup("derive").expect("derive is registered");
    assert_eq!(
        derive.targets,
        [
            AttributeTarget::Struct,
            AttributeTarget::Union,
            AttributeTarget::Enum
        ]
    );
    assert!(matches!(derive.arguments, ArgumentSpec::Structured(_)));
    assert_eq!(derive.duplicate, DuplicatePolicy::Combine);
    assert_eq!(derive.phase, AttributePhase::Expand);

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
    let name = interner.intern("unregistered");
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
        AttributeTarget::ExternBlockMember,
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
fn track_caller_is_accepted_on_free_and_impl_functions() {
    let interner = Interner::new();
    for target in [AttributeTarget::FreeFunction, AttributeTarget::ImplFunction] {
        let result = validate(
            &[attribute(&interner, "track_caller", None)],
            target,
            &LowerContext::new(&interner),
        );
        assert!(result.errors.is_empty(), "target {target:?}");
        assert_eq!(result.attributes[0].kind, AttributeKind::TrackCaller);
    }
}

#[test]
fn track_caller_is_rejected_on_a_trait_method_and_on_types() {
    let interner = Interner::new();
    for target in [
        AttributeTarget::TraitMethod,
        AttributeTarget::Struct,
        AttributeTarget::Const,
        AttributeTarget::ExternFunction,
    ] {
        let result = validate(
            &[attribute(&interner, "track_caller", None)],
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
fn track_caller_accepts_no_arguments() {
    let interner = Interner::new();
    let result = validate(
        &[attribute(&interner, "track_caller", Some(args(Vec::new())))],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(result.attributes.is_empty());
    assert!(matches!(
        result.errors.as_slice(),
        [AttributeError::InvalidArguments {
            detail: ArgumentError::UnexpectedArguments { .. },
            ..
        }]
    ));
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

#[test]
fn bench_is_word_only_and_free_function_only() {
    let interner = Interner::new();
    let valid = validate(
        &[attribute(&interner, "bench", None)],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(valid.errors.is_empty());
    assert_eq!(valid.attributes[0].kind, AttributeKind::Bench);

    let with_args = validate(
        &[attribute(&interner, "bench", Some(args(Vec::new())))],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(matches!(
        with_args.errors.as_slice(),
        [AttributeError::InvalidArguments { .. }]
    ));

    let on_impl = validate(
        &[attribute(&interner, "bench", None)],
        AttributeTarget::ImplFunction,
        &LowerContext::new(&interner),
    );
    assert!(matches!(
        on_impl.errors.as_slice(),
        [AttributeError::WrongTarget { .. }]
    ));
}

#[test]
fn deprecated_lowers_named_string_arguments() {
    let interner = Interner::new();
    let result = validate(
        &[attribute(
            &interner,
            "deprecated",
            Some(args(vec![
                named_str(&interner, "since", "0.2.0"),
                named_str(&interner, "note", "use new_api"),
                named_str(&interner, "replacement", "new_api"),
            ])),
        )],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(result.errors.is_empty());
    let AttributeKind::Deprecated(deprecation) = result.attributes[0].kind else {
        panic!("expected a typed deprecation");
    };
    assert_eq!(interner.resolve(deprecation.since), "0.2.0");
    assert_eq!(
        deprecation.note.map(|note| interner.resolve(note)),
        Some("use new_api")
    );
    assert_eq!(
        deprecation
            .replacement
            .map(|replacement| interner.resolve(replacement)),
        Some("new_api")
    );
}

#[test]
fn deprecated_rejects_missing_and_invalid_versions() {
    let interner = Interner::new();
    let missing = validate(
        &[attribute(
            &interner,
            "deprecated",
            Some(args(vec![named_str(&interner, "note", "old")])),
        )],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(matches!(
        missing.errors.as_slice(),
        [AttributeError::InvalidArguments {
            detail: ArgumentError::MissingNamedArgument { name: "since" },
            ..
        }]
    ));

    let invalid = validate(
        &[attribute(
            &interner,
            "deprecated",
            Some(args(vec![named_str(&interner, "since", "0.2")])),
        )],
        AttributeTarget::FreeFunction,
        &LowerContext::new(&interner),
    );
    assert!(matches!(
        invalid.errors.as_slice(),
        [AttributeError::InvalidArguments {
            detail: ArgumentError::InvalidValue {
                detail: ValueProblem::InvalidVersion { .. }
            },
            ..
        }]
    ));
}
