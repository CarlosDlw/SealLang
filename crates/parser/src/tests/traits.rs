//! Trait declarations and `impl Trait for Type` blocks.

use seal_ast::{ItemKind, TypeKind};

use super::support::{Fixture, parse_clean};

#[test]
fn a_trait_records_associated_types_alongside_methods() {
    let (fixture, ast) = parse_clean(
        "trait Container { \
             type Item; \
             type Index: Copy; \
             func first(self: *Self) -> Self::Item; \
         }",
    );
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(declaration.assoc_types.len(), 2);
    assert_eq!(declaration.methods.len(), 1);
    let ItemKind::AssocTypeDecl(item) = &ast.item(declaration.assoc_types[0]).kind else {
        panic!("expected an associated type declaration");
    };
    assert_eq!(fixture.symbol(item.name), "Item");
    assert!(item.bounds.is_empty());
    assert!(item.default.is_none());
    let ItemKind::AssocTypeDecl(index) = &ast.item(declaration.assoc_types[1]).kind else {
        panic!("expected an associated type declaration");
    };
    assert_eq!(fixture.symbol(index.name), "Index");
    assert_eq!(index.bounds.len(), 1);
}

#[test]
fn a_generic_associated_type_is_rejected_and_recovered() {
    let fixture = Fixture::new("trait Container { type Item<T>; func first(self: *Self) -> i32; }");
    let _ = fixture.parse();
    fixture.expect("E3123", "generic associated type is not supported");
}

#[test]
fn an_associated_type_without_a_semicolon_recovers_at_the_next_item() {
    let fixture = Fixture::new("trait Container { type Item func first(self: *Self) -> i32; }");
    let ast = fixture.parse();
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(declaration.assoc_types.len(), 1);
    assert_eq!(declaration.methods.len(), 1);
    assert!(
        fixture.codes().contains(&"E1002".to_owned()),
        "the missing `;` is reported: {:?}",
        fixture.codes()
    );
}

#[test]
fn traits_group_signatures_and_reify_self() {
    let (fixture, ast) = parse_clean(
        "struct Circle { radius: i32 } \
         trait Shape { \
             func area(self: *Self) -> i32; \
             func make() -> Self; \
         }",
    );

    assert_eq!(ast.program().len(), 2);
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(fixture.symbol(declaration.name), "Shape");
    assert_eq!(declaration.methods.len(), 2);

    let ItemKind::TraitMethod(area) = &ast.item(declaration.methods[0]).kind else {
        panic!("expected a trait method");
    };
    assert_eq!(fixture.symbol(area.name), "area");
    assert!(area.body.is_none());
    assert_eq!(area.params.len(), 1);
    let receiver = ast.param(area.params[0]);
    assert_eq!(
        fixture.symbol(
            ast.param_binding(area.params[0])
                .expect("the receiver is a simple binding")
                .name
        ),
        "self"
    );
    let TypeKind::Pointer {
        pointee, mutable, ..
    } = ast.ty(receiver.ty).kind
    else {
        panic!("expected a pointer receiver");
    };
    assert!(!mutable);
    assert!(matches!(ast.ty(pointee).kind, TypeKind::Path { .. }));

    let ItemKind::TraitMethod(make) = &ast.item(declaration.methods[1]).kind else {
        panic!("expected a trait method");
    };
    assert!(make.params.is_empty());
    assert!(make.ret.is_some());
    assert!(make.body.is_none());
}

#[test]
fn impl_blocks_record_the_trait_they_implement() {
    let (fixture, ast) = parse_clean(
        "struct Circle { radius: i32 } \
         trait Shape { func area(self: *Self) -> i32; } \
         impl Shape for Circle { func area(self: *Circle) -> i32 { (*self).radius } }",
    );

    assert_eq!(ast.program().len(), 3);
    let ItemKind::Impl(declaration) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected an impl item");
    };
    let trait_ref = declaration
        .trait_ref
        .as_ref()
        .expect("the impl names a trait");
    assert_eq!(fixture.symbol(trait_ref.name), "Shape");
    let TypeKind::Path(self_path) = &ast.ty(declaration.self_ty).kind else {
        panic!("expected a named impl target");
    };
    assert_eq!(fixture.symbol(self_path.name), "Circle");
    assert_eq!(declaration.functions.len(), 1);
}

#[test]
fn inherent_impls_have_no_trait() {
    let (_, ast) = parse_clean(
        "struct Point { x: i32 } impl Point { func get(self: *Point) -> i32 { (*self).x } }",
    );
    let ItemKind::Impl(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected an impl item");
    };
    assert!(declaration.trait_ref.is_none());
}

#[test]
fn a_trait_method_may_declare_a_default_body() {
    let (fixture, ast) =
        parse_clean("trait Shape { func area(self: *Self) -> i32 { 0 } func name() -> i32; }");
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(declaration.methods.len(), 2);

    let ItemKind::TraitMethod(area) = &ast.item(declaration.methods[0]).kind else {
        panic!("expected a trait method");
    };
    assert_eq!(fixture.symbol(area.name), "area");
    let body = area.body.expect("area declares a default body");
    let block = ast.block(body);
    assert!(block.statements.is_empty());
    assert!(block.tail.is_some());

    let ItemKind::TraitMethod(name) = &ast.item(declaration.methods[1]).kind else {
        panic!("expected a trait method");
    };
    assert!(name.body.is_none());
}

#[test]
fn a_default_body_keeps_control_flow_and_the_next_method() {
    let (_, ast) = parse_clean(
        "trait Shape { \
             func area(self: *Self) -> i32 { \
                 let base = 1; \
                 if base { 2 } else { 3 } \
             } \
             func name() -> i32; \
         }",
    );
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(declaration.methods.len(), 2);
    let ItemKind::TraitMethod(area) = &ast.item(declaration.methods[0]).kind else {
        panic!("expected a trait method");
    };
    let body = area.body.expect("area declares a default body");
    assert_eq!(ast.block(body).statements.len(), 1);
    assert!(ast.block(body).tail.is_some());
    let ItemKind::TraitMethod(name) = &ast.item(declaration.methods[1]).kind else {
        panic!("expected a trait method");
    };
    assert!(name.body.is_none());
}

#[test]
fn a_default_body_follows_a_where_clause() {
    let (_, ast) =
        parse_clean("trait Shape { func value<T>(self: *Self) -> T where T: Copy { 0 } }");
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    let ItemKind::TraitMethod(value) = &ast.item(declaration.methods[0]).kind else {
        panic!("expected a trait method");
    };
    assert!(value.body.is_some());
}

#[test]
fn a_trait_method_signature_ends_with_a_semicolon_or_body() {
    let fixture = Fixture::new("trait Shape { func area(self: *Self) -> i32 }");
    let _ = fixture.parse();
    fixture.expect(
        "E1002",
        "expected `;` or a default body after the trait method signature",
    );
}

#[test]
fn an_orphan_body_after_a_signature_is_recovered() {
    let fixture =
        Fixture::new("trait Shape { func area(self: *Self) -> i32; { 0 } func name() -> i32; }");
    let ast = fixture.parse();
    fixture.expect("E1001", "expected `func` in the trait");
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(declaration.methods.len(), 2);
    let ItemKind::TraitMethod(area) = &ast.item(declaration.methods[0]).kind else {
        panic!("expected a trait method");
    };
    assert!(area.body.is_none());
    let ItemKind::TraitMethod(name) = &ast.item(declaration.methods[1]).kind else {
        panic!("expected a trait method");
    };
    assert!(name.body.is_none());
}

#[test]
fn malformed_trait_members_are_diagnosed() {
    let fixture = Fixture::new("trait Shape { let x = 1; }");
    let ast = fixture.parse();
    fixture.expect("E1001", "expected `func` in the trait");
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert!(declaration.methods.is_empty());
}

#[test]
fn a_trait_records_associated_constants_alongside_methods() {
    let (fixture, ast) = parse_clean(
        "trait Limit { \
             const MAX: i32; \
             const MIN: i32 = 0; \
             func clamp(self: *Self) -> i32; \
         }",
    );
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(declaration.assoc_consts.len(), 2);
    assert_eq!(declaration.methods.len(), 1);
    let ItemKind::AssocConst(maximum) = &ast.item(declaration.assoc_consts[0]).kind else {
        panic!("expected an associated constant");
    };
    assert_eq!(fixture.symbol(maximum.name), "MAX");
    assert!(maximum.value.is_none(), "a declaration needs no value");
    let ItemKind::AssocConst(minimum) = &ast.item(declaration.assoc_consts[1]).kind else {
        panic!("expected an associated constant");
    };
    assert_eq!(fixture.symbol(minimum.name), "MIN");
    assert!(minimum.value.is_some(), "a default keeps its value");
}

#[test]
fn an_associated_constant_without_a_type_is_diagnosed() {
    let fixture = Fixture::new("trait Limit { const MAX = 1; }");
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `:` and the declared type");
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(
        declaration.assoc_consts.len(),
        1,
        "the item is still recorded"
    );
}

#[test]
fn an_associated_constant_without_a_semicolon_recovers_at_the_next_item() {
    let fixture = Fixture::new("trait Limit { const MAX: i32 func clamp(self: *Self) -> i32; }");
    let ast = fixture.parse();
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(declaration.assoc_consts.len(), 1);
    assert_eq!(declaration.methods.len(), 1);
    assert!(
        fixture.codes().contains(&"E1002".to_owned()),
        "the missing `;` is reported: {:?}",
        fixture.codes()
    );
}

#[test]
fn a_generic_associated_constant_is_rejected_and_recovered() {
    let fixture =
        Fixture::new("trait Limit { const MAX<T>: i32; func clamp(self: *Self) -> i32; }");
    let ast = fixture.parse();
    fixture.expect("E3123", "associated constant cannot declare parameters");
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert_eq!(declaration.assoc_consts.len(), 1);
    assert_eq!(
        declaration.methods.len(),
        1,
        "recovery reaches the next item"
    );
}

#[test]
fn a_const_trait_method_is_rejected_but_kept() {
    let fixture = Fixture::new("trait Limit { const func max(self: *Self) -> i32; }");
    let ast = fixture.parse();
    fixture.expect("E1016", "a trait method cannot be declared `const`");
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait item");
    };
    assert!(declaration.assoc_consts.is_empty());
    assert_eq!(declaration.methods.len(), 1);
}
