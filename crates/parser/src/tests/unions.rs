//! Union declarations, literals, and patterns.

use seal_ast::{ExprKind, ItemKind, Literal, PatternKind, PrimitiveType, TypeKind, Visibility};

use crate::tests::support::{Fixture, assert_invariants, parse_clean};

fn union(ast: &seal_ast::Ast, index: usize) -> &seal_ast::UnionDecl {
    let item = ast.item(ast.program().items()[index]);
    match &item.kind {
        ItemKind::Union(declaration) => declaration,
        other => panic!("item {index} is not a union: {other:?}"),
    }
}

#[test]
fn union_declarations_keep_fields_in_source_order() {
    let (fixture, ast) = parse_clean("union Value { integer: i32, float: f32, } func main() {}");
    let declaration = union(&ast, 0);
    assert_eq!(fixture.symbol(declaration.name), "Value");
    assert_eq!(fixture.text(declaration.name_span), "Value");
    assert_eq!(declaration.fields.len(), 2);

    let integer = ast.field(declaration.fields[0]);
    assert_eq!(fixture.symbol(integer.name), "integer");
    assert!(matches!(
        ast.ty(integer.ty).kind,
        TypeKind::Primitive(PrimitiveType::I32)
    ));

    let float = ast.field(declaration.fields[1]);
    assert_eq!(fixture.symbol(float.name), "float");
    assert!(matches!(
        ast.ty(float.ty).kind,
        TypeKind::Primitive(PrimitiveType::F32)
    ));
    assert_invariants(&fixture, &ast);
}

#[test]
fn union_fields_accept_compound_types_and_named_types() {
    let (fixture, ast) = parse_clean(
        "struct Header { tag: u32 }\n\
         union Payload { bytes: [u8; 8], pair: (u32, f32), header: Header, }",
    );
    let declaration = union(&ast, 1);
    assert_eq!(declaration.fields.len(), 3);
    let bytes = ast.field(declaration.fields[0]);
    assert!(matches!(ast.ty(bytes.ty).kind, TypeKind::Array { .. }));
    let pair = ast.field(declaration.fields[1]);
    assert!(matches!(ast.ty(pair.ty).kind, TypeKind::Tuple(_)));
    let header = ast.field(declaration.fields[2]);
    match &ast.ty(header.ty).kind {
        TypeKind::Path(path) => assert_eq!(fixture.symbol(path.name), "Header"),
        other => panic!("expected a named field type, got {other:?}"),
    }
    assert_invariants(&fixture, &ast);
}

#[test]
fn generic_union_parameters_and_where_clauses_are_recorded() {
    let (fixture, ast) =
        parse_clean("union Slot<T: Copy> where T: Copy { value: T } func main() {}");
    let declaration = union(&ast, 0);
    assert_eq!(declaration.generics.params.len(), 1);
    let parameter = ast.generic_param(declaration.generics.params[0]);
    assert_eq!(fixture.symbol(parameter.name), "T");
    assert_eq!(declaration.where_clause.predicates.len(), 1);

    let value = ast.field(declaration.fields[0]);
    match &ast.ty(value.ty).kind {
        TypeKind::Path(path) => assert_eq!(fixture.symbol(path.name), "T"),
        other => panic!("expected the type parameter, got {other:?}"),
    }
    assert_invariants(&fixture, &ast);
}

#[test]
fn visibility_docs_cfg_and_deprecation_attach_to_unions() {
    let (fixture, ast) = parse_clean(
        "/// A tagged payload.\n\
         public cfg(target.os == \"linux\") deprecated(since: \"0.2.0\")\n\
         union Value {\n\
           /// The integer view.\n\
           integer: u32,\n\
           private float: f32,\n\
         }",
    );
    let item = ast.item(ast.program().items()[0]);
    assert_eq!(item.modifiers.visibility, Visibility::Public);
    assert!(item.modifiers.has_visibility);
    assert!(item.modifiers.cfg.is_some());
    assert!(item.modifiers.deprecated.is_some());

    let declaration = union(&ast, 0);
    let integer = ast.field(declaration.fields[0]);
    assert!(integer.docs.is_some());
    let float = ast.field(declaration.fields[1]);
    assert_eq!(float.visibility, Visibility::Private);
    assert_invariants(&fixture, &ast);
}

#[test]
fn an_empty_union_body_parses() {
    let (fixture, ast) = parse_clean("union Empty {} func main() {}");
    let declaration = union(&ast, 0);
    assert!(declaration.fields.is_empty());
    assert_invariants(&fixture, &ast);
}

#[test]
fn duplicate_field_names_parse_and_are_left_to_lowering() {
    let (fixture, ast) = parse_clean("union Dup { a: u32, a: f32 } func main() {}");
    let declaration = union(&ast, 0);
    assert_eq!(declaration.fields.len(), 2);
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_tuple_form_union_is_rejected() {
    let fixture = Fixture::new("union Tuple(u32, f32); func main() {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `{` after the union name");
    assert_invariants(&fixture, &ast);
}

#[test]
fn extern_union_is_rejected_and_the_next_item_survives() {
    let fixture = Fixture::new("extern union Native { value: u32 }\nfunc main() {}");
    let ast = fixture.parse();
    fixture.expect("E1015", "`extern union` is not a native union declaration");
    assert_invariants(&fixture, &ast);
    // The rejected declaration becomes an error item and the following item is
    // still parsed, so one mistake does not erase the rest of the file.
    assert_eq!(ast.program().len(), 2);
    assert!(matches!(
        ast.item(ast.program().items()[0]).kind,
        ItemKind::Error
    ));
    assert!(matches!(
        ast.item(ast.program().items()[1]).kind,
        ItemKind::Func(_)
    ));
}

#[test]
fn unsafe_union_is_rejected_and_the_declaration_survives() {
    let fixture = Fixture::new("unsafe union Odd { value: u32 } func main() {}");
    let ast = fixture.parse();
    fixture.expect("E3071", "`unsafe` applies only to functions");
    assert_invariants(&fixture, &ast);
    assert!(matches!(
        ast.item(ast.program().items()[0]).kind,
        ItemKind::Union(_)
    ));
}

#[test]
fn a_missing_comma_between_fields_is_reported() {
    let fixture = Fixture::new("union Value { integer: u32 float: f32 } func main() {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "between fields");
    assert_invariants(&fixture, &ast);
}

#[test]
fn an_unclosed_union_is_reported() {
    let fixture = Fixture::new("union Value { integer: u32");
    let ast = fixture.parse();
    fixture.expect("E1002", "`}` to close the union");
    assert_invariants(&fixture, &ast);
}

#[test]
fn a_mistake_inside_a_union_recovers_at_the_next_field() {
    let fixture = Fixture::new("union Value { integer u32, float: f32 } func main() {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `:` after the field name");
    assert_invariants(&fixture, &ast);
    let declaration = union(&ast, 0);
    assert_eq!(declaration.fields.len(), 2);
}

#[test]
fn union_is_an_ordinary_identifier_outside_item_position() {
    let (fixture, ast) = parse_clean(
        "union Value { integer: u32 }\n\
         func union() -> u32 { let union = 1u32; union }",
    );
    assert!(matches!(
        ast.item(ast.program().items()[0]).kind,
        ItemKind::Union(_)
    ));
    let function = second_function(&ast);
    assert_eq!(fixture.symbol(function.name), "union");
    assert_invariants(&fixture, &ast);
}

fn second_function(ast: &seal_ast::Ast) -> &seal_ast::FnDecl {
    match &ast.item(ast.program().items()[1]).kind {
        ItemKind::Func(declaration) => declaration,
        other => panic!("expected a function, got {other:?}"),
    }
}

#[test]
fn union_literals_name_their_field_and_checking_is_left_to_lowering() {
    let (fixture, ast) = parse_clean(
        "union Value { integer: u32 }\n\
         func main() -> Value { Value { integer: 7u32 } }",
    );
    let function = second_function(&ast);
    let body = ast.block(function.body.expect("the function under test has a body"));
    let ExprKind::Struct { name, fields, .. } = &ast.expr(body.tail.expect("tail expression")).kind
    else {
        panic!("expected a struct literal");
    };
    assert_eq!(fixture.symbol(*name), "Value");
    assert_eq!(fields.len(), 1);
    let value = fields[0].value;
    assert!(matches!(
        ast.expr(value).kind,
        ExprKind::Lit(Literal::Int { .. })
    ));
    assert_invariants(&fixture, &ast);
}

#[test]
fn union_literals_accept_shorthand_field_initializers() {
    let (fixture, ast) = parse_clean(
        "union Value { integer: u32 }\n\
         func main(integer: u32) -> Value { Value { integer } }",
    );
    let function = second_function(&ast);
    let body = ast.block(function.body.expect("the function under test has a body"));
    let ExprKind::Struct { fields, .. } = &ast.expr(body.tail.expect("tail expression")).kind
    else {
        panic!("expected a struct literal");
    };
    assert_eq!(fields.len(), 1);
    assert_eq!(fixture.symbol(fields[0].name), "integer");
    assert_eq!(fixture.text(fields[0].span), "integer");
    let value = ast.expr(fields[0].value);
    assert_eq!(value.span, fields[0].name_span);
    assert!(matches!(value.kind, ExprKind::Path { args: None, .. }));
    assert_invariants(&fixture, &ast);
}

#[test]
fn union_patterns_parse_as_struct_patterns() {
    let (fixture, ast) = parse_clean(
        "union Value { integer: u32 }\n\
         func main(value: Value) -> u32 { match value { Value { integer } => integer } }",
    );
    let function = second_function(&ast);
    let body = ast.block(function.body.expect("the function under test has a body"));
    let ExprKind::Match { arms, .. } = &ast.expr(body.tail.expect("tail expression")).kind else {
        panic!("expected a match expression");
    };
    assert_eq!(arms.len(), 1);
    let PatternKind::Struct {
        name,
        fields,
        has_rest,
        ..
    } = &ast.pattern(arms[0].pattern).kind
    else {
        panic!("expected a struct pattern");
    };
    assert_eq!(fixture.symbol(*name), "Value");
    assert!(!has_rest);
    assert_eq!(fields.len(), 1);
    assert_eq!(fixture.symbol(fields[0].name), "integer");
    assert_invariants(&fixture, &ast);
}
