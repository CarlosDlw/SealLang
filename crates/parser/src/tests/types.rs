//! Qualified projection types: `<T as Trait>::Name`.

use seal_ast::{ItemKind, TypeKind};

use super::support::{Fixture, parse_clean};

fn return_type(ast: &seal_ast::Ast, index: usize) -> seal_ast::TypeId {
    let id = ast.program().items()[index];
    let ItemKind::Func(declaration) = &ast.item(id).kind else {
        panic!("item {index} is not a function");
    };
    declaration.ret.expect("the function returns a type")
}

#[test]
fn a_qualified_projection_names_its_trait_and_associated_type() {
    let (fixture, ast) = parse_clean(
        "trait Container { type Item; } \
         func read<T>(value: *T) -> <T as Container>::Item { 0 }",
    );
    let ty = return_type(&ast, 1);
    let TypeKind::QualifiedPath {
        self_ty,
        trait_path,
        assoc,
        ..
    } = &ast.ty(ty).kind
    else {
        panic!("expected a qualified path, got {:?}", ast.ty(ty).kind);
    };
    assert!(matches!(ast.ty(*self_ty).kind, TypeKind::Path(_)));
    assert_eq!(fixture.symbol(trait_path.name), "Container");
    assert_eq!(fixture.symbol(*assoc), "Item");
    assert_eq!(fixture.text(ast.ty(ty).span), "<T as Container>::Item");
}

#[test]
fn a_qualified_projection_keeps_trait_arguments_and_nested_closers() {
    let (fixture, ast) = parse_clean(
        "trait Container<Meta> { type Item; } \
         struct Pair<T> { first: T } \
         func read<T>(value: *T) -> <Pair<T> as Container<Pair<u8>>>::Item { 0 }",
    );
    let ty = return_type(&ast, 2);
    let TypeKind::QualifiedPath { trait_path, .. } = &ast.ty(ty).kind else {
        panic!("expected a qualified path");
    };
    let args = trait_path.args.as_ref().expect("the trait has arguments");
    assert_eq!(args.args.len(), 1);
    assert_eq!(
        fixture.text(ast.ty(ty).span),
        "<Pair<T> as Container<Pair<u8>>>::Item"
    );
}

#[test]
fn a_qualified_projection_without_as_recovers() {
    let fixture = Fixture::new(
        "trait Container { type Item; } \
         func read<T>(value: *T) -> <T Container>::Item { 0 }",
    );
    let _ = fixture.parse();
    assert!(
        fixture.codes().contains(&"E1002".to_owned()),
        "the missing `as` is reported: {:?}",
        fixture.codes()
    );
}

#[test]
fn a_qualified_projection_without_a_name_recovers() {
    let fixture = Fixture::new(
        "trait Container { type Item; } \
         func read<T>(value: *T) -> <T as Container> { 0 }",
    );
    let _ = fixture.parse();
    assert!(
        fixture.codes().contains(&"E1002".to_owned()),
        "the missing `::Name` is reported: {:?}",
        fixture.codes()
    );
}
