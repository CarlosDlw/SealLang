//! Inherent impl blocks and `Type::name` paths.

use seal_ast::{ExprKind, ItemKind, TypeKind};

use super::support::{Fixture, body, parse_clean};

#[test]
fn an_impl_records_body_definitions_and_header_bindings() {
    let (fixture, ast) = parse_clean(
        "struct Bytes { value: u8 } \
         trait Container { type Item; func first(self: *Self) -> Self::Item; } \
         impl Container<Item = u8> for Bytes { \
             func first(self: *Bytes) -> u8 { (*self).value } \
         } \
         impl Container for Bytes { \
             type Item = u8; \
             func first(self: *Bytes) -> u8 { (*self).value } \
         }",
    );
    let ItemKind::Impl(header) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected an impl block");
    };
    assert!(header.assoc_types.is_empty());
    let trait_ref = header.trait_ref.as_ref().expect("the impl names a trait");
    let args = trait_ref.args.as_ref().expect("the header binds a type");
    assert_eq!(args.bindings.len(), 1);
    assert_eq!(fixture.symbol(args.bindings[0].name), "Item");

    let ItemKind::Impl(body_form) = &ast.item(ast.program().items()[3]).kind else {
        panic!("expected an impl block");
    };
    assert_eq!(body_form.assoc_types.len(), 1);
    let ItemKind::AssocTypeDecl(definition) = &ast.item(body_form.assoc_types[0]).kind else {
        panic!("expected an associated type definition");
    };
    assert_eq!(fixture.symbol(definition.name), "Item");
    assert!(definition.default.is_some());
}

#[test]
fn a_qualified_trait_path_with_regions_and_types_is_parsed_before_for() {
    let (fixture, ast) = parse_clean(
        "struct Think {} \
         impl<'a> traits::Borrow<'a, i32> for Think {} \
         impl<'a> traits::Borrow<'a, Pair<i32, u8>> for Think {}",
    );
    let ItemKind::Impl(first) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected an impl block");
    };
    let trait_ref = first.trait_ref.as_ref().expect("the impl names a trait");
    assert_eq!(trait_ref.segments.len(), 1);
    assert_eq!(fixture.symbol(trait_ref.segments[0].name), "traits");
    assert_eq!(fixture.symbol(trait_ref.name), "Borrow");
    let args = trait_ref.args.as_ref().expect("the trait arguments");
    assert_eq!(args.regions.len(), 1);
    assert_eq!(fixture.symbol(args.regions[0].name), "a");
    assert_eq!(args.args.len(), 1);

    let ItemKind::Impl(second) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected an impl block");
    };
    let trait_ref = second.trait_ref.as_ref().expect("the impl names a trait");
    assert_eq!(fixture.symbol(trait_ref.name), "Borrow");
    assert_eq!(
        trait_ref
            .args
            .as_ref()
            .expect("the trait arguments")
            .args
            .len(),
        1,
        "the nested comma stays inside the type argument"
    );
}

#[test]
fn an_impl_definition_with_bounds_is_rejected() {
    let fixture = Fixture::new(
        "struct Bytes { value: u8 } \
         trait Container { type Item; } \
         impl Container for Bytes { type Item: Copy = u8; }",
    );
    let _ = fixture.parse();
    fixture.expect(
        "E3123",
        "an associated type definition cannot repeat the declared bounds",
    );
}

#[test]
fn an_impl_definition_without_a_type_recovers() {
    let fixture = Fixture::new(
        "struct Bytes { value: u8 } \
         trait Container { type Item; } \
         impl Container for Bytes { type Item; }",
    );
    let _ = fixture.parse();
    assert!(
        fixture.codes().contains(&"E1002".to_owned()),
        "the missing `=` is reported: {:?}",
        fixture.codes()
    );
}

#[test]
fn an_inherent_impl_parses_its_associated_type_for_lowering() {
    let (fixture, ast) = parse_clean("struct Bytes { value: u8 } impl Bytes { type Item = u8; }");
    let ItemKind::Impl(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected an impl block");
    };
    assert!(declaration.trait_ref.is_none());
    assert_eq!(declaration.assoc_types.len(), 1);
    assert_eq!(
        fixture
            .text(ast.item(declaration.assoc_types[0]).span)
            .trim_start(),
        "type Item = u8;"
    );
}

#[test]
fn impl_blocks_group_functions_under_a_type() {
    let (fixture, ast) = parse_clean(
        "struct Point { x: i32 } \
         impl Point { \
             func new(x: i32) -> Point { Point { x: x } } \
             func get(self: *Point) -> i32 { (*self).x } \
             func shift(self: *mut Point, delta: i32) { (*self).x += delta; } \
         }",
    );

    assert_eq!(ast.program().len(), 2);
    let impl_id = ast.program().items()[1];
    let ItemKind::Impl(declaration) = &ast.item(impl_id).kind else {
        panic!("expected an impl item");
    };
    assert_eq!(impl_target_name(&fixture, &ast, declaration), "Point");
    assert_eq!(declaration.functions.len(), 3);

    let names: Vec<String> = declaration
        .functions
        .iter()
        .map(|id| {
            let ItemKind::Func(function) = &ast.item(*id).kind else {
                panic!("impl members must be functions");
            };
            fixture.symbol(function.name)
        })
        .collect();
    assert_eq!(names, ["new", "get", "shift"]);

    let ItemKind::Func(get) = &ast.item(declaration.functions[1]).kind else {
        panic!("expected a function");
    };
    let receiver = ast.param(get.params[0]);
    assert_eq!(
        fixture.symbol(
            ast.param_binding(get.params[0])
                .expect("the receiver is a simple binding")
                .name
        ),
        "self"
    );
    assert!(matches!(
        ast.ty(receiver.ty).kind,
        TypeKind::Pointer { mutable: false, .. }
    ));

    let ItemKind::Func(shift) = &ast.item(declaration.functions[2]).kind else {
        panic!("expected a function");
    };
    let receiver = ast.param(shift.params[0]);
    assert!(matches!(
        ast.ty(receiver.ty).kind,
        TypeKind::Pointer { mutable: true, .. }
    ));
}

#[test]
fn multiple_impl_blocks_are_separate_items() {
    let (_, ast) = parse_clean(
        "struct Counter { value: i32 } \
         impl Counter { func zero() -> Counter { Counter { value: 0 } } } \
         impl Counter { func get(self: *Counter) -> i32 { (*self).value } }",
    );

    assert_eq!(ast.program().len(), 3);
    for item_id in ast.program().items().iter().skip(1) {
        assert!(matches!(ast.item(*item_id).kind, ItemKind::Impl(_)));
    }
}

#[test]
fn qualified_paths_are_parsed_as_associated_names() {
    let (fixture, ast) = parse_clean(
        "struct Point { x: i32 } \
         impl Point { func origin() -> Point { Point { x: 0 } } } \
         func main() -> Point { Point::origin() }",
    );
    let main = sole_function_at(&ast, 2);
    let ExprKind::Call { callee, .. } = &tail_of(&ast, main).kind else {
        panic!("expected a call");
    };
    match &ast.expr(*callee).kind {
        ExprKind::PathQualified {
            type_name, name, ..
        } => {
            assert_eq!(fixture.symbol(*type_name), "Point");
            assert_eq!(fixture.symbol(*name), "origin");
        }
        other => panic!("expected a qualified path, got {other:?}"),
    }
}

#[test]
fn inherent_const_methods_record_their_markers() {
    let (fixture, ast) = parse_clean(
        "struct Point { x: i32 } \
         impl Point { \
             const func origin() -> Point { Point { x: 0 } } \
             const func get(self: *Point) -> i32 { (*self).x } \
             const unsafe func load(self: *Point) -> i32 { (*self).x } \
             unsafe const func reload(self: *Point) -> i32 { (*self).x } \
         }",
    );

    let ItemKind::Impl(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected an impl item");
    };
    let mut methods = declaration.functions.iter().map(|id| {
        let ItemKind::Func(function) = &ast.item(*id).kind else {
            panic!("impl members must be functions");
        };
        (
            fixture.symbol(function.name),
            function.is_const,
            function.is_unsafe,
        )
    });
    assert_eq!(
        methods.next(),
        Some(("origin".to_owned(), true, false)),
        "an associated function may be const"
    );
    assert_eq!(
        methods.next(),
        Some(("get".to_owned(), true, false)),
        "a const method keeps its receiver"
    );
    assert_eq!(
        methods.next(),
        Some(("load".to_owned(), true, true)),
        "`const unsafe func` records both markers"
    );
    assert_eq!(
        methods.next(),
        Some(("reload".to_owned(), true, true)),
        "`unsafe const func` records both markers"
    );
    assert!(methods.next().is_none());
}

#[test]
fn trait_impl_const_methods_are_parsed_for_lowering() {
    let (_, ast) = parse_clean(
        "struct Point { x: i32 } \
         trait Value { func get(self: *Self) -> i32; } \
         impl Value for Point { \
             const func get(self: *Point) -> i32 { (*self).x } \
             const unsafe func load(self: *Point) -> i32 { (*self).x } \
         }",
    );

    let ItemKind::Impl(declaration) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected an impl item");
    };
    assert_eq!(declaration.functions.len(), 2);
    for function in &declaration.functions {
        let ItemKind::Func(function) = &ast.item(*function).kind else {
            panic!("impl members must be functions");
        };
        assert!(
            function.is_const,
            "lowering needs the marker to reject a const trait method"
        );
    }
}

#[test]
fn an_associated_constant_in_an_impl_keeps_the_next_method() {
    let fixture = super::support::Fixture::new(
        "struct Point { x: i32 } \
         impl Point { const LIMIT: i32 = 1; func get(self: *Point) -> i32 { (*self).x } }",
    );
    let ast = fixture.parse();
    assert!(
        fixture.codes().is_empty(),
        "the declaration is accepted: {:?}",
        fixture.codes()
    );

    let ItemKind::Impl(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected an impl item");
    };
    assert_eq!(declaration.assoc_consts.len(), 1);
    assert_eq!(declaration.functions.len(), 1);
    let ItemKind::AssocConst(constant) = &ast.item(declaration.assoc_consts[0]).kind else {
        panic!("expected an associated constant");
    };
    assert_eq!(fixture.symbol(constant.name), "LIMIT");
    assert!(constant.value.is_some());
}

#[test]
fn malformed_impl_members_are_diagnosed() {
    let fixture = super::support::Fixture::new("struct Point { x: i32 } impl Point { let x = 1; }");
    let ast = fixture.parse();
    fixture.expect("E1001", "expected `func` in the impl block");
    let ItemKind::Impl(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected an impl item");
    };
    assert!(declaration.functions.is_empty());
}

#[test]
fn paths_without_a_name_are_diagnosed() {
    let fixture = super::support::Fixture::new(
        "struct Point { x: i32 } impl Point {} func main() -> i32 { Point:: }",
    );
    let ast = fixture.parse();
    fixture.expect("E1005", "associated name after `::`");
    let main = sole_function_at(&ast, 2);
    assert!(matches!(
        tail_of(&ast, main).kind,
        ExprKind::PathQualified { .. }
    ));
}

fn impl_target_name(
    fixture: &super::support::Fixture,
    ast: &seal_ast::Ast,
    declaration: &seal_ast::ImplDecl,
) -> String {
    match &ast.ty(declaration.self_ty).kind {
        TypeKind::Path(path) => fixture.symbol(path.name),
        other => panic!("expected a named impl target, got {other:?}"),
    }
}

fn sole_function_at(ast: &seal_ast::Ast, index: usize) -> &seal_ast::FnDecl {
    let id = ast.program().items()[index];
    let ItemKind::Func(declaration) = &ast.item(id).kind else {
        panic!("item {index} is not a function");
    };
    declaration
}

fn tail_of<'a>(ast: &'a seal_ast::Ast, declaration: &seal_ast::FnDecl) -> &'a seal_ast::Expr {
    let block = body(ast, declaration);
    ast.expr(block.tail.expect("function has a tail"))
}

#[test]
fn receiver_shorthand_desugars_to_ordinary_self_parameters() {
    let (fixture, ast) = parse_clean(
        "struct Counter { hits: i32 } \
         trait Read { func read(self) -> i32; } \
         impl Counter { \
             func value(self) -> i32 { 0 } \
             func peek(*self) -> i32 { 0 } \
             func bump(*mut self) {} \
             func tie(*'a self) -> i32 { 0 } \
             func retie(*mut 'a self) -> i32 { 0 } \
             func raw(*raw self) -> i32 { 0 } \
             func raw_mut(*raw mut self) -> i32 { 0 } \
         } \
         impl Read for Counter { func read(self) -> i32 { 0 } }",
    );
    let cases = [
        ("value", "self"),
        ("peek", "*self"),
        ("bump", "*mut self"),
        ("tie", "*'a self"),
        ("retie", "*mut 'a self"),
        ("raw", "*raw self"),
        ("raw_mut", "*raw mut self"),
    ];
    let ItemKind::Impl(implementation) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected an impl block");
    };
    assert_eq!(implementation.functions.len(), cases.len());
    for (function_id, (name, spelling)) in implementation.functions.iter().zip(cases) {
        let ItemKind::Func(function) = &ast.item(*function_id).kind else {
            panic!("impl members must be functions");
        };
        assert_eq!(fixture.symbol(function.name), name);
        let param = ast.param(function.params[0]);
        let receiver = ast
            .param_binding(function.params[0])
            .expect("the receiver is a simple binding");
        assert_eq!(fixture.symbol(receiver.name), "self");
        assert_eq!(fixture.text(param.span), spelling, "{name}");
        assert_eq!(fixture.text(receiver.name_span), "self", "{name}");
        let mut ty = param.ty;
        match &ast.ty(ty).kind {
            TypeKind::Path(path) => {
                assert_eq!(fixture.symbol(path.name), "Self");
                assert_eq!(path.name_span, receiver.name_span);
            }
            TypeKind::Pointer {
                pointee,
                mutable,
                region,
            } => {
                assert_eq!(*mutable, spelling.starts_with("*mut"));
                assert_eq!(region.is_some(), spelling.contains("'a"));
                if let Some(region) = region {
                    assert_eq!(fixture.symbol(region.name), "a");
                    assert_eq!(fixture.text(region.span), "'a");
                }
                ty = *pointee;
                let TypeKind::Path(path) = &ast.ty(ty).kind else {
                    panic!("the shorthand pointee is `Self`");
                };
                assert_eq!(fixture.symbol(path.name), "Self");
                assert_eq!(path.name_span, receiver.name_span);
            }
            TypeKind::RawPointer { pointee, mutable } => {
                assert_eq!(*mutable, spelling.starts_with("*raw mut"));
                ty = *pointee;
                let TypeKind::Path(path) = &ast.ty(ty).kind else {
                    panic!("the shorthand pointee is `Self`");
                };
                assert_eq!(fixture.symbol(path.name), "Self");
                assert_eq!(path.name_span, receiver.name_span);
            }
            other => panic!("unexpected shorthand type {other:?}"),
        }
    }
    let ItemKind::Trait(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected a trait item");
    };
    let ItemKind::TraitMethod(read) = &ast.item(declaration.methods[0]).kind else {
        panic!("expected a trait method");
    };
    let param = ast.param(read.params[0]);
    assert_eq!(
        fixture.symbol(
            ast.param_binding(read.params[0])
                .expect("the receiver is a simple binding")
                .name
        ),
        "self"
    );
    let TypeKind::Path(path) = &ast.ty(param.ty).kind else {
        panic!("the shorthand trait receiver is `Self`");
    };
    assert_eq!(fixture.symbol(path.name), "Self");

    let fixture = Fixture::new(
        "struct Counter { hits: i32 } \
         impl Counter { \
             func a(*'a mut self) {} \
             func b(*raw 'a self) {} \
         }",
    );
    let _ = fixture.parse();
    fixture.expect("E1002", "write the region after `mut`");
    fixture.expect("E3148", "raw pointer cannot carry a region");
}

#[test]
fn impl_target_is_not_parsed_as_a_primitive() {
    let (fixture, ast) =
        parse_clean("struct Marker {} impl Marker { func make() -> Marker { Marker {} } }");
    let ItemKind::Impl(declaration) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected an impl item");
    };
    assert_eq!(impl_target_name(&fixture, &ast, declaration), "Marker");
    let ItemKind::Func(make) = &ast.item(declaration.functions[0]).kind else {
        panic!("expected a function");
    };
    assert!(matches!(
        ast.ty(make.ret.expect("return type")).kind,
        TypeKind::Path { .. }
    ));
    assert!(make.params.is_empty());
}
