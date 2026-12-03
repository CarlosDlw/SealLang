//! Declaration attributes and their arguments.

use seal_ast::{AttributeArg, AttributeValueKind, ItemKind, VariantFieldList, Visibility};

use crate::tests::support::{Fixture, assert_invariants, parse_clean};

#[test]
fn a_bare_attribute_precedes_a_function() {
    let (fixture, ast) = parse_clean("@test\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    assert_eq!(item.attributes.len(), 1);
    let attribute = &item.attributes[0];
    assert_eq!(fixture.symbol(attribute.name), "test");
    assert_eq!(fixture.text(attribute.name_span), "test");
    assert_eq!(fixture.text(attribute.span), "@test");
    assert!(attribute.args.is_none());
    assert_invariants(&fixture, &ast);
}

#[test]
fn attributes_keep_source_order_and_attach_to_the_declaration() {
    let (fixture, ast) = parse_clean("@inline\n@cold\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    let names = item
        .attributes
        .iter()
        .map(|attribute| fixture.symbol(attribute.name))
        .collect::<Vec<_>>();
    assert_eq!(names, ["inline", "cold"]);
    assert_invariants(&fixture, &ast);
}

#[test]
fn positional_named_and_trailing_arguments_parse() {
    let (fixture, ast) = parse_clean(
        "@deprecated(since: \"0.2.0\", note: \"use new_api\",)\n\
         @derive(Copy, Clone,)\n\
         func old_api() {}",
    );
    let item = ast.item(ast.program().items()[0]);
    let deprecated = &item.attributes[0];
    let args = deprecated.args.as_ref().expect("arguments are recorded");
    assert_eq!(args.args.len(), 2);
    assert!(matches!(args.args[0], AttributeArg::Named { .. }));
    assert!(matches!(args.args[1], AttributeArg::Named { .. }));

    let derive = &item.attributes[1];
    let args = derive.args.as_ref().expect("arguments are recorded");
    assert_eq!(args.args.len(), 2);
    let AttributeArg::Positional(value) = &args.args[0] else {
        panic!("expected a positional path");
    };
    let AttributeValueKind::Path(path) = &value.kind else {
        panic!("expected a path value");
    };
    assert_eq!(fixture.symbol(path.segments[0].name), "Copy");
    assert_invariants(&fixture, &ast);
}

#[test]
fn attribute_paths_and_literals_keep_their_spans() {
    let (fixture, ast) = parse_clean("@hint(core::marker::Copy, \"note\", 1, true)\nfunc run() {}");
    let attribute = &ast.item(ast.program().items()[0]).attributes[0];
    let args = attribute.args.as_ref().expect("arguments are recorded");
    let AttributeArg::Positional(value) = &args.args[0] else {
        panic!("expected a positional path");
    };
    let AttributeValueKind::Path(path) = &value.kind else {
        panic!("expected a path value");
    };
    assert_eq!(path.segments.len(), 3);
    assert_eq!(fixture.text(path.span), "core::marker::Copy");
    assert_eq!(fixture.text(value.span), "core::marker::Copy");
    assert_eq!(fixture.text(argument_value(&args.args[1]).span), "\"note\"");
    assert_eq!(fixture.text(argument_value(&args.args[2]).span), "1");
    assert_eq!(fixture.text(argument_value(&args.args[3]).span), "true");
    assert_invariants(&fixture, &ast);
}

#[test]
fn attributes_survive_visibility_and_configuration_modifiers() {
    let (fixture, ast) = parse_clean(
        "@test public cfg(test) func canonical() {}\n\
         public @test func interleaved() {}",
    );
    let items = ast.program().items();
    for item in items {
        let item = ast.item(*item);
        assert_eq!(item.attributes.len(), 1);
        assert_eq!(item.modifiers.visibility, Visibility::Public);
    }
    assert!(ast.item(items[0]).modifiers.cfg.is_some());
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_cfg_attribute_parses_the_typed_condition() {
    let (fixture, ast) =
        parse_clean("@cfg(target.os == \"linux\" && feature(\"std\"))\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    assert!(item.modifiers.cfg.is_none());
    let condition = ast
        .item_cfg(ast.program().items()[0])
        .expect("item has a cfg condition");
    assert_eq!(
        fixture.text(ast.cfg_expr(condition).span),
        "target.os == \"linux\" && feature(\"std\")"
    );
    let attribute = &item.attributes[0];
    assert_eq!(fixture.symbol(attribute.name), "cfg");
    assert_eq!(attribute.cfg_expression(), Some(condition));
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_cfg_attribute_and_a_cfg_modifier_are_both_recorded() {
    let (fixture, ast) = parse_clean("@cfg(test) cfg(bench) func run() {}");
    let item = ast.item(ast.program().items()[0]);
    assert!(item.modifiers.cfg.is_some());
    assert!(item.attributes[0].cfg_expression().is_some());
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_cfg_attribute_reports_malformed_conditions() {
    let fixture = Fixture::new("@cfg(unknown) func run() {}");
    let ast = fixture.parse();
    assert_invariants(&fixture, &ast);
    fixture.expect("E2084", "unknown configuration key `unknown`");
}

fn argument_value(argument: &AttributeArg) -> &seal_ast::AttributeValue {
    match argument {
        AttributeArg::Positional(value) => value,
        AttributeArg::Named { value, .. } => value,
    }
}

#[test]
fn every_declaration_form_accepts_attributes() {
    let (fixture, ast) = parse_clean(
        "@test module nested;\n\
         @test use root::nested;\n\
         @test struct S { @test value: i32 }\n\
         @test union U { @test value: i32 }\n\
         @test enum E {\n\
             @test Unit,\n\
             @test Tuple(i32),\n\
             @test Named { @test value: i32 },\n\
         }\n\
         @test impl S { @test func method(value: i32) {} }\n\
         @test trait T { @test func method(value: i32); }\n\
         @test extern \"c\" { @test func external(); @test static VALUE: i32; }\n\
         @test const VALUE: i32 = 0;\n\
         @test static GLOBAL: i32 = 0;\n\
         @test type Alias = i32;\n\
         @test extern type Opaque;",
    );
    let items = ast.program().items();
    assert_eq!(items.len(), 12);
    for item in items {
        assert_eq!(
            ast.item(*item).attributes.len(),
            1,
            "item {:?} carries one attribute",
            ast.item(*item).kind
        );
    }

    let ItemKind::Struct(declaration) = &ast.item(items[2]).kind else {
        panic!("expected a struct");
    };
    assert_eq!(ast.field(declaration.fields[0]).attributes.len(), 1);

    let ItemKind::Union(declaration) = &ast.item(items[3]).kind else {
        panic!("expected a union");
    };
    assert_eq!(ast.field(declaration.fields[0]).attributes.len(), 1);

    let ItemKind::Enum(declaration) = &ast.item(items[4]).kind else {
        panic!("expected an enum");
    };
    assert_eq!(ast.variant(declaration.variants[0]).attributes.len(), 1);
    let VariantFieldList::Named(fields) = &ast.variant(declaration.variants[2]).fields else {
        panic!("expected named fields");
    };
    assert_eq!(ast.field(fields[0]).attributes.len(), 1);

    let ItemKind::Impl(declaration) = &ast.item(items[5]).kind else {
        panic!("expected an impl");
    };
    assert_eq!(ast.item(declaration.functions[0]).attributes.len(), 1);
    let ItemKind::Trait(declaration) = &ast.item(items[6]).kind else {
        panic!("expected a trait");
    };
    assert_eq!(ast.item(declaration.methods[0]).attributes.len(), 1);
    let ItemKind::ExternBlock(declaration) = &ast.item(items[7]).kind else {
        panic!("expected an extern block");
    };
    assert_eq!(ast.item(declaration.items[0]).attributes.len(), 1);
    assert_eq!(ast.item(declaration.items[1]).attributes.len(), 1);
    assert_invariants(&fixture, &ast);
}

#[test]
fn docs_and_attributes_share_the_declaration_prefix() {
    let (fixture, ast) = parse_clean("/// Documentation.\n@test\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    assert_eq!(item.attributes.len(), 1);
    assert_eq!(
        fixture.text(item.docs.expect("the doc comment is attached")),
        "/// Documentation."
    );
    assert_invariants(&fixture, &ast);
}

#[test]
fn paths_and_integer_arguments_keep_their_kind() {
    let (fixture, ast) = parse_clean("@inline(always)\n@align(8)\nfunc run() {}");
    let attributes = &ast.item(ast.program().items()[0]).attributes;
    let inline = attributes[0].args.as_ref().expect("inline arguments");
    let AttributeArg::Positional(value) = &inline.args[0] else {
        panic!("expected a positional path");
    };
    assert!(matches!(value.kind, AttributeValueKind::Path(_)));
    assert_eq!(fixture.text(value.span), "always");
    let align = attributes[1].args.as_ref().expect("align arguments");
    let AttributeArg::Positional(value) = &align.args[0] else {
        panic!("expected a positional integer");
    };
    assert!(matches!(
        value.kind,
        AttributeValueKind::Literal(seal_ast::Literal::Int { .. })
    ));
    assert_eq!(fixture.text(value.span), "8");
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_doc_comment_after_an_attribute_is_not_attached() {
    let (fixture, ast) = parse_clean("@test\n/// Later documentation.\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    assert_eq!(item.attributes.len(), 1);
    assert!(item.docs.is_none());
    assert_invariants(&fixture, &ast);
}

#[test]
fn the_legacy_test_word_normalizes_to_the_same_attribute() {
    for source in ["@test\nfunc run() {}", "test func run() {}"] {
        let (fixture, ast) = parse_clean(source);
        let item = ast.item(ast.program().items()[0]);
        assert_eq!(item.attributes.len(), 1, "source: {source}");
        let attribute = &item.attributes[0];
        assert_eq!(fixture.symbol(attribute.name), "test");
        assert!(attribute.args.is_none());
        assert_eq!(
            fixture.text(attribute.span),
            if source.starts_with('@') {
                "@test"
            } else {
                "test"
            }
        );
        assert!(item.modifiers.is_empty());
        assert_invariants(&fixture, &ast);
    }
}

#[test]
fn legacy_and_attribute_test_forms_are_both_recorded() {
    let (fixture, ast) = parse_clean("test\n@test\nfunc run() {}");
    let item = ast.item(ast.program().items()[0]);
    let names = item
        .attributes
        .iter()
        .map(|attribute| fixture.symbol(attribute.name))
        .collect::<Vec<_>>();
    assert_eq!(names, ["test", "test"]);
    assert_invariants(&fixture, &ast);
}

#[test]
fn test_is_usable_as_a_function_name() {
    let (fixture, ast) = parse_clean("func test() -> i32 { 0 }");
    let item = ast.item(ast.program().items()[0]);
    let ItemKind::Func(function) = &item.kind else {
        panic!("expected a function");
    };
    assert_eq!(fixture.symbol(function.name), "test");
    assert!(item.attributes.is_empty());
    assert_invariants(&fixture, &ast);
}

#[test]
fn test_remains_an_identifier_in_expression_and_pattern_positions() {
    let (fixture, ast) = parse_clean(
        "func run(value: i32) -> i32 {\n\
             let test = value;\n\
             match value {\n\
                 test @ 1 => test,\n\
                 _ => test,\n\
             }\n\
         }",
    );
    assert_invariants(&fixture, &ast);
}

#[test]
fn malformed_attributes_report_e1017_and_keep_the_declaration() {
    for source in [
        "@ func run() {}",
        "@test( func run() {}",
        "@derive(Copy Clone) func run() {}",
        "@hint(core::cmp::Eq(1)) func run() {}",
        "@hint(1.5) func run() {}",
        "@hint(-1) func run() {}",
        "@hint('x') func run() {}",
        "@hint(c\"x\") func run() {}",
    ] {
        let fixture = Fixture::new(source);
        let ast = fixture.parse();
        fixture.expect("E1017", "attribute");
        assert_eq!(
            ast.program().len(),
            1,
            "the declaration after a malformed attribute is kept: {source}"
        );
        assert_eq!(fixture.codes(), ["E1017"], "source: {source}");
        assert_invariants(&fixture, &ast);
    }
}

#[test]
fn a_missing_attribute_name_does_not_consume_the_declaration() {
    let fixture = Fixture::new("@ func run() {}\nfunc after() {}");
    let ast = fixture.parse();
    assert_eq!(ast.program().len(), 2);
    fixture.expect("E1017", "attribute name");
    assert_invariants(&fixture, &ast);
}

#[test]
fn attribute_arguments_recover_at_the_next_declaration() {
    let fixture = Fixture::new("@hint(\nfunc run() {}\n@test\nfunc after() {}");
    let ast = fixture.parse();
    assert_eq!(ast.program().len(), 2);
    fixture.expect("E1017", "expected `)`");
    assert_invariants(&fixture, &ast);
}
