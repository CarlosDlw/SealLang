//! Macro definitions: item shape, kinds, rules, recovery, and modifiers.

use seal_ast::{ItemKind, MacroKind};
use seal_symbol::SyntaxContextId;

use crate::tests::support::{Fixture, assert_invariants, parse_clean};

/// Returns the macro declaration of the first item.
fn declaration(ast: &seal_ast::Ast) -> &seal_ast::MacroDecl {
    let item = ast.item(ast.program().items()[0]);
    match &item.kind {
        ItemKind::Macro(declaration) => declaration,
        other => panic!("expected a macro declaration, got {other:?}"),
    }
}

/// Parses a definition and returns its declaration.
fn parse_definition(source: &str) -> (Fixture, seal_ast::Ast) {
    parse_clean(source)
}

#[test]
fn an_expr_macro_parses() {
    let (fixture, ast) =
        parse_definition("macro double -> expr { ($value:expr) => $value + $value; }");
    let declaration = declaration(&ast);
    assert_eq!(fixture.symbol(declaration.name), "double");
    assert_eq!(declaration.kind, MacroKind::Expr);
    assert_eq!(declaration.rules.len(), 1);
    let rule = &declaration.rules[0];
    assert!(rule.matcher.is_group(), "the matcher is one group");
    assert_eq!(
        rule.template.len(),
        5,
        "the template keeps the raw `$value + $value` tokens"
    );
}

#[test]
fn a_ty_macro_parses() {
    let (fixture, ast) = parse_definition("macro pair -> ty { ($ty:ty) => ($ty, $ty); }");
    let declaration = declaration(&ast);
    assert_eq!(fixture.symbol(declaration.name), "pair");
    assert_eq!(declaration.kind, MacroKind::Ty);
}

#[test]
fn a_pat_macro_parses() {
    let (fixture, ast) = parse_definition("macro both -> pat { ($pat:pat) => ($pat, $pat); }");
    let declaration = declaration(&ast);
    assert_eq!(fixture.symbol(declaration.name), "both");
    assert_eq!(declaration.kind, MacroKind::Pat);
}

#[test]
fn a_stmt_macro_parses() {
    let (fixture, ast) = parse_definition(
        "macro bind -> stmt { ($name:ident, $value:expr) => { let $name = $value; } }",
    );
    let declaration = declaration(&ast);
    assert_eq!(fixture.symbol(declaration.name), "bind");
    assert_eq!(declaration.kind, MacroKind::Stmt);
    assert_eq!(
        declaration.rules[0].template.len(),
        1,
        "a statement template is one braced group"
    );
}

#[test]
fn an_item_macro_parses() {
    let (fixture, ast) =
        parse_definition("macro constant -> item { ($name:ident) => { const $name: i32 = 0; } }");
    let declaration = declaration(&ast);
    assert_eq!(fixture.symbol(declaration.name), "constant");
    assert_eq!(declaration.kind, MacroKind::Item);
    assert!(declaration.rules[0].template[0].is_group());
}

#[test]
fn a_definition_has_one_or_more_rules() {
    let (_, ast) = parse_definition("macro pick -> expr { () => 0; ($value:expr) => $value; }");
    let declaration = declaration(&ast);
    assert_eq!(declaration.rules.len(), 2, "rules keep source order");
    let first = declaration.rules[0].span;
    let second = declaration.rules[1].span;
    assert!(
        first.lo() <= second.lo(),
        "the first rule starts before the second"
    );
}

#[test]
fn every_macro_name_carries_its_token_context() {
    let (_, ast) = parse_definition("macro answer -> expr { () => 42; }");
    let declaration = declaration(&ast);
    assert_eq!(declaration.name_ctx, SyntaxContextId::ROOT);
}

#[test]
fn a_definition_with_no_rules_is_e2200() {
    let fixture = Fixture::new("macro empty -> expr { }");
    let _ = fixture.parse();
    fixture.expect("E2200", "at least one rule");
}

#[test]
fn a_macro_definition_inside_an_impl_is_rejected() {
    let fixture = Fixture::new("struct S { v: i32 } impl S { macro m -> expr { () => 0; } }");
    let _ = fixture.parse();
    fixture.expect("E1001", "expected");
}

#[test]
fn a_macro_definition_inside_a_trait_is_rejected() {
    let fixture = Fixture::new("trait T { macro m -> expr { () => 0; } }");
    let _ = fixture.parse();
    fixture.expect("E1001", "expected");
}

#[test]
fn a_macro_definition_inside_an_extern_block_is_rejected() {
    let fixture = Fixture::new("extern \"c\" { macro m -> expr { () => 0; } }");
    let _ = fixture.parse();
    fixture.expect("E3081", "only contains declarations");
}

#[test]
fn a_macro_definition_inside_a_block_is_rejected() {
    let fixture = Fixture::new("func f() { macro m -> expr { () => 0; } }");
    let _ = fixture.parse();
    fixture.expect("E1001", "expected");
}

#[test]
fn the_final_rule_semicolon_is_optional() {
    let (_, ast) = parse_definition("macro id -> expr { ($value:expr) => $value }");
    assert_eq!(declaration(&ast).rules.len(), 1);
}

#[test]
fn rules_are_separated_by_semicolons() {
    let (_, ast) = parse_definition("macro m -> expr { () => 0; () => 1; }");
    assert_eq!(declaration(&ast).rules.len(), 2);
}

#[test]
fn the_matcher_group_is_mandatory() {
    let fixture = Fixture::new("macro m -> expr { $value:expr => $value; }");
    let _ = fixture.parse();
    fixture.expect("E2200", "matcher group");
}

#[test]
fn a_macro_definition_cannot_have_generic_parameters() {
    let fixture = Fixture::new("macro m<T> -> expr { () => 0; }");
    let _ = fixture.parse();
    fixture.expect("E2200", "generic parameters");
}

#[test]
fn a_missing_arrow_is_e2200() {
    let fixture = Fixture::new("macro m expr { () => 0; }");
    let _ = fixture.parse();
    fixture.expect("E2200", "output kind");
}

#[test]
fn an_unknown_kind_is_e2201() {
    let fixture = Fixture::new("macro m -> value { () => 0; }");
    let _ = fixture.parse();
    fixture.expect("E2201", "not a macro output kind");
}

#[test]
fn a_missing_rule_semicolon_recovers_at_the_next_rule() {
    let fixture = Fixture::new("macro m -> expr { () => 0 () => 1; }");
    let _ = fixture.parse();
    fixture.expect("E2200", "must end with `;`");
}

#[test]
fn a_missing_closing_brace_recovers_at_eof() {
    let fixture = Fixture::new("macro m -> expr { () => 0;");
    let _ = fixture.parse();
    assert!(
        fixture.codes().is_empty(),
        "an unterminated rule block is reported by the fragment end check, not duplicated"
    );
}

#[test]
fn macro_remains_a_legal_identifier() {
    let fixture = Fixture::new("func f(macro: i32) -> i32 { let macro = macro; macro }");
    let ast = fixture.parse();
    fixture.assert_clean();
    assert_invariants(&fixture, &ast);
}

#[test]
fn func_macro_still_parses_as_a_function() {
    let (fixture, ast) = parse_clean("func macro() -> i32 { 0 }");
    let item = ast.item(ast.program().items()[0]);
    assert!(matches!(item.kind, ItemKind::Func(_)));
    assert!(fixture.codes().is_empty());
}

#[test]
fn a_struct_named_macro_still_parses() {
    let (_, ast) = parse_clean("struct macro { value: i32 }");
    let item = ast.item(ast.program().items()[0]);
    assert!(matches!(item.kind, ItemKind::Struct(_)));
}

#[test]
fn visibility_on_a_definition_is_parsed() {
    let fixture = Fixture::new("public macro m -> expr { () => 0; }");
    let ast = fixture.parse();
    fixture.assert_clean();
    let item = ast.item(ast.program().items()[0]);
    assert!(item.modifiers.has_visibility);
    assert!(matches!(item.kind, ItemKind::Macro(_)));
}

#[test]
fn cfg_on_a_definition_is_parsed() {
    let fixture = Fixture::new("@cfg(feature(\"macros\")) macro m -> expr { () => 0; }");
    let ast = fixture.parse();
    fixture.assert_clean();
    let item = ast.item(ast.program().items()[0]);
    assert_eq!(item.attributes.len(), 1);
}

#[test]
fn deprecated_on_a_definition_is_parsed() {
    let fixture = Fixture::new("@deprecated(since: \"0.1.0\") macro m -> expr { () => 0; }");
    let ast = fixture.parse();
    fixture.assert_clean();
    let item = ast.item(ast.program().items()[0]);
    assert_eq!(item.attributes.len(), 1);
}

#[test]
fn test_on_a_definition_is_parsed_then_e2120() {
    // The parser keeps the attribute; rejecting it as inapplicable to a macro
    // is attribute lowering's job, because that is where every target is known.
    let fixture = Fixture::new("@test macro m -> expr { () => 0; }");
    let ast = fixture.parse();
    fixture.assert_clean();
    let item = ast.item(ast.program().items()[0]);
    assert_eq!(item.attributes.len(), 1);
}

#[test]
fn unsafe_on_a_definition_is_e2079() {
    let fixture = Fixture::new("unsafe macro m -> expr { () => 0; }");
    let _ = fixture.parse();
    fixture.expect("E2079", "cannot be `unsafe`");
}

#[test]
fn const_on_a_definition_is_e2079() {
    let fixture = Fixture::new("const macro m -> expr { () => 0; }");
    let _ = fixture.parse();
    fixture.expect("E2079", "cannot be `const`");
}

#[test]
fn export_on_a_definition_is_e2079() {
    let fixture = Fixture::new("export \"c\" macro m -> expr { () => 0; }");
    let _ = fixture.parse();
    fixture.expect("E2079", "cannot be exported");
}

#[test]
fn the_template_of_an_expr_macro_is_one_expression() {
    let fixture = Fixture::new("macro m -> expr { () => 1 + ; }");
    let _ = fixture.parse();
    assert!(
        !fixture.codes().is_empty(),
        "a template that is not one expression is diagnosed at the definition"
    );
}

#[test]
fn the_template_of_a_stmt_macro_is_a_braced_list() {
    let fixture = Fixture::new("macro m -> stmt { () => let value = 0; }");
    let _ = fixture.parse();
    fixture.expect("E2200", "braced list");
}

#[test]
fn the_template_of_an_item_macro_is_a_braced_list() {
    let fixture = Fixture::new("macro m -> item { () => const VALUE: i32 = 0; }");
    let _ = fixture.parse();
    fixture.expect("E2200", "braced list");
}

#[test]
fn a_repeated_body_that_spells_a_whole_construct_is_validated_once() {
    // The repetition's body is what the output grammar sees, so a body that
    // spells a whole field declaration must be validated as a field, not as its
    // first hole alone.
    let fixture = Fixture::new(
        "macro record -> item { ($name:ident, $($field:ident: $ty:ty),*) => { \
         struct `$name` { $(`$field`: $ty,)* } } }",
    );
    let _ = fixture.parse();
    fixture.assert_clean();
}

#[test]
fn a_leading_separator_is_not_part_of_the_repeated_body() {
    // `$(, $item:expr)*` separates elements the same way `$($item:expr),*`
    // does, so the comma is repetition syntax and not the first node of the
    // body the output grammar sees.
    let fixture = Fixture::new("macro list -> expr { ($(, $item:expr)*) => [$($item),*] }");
    let _ = fixture.parse();
    fixture.assert_clean();
}

#[test]
fn a_definition_keeps_its_docs() {
    let fixture = Fixture::new(
        "/// Doubles a value.\nmacro double -> expr { ($value:expr) => $value + $value; }",
    );
    let ast = fixture.parse();
    fixture.assert_clean();
    let item = ast.item(ast.program().items()[0]);
    let docs = item.docs.expect("the definition keeps its doc comment");
    assert_eq!(fixture.text(docs), "/// Doubles a value.");
}
