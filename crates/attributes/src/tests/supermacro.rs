//! Registry tests for the macro attributes.
//!
//! Every case asserts the exact structured problem, so a change in the grammar
//! cannot silently become a different diagnostic.

use seal_ast::{
    AttributeArg, AttributeArgs, AttributeCall, AttributeName, AttributeValue, Literal,
};
use seal_symbol::{Interner, Symbol};

use super::{args, attribute, named_str, path_value};
use crate::{
    ArgumentError, ArgumentSpec, AttributeError, AttributeKind, AttributePhase, AttributeTarget,
    Capability, DuplicatePolicy, MAX_HEAP_BYTES, MAX_STEPS, MacroForm, SignatureKind,
    StructuredProblem, SupermacroArgument, SupermacroSpec, Validation, lookup, validate,
};

fn int_value(value: u128) -> AttributeValue {
    AttributeValue {
        kind: seal_ast::AttributeValueKind::Literal(Literal::Int {
            value,
            base: 10,
            suffix: None,
        }),
        span: seal_span::Span::default(),
    }
}

fn at_value(interner: &Interner, name: &str) -> AttributeValue {
    AttributeValue {
        kind: seal_ast::AttributeValueKind::Attribute(AttributeName {
            name: interner.intern(name),
            name_span: seal_span::Span::default(),
            span: seal_span::Span::default(),
        }),
        span: seal_span::Span::default(),
    }
}

fn call_value(interner: &Interner, name: &str, args: Vec<AttributeArg>) -> AttributeValue {
    AttributeValue {
        kind: seal_ast::AttributeValueKind::Call(AttributeCall {
            name: interner.intern(name),
            name_span: seal_span::Span::default(),
            args,
            span: seal_span::Span::default(),
        }),
        span: seal_span::Span::default(),
    }
}

fn named(interner: &Interner, name: &str, value: AttributeValue) -> AttributeArg {
    AttributeArg::Named {
        name: interner.intern(name),
        name_span: seal_span::Span::default(),
        value,
    }
}

fn positional(value: AttributeValue) -> AttributeArg {
    AttributeArg::Positional(value)
}

fn string_arg(interner: &Interner, text: &str) -> AttributeArg {
    positional(AttributeValue {
        kind: seal_ast::AttributeValueKind::Literal(Literal::Str(interner.intern(text))),
        span: seal_span::Span::default(),
    })
}

fn supermacro(interner: &Interner, entries: Vec<AttributeArg>) -> seal_ast::Attribute {
    attribute(interner, "supermacro", Some(args(entries)))
}

fn run(interner: &Interner, attribute: seal_ast::Attribute) -> Validation {
    validate(
        &[attribute],
        AttributeTarget::FreeFunction,
        &crate::LowerContext::new(interner),
    )
}

fn spec(result: &Validation) -> &SupermacroSpec {
    match result.attributes.as_slice() {
        [assertion] => match &assertion.kind {
            AttributeKind::Supermacro(spec) => spec,
            other => panic!("expected a supermacro, got {other:?}"),
        },
        other => panic!("expected one attribute, got {other:?}"),
    }
}

fn problem(result: &Validation) -> StructuredProblem {
    match result.errors.as_slice() {
        [
            AttributeError::InvalidArguments {
                detail: ArgumentError::Structured { detail, .. },
                ..
            },
        ] => *detail,
        other => panic!("expected one structured argument error, got {other:?}"),
    }
}

fn capabilities(interner: &Interner, names: &[&str]) -> AttributeArg {
    positional(call_value(
        interner,
        "capabilities",
        names
            .iter()
            .map(|name| positional(path_value(interner, name)))
            .collect(),
    ))
}

fn form(interner: &Interner, name: &str) -> AttributeArg {
    named(interner, "form", path_value(interner, name))
}

/// Builds one `signature(...)` value from `(name, kind, marker)` entries.
fn signature_value(
    interner: &Interner,
    entries: &[(&str, &str, seal_ast::SignatureMarker)],
) -> AttributeValue {
    AttributeValue {
        kind: seal_ast::AttributeValueKind::Signature(seal_ast::AttributeSignature {
            entries: entries
                .iter()
                .map(|(name, kind, marker)| seal_ast::AttributeSignatureEntry {
                    name: interner.intern(name),
                    name_span: seal_span::Span::default(),
                    kind: interner.intern(kind),
                    kind_span: seal_span::Span::default(),
                    marker: *marker,
                    span: seal_span::Span::default(),
                })
                .collect(),
            span: seal_span::Span::default(),
        }),
        span: seal_span::Span::default(),
    }
}

/// Builds the `signature(...)` argument written positionally.
fn signature(
    interner: &Interner,
    entries: &[(&str, &str, seal_ast::SignatureMarker)],
) -> AttributeArg {
    positional(signature_value(interner, entries))
}

#[test]
fn word_only_and_empty_parentheses_are_the_same() {
    let interner = Interner::new();
    let bare = run(&interner, attribute(&interner, "supermacro", None));
    let empty = run(
        &interner,
        attribute(
            &interner,
            "supermacro",
            Some(AttributeArgs {
                args: Vec::new(),
                span: seal_span::Span::default(),
            }),
        ),
    );
    assert!(bare.errors.is_empty());
    assert!(empty.errors.is_empty());
    assert_eq!(spec(&bare), spec(&empty));
    assert_eq!(spec(&bare).form, MacroForm::Bang);
}

#[test]
fn api_is_a_positive_integer() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(&interner, vec![named(&interner, "api", int_value(7))]),
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(spec(&result).api, Some(7));
}

#[test]
fn api_is_a_positive_integer_only() {
    let interner = Interner::new();
    let zero = run(
        &interner,
        supermacro(&interner, vec![named(&interner, "api", int_value(0))]),
    );
    assert_eq!(problem(&zero), StructuredProblem::InvalidApi);

    let text = run(
        &interner,
        supermacro(&interner, vec![named_str(&interner, "api", "1")]),
    );
    assert_eq!(problem(&text), StructuredProblem::InvalidApi);

    let huge = run(
        &interner,
        supermacro(
            &interner,
            vec![named(&interner, "api", int_value(u128::from(u32::MAX) + 1))],
        ),
    );
    assert_eq!(
        problem(&huge),
        StructuredProblem::InvalidApi,
        "an API version must fit a u32"
    );
}

#[test]
fn capabilities_take_known_names_only() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![capabilities(&interner, &["query", "source"])],
        ),
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        spec(&result).capabilities,
        [Capability::Query, Capability::Source]
    );

    let unknown = run(
        &interner,
        supermacro(
            &interner,
            vec![capabilities(&interner, &["query", "clock"])],
        ),
    );
    assert_eq!(
        problem(&unknown),
        StructuredProblem::UnknownCapability {
            name: interner.intern("clock")
        }
    );
}

#[test]
fn a_repeated_capability_is_e2302() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![capabilities(&interner, &["source", "source"])],
        ),
    );
    assert_eq!(
        problem(&result),
        StructuredProblem::DuplicateCapability {
            name: interner.intern("source")
        }
    );
}

#[test]
fn budget_accepts_named_integer_steps() {
    let interner = Interner::new();
    let budget = positional(call_value(
        &interner,
        "budget",
        vec![named(&interner, "steps", int_value(20_000_000))],
    ));
    let result = run(&interner, supermacro(&interner, vec![budget]));
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(spec(&result).budget.steps, Some(20_000_000));
    assert_eq!(spec(&result).budget.heap_bytes, None);
    assert_eq!(spec(&result).budget.steps(), 20_000_000);
}

#[test]
fn a_zero_budget_is_e2302() {
    let interner = Interner::new();
    let budget = positional(call_value(
        &interner,
        "budget",
        vec![named(&interner, "steps", int_value(0))],
    ));
    let result = run(&interner, supermacro(&interner, vec![budget]));
    assert_eq!(
        problem(&result),
        StructuredProblem::ZeroBudget { key: "steps" }
    );
}

#[test]
fn a_budget_above_the_ceiling_is_e2302() {
    let interner = Interner::new();
    let steps = positional(call_value(
        &interner,
        "budget",
        vec![named(
            &interner,
            "steps",
            int_value(u128::from(MAX_STEPS) + 1),
        )],
    ));
    let result = run(&interner, supermacro(&interner, vec![steps]));
    assert_eq!(
        problem(&result),
        StructuredProblem::BudgetAboveCeiling {
            key: "steps",
            max: MAX_STEPS
        }
    );

    let heap = positional(call_value(
        &interner,
        "budget",
        vec![named(
            &interner,
            "heap_bytes",
            int_value(u128::from(MAX_HEAP_BYTES) + 1),
        )],
    ));
    let result = run(&interner, supermacro(&interner, vec![heap]));
    assert_eq!(
        problem(&result),
        StructuredProblem::BudgetAboveCeiling {
            key: "heap_bytes",
            max: MAX_HEAP_BYTES
        }
    );
}

#[test]
fn form_defaults_to_bang() {
    let interner = Interner::new();
    let result = run(&interner, supermacro(&interner, vec![]));
    assert_eq!(spec(&result).form, MacroForm::Bang);

    let explicit = run(
        &interner,
        supermacro(&interner, vec![form(&interner, "bang")]),
    );
    assert_eq!(spec(&explicit).form, MacroForm::Bang);
}

#[test]
fn form_attribute_and_derive_are_accepted() {
    let interner = Interner::new();
    let attribute_form = run(
        &interner,
        supermacro(&interner, vec![form(&interner, "attribute")]),
    );
    assert_eq!(spec(&attribute_form).form, MacroForm::Attribute);

    let derive_form = run(
        &interner,
        supermacro(&interner, vec![form(&interner, "derive")]),
    );
    assert_eq!(spec(&derive_form).form, MacroForm::Derive);
}

#[test]
fn an_unknown_form_is_e2302() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(&interner, vec![form(&interner, "template")]),
    );
    assert_eq!(
        problem(&result),
        StructuredProblem::UnknownForm {
            name: interner.intern("template")
        }
    );
}

#[test]
fn helper_requires_a_non_bang_form() {
    let interner = Interner::new();
    let helper = positional(call_value(
        &interner,
        "helper",
        vec![positional(path_value(&interner, "skip"))],
    ));
    let result = run(&interner, supermacro(&interner, vec![helper]));
    assert_eq!(problem(&result), StructuredProblem::HelperWithoutForm);
}

#[test]
fn helpers_mix_item_and_member_names() {
    let interner = Interner::new();
    let helper = positional(call_value(
        &interner,
        "helper",
        vec![
            positional(at_value(&interner, "rename_all")),
            positional(path_value(&interner, "skip")),
        ],
    ));
    let result = run(
        &interner,
        supermacro(&interner, vec![form(&interner, "derive"), helper]),
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        spec(&result).helpers.item,
        [interner.intern("rename_all")],
        "an `@name` helper decorates a generated item"
    );
    assert_eq!(
        spec(&result).helpers.member,
        [interner.intern("skip")],
        "a plain name decorates a member"
    );
}

#[test]
fn a_helper_named_test_is_e2302() {
    let interner = Interner::new();
    let helper = positional(call_value(
        &interner,
        "helper",
        vec![positional(path_value(&interner, "test"))],
    ));
    let result = run(
        &interner,
        supermacro(&interner, vec![form(&interner, "attribute"), helper]),
    );
    assert_eq!(
        problem(&result),
        StructuredProblem::BuiltinHelper {
            name: interner.intern("test")
        }
    );
}

#[test]
fn a_helper_is_checked_against_builtins_at_definition_time() {
    let interner = Interner::new();
    // A name that is not a built-in is accepted here; whether it names a macro
    // in scope is a resolution question for the macro namespace.
    let helper = positional(call_value(
        &interner,
        "helper",
        vec![positional(path_value(&interner, "serialize"))],
    ));
    let result = run(
        &interner,
        supermacro(&interner, vec![form(&interner, "derive"), helper]),
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(spec(&result).helpers.member, [interner.intern("serialize")]);

    for builtin in ["cfg", "deprecated", "derive", "host", "supermacro", "bench"] {
        let helper = positional(call_value(
            &interner,
            "helper",
            vec![positional(path_value(&interner, builtin))],
        ));
        let result = run(
            &interner,
            supermacro(&interner, vec![form(&interner, "derive"), helper]),
        );
        assert_eq!(
            problem(&result),
            StructuredProblem::BuiltinHelper {
                name: interner.intern(builtin)
            },
            "`@{builtin}` always wins and cannot be a helper"
        );
    }
}

#[test]
fn a_repeated_helper_is_e2302() {
    let interner = Interner::new();
    let helper = positional(call_value(
        &interner,
        "helper",
        vec![
            positional(path_value(&interner, "skip")),
            positional(at_value(&interner, "skip")),
        ],
    ));
    let result = run(
        &interner,
        supermacro(&interner, vec![form(&interner, "derive"), helper]),
    );
    assert_eq!(
        problem(&result),
        StructuredProblem::DuplicateHelper {
            name: interner.intern("skip")
        },
        "a helper is declared once, whatever position it decorates"
    );
}

#[test]
fn host_requires_a_dotted_string() {
    let interner = Interner::new();
    let ok = attribute(
        &interner,
        "host",
        Some(args(vec![string_arg(&interner, "token.len")])),
    );
    let result = run(&interner, ok);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.attributes[0].kind,
        AttributeKind::Host(interner.intern("token.len"))
    );

    let bare = attribute(
        &interner,
        "host",
        Some(args(vec![string_arg(&interner, "len")])),
    );
    let result = run(&interner, bare);
    assert_eq!(
        problem(&result),
        StructuredProblem::HostName {
            value: interner.intern("len")
        }
    );
}

#[test]
fn derive_combines_two_occurrences() {
    let interner = Interner::new();
    let first = attribute(
        &interner,
        "derive",
        Some(args(vec![AttributeArg::Positional(path_value(
            &interner, "Clone",
        ))])),
    );
    let second = attribute(
        &interner,
        "derive",
        Some(args(vec![AttributeArg::Positional(path_value(
            &interner, "Debug",
        ))])),
    );
    let result = validate(
        &[first, second],
        AttributeTarget::Struct,
        &crate::LowerContext::new(&interner),
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.attributes.len(), 2);
    assert_eq!(
        result.attributes[0].kind,
        AttributeKind::Derive(vec![seal_ast::AttributePath {
            segments: vec![seal_ast::AttributePathSegment {
                name: interner.intern("Clone"),
                name_span: seal_span::Span::default(),
            }],
            span: seal_span::Span::default(),
        }])
    );
    assert_eq!(
        result.attributes[1].kind,
        AttributeKind::Derive(vec![seal_ast::AttributePath {
            segments: vec![seal_ast::AttributePathSegment {
                name: interner.intern("Debug"),
                name_span: seal_span::Span::default(),
            }],
            span: seal_span::Span::default(),
        }])
    );
}

#[test]
fn derive_without_a_path_is_rejected() {
    let interner = Interner::new();
    let empty = attribute(
        &interner,
        "derive",
        Some(AttributeArgs {
            args: Vec::new(),
            span: seal_span::Span::default(),
        }),
    );
    let result = validate(
        &[empty],
        AttributeTarget::Struct,
        &crate::LowerContext::new(&interner),
    );
    assert_eq!(problem(&result), StructuredProblem::EmptyDerive);

    let bare = attribute(&interner, "derive", None);
    let result = validate(
        &[bare],
        AttributeTarget::Struct,
        &crate::LowerContext::new(&interner),
    );
    assert_eq!(problem(&result), StructuredProblem::EmptyDerive);
}

#[test]
fn supermacro_is_expand_phase() {
    let interner = Interner::new();
    let spec = lookup("supermacro").expect("supermacro is registered");
    assert_eq!(spec.phase, AttributePhase::Expand);
    assert_eq!(spec.duplicate, DuplicatePolicy::Error);
    assert!(matches!(spec.arguments, ArgumentSpec::Structured(_)));

    let host = lookup("host").expect("host is registered");
    assert_eq!(host.phase, AttributePhase::Expand);

    let derive = lookup("derive").expect("derive is registered");
    assert_eq!(derive.phase, AttributePhase::Expand);
    assert_eq!(derive.duplicate, DuplicatePolicy::Combine);
    // The interner is only here to keep the test's shape uniform with the rest.
    let _ = interner.intern("supermacro");
}

#[test]
fn deriving_on_a_field_is_e2317() {
    let interner = Interner::new();
    let derive = attribute(
        &interner,
        "derive",
        Some(args(vec![AttributeArg::Positional(path_value(
            &interner, "Clone",
        ))])),
    );
    let result = validate(
        &[derive],
        AttributeTarget::Field,
        &crate::LowerContext::new(&interner),
    );
    assert!(matches!(
        result.errors.as_slice(),
        [AttributeError::WrongTarget {
            target: AttributeTarget::Field,
            ..
        }]
    ));
}

#[test]
fn a_signature_declares_the_call_site_parameters() {
    use seal_ast::SignatureMarker::{Optional, Repetition, Required};
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![signature(
                &interner,
                &[
                    ("target", "keyword", Optional),
                    ("message", "format", Required),
                    ("args", "expr", Repetition),
                    ("fields", "field", Repetition),
                ],
            )],
        ),
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let declared = spec(&result)
        .signature
        .as_ref()
        .expect("a declared signature");
    let kinds: Vec<_> = declared.parameters.iter().map(|entry| entry.kind).collect();
    assert_eq!(
        kinds,
        [
            SignatureKind::Keyword,
            SignatureKind::Format,
            SignatureKind::Expr,
            SignatureKind::Field
        ]
    );
    assert_eq!(declared.parameters[0].marker, Optional);
    assert_eq!(declared.parameters[2].marker, Repetition);
    assert_eq!(
        declared.render(&interner),
        "target: keyword?, message: format, args: expr*, fields: field*"
    );
}

#[test]
fn an_empty_signature_is_not_an_absent_one() {
    let interner = Interner::new();
    let absent = run(&interner, supermacro(&interner, vec![]));
    assert!(spec(&absent).signature.is_none());

    let empty = run(
        &interner,
        supermacro(&interner, vec![signature(&interner, &[])]),
    );
    assert!(empty.errors.is_empty(), "{:?}", empty.errors);
    let declared = spec(&empty)
        .signature
        .as_ref()
        .expect("a declared signature");
    assert!(declared.is_empty());
}

#[test]
fn an_unknown_signature_kind_is_e2302() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![signature(
                &interner,
                &[("args", "tt", seal_ast::SignatureMarker::Required)],
            )],
        ),
    );
    assert_eq!(
        problem(&result),
        StructuredProblem::UnknownSignatureKind {
            name: interner.intern("tt")
        }
    );
}

#[test]
fn a_repeated_signature_parameter_is_e2302() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![signature(
                &interner,
                &[
                    ("args", "expr", seal_ast::SignatureMarker::Required),
                    ("args", "expr", seal_ast::SignatureMarker::Optional),
                ],
            )],
        ),
    );
    assert_eq!(
        problem(&result),
        StructuredProblem::DuplicateSignatureParameter {
            name: interner.intern("args")
        }
    );
}

#[test]
fn a_signature_argument_must_be_a_list() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![named(&interner, "signature", path_value(&interner, "args"))],
        ),
    );
    assert_eq!(problem(&result), StructuredProblem::SignatureShape);
}

#[test]
fn a_derive_macro_has_no_call_site() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![
                form(&interner, "derive"),
                signature(
                    &interner,
                    &[("args", "expr", seal_ast::SignatureMarker::Repetition)],
                ),
            ],
        ),
    );
    assert_eq!(problem(&result), StructuredProblem::SignatureOnDerive);
}

#[test]
fn a_form_written_after_the_signature_still_decides_the_rejection() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![
                signature(
                    &interner,
                    &[("args", "expr", seal_ast::SignatureMarker::Required)],
                ),
                form(&interner, "derive"),
            ],
        ),
    );
    assert_eq!(problem(&result), StructuredProblem::SignatureOnDerive);
}

#[test]
fn an_attribute_form_macro_keeps_its_signature() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![
                form(&interner, "attribute"),
                signature(
                    &interner,
                    &[("name", "ident", seal_ast::SignatureMarker::Required)],
                ),
            ],
        ),
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(spec(&result).signature.is_some());
}

#[test]
fn the_signature_key_is_offered_and_read_as_an_argument() {
    let interner = Interner::new();
    assert!(SupermacroArgument::ALL.contains(&SupermacroArgument::Signature));
    assert_eq!(SupermacroArgument::Signature.name(), "signature");
    assert_eq!(
        SupermacroArgument::parse("signature"),
        Some(SupermacroArgument::Signature)
    );
    let result = run(
        &interner,
        supermacro(
            &interner,
            vec![named(
                &interner,
                "signature",
                signature_value(
                    &interner,
                    &[("message", "str", seal_ast::SignatureMarker::Required)],
                ),
            )],
        ),
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(spec(&result).signature.is_some());
}

#[test]
fn an_attribute_argument_error_names_the_argument() {
    let interner = Interner::new();
    let result = run(
        &interner,
        supermacro(&interner, vec![capabilities(&interner, &["clock"])]),
    );
    let name: Symbol = match problem(&result) {
        StructuredProblem::UnknownCapability { name } => name,
        other => panic!("expected an unknown capability, got {other:?}"),
    };
    assert_eq!(interner.resolve(name), "clock");
}
