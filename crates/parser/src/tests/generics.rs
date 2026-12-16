//! Generic syntax: declarations, bounds, arguments, and recovery.

use seal_ast::{
    BoundKind, ExprKind, GenericArg, GenericArgs, GenericParamKind, ItemKind, Literal,
    PrimitiveType, StmtKind, TypeKind, TypePath, VariantFieldList,
};

use crate::tests::support::{Fixture, assert_invariants, body, parse_clean, sole_function};

fn function(ast: &seal_ast::Ast, index: usize) -> &seal_ast::FnDecl {
    let id = ast.program().items()[index];
    let ItemKind::Func(declaration) = &ast.item(id).kind else {
        panic!("item {index} is not a function");
    };
    declaration
}

fn struct_decl(ast: &seal_ast::Ast, index: usize) -> &seal_ast::StructDecl {
    let id = ast.program().items()[index];
    let ItemKind::Struct(declaration) = &ast.item(id).kind else {
        panic!("item {index} is not a struct");
    };
    declaration
}

fn path(ast: &seal_ast::Ast, ty: seal_ast::TypeId) -> &TypePath {
    match &ast.ty(ty).kind {
        TypeKind::Path(path) => path,
        other => panic!("expected a path type, got {other:?}"),
    }
}

fn args(ast: &seal_ast::Ast, ty: seal_ast::TypeId) -> &GenericArgs {
    path(ast, ty)
        .args
        .as_ref()
        .expect("the type has explicit arguments")
}

fn let_init(ast: &seal_ast::Ast, function: &seal_ast::FnDecl, index: usize) -> seal_ast::ExprId {
    let block = body(ast, function);
    let statement = ast.stmt(block.statements[index]);
    let StmtKind::Let(binding) = &statement.kind else {
        panic!("statement {index} is not a let");
    };
    binding.init.expect("the binding has an initializer")
}

#[test]
fn every_generic_item_kind_parses_with_parameters() {
    let (fixture, ast) = parse_clean(
        "struct Pair<T, U> { first: T, second: U } \
         enum Choice<T> { Some(T), None } \
         trait Convert<T, U, V> { func convert(self: *Self, value: T) -> U; } \
         impl<T, U> Pair<T, U> { \
             func first(self: *Pair<T, U>) -> T { (*self).first } \
         } \
         func id<T>(value: T) -> T { value }",
    );
    assert_invariants(&fixture, &ast);

    assert_eq!(struct_decl(&ast, 0).generics.len(), 2);
    let ItemKind::Enum(choice) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected an enum");
    };
    assert_eq!(choice.generics.len(), 1);
    let ItemKind::Trait(convert) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected a trait");
    };
    assert_eq!(convert.generics.len(), 3);
    let ItemKind::Impl(implementation) = &ast.item(ast.program().items()[3]).kind else {
        panic!("expected an impl");
    };
    assert_eq!(implementation.generics.len(), 2);
    assert!(implementation.trait_ref.is_none());
    assert_eq!(args(&ast, implementation.self_ty).args.len(), 2);
    assert_eq!(function(&ast, 4).generics.len(), 1);
}

#[test]
fn defaults_parse_on_every_declaration_form_and_keep_the_parameter_span() {
    let (fixture, ast) = parse_clean(
        "struct S<T: Copy = i32> { value: T } \
         enum E<T = i32> { A(T) } \
         union U<T = i32> { value: T } \
         trait Tr<T: Copy = i32> where T: Copy { } \
         type Alias<T: Copy = i32> = T;",
    );
    assert_invariants(&fixture, &ast);

    let declarations = [
        (ast.program().items()[0], 1),
        (ast.program().items()[1], 1),
        (ast.program().items()[2], 1),
        (ast.program().items()[3], 1),
        (ast.program().items()[4], 1),
    ];
    for (item, param_index) in declarations {
        let params = match &ast.item(item).kind {
            ItemKind::Struct(declaration) => &declaration.generics,
            ItemKind::Enum(declaration) => &declaration.generics,
            ItemKind::Union(declaration) => &declaration.generics,
            ItemKind::Trait(declaration) => &declaration.generics,
            ItemKind::TypeAlias(declaration) => &declaration.generics,
            other => panic!("unexpected declaration: {other:?}"),
        };
        assert_eq!(params.len(), param_index);
        let declaration = ast.generic_param(params.params[0]);
        let default = declaration
            .type_default()
            .expect("the parameter has a default");
        assert_eq!(fixture.text(ast.ty(default).span), "i32");
    }

    let ItemKind::Struct(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a struct");
    };
    let parameter = ast.generic_param(declaration.generics.params[0]);
    assert_eq!(fixture.text(parameter.span), "T: Copy");
}

#[test]
fn defaults_accept_bounds_a_trailing_comma_and_nested_closers() {
    let (fixture, ast) = parse_clean(
        "struct Pair<T, U> { first: T, second: U } \
         struct S<T: Copy = Pair<i32, i32>> { value: T } \
         struct T2<U = i32,> { value: U }",
    );
    assert_invariants(&fixture, &ast);
    let ItemKind::Struct(s) = &ast.item(ast.program().items()[1]).kind else {
        panic!("expected a struct");
    };
    let default = ast.generic_param(s.generics.params[0]).type_default();
    assert!(default.is_some());
    assert_eq!(args(&ast, default.expect("default")).args.len(), 2);
}

#[test]
fn malformed_defaults_recover_without_losing_the_declaration() {
    let fixture = Fixture::new("struct S<T = > { value: T }");
    let _ = fixture.parse();
    fixture.expect("E1004", "expected a type");

    let fixture = Fixture::new("struct S<T = i32 = bool> { value: T }");
    let _ = fixture.parse();
    fixture.expect("E1002", "expected `,`");

    let fixture = Fixture::new("struct S<T = i32: Copy> { value: T }");
    let _ = fixture.parse();
    fixture.expect("E1002", "expected `,`");
}

#[test]
fn trailing_commas_are_accepted_in_every_generic_list() {
    let (fixture, ast) = parse_clean(
        "func f<T, U: Copy + Trait<V,>>(value: Pair<T, U,>) -> T \
         where T: Copy + Trait<U,>, U: Copy, { value }",
    );
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    assert_eq!(declaration.generics.len(), 2);
    assert_eq!(declaration.where_clause.len(), 2);
    let first = ast.generic_param(declaration.generics.params[0]);
    assert!(first.bounds().is_empty());
    let second = ast.generic_param(declaration.generics.params[1]);
    assert_eq!(second.bounds().len(), 2);
}

#[test]
fn inline_bounds_and_where_predicates_keep_their_kinds() {
    let (fixture, ast) = parse_clean(
        "func f<T: Copy + Trait<U>, U: Copy>(value: T) -> U \
         where T: Trait<U> + Copy, U: Copy, { value }",
    );
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let first = ast.generic_param(declaration.generics.params[0]);
    assert!(matches!(ast.bound(first.bounds()[0]).kind, BoundKind::Copy));
    assert!(matches!(
        &ast.bound(first.bounds()[1]).kind,
        BoundKind::Trait(trait_ref) if fixture.symbol(trait_ref.name) == "Trait"
    ));

    assert_eq!(declaration.where_clause.len(), 2);
    let predicate = &declaration.where_clause.predicates[0];
    assert_eq!(predicate.bounds.len(), 2);
    assert!(matches!(
        ast.bound(predicate.bounds[1]).kind,
        BoundKind::Copy
    ));
}

#[test]
fn sized_and_relaxed_sized_bounds_parse_in_every_order() {
    let (fixture, ast) = parse_clean(
        "func f<T: ?Sized, U: Sized, V: ?Sized + Copy, W: Copy + ?Sized, \
         X: ?Sized + Trait<U>, Y>(t: *T, u: *U, v: *V, w: *W, x: *X, y: *Y) \
         where Y: ?Sized {}",
    );
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let cases = [
        (0, 0, true),
        (1, 0, false),
        (2, 0, true),
        (3, 1, true),
        (4, 0, true),
    ];
    for (parameter_index, bound_index, relaxed) in cases {
        let parameter = ast.generic_param(declaration.generics.params[parameter_index]);
        assert!(
            matches!(
                ast.bound(parameter.bounds()[bound_index]).kind,
                BoundKind::Sized { relaxed: found } if found == relaxed
            ),
            "parameter {parameter_index}, bound {bound_index}"
        );
    }
    let y = ast.generic_param(declaration.generics.params[5]);
    assert!(y.bounds().is_empty());
    let predicate = &declaration.where_clause.predicates[0];
    assert!(matches!(
        ast.bound(predicate.bounds[0]).kind,
        BoundKind::Sized { relaxed: true }
    ));
}

#[test]
fn malformed_sized_bounds_are_rejected() {
    let fixture = Fixture::new("func f<T: ?>(value: T) {}");
    let _ = fixture.parse();
    fixture.expect("E2099", "followed by `Sized`");

    let fixture = Fixture::new("func f<T: ?Copy>(value: T) {}");
    let _ = fixture.parse();
    fixture.expect("E2099", "only introduce the `Sized` bound");

    let fixture = Fixture::new("func f<T: ?Trait>(value: T) {}");
    let _ = fixture.parse();
    fixture.expect("E2099", "only introduce the `Sized` bound");

    let fixture = Fixture::new("func f<T: Sized<i32>>(value: T) {}");
    let _ = fixture.parse();
    fixture.expect("E2099", "does not take type arguments");
}

#[test]
fn relaxed_sized_is_rejected_in_non_parameter_positions() {
    let fixture = Fixture::new("trait Tr: ?Sized {}");
    let _ = fixture.parse();
    fixture.expect("E2099", "only allowed on a generic type parameter");
}

#[test]
fn duplicate_relaxed_sized_is_rejected_once() {
    let fixture = Fixture::new("func f<T: ?Sized + ?Sized>(value: *T) {}");
    let ast = fixture.parse();
    fixture.expect("E2098", "written more than once");
    let parameter = ast.generic_param(sole_function(&ast).generics.params[0]);
    assert_eq!(parameter.bounds().len(), 1);
}

#[test]
fn nested_generic_types_split_shr_into_two_closers() {
    let (fixture, ast) = parse_clean(
        "struct Wrapper<T> { value: T } \
         func f(value: Wrapper<Wrapper<Wrapper<i32>>>) -> i32 { 0 }",
    );
    assert_invariants(&fixture, &ast);
    let declaration = function(&ast, 1);
    let parameter = ast.param(declaration.params[0]);
    let outer = args(&ast, parameter.ty);
    assert_eq!(outer.args.len(), 1);
    let middle = args(&ast, super::support::type_arg(&outer.args[0]));
    assert_eq!(middle.args.len(), 1);
    let inner = args(&ast, super::support::type_arg(&middle.args[0]));
    assert!(matches!(
        ast.ty(super::support::type_arg(&inner.args[0])).kind,
        TypeKind::Primitive(seal_ast::PrimitiveType::I32)
    ));
}

#[test]
fn shifts_and_comparisons_stay_expressions_outside_generics() {
    let (_, ast) = parse_clean(
        "func shr(a: i32, b: i32) -> i32 { a >> b } \
         func shl(a: i32, b: i32) -> i32 { a << b } \
         func lt(a: i32, b: i32) -> bool { a < b } \
         func assign(a: i32, b: i32) -> i32 { a >>= b; a }",
    );

    let shr = function(&ast, 0);
    let tail = ast.expr(body(&ast, shr).tail.expect("tail"));
    assert!(matches!(
        tail.kind,
        ExprKind::Binary {
            op: seal_ast::BinaryOp::Shr,
            ..
        }
    ));

    let shl = function(&ast, 1);
    let tail = ast.expr(body(&ast, shl).tail.expect("tail"));
    assert!(matches!(
        tail.kind,
        ExprKind::Binary {
            op: seal_ast::BinaryOp::Shl,
            ..
        }
    ));

    let lt = function(&ast, 2);
    let tail = ast.expr(body(&ast, lt).tail.expect("tail"));
    assert!(matches!(
        tail.kind,
        ExprKind::Binary {
            op: seal_ast::BinaryOp::Lt,
            ..
        }
    ));

    let assign = function(&ast, 3);
    let statement = ast.stmt(body(&ast, assign).statements[0]);
    assert!(matches!(
        statement.kind,
        StmtKind::Expr(expr)
            if matches!(
                ast.expr(expr).kind,
                ExprKind::Assign {
                    op: seal_ast::AssignOp::ShrAssign,
                    ..
                }
            )
    ));
}

#[test]
fn turbofish_is_kept_on_every_expression_form() {
    let (fixture, ast) = parse_clean(
        "func f<T>() {} \
         func main() { \
             let a = f::<i32>(1); \
             let b = Make::<i32>::new(); \
             let c = Option::<i32>::Some(1); \
             let d = Pair::<i32, bool> { first: 1, second: true }; \
             let e = value.method::<i32>(); \
         }",
    );
    assert_invariants(&fixture, &ast);
    let main = function(&ast, 1);

    let a = let_init(&ast, main, 0);
    let ExprKind::Call { callee, .. } = &ast.expr(a).kind else {
        panic!("expected a call");
    };
    let ExprKind::Path {
        args: Some(args), ..
    } = &ast.expr(*callee).kind
    else {
        panic!("expected a generic path");
    };
    assert_eq!(args.args.len(), 1);

    let b = let_init(&ast, main, 1);
    let ExprKind::Call { callee, .. } = &ast.expr(b).kind else {
        panic!("expected a call");
    };
    let ExprKind::PathQualified {
        type_args: Some(args),
        name,
        ..
    } = &ast.expr(*callee).kind
    else {
        panic!("expected a generic qualified path");
    };
    assert_eq!(args.args.len(), 1);
    assert_eq!(fixture.symbol(*name), "new");

    let c = let_init(&ast, main, 2);
    let ExprKind::Call { callee, .. } = &ast.expr(c).kind else {
        panic!("expected a call");
    };
    assert!(matches!(
        &ast.expr(*callee).kind,
        ExprKind::PathQualified {
            type_args: Some(args),
            ..
        } if args.args.len() == 1
    ));

    let d = let_init(&ast, main, 3);
    assert!(matches!(
        &ast.expr(d).kind,
        ExprKind::Struct {
            type_args: Some(args),
            ..
        } if args.args.len() == 2
    ));

    let e = let_init(&ast, main, 4);
    assert!(matches!(
        &ast.expr(e).kind,
        ExprKind::MethodCall {
            generic_args: Some(args),
            ..
        } if args.args.len() == 1
    ));
}

#[test]
fn qualified_variant_literals_keep_type_arguments() {
    let (fixture, ast) = parse_clean(
        "enum Option<T> { Some(T), None } \
         func main() { let value = Option::<i32>::Some(1); }",
    );
    assert_invariants(&fixture, &ast);
    let main = function(&ast, 1);
    let value = let_init(&ast, main, 0);
    let ExprKind::Call { callee, .. } = &ast.expr(value).kind else {
        panic!("expected a call");
    };
    assert!(matches!(
        &ast.expr(*callee).kind,
        ExprKind::PathQualified {
            type_args: Some(args),
            name,
            ..
        } if args.args.len() == 1 && fixture.symbol(*name) == "Some"
    ));
}

#[test]
fn generic_types_nest_in_pointers_arrays_slices_and_tuples() {
    let (fixture, ast) = parse_clean(
        "func f(a: *Pair<T, U>, b: [Pair<T, U>; 2], c: [Pair<T, U>], \
         d: (Pair<T, U>, (T, U))) {}",
    );
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let parameters = &declaration.params;
    let pointer = ast.param(parameters[0]);
    let TypeKind::Pointer { pointee, .. } = ast.ty(pointer.ty).kind else {
        panic!("expected a pointer");
    };
    assert_eq!(args(&ast, pointee).args.len(), 2);

    let array = ast.param(parameters[1]);
    let TypeKind::Array { element, .. } = ast.ty(array.ty).kind else {
        panic!("expected an array");
    };
    assert_eq!(args(&ast, element).args.len(), 2);

    let slice = ast.param(parameters[2]);
    let TypeKind::Slice { element } = ast.ty(slice.ty).kind else {
        panic!("expected a slice");
    };
    assert_eq!(args(&ast, element).args.len(), 2);

    let tuple = ast.param(parameters[3]);
    let TypeKind::Tuple(elements) = &ast.ty(tuple.ty).kind else {
        panic!("expected a tuple");
    };
    assert_eq!(args(&ast, elements[0]).args.len(), 2);
}

#[test]
fn impl_headers_parse_inherent_trait_and_blanket_forms() {
    let (fixture, ast) = parse_clean(
        "impl<T> Pair<T> {} \
         impl<T, U> Pair<T, U> {} \
         impl<T> Trait<T> for Pair<T> {} \
         impl<T> Trait for T {} \
         impl Trait for i32 {} \
         impl<T> Trait<T> for i32 {}",
    );
    assert_invariants(&fixture, &ast);
    assert_eq!(ast.program().len(), 6);

    let ItemKind::Impl(first) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected an impl");
    };
    assert_eq!(first.generics.len(), 1);
    assert!(first.trait_ref.is_none());
    assert_eq!(args(&ast, first.self_ty).args.len(), 1);

    let ItemKind::Impl(third) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected an impl");
    };
    let trait_ref = third.trait_ref.as_ref().expect("trait impl");
    assert_eq!(fixture.symbol(trait_ref.name), "Trait");
    assert_eq!(trait_ref.args.as_ref().expect("trait args").args.len(), 1);

    let ItemKind::Impl(blanket) = &ast.item(ast.program().items()[3]).kind else {
        panic!("expected an impl");
    };
    assert_eq!(fixture.symbol(path(&ast, blanket.self_ty).name), "T");

    let ItemKind::Impl(primitive) = &ast.item(ast.program().items()[4]).kind else {
        panic!("expected an impl");
    };
    assert!(matches!(
        ast.ty(primitive.self_ty).kind,
        TypeKind::Primitive(seal_ast::PrimitiveType::I32)
    ));
}

#[test]
fn self_is_a_type_path_inside_traits_and_impls() {
    let (fixture, ast) = parse_clean(
        "trait Convert<T> { func convert<U>(self: *Self, value: Pair<Self, T>) -> Self; } \
         struct S {} \
         impl<T> Convert<T> for S { \
             func convert<U>(self: *S, value: Pair<Self, T>) -> S { self } \
         }",
    );
    assert_invariants(&fixture, &ast);

    let ItemKind::Trait(convert) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected a trait");
    };
    let ItemKind::TraitMethod(method) = &ast.item(convert.methods[0]).kind else {
        panic!("expected a trait method");
    };
    assert_eq!(method.generics.len(), 1);
    let value = ast.param(method.params[1]);
    let type_args = args(&ast, value.ty);
    assert_eq!(
        fixture.symbol(path(&ast, super::support::type_arg(&type_args.args[0])).name),
        "Self"
    );

    let ItemKind::Impl(implementation) = &ast.item(ast.program().items()[2]).kind else {
        panic!("expected an impl");
    };
    let ItemKind::Func(method) = &ast.item(implementation.functions[0]).kind else {
        panic!("expected an impl method");
    };
    assert_eq!(method.generics.len(), 1);
}

#[test]
fn where_clauses_are_recorded_before_bodies_semicolons_and_braces() {
    let (fixture, ast) = parse_clean(
        "struct Pair<T> where T: Copy { value: T } \
         trait Trait<T> where T: Copy { func f(self: *Self); } \
         impl<T> Pair<T> where T: Copy { func f(self: *Pair<T>) {} } \
         func f<T>(value: T) -> T where T: Copy { value }",
    );
    assert_invariants(&fixture, &ast);
    for item in ast.program().items() {
        let clause = match &ast.item(*item).kind {
            ItemKind::Struct(declaration) => &declaration.where_clause,
            ItemKind::Trait(declaration) => &declaration.where_clause,
            ItemKind::Impl(declaration) => &declaration.where_clause,
            ItemKind::Func(declaration) => &declaration.where_clause,
            _ => continue,
        };
        assert_eq!(clause.len(), 1);
        assert!(!clause.span.is_empty());
    }
}

#[test]
fn generic_spans_cover_each_delimiter_and_name() {
    let (fixture, ast) =
        parse_clean("func f<T: Copy>(value: Pair<i32, bool>) -> T where T: Copy { value }");
    let declaration = sole_function(&ast);
    assert_eq!(fixture.text(declaration.generics.span), "<T: Copy>");
    let parameter = ast.generic_param(declaration.generics.params[0]);
    assert_eq!(fixture.text(parameter.name_span), "T");
    assert_eq!(fixture.text(ast.bound(parameter.bounds()[0]).span), "Copy");
    assert_eq!(fixture.text(declaration.where_clause.span), "where T: Copy");

    let value = ast.param(declaration.params[0]);
    let type_args = args(&ast, value.ty);
    assert_eq!(fixture.text(type_args.span), "<i32, bool>");
    assert_eq!(
        fixture.text(ast.ty(super::support::type_arg(&type_args.args[0])).span),
        "i32"
    );
    assert_eq!(
        fixture.text(ast.ty(super::support::type_arg(&type_args.args[1])).span),
        "bool"
    );
    assert!(
        fixture
            .text(ast.item(ast.program().items()[0]).span)
            .starts_with("func f")
    );
}

#[test]
fn region_arguments_precede_type_arguments_and_keep_their_spans() {
    let (fixture, ast) = parse_clean(
        "struct Held<'a, T> { value: *'a T } \
         func f(value: Held<'a, i32>) -> Held<'static, i32> { value }",
    );
    let declaration = struct_decl(&ast, 0);
    assert_eq!(declaration.generics.regions.len(), 1);
    assert_eq!(
        fixture.text(declaration.generics.regions[0].name_span),
        "'a"
    );

    let function = function(&ast, 1);
    let value = ast.param(function.params[0]);
    let type_args = args(&ast, value.ty);
    assert_eq!(type_args.regions.len(), 1);
    assert_eq!(fixture.text(type_args.regions[0].span), "'a");
    assert_eq!(type_args.args.len(), 1);
    assert_eq!(
        fixture.text(ast.ty(super::support::type_arg(&type_args.args[0])).span),
        "i32"
    );

    let ret = function.ret.expect("the function returns a type");
    let ret_args = args(&ast, ret);
    assert_eq!(fixture.text(ret_args.regions[0].span), "'static");
    assert_eq!(
        fixture.text(ast.ty(super::support::type_arg(&ret_args.args[0])).span),
        "i32"
    );
}

#[test]
fn a_region_argument_after_a_type_argument_is_reported_once() {
    let fixture = Fixture::new("func f(value: Held<i32, 'a>) {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "region arguments must come before type arguments");
    let declaration = sole_function(&ast);
    let parameter = ast.param(declaration.params[0]);
    let arguments = args(&ast, parameter.ty);
    assert_eq!(arguments.regions.len(), 1);
    assert_eq!(arguments.args.len(), 1);
    assert_eq!(fixture.diagnostics().len(), 1);
}

#[test]
fn a_region_argument_parses_in_a_turbofish() {
    let (fixture, ast) = parse_clean("func f() { let value = wrap::<'a>(1); }");
    let declaration = sole_function(&ast);
    let init = let_init(&ast, declaration, 0);
    let ExprKind::Call { callee, .. } = &ast.expr(init).kind else {
        panic!("expected a call");
    };
    let ExprKind::Path {
        args: Some(type_args),
        ..
    } = &ast.expr(*callee).kind
    else {
        panic!("expected a generic path");
    };
    assert_eq!(type_args.regions.len(), 1);
    assert_eq!(fixture.text(type_args.regions[0].span), "'a");
    assert!(type_args.args.is_empty());
}

#[test]
fn empty_generic_parameter_and_argument_lists_are_rejected_once() {
    let fixture = Fixture::new("func f<>(x: i32) {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "cannot be empty");
    assert!(sole_function(&ast).generics.is_empty());

    let fixture = Fixture::new("func f(value: Pair<>) {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "cannot be empty");
    let declaration = sole_function(&ast);
    let parameter = ast.param(declaration.params[0]);
    let arguments = args(&ast, parameter.ty);
    assert!(arguments.args.is_empty());
}

#[test]
fn a_missing_generic_closer_recovers_at_the_next_item() {
    let fixture = Fixture::new("func f<T(x: T) {} func g() {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "close the generic parameter list");
    assert_eq!(ast.program().len(), 2);
    assert_eq!(function(&ast, 0).generics.len(), 1);
    assert_eq!(function(&ast, 1).params.len(), 0);
}

#[test]
fn missing_commas_in_parameters_and_arguments_do_not_cascade() {
    let fixture = Fixture::new("struct Pair<T U> { value: T }");
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `,` or `>`");
    assert_eq!(struct_decl(&ast, 0).generics.len(), 2);
    assert_eq!(fixture.diagnostics().len(), 1);

    let fixture = Fixture::new("func f(value: Pair<i32 bool>) {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "type argument list");
    let declaration = sole_function(&ast);
    let parameter = ast.param(declaration.params[0]);
    assert_eq!(args(&ast, parameter.ty).args.len(), 2);
    assert_eq!(fixture.diagnostics().len(), 1);
}

#[test]
fn a_bound_without_a_name_is_rejected_once() {
    let fixture = Fixture::new("func f<T: + Copy>(value: T) {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "expected a bound name");
    let declaration = sole_function(&ast);
    let parameter = ast.generic_param(declaration.generics.params[0]);
    assert_eq!(parameter.bounds().len(), 1);
    assert_eq!(fixture.diagnostics().len(), 1);
}

#[test]
fn an_empty_where_clause_is_rejected() {
    let fixture = Fixture::new("func f() where {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "needs at least one predicate");
    assert!(sole_function(&ast).where_clause.is_empty());
}

#[test]
fn method_arguments_without_turbofish_get_a_targeted_message() {
    let fixture = Fixture::new("func f() { value.m<u8>(); }");
    let ast = fixture.parse();
    fixture.expect("E1002", "require `::`");
    let declaration = sole_function(&ast);
    let statement = ast.stmt(body(&ast, declaration).statements[0]);
    let StmtKind::Expr(expr) = statement.kind else {
        panic!("expected an expression statement");
    };
    assert!(matches!(
        ast.expr(expr).kind,
        ExprKind::MethodCall {
            generic_args: Some(_),
            ..
        }
    ));
}

#[test]
fn malformed_generic_headers_recover_without_consuming_the_body() {
    let fixture = Fixture::new("impl<T Pair<T> { func f(self: *Pair<T>) {} }");
    let ast = fixture.parse();
    fixture.expect("E1002", "close the generic parameter list");
    assert_eq!(ast.program().len(), 1);

    let fixture = Fixture::new("impl<> Marker {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "cannot be empty");
    assert_eq!(ast.program().len(), 1);

    let fixture = Fixture::new("impl Trait for {}");
    let ast = fixture.parse();
    fixture.expect("E1004", "expected a type");
    assert_eq!(ast.program().len(), 1);
}

#[test]
fn unknown_parameter_names_in_bounds_are_left_for_hir() {
    let (fixture, ast) = parse_clean("func f<T: Trait<U>>(value: T) {}");
    assert_invariants(&fixture, &ast);
    let declaration = sole_function(&ast);
    let parameter = ast.generic_param(declaration.generics.params[0]);
    let BoundKind::Trait(trait_ref) = &ast.bound(parameter.bounds()[0]).kind else {
        panic!("expected a trait bound");
    };
    assert_eq!(trait_ref.args.as_ref().expect("trait args").args.len(), 1);
}

#[test]
fn pattern_nodes_do_not_gain_type_arguments() {
    let (fixture, ast) = parse_clean(
        "enum Option<T> { Some(T), None } \
         func f(value: Option<i32>) -> i32 { match value { Option::Some(x) => x, Option::None => 0 } }",
    );
    assert_invariants(&fixture, &ast);
    let declaration = function(&ast, 1);
    let block = body(&ast, declaration);
    let tail = ast.expr(block.tail.expect("match tail"));
    let ExprKind::Match { arms, .. } = &tail.kind else {
        panic!("expected a match");
    };
    assert_eq!(arms.len(), 2);
}

#[test]
fn generic_tuple_variant_fields_keep_their_types() {
    let (fixture, ast) = parse_clean(
        "enum Pair<T, U> { Both(T, U) } \
         func f(value: Pair<i32, bool>) {}",
    );
    assert_invariants(&fixture, &ast);
    let ItemKind::Enum(declaration) = &ast.item(ast.program().items()[0]).kind else {
        panic!("expected an enum");
    };
    let variant = ast.variant(declaration.variants[0]);
    let VariantFieldList::Tuple(fields) = &variant.fields else {
        panic!("expected positional fields");
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(
        fixture.symbol(path(&ast, ast.tuple_field(fields[0]).ty).name),
        "T"
    );
}

#[test]
fn specified_recovery_cases_report_and_keep_the_tree_well_formed() {
    let fixture = Fixture::new("func f() { let x: Pair<i32 = 1; }");
    let ast = fixture.parse();
    fixture.expect("E1002", "close the type argument list");
    assert_invariants(&fixture, &ast);

    let fixture = Fixture::new("func f<T:>(x: T) {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "expected a bound after `:`");
    assert_invariants(&fixture, &ast);

    let fixture = Fixture::new("func f() { f::<>(); }");
    let ast = fixture.parse();
    fixture.expect("E1002", "generic argument list cannot be empty");
    assert_invariants(&fixture, &ast);

    let fixture = Fixture::new("func f(x: i32) { f::<Pair<i32, bool>>(x); }");
    let ast = fixture.parse();
    assert_invariants(&fixture, &ast);
    assert!(fixture.diagnostics().is_empty());

    let fixture = Fixture::new("func f() where T {}");
    let ast = fixture.parse();
    fixture.expect("E1002", "expected `:` after the where-clause type");
    assert_invariants(&fixture, &ast);
}

#[test]
fn generated_unclosed_generic_forms_recover_without_panicking() {
    for depth in 1..=8 {
        let params = "T, ".repeat(depth);
        let arguments = "i32, ".repeat(depth);
        for source in [
            format!("func f<{params}(value: i32) -> i32 {{ value }}"),
            format!("struct S<{params} {{ value: i32 }}"),
            format!("func f() {{ let value: Pair<{arguments} = 0; }}"),
        ] {
            let fixture = Fixture::new(&source);
            let ast = fixture.parse();
            assert_invariants(&fixture, &ast);
            assert!(
                !fixture.diagnostics().is_empty(),
                "an unclosed generic form must report a diagnostic: {source:?}"
            );
        }
    }
}

#[test]
fn function_trait_bounds_accept_the_call_sugar() {
    let (fixture, ast) = parse_clean("func apply<F: Fn(i32, bool) -> u8>(f: F) {}");
    assert_invariants(&fixture, &ast);

    let declaration = sole_function(&ast);
    let parameter = ast.generic_param(declaration.generics.params[0]);
    let BoundKind::Trait(trait_ref) = &ast.bound(parameter.bounds()[0]).kind else {
        panic!("expected a trait bound");
    };
    assert_eq!(fixture.symbol(trait_ref.name), "Fn");
    let args = trait_ref
        .args
        .as_ref()
        .expect("the sugar produces explicit arguments");
    assert_eq!(args.args.len(), 2);
    let TypeKind::Tuple(elements) = &ast.ty(super::support::type_arg(&args.args[0])).kind else {
        panic!("the first argument is the parameter tuple");
    };
    assert_eq!(elements.len(), 2);
    assert!(matches!(
        ast.ty(elements[0]).kind,
        TypeKind::Primitive(PrimitiveType::I32)
    ));
    assert!(matches!(
        ast.ty(elements[1]).kind,
        TypeKind::Primitive(PrimitiveType::Bool)
    ));
    assert!(matches!(
        ast.ty(super::support::type_arg(&args.args[1])).kind,
        TypeKind::Primitive(PrimitiveType::U8)
    ));
    assert_eq!(fixture.text(trait_ref.span), "Fn(i32, bool) -> u8");
}

#[test]
fn function_trait_bounds_default_to_unit_arguments_and_result() {
    let (fixture, ast) = parse_clean("func apply<F: Fn()>(f: F) {}");
    assert_invariants(&fixture, &ast);

    let declaration = sole_function(&ast);
    let parameter = ast.generic_param(declaration.generics.params[0]);
    let BoundKind::Trait(trait_ref) = &ast.bound(parameter.bounds()[0]).kind else {
        panic!("expected a trait bound");
    };
    let args = trait_ref
        .args
        .as_ref()
        .expect("the sugar produces arguments");
    assert_eq!(args.args.len(), 2);
    for argument in &args.args {
        let TypeKind::Tuple(elements) = &ast.ty(super::support::type_arg(argument)).kind else {
            panic!("both arguments are tuples");
        };
        assert!(elements.is_empty());
    }
    assert_eq!(fixture.text(trait_ref.span), "Fn()");
}

#[test]
fn function_trait_bounds_still_accept_the_explicit_arguments() {
    let (fixture, ast) = parse_clean("func apply<F: Fn<(i32,), i32>>(f: F) {}");
    assert_invariants(&fixture, &ast);

    let declaration = sole_function(&ast);
    let parameter = ast.generic_param(declaration.generics.params[0]);
    let BoundKind::Trait(trait_ref) = &ast.bound(parameter.bounds()[0]).kind else {
        panic!("expected a trait bound");
    };
    let args = trait_ref.args.as_ref().expect("explicit arguments");
    assert_eq!(args.args.len(), 2);
    assert!(matches!(
        ast.ty(super::support::type_arg(&args.args[0])).kind,
        TypeKind::Tuple(_)
    ));
    assert!(matches!(
        ast.ty(super::support::type_arg(&args.args[1])).kind,
        TypeKind::Primitive(PrimitiveType::I32)
    ));
}

#[test]
fn where_clauses_accept_function_trait_sugar() {
    let (fixture, ast) = parse_clean("func f<T>(value: T) where T: FnMut(i32) -> i32 {}");
    assert_invariants(&fixture, &ast);

    let declaration = sole_function(&ast);
    let predicate = &declaration.where_clause.predicates[0];
    let BoundKind::Trait(trait_ref) = &ast.bound(predicate.bounds[0]).kind else {
        panic!("expected a trait bound");
    };
    assert_eq!(fixture.symbol(trait_ref.name), "FnMut");
    assert_eq!(
        trait_ref.args.as_ref().expect("sugar arguments").args.len(),
        2
    );
}

#[test]
fn dyn_function_trait_sugar_reaches_the_tree() {
    let (fixture, ast) = parse_clean("func f(callback: dyn Fn(i32) -> i32) {}");
    assert_invariants(&fixture, &ast);

    let declaration = sole_function(&ast);
    let ty = ast.param(declaration.params[0]).ty;
    let TypeKind::Dyn(path) = &ast.ty(ty).kind else {
        panic!("expected a trait object type");
    };
    assert_eq!(fixture.symbol(path.name), "Fn");
    let args = path.args.as_ref().expect("sugar arguments");
    assert_eq!(args.args.len(), 2);
    assert_eq!(fixture.text(path.span), "Fn(i32) -> i32");
}

#[test]
fn trait_argument_lists_keep_associated_type_bindings() {
    let (fixture, ast) = parse_clean(
        "struct Bytes { value: u8 } \
         trait Container<Meta> { type Item; type Index; } \
         func read(value: Container<i32, Item = u8, Index = u16,>) {}",
    );
    let declaration = function(&ast, 2);
    let ty = ast.param(declaration.params[0]).ty;
    let list = args(&ast, ty);
    assert_eq!(list.args.len(), 1);
    assert_eq!(list.bindings.len(), 2);
    assert_eq!(fixture.symbol(list.bindings[0].name), "Item");
    assert_eq!(fixture.symbol(list.bindings[1].name), "Index");
    assert_eq!(fixture.text(list.bindings[0].span), "Item = u8");
}

#[test]
fn a_binding_may_end_with_a_nested_type_argument_list() {
    let (fixture, ast) = parse_clean(
        "struct Bytes { value: u8 } \
         struct Holder<T> { value: T } \
         trait Container { type Item; } \
         func read(value: Container<Item = Holder<Holder<u8>>>) {}",
    );
    let declaration = function(&ast, 3);
    let ty = ast.param(declaration.params[0]).ty;
    let list = args(&ast, ty);
    assert_eq!(list.bindings.len(), 1);
    assert_eq!(
        fixture.text(list.bindings[0].span),
        "Item = Holder<Holder<u8>>"
    );
}

#[test]
fn a_bound_in_an_argument_list_is_a_placement_error() {
    let fixture = Fixture::new(
        "struct Bytes { value: u8 } \
         trait Container { type Item; } \
         func read(value: Container<Item: Copy>) {}",
    );
    let _ = fixture.parse();
    fixture.expect("E3127", "cannot be bounded in an argument list");
}

#[test]
fn a_binding_without_a_type_recovers() {
    let fixture = Fixture::new(
        "struct Bytes { value: u8 } \
         trait Container { type Item; } \
         func read(value: Container<Item =>) {}",
    );
    let _ = fixture.parse();
    assert!(
        fixture.codes().contains(&"E1002".to_owned()),
        "the missing type is reported: {:?}",
        fixture.codes()
    );
}

#[test]
fn region_parameters_and_references_parse() {
    let (fixture, ast) = parse_clean("func f<'a, 'b: 'a, T>(x: *'a T) -> *mut 'b T { x }");
    let declaration = sole_function(&ast);
    assert_eq!(declaration.generics.regions.len(), 2);
    assert_eq!(fixture.symbol(declaration.generics.regions[0].name), "a");
    assert_eq!(fixture.symbol(declaration.generics.regions[1].name), "b");
    assert_eq!(declaration.generics.regions[1].bounds.len(), 1);
    assert_eq!(
        fixture.symbol(declaration.generics.regions[1].bounds[0].name),
        "a"
    );
    assert_eq!(declaration.generics.params.len(), 1);

    let param = ast.param(declaration.params[0]);
    let TypeKind::Pointer {
        region: Some(region),
        ..
    } = &ast.ty(param.ty).kind
    else {
        panic!("the parameter has a written region");
    };
    assert_eq!(fixture.symbol(region.name), "a");

    let ret = declaration.ret.expect("the function returns a reference");
    let TypeKind::Pointer {
        region: Some(region),
        mutable: true,
        ..
    } = &ast.ty(ret).kind
    else {
        panic!("the result is an exclusive reference with a region");
    };
    assert_eq!(fixture.symbol(region.name), "b");
}

#[test]
fn where_clauses_accept_outlives_predicates() {
    let (fixture, ast) = parse_clean("func f<'a, 'b>(x: *'a i32) -> *'b i32 where 'b: 'a { x }");
    let declaration = sole_function(&ast);
    assert_eq!(declaration.where_clause.outlives.len(), 1);
    let predicate = declaration.where_clause.outlives[0];
    assert_eq!(fixture.symbol(predicate.longer.name), "b");
    assert_eq!(fixture.symbol(predicate.shorter.name), "a");
    assert!(declaration.where_clause.predicates.is_empty());
}

#[test]
fn a_region_before_mut_is_reported() {
    let fixture = Fixture::new("func f<'a>(x: *'a mut i32) {}");
    let ast = fixture.parse();
    assert_invariants(&fixture, &ast);
    assert!(
        fixture.codes().iter().any(|code| code == "E1002"),
        "the misordered region is reported: {:?}",
        fixture.codes()
    );
}

#[test]
fn const_parameters_const_arguments_and_array_lengths_parse() {
    let (fixture, ast) = parse_clean(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         struct Defaulted<const N: usize = 3> { data: [u8; N] } \
         struct Flag<const B: bool> { marker: u8 } \
         struct Signed<const V: i32> { marker: u8 } \
         struct Letter<const C: char> { marker: u8 } \
         struct Outer<T> { inner: T } \
         func take<const N: usize>(a: Buffer<4>, b: Buffer<N>, c: Flag<true>, d: Signed<-7>, e: Letter<'A'>, f: Outer<Buffer<4>>) {}",
    );
    assert_invariants(&fixture, &ast);

    let buffer = struct_decl(&ast, 0);
    assert_eq!(buffer.generics.len(), 1);
    let parameter = ast.generic_param(buffer.generics.params[0]);
    assert_eq!(fixture.text(parameter.span), "const N: usize");
    let GenericParamKind::Const { ty, default } = &parameter.kind else {
        panic!("expected a const parameter");
    };
    assert!(matches!(
        ast.ty(*ty).kind,
        TypeKind::Primitive(PrimitiveType::Usize)
    ));
    assert!(default.is_none());

    let field = ast.field(buffer.fields[0]);
    let TypeKind::Array { length, .. } = ast.ty(field.ty).kind else {
        panic!("expected an array field");
    };
    assert!(matches!(
        &ast.expr(length).kind,
        ExprKind::Path { name, .. } if fixture.symbol(*name) == "N"
    ));

    let defaulted = struct_decl(&ast, 1);
    let default_param = ast.generic_param(defaulted.generics.params[0]);
    let GenericParamKind::Const {
        default: Some(default),
        ..
    } = default_param.kind
    else {
        panic!("expected a const default");
    };
    assert!(matches!(
        ast.expr(default).kind,
        ExprKind::Lit(Literal::Int { value: 3, .. })
    ));

    let take = function(&ast, 6);
    let GenericArg::Const(literal) = args(&ast, ast.param(take.params[0]).ty).args[0] else {
        panic!("expected a literal const argument");
    };
    assert!(matches!(
        ast.expr(literal).kind,
        ExprKind::Lit(Literal::Int { value: 4, .. })
    ));
    // A bare path argument is syntactically ambiguous; the parser keeps it as
    // a type path and lowering decides whether it names a type or a const
    // parameter from the declaration.
    let GenericArg::Type(bare) = args(&ast, ast.param(take.params[1]).ty).args[0] else {
        panic!("expected a type path for the bare argument");
    };
    assert_eq!(fixture.symbol(path(&ast, bare).name), "N");
    let GenericArg::Const(flag) = args(&ast, ast.param(take.params[2]).ty).args[0] else {
        panic!("expected a bool const argument");
    };
    assert!(matches!(
        ast.expr(flag).kind,
        ExprKind::Lit(Literal::Bool(true))
    ));
    let GenericArg::Const(negative) = args(&ast, ast.param(take.params[3]).ty).args[0] else {
        panic!("expected a signed const argument");
    };
    assert!(matches!(ast.expr(negative).kind, ExprKind::Unary { .. }));

    let GenericArg::Const(letter) = args(&ast, ast.param(take.params[4]).ty).args[0] else {
        panic!("expected a char const argument");
    };
    assert!(matches!(
        ast.expr(letter).kind,
        ExprKind::Lit(Literal::Char('A'))
    ));

    let nested = args(&ast, ast.param(take.params[5]).ty);
    let GenericArg::Type(inner) = nested.args[0] else {
        panic!("expected a nested type argument");
    };
    assert_eq!(args(&ast, inner).args.len(), 1);
}

#[test]
fn malformed_const_parameter_lists_report_and_recover() {
    let fixture = Fixture::new("struct Missing<const N> { value: i32 }");
    let ast = fixture.parse();
    assert_invariants(&fixture, &ast);
    assert!(
        fixture.codes().iter().any(|code| code == "E1002"),
        "missing const type is reported: {:?}",
        fixture.codes()
    );
}

#[test]
fn generic_forms_terminate_on_hostile_combinations() {
    for source in [
        "func f<T",
        "func f<T,",
        "func f<T:",
        "func f<T: +",
        "func f(x: Pair<",
        "func f(x: Pair<i32,",
        "func f(x: Pair<Pair<i32, bool>) {}",
        "func f() { Pair::<i32, bool>> { first: 1 }; }",
        "func f() { value.m<Pair<u8, bool>>(); }",
        "impl<T Pair<T> {",
        "impl Trait for",
    ] {
        let fixture = Fixture::new(source);
        let ast = fixture.parse();
        assert_invariants(&fixture, &ast);
    }
}
