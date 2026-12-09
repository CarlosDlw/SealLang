//! The `signature(...)` argument of `@supermacro`.
//!
//! The entries are not ordinary attribute values: each one pairs a parameter
//! name with a kind and an optional cardinality marker. The parser records the
//! syntax and its spans; the registry decides which kinds exist. These tests
//! pin the node shapes, the markers, and the recovery rules.

use seal_ast::{AttributeArg, AttributeSignature, AttributeValueKind, SignatureMarker};

use crate::tests::support::{Fixture, assert_invariants, parse_clean};

/// Returns the signature written as the first argument of the first attribute.
fn signature(ast: &seal_ast::Ast) -> &AttributeSignature {
    let item = ast.item(ast.program().items()[0]);
    let attribute = item.attributes.first().expect("one attribute");
    let args = attribute.args.as_ref().expect("an argument list");
    match &args.args[0] {
        AttributeArg::Positional(value) => value.signature().expect("a signature value"),
        AttributeArg::Named { .. } => panic!("expected a positional signature"),
    }
}

#[test]
fn a_signature_list_is_its_own_value() {
    let (fixture, ast) =
        parse_clean("@supermacro(signature(message: str, args: expr*))\nfunc run() {}");
    let signature = signature(&ast);
    assert_eq!(signature.entries.len(), 2);
    assert_eq!(
        fixture.text(signature.span),
        "signature(message: str, args: expr*)"
    );
    let first = &signature.entries[0];
    assert_eq!(fixture.symbol(first.name), "message");
    assert_eq!(fixture.symbol(first.kind), "str");
    assert_eq!(first.marker, SignatureMarker::Required);
    assert_eq!(fixture.text(first.span), "message: str");
    assert_eq!(fixture.text(first.name_span), "message");
    assert_eq!(fixture.text(first.kind_span), "str");
    let second = &signature.entries[1];
    assert_eq!(fixture.symbol(second.kind), "expr");
    assert_eq!(second.marker, SignatureMarker::Repetition);
    assert_eq!(fixture.text(second.span), "args: expr*");
    assert_invariants(&fixture, &ast);
}

#[test]
fn every_marker_has_its_own_node() {
    let (fixture, ast) = parse_clean(
        "@supermacro(signature(positional: expr, repeated: expr*, optional: expr?))\nfunc run() {}",
    );
    let markers: Vec<_> = signature(&ast)
        .entries
        .iter()
        .map(|entry| entry.marker)
        .collect();
    assert_eq!(
        markers,
        [
            SignatureMarker::Required,
            SignatureMarker::Repetition,
            SignatureMarker::Optional
        ]
    );
    assert_eq!(
        fixture.text(signature(&ast).entries[2].span),
        "optional: expr?"
    );
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_signature_may_be_empty() {
    let (fixture, ast) = parse_clean("@supermacro(signature())\nfunc run() {}");
    assert!(signature(&ast).entries.is_empty());
    assert_eq!(fixture.text(signature(&ast).span), "signature()");
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_trailing_comma_is_accepted() {
    let (fixture, ast) = parse_clean("@supermacro(signature(message: str,))\nfunc run() {}");
    assert_eq!(signature(&ast).entries.len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_signature_is_not_recognized_outside_a_supermacro_list() {
    // `signature(...)` is an ordinary nested call everywhere else: only
    // `@supermacro` gives the name its entry grammar.
    let (fixture, ast) = parse_clean("@other(signature(message: str))\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    let args = item.attributes[0].args.as_ref().expect("arguments");
    let AttributeArg::Positional(value) = &args.args[0] else {
        panic!("expected a positional call");
    };
    assert!(matches!(value.kind, AttributeValueKind::Call(_)));
    assert!(value.signature().is_none());
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_missing_colon_is_reported_once_and_recovers() {
    let fixture = Fixture::new("@supermacro(signature(message str, args: expr))\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "expected `:` after the signature parameter");
    let signature = signature(&ast);
    assert_eq!(signature.entries.len(), 1, "the good entry still parses");
    assert_eq!(fixture.symbol(signature.entries[0].name), "args");
    assert_eq!(ast.program().len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_missing_kind_is_reported_once_and_recovers() {
    let fixture = Fixture::new("@supermacro(signature(message:, args: expr))\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "expected a signature kind after `:`");
    assert_eq!(signature(&ast).entries.len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_parameter_name_that_is_not_a_name_is_rejected() {
    let fixture = Fixture::new("@supermacro(signature(\"message\": str))\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "expected a signature parameter name");
    assert_eq!(ast.program().len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn two_markers_on_one_parameter_are_rejected() {
    let fixture = Fixture::new("@supermacro(signature(args: expr*?))\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "one cardinality marker");
    let entry = &signature(&ast).entries[0];
    assert_eq!(entry.marker, SignatureMarker::Repetition, "the first wins");
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_qualified_kind_is_rejected_but_still_parses() {
    let fixture = Fixture::new("@supermacro(signature(args: kinds::expr))\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "a signature kind is one name");
    let entry = &signature(&ast).entries[0];
    assert_eq!(fixture.symbol(entry.kind), "kinds");
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_group_after_a_kind_is_reported_as_a_missing_comma() {
    let fixture = Fixture::new("@supermacro(signature(args: expr (extra)))\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "expected `,` between signature parameters");
    assert_eq!(ast.program().len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_missing_close_paren_recovers_at_the_next_item() {
    let fixture = Fixture::new("@supermacro(signature(args: expr)\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "expected `)`");
    assert_eq!(ast.program().len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_double_comma_is_rejected_once() {
    let fixture = Fixture::new("@supermacro(signature(args: expr,, fields: field))\nfunc run() {}");
    let ast = fixture.parse();
    assert_eq!(fixture.codes(), ["E1017"]);
    assert_eq!(signature(&ast).entries.len(), 2);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_named_signature_argument_keeps_its_name() {
    let (fixture, ast) = parse_clean("@supermacro(signature(message: str))\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    let args = item.attributes[0].args.as_ref().expect("arguments");
    assert_eq!(signature(&ast).entries.len(), 1);
    assert_eq!(fixture.text(args.span), "(signature(message: str))");
    assert_invariants(&fixture, &ast);
}

#[test]
fn arbitrary_signature_tokens_never_panic() {
    let pool = [
        "signature",
        "(",
        ")",
        ",",
        "args",
        ":",
        "expr",
        "*",
        "?",
        "::",
        "\"x\"",
        "1",
        "@",
        "=",
        "\n",
    ];
    let mut state = 0x9e37_79b9_u32;
    for _ in 0..400 {
        let mut source = String::from("@supermacro(");
        for _ in 0..6 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            source.push_str(pool[(state >> 16) as usize % pool.len()]);
            source.push(' ');
        }
        source.push_str(")\nfunc run() {}");
        let fixture = Fixture::new(&source);
        let ast = fixture.parse();
        assert_invariants(&fixture, &ast);
    }
}
