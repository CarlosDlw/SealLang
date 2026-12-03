//! Nested calls and `@name` values in attribute arguments.
//!
//! The grammar is generic: a plain name may take arguments, and an `@name` is
//! a value inside a call. The tests pin the node shapes and spans, and the
//! recovery rules that keep a malformed list from consuming the declaration.

use seal_ast::{AttributeArg, AttributeValue, AttributeValueKind};

use crate::tests::support::{Fixture, assert_invariants, parse_clean};

/// Returns the first positional value of the first attribute on the first item.
fn first_value(ast: &seal_ast::Ast) -> &AttributeValue {
    let item = ast.item(ast.program().items()[0]);
    let attribute = item.attributes.first().expect("one attribute");
    let args = attribute.args.as_ref().expect("an argument list");
    match &args.args[0] {
        AttributeArg::Positional(value) => value,
        AttributeArg::Named { .. } => panic!("expected a positional argument"),
    }
}

/// Returns the only call argument of the first attribute.
fn only_call(ast: &seal_ast::Ast) -> &seal_ast::AttributeCall {
    first_value(ast).call().expect("a call value")
}

#[test]
fn a_nested_call_is_a_call_value() {
    let (fixture, ast) = parse_clean("@supermacro(capabilities(query, source))\nfunc run() {}");
    let call = only_call(&ast);
    assert_eq!(fixture.symbol(call.name), "capabilities");
    assert_eq!(call.args.len(), 2);
    assert_eq!(fixture.text(call.span), "capabilities(query, source)");
    for (arg, expected) in call.args.iter().zip(["query", "source"]) {
        let AttributeArg::Positional(value) = arg else {
            panic!("expected a positional capability");
        };
        let path = value.path().expect("a path value");
        assert_eq!(fixture.symbol(path.segments[0].name), expected);
    }
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_nested_call_keeps_named_arguments() {
    let (fixture, ast) = parse_clean("@supermacro(budget(steps = 20_000_000))\nfunc run() {}");
    let call = only_call(&ast);
    assert_eq!(fixture.symbol(call.name), "budget");
    let AttributeArg::Named { name, value, .. } = &call.args[0] else {
        panic!("expected a named argument");
    };
    assert_eq!(fixture.symbol(*name), "steps");
    let AttributeValueKind::Literal(seal_ast::Literal::Int { value, .. }) = value.kind else {
        panic!("expected an integer");
    };
    assert_eq!(value, 20_000_000);
    assert_invariants(&fixture, &ast);
}

#[test]
fn an_attribute_name_is_a_value() {
    let (fixture, ast) =
        parse_clean("@supermacro(form = derive, helper(@rename_all, skip))\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    let args = item.attributes[0].args.as_ref().expect("arguments");
    let AttributeArg::Positional(value) = &args.args[1] else {
        panic!("expected the helper call");
    };
    let call = value.call().expect("a call");
    assert_eq!(fixture.symbol(call.name), "helper");
    let AttributeArg::Positional(first) = &call.args[0] else {
        panic!("expected a positional helper");
    };
    let name = first.attribute_name().expect("an `@name` value");
    assert_eq!(fixture.symbol(name.name), "rename_all");
    let AttributeArg::Positional(second) = &call.args[1] else {
        panic!("expected a positional helper");
    };
    assert_eq!(
        fixture.symbol(second.path().unwrap().segments[0].name),
        "skip"
    );
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_call_may_not_be_empty_when_the_spec_forbids_it() {
    // The parser records shapes only; an empty call is valid syntax and the
    // registry decides whether the attribute accepts it.
    let (fixture, ast) = parse_clean("@supermacro(capabilities())\nfunc run() {}");
    let call = only_call(&ast);
    assert_eq!(fixture.symbol(call.name), "capabilities");
    assert!(call.args.is_empty());
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_missing_close_paren_recovers_at_the_next_item() {
    let fixture = Fixture::new("@supermacro(capabilities(query)\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "expected `)`");
    assert_eq!(ast.program().len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_trailing_comma_is_accepted() {
    let (fixture, ast) = parse_clean("@supermacro(helper(skip,))\nfunc run() {}");
    let call = only_call(&ast);
    assert_eq!(call.args.len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_double_comma_is_rejected_once() {
    let fixture = Fixture::new("@supermacro(helper(skip,, rename))\nfunc run() {}");
    let ast = fixture.parse();
    assert_eq!(fixture.codes(), ["E1017"]);
    assert_eq!(ast.program().len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_nested_call_inside_a_nested_call_parses() {
    let (fixture, ast) = parse_clean("@a(b(c(d)))\nfunc run() {}");
    let outer = only_call(&ast);
    assert_eq!(fixture.symbol(outer.name), "b");
    let AttributeArg::Positional(value) = &outer.args[0] else {
        panic!("expected a positional call");
    };
    let inner = value.call().expect("an inner call");
    assert_eq!(fixture.symbol(inner.name), "c");
    assert_eq!(fixture.text(value.span), "c(d)");
    assert_invariants(&fixture, &ast);
}

#[test]
fn an_at_value_without_a_name_is_rejected() {
    let fixture = Fixture::new("@supermacro(helper(@, skip))\nfunc run() {}");
    let ast = fixture.parse();
    fixture.expect("E1017", "expected an attribute name after `@`");
    assert_eq!(ast.program().len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn an_at_value_keeps_its_span() {
    let (fixture, ast) = parse_clean("@supermacro(helper(@rename_all))\nfunc run() {}");
    let call = only_call(&ast);
    let AttributeArg::Positional(value) = &call.args[0] else {
        panic!("expected a positional helper");
    };
    let name = value.attribute_name().expect("an `@name` value");
    assert_eq!(fixture.text(name.span), "@rename_all");
    assert_eq!(fixture.text(name.name_span), "rename_all");
    assert_eq!(fixture.text(value.span), "@rename_all");
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_path_and_a_call_with_one_segment_are_distinct() {
    let (fixture, ast) = parse_clean("@a(Copy, b(c))\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    let args = item.attributes[0].args.as_ref().expect("arguments");
    let AttributeArg::Positional(first) = &args.args[0] else {
        panic!("expected a path");
    };
    assert!(first.path().is_some());
    assert!(first.call().is_none());
    let AttributeArg::Positional(second) = &args.args[1] else {
        panic!("expected a call");
    };
    assert!(second.call().is_some());
    assert!(second.path().is_none());
    assert_invariants(&fixture, &ast);
}

#[test]
fn existing_argument_forms_are_unchanged() {
    let (fixture, ast) =
        parse_clean("@deprecated(since: \"0.2.0\", note: \"use new_api\")\nfunc old_api() {}");
    let item = ast.item(ast.program().items()[0]);
    let args = item.attributes[0].args.as_ref().expect("arguments");
    assert_eq!(args.args.len(), 2);
    for arg in &args.args {
        let AttributeArg::Named { value, .. } = arg else {
            panic!("expected a named argument");
        };
        assert!(matches!(
            value.kind,
            AttributeValueKind::Literal(seal_ast::Literal::Str(_))
        ));
    }
    assert_invariants(&fixture, &ast);
}

#[test]
fn cfg_still_reads_its_expression() {
    let (fixture, ast) = parse_clean("@cfg(test)\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    assert!(item.attributes[0].cfg_expression().is_some());
    assert_invariants(&fixture, &ast);
}

#[test]
fn derive_accepts_one_or_more_paths() {
    let (fixture, ast) = parse_clean("@derive(Clone, core::cmp::Eq)\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    let args = item.attributes[0].args.as_ref().expect("arguments");
    assert_eq!(args.args.len(), 2);
    let AttributeArg::Positional(second) = &args.args[1] else {
        panic!("expected a path");
    };
    let path = second.path().expect("a path");
    assert_eq!(path.segments.len(), 3);
    assert_eq!(fixture.symbol(path.segments[2].name), "Eq");
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_bare_derive_argument_list_parses() {
    // Rejection belongs to the registry, which knows that `@derive` needs a
    // path; the parser only records the empty list.
    let (fixture, ast) = parse_clean("@derive()\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    let args = item.attributes[0].args.as_ref().expect("arguments");
    assert!(args.args.is_empty());
    assert_invariants(&fixture, &ast);
}

#[test]
fn arbitrary_attribute_tokens_never_panic() {
    let pool = [
        "@",
        "(",
        ")",
        ",",
        "@supermacro",
        "capabilities",
        "helper",
        "budget",
        "form",
        "=",
        "query",
        "derive",
        "func",
        "run",
        "{",
        "}",
        "\"x\"",
        "1",
        "::",
        "@rename_all",
        "\n",
    ];
    let mut state = 0x2545_f491_u32;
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
