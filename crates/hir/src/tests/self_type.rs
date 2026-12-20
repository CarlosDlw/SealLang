//! Receiver shorthand, concrete `Self` construction, and `Self` patterns.

use seal_def::{DefId, DefKind};
use seal_ty::{RefKind, TyKind};

use super::support::{Fixture, PackageSpec, assert_invariants, lower_clean, tail};
use crate::pattern::PatternKind;
use crate::{ExprKind, ReceiverKind, Res, TraitMethodLookup};

fn type_def(fixture: &Fixture, hir: &crate::Hir, name: &str) -> DefId {
    let symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            matches!(data.kind, DefKind::Struct | DefKind::Enum | DefKind::Union)
                && data.name == symbol
        })
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no type named `{name}`"))
}

fn trait_def(fixture: &Fixture, hir: &crate::Hir, name: &str) -> DefId {
    let symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Trait && data.name == symbol)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no trait named `{name}`"))
}

fn method_def(fixture: &Fixture, hir: &crate::Hir, owner: DefId, name: &str) -> DefId {
    hir.method(owner, fixture.interner.intern(name))
        .unwrap_or_else(|| panic!("no method `{name}`"))
}

fn body_of(hir: &crate::Hir, definition: DefId) -> &crate::Body {
    hir.body_of(definition)
        .unwrap_or_else(|| panic!("no body for {definition:?}"))
}

fn path_res_at(body: &crate::Body, expr: crate::HirExprId) -> Res {
    match body.expr(expr).kind.clone() {
        ExprKind::Path { res, .. } => res,
        other => panic!("expected a path, got {other:?}"),
    }
}

#[test]
fn shorthand_receivers_resolve_to_the_same_receiver_kinds() {
    let (fixture, hir) = lower_clean(
        "struct Counter { hits: i32 } \
         trait Access { \
             func read(self) -> i32; \
             func bump(*mut self); \
         } \
         impl Access for Counter { \
             func read(self) -> i32 { (*self).hits } \
             func bump(*mut self) { (*self).hits = 1; } \
         } \
         impl Counter { \
             func take(self) -> i32 { self.hits } \
             func peek(*self) -> i32 { (*self).hits } \
             func update(*mut self) { (*self).hits = 1; } \
             func tied<'a>(*'a self) -> i32 { (*self).hits } \
             func retied<'a>(*mut 'a self) -> i32 { (*self).hits } \
         }",
    );
    let counter = type_def(&fixture, &hir, "Counter");
    for (name, kind) in [
        ("take", ReceiverKind::Value),
        ("peek", ReceiverKind::Shared),
        ("update", ReceiverKind::Exclusive),
    ] {
        let method = method_def(&fixture, &hir, counter, name);
        assert_eq!(hir.receiver(method), Some(kind), "{name}");
    }
    let access = trait_def(&fixture, &hir, "Access");
    for (name, kind) in [
        ("read", ReceiverKind::Value),
        ("bump", ReceiverKind::Exclusive),
    ] {
        let TraitMethodLookup::Found { function, .. } =
            hir.trait_method(counter, fixture.interner.intern(name))
        else {
            panic!("`{name}` is implemented");
        };
        assert_eq!(hir.receiver(function), Some(kind), "{name}");
        assert_eq!(
            hir.definitions().get(function).parent,
            Some(counter),
            "{name}"
        );
    }
    let trait_definition = hir
        .trait_definition(access)
        .expect("Access has a trait definition");
    assert_eq!(
        trait_definition
            .method(fixture.interner.intern("read"))
            .and_then(|method| method.receiver),
        Some(seal_ty::TraitMethodReceiver { reference: None })
    );
    assert_eq!(
        trait_definition
            .method(fixture.interner.intern("bump"))
            .and_then(|method| method.receiver),
        Some(seal_ty::TraitMethodReceiver {
            reference: Some(RefKind::Exclusive),
        })
    );

    let (fixture, hir) = lower_clean(
        "struct Counter { hits: i32 } \
         trait Access { \
             func read(self) -> i32 { 7 } \
             func peek(*self) -> i32 { (*self).hits } \
         }",
    );
    let access = trait_def(&fixture, &hir, "Access");
    let trait_definition = hir
        .trait_definition(access)
        .expect("Access has a trait definition");
    assert_eq!(
        trait_definition
            .method(fixture.interner.intern("read"))
            .and_then(|method| method.receiver),
        Some(seal_ty::TraitMethodReceiver { reference: None })
    );
    assert_eq!(
        trait_definition
            .method(fixture.interner.intern("peek"))
            .and_then(|method| method.receiver),
        Some(seal_ty::TraitMethodReceiver {
            reference: Some(RefKind::Shared),
        })
    );
    assert_invariants(&fixture, &hir);

    let fixture =
        Fixture::new("struct Counter { hits: i32 } impl Counter { func raw(*raw self) {} }");
    let _ = fixture.lower();
    fixture.expect("E2016", "not a valid receiver");

    let fixture =
        Fixture::new("struct Counter { hits: i32 } impl Counter { func bad(*raw mut self) {} }");
    let _ = fixture.lower();
    fixture.expect("E2016", "not a valid receiver");

    let fixture = Fixture::new("func free(self) {}");
    let _ = fixture.lower();
    fixture.expect("E2059", "`Self` is only allowed in a trait or impl context");
}

#[test]
fn self_constructs_structs_unions_and_enums() {
    let (fixture, hir) = lower_clean(
        "struct Pair<T> { left: T, right: T } \
         union Bits { value: u32 } \
         enum Mode { Idle, Code(i32), Named { value: i32 } } \
         impl<T> Pair<T> { \
             func make(left: T, right: T) -> Self { \
                 Self { left: left, right: right } \
             } \
         } \
         impl Bits { \
             func from_value(value: u32) -> Self { Self { value: value } } \
         } \
         impl Mode { \
             func idle() -> Self { Self::Idle } \
             func code(value: i32) -> Self { Self::Code(value) } \
             func named(value: i32) -> Self { Self::Named { value: value } } \
             func label(self) -> i32 { \
                 match self { \
                     Self::Idle => 0, \
                     Self::Code(value) => value, \
                     Self::Named { value } => value, \
                 } \
             } \
         }",
    );
    assert!(fixture.codes().is_empty(), "{:?}", fixture.codes());
    let pair = type_def(&fixture, &hir, "Pair");
    let make = method_def(&fixture, &hir, pair, "make");
    let pair_body = body_of(&hir, make);
    let ExprKind::Struct {
        adt,
        args,
        fields,
        regions,
    } = pair_body.expr(tail(pair_body)).kind.clone()
    else {
        panic!("expected a `Self {{ ... }}` struct literal");
    };
    assert_eq!(adt, pair);
    assert_eq!(fields.len(), 2);
    assert!(regions.is_none());
    let args = args.expect("a generic impl passes its own arguments to `Self`");
    let arguments = hir.ty_ctxt().substs_args(args);
    assert_eq!(arguments.len(), 1);
    assert!(
        matches!(arguments[0], seal_ty::GenericArg::Type(ty) if matches!(hir.ty_ctxt().kind(ty), TyKind::Param(_)))
    );

    let bits = type_def(&fixture, &hir, "Bits");
    let from_value = method_def(&fixture, &hir, bits, "from_value");
    let bits_body = body_of(&hir, from_value);
    let ExprKind::Struct {
        adt, fields, args, ..
    } = bits_body.expr(tail(bits_body)).kind.clone()
    else {
        panic!("expected a `Self {{ ... }}` union literal");
    };
    assert_eq!(adt, bits);
    assert_eq!(fields.len(), 1);
    assert!(
        hir.ty_ctxt()
            .substs_args(args.expect("an empty argument list is explicit"))
            .is_empty()
    );

    let mode = type_def(&fixture, &hir, "Mode");
    let idle = method_def(&fixture, &hir, mode, "idle");
    let idle_body = body_of(&hir, idle);
    let ExprKind::Variant {
        adt, fields, args, ..
    } = idle_body.expr(tail(idle_body)).kind.clone()
    else {
        panic!("expected `Self::Idle`");
    };
    assert_eq!(adt, mode);
    assert!(fields.is_empty());
    assert!(args.is_some());

    let code = method_def(&fixture, &hir, mode, "code");
    let code_body = body_of(&hir, code);
    let ExprKind::Variant {
        adt, fields, args, ..
    } = code_body.expr(tail(code_body)).kind.clone()
    else {
        panic!("expected `Self::Code(...)`");
    };
    assert_eq!(adt, mode);
    assert_eq!(fields.len(), 1);
    assert!(args.is_some());

    let named = method_def(&fixture, &hir, mode, "named");
    let named_body = body_of(&hir, named);
    let ExprKind::Variant {
        adt, fields, args, ..
    } = named_body.expr(tail(named_body)).kind.clone()
    else {
        panic!("expected `Self::Named {{ ... }}`");
    };
    assert_eq!(adt, mode);
    assert_eq!(fields.len(), 1);
    assert!(args.is_some());

    let label = method_def(&fixture, &hir, mode, "label");
    let label_body = body_of(&hir, label);
    let ExprKind::Match { arms, .. } = label_body.expr(tail(label_body)).kind.clone() else {
        panic!("expected a match");
    };
    let variants: Vec<_> = arms
        .iter()
        .map(|arm| match &label_body.pattern(arm.pattern).kind {
            PatternKind::Variant { adt, fields, .. } => (*adt, fields.len()),
            other => panic!("expected a `Self::Variant` pattern, got {other:?}"),
        })
        .collect();
    assert_eq!(variants, vec![(mode, 0), (mode, 1), (mode, 1)]);
    assert_invariants(&fixture, &hir);
}

#[test]
fn self_keeps_regions_aliases_and_associated_values() {
    let (fixture, hir) = lower_clean(
        "struct Held<'a> { value: *'a i32 } \
         impl<'a> Held<'a> { \
             func wrap(value: *'a i32) -> Self { Self { value: value } } \
         } \
         struct Pair<T> { value: T } \
         type IntPair = Pair<i32>; \
         impl IntPair { \
             func zero() -> Self { Self { value: 0 } } \
         }",
    );
    assert!(fixture.codes().is_empty(), "{:?}", fixture.codes());
    let held = type_def(&fixture, &hir, "Held");
    let wrap = method_def(&fixture, &hir, held, "wrap");
    let body = body_of(&hir, wrap);
    let ExprKind::Struct { adt, regions, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a held literal");
    };
    assert_eq!(adt, held);
    let regions = regions.expect("the construction carries the impl's region");
    assert_eq!(hir.ty_ctxt().region_list_len(regions), 1);

    let pair = type_def(&fixture, &hir, "Pair");
    let zero = method_def(&fixture, &hir, pair, "zero");
    let body = body_of(&hir, zero);
    let ExprKind::Struct { adt, args, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected an aliased struct literal");
    };
    assert_eq!(adt, pair);
    let args = hir
        .ty_ctxt()
        .substs_args(args.expect("the alias provides the arguments"));
    assert!(
        matches!(args[0], seal_ty::GenericArg::Type(ty) if matches!(hir.ty_ctxt().kind(ty), TyKind::Int(_)))
    );
    assert_invariants(&fixture, &hir);

    let (fixture, hir) = lower_clean(
        "struct Counter { hits: i32 } \
         trait Limit { const MAX: i32; func base() -> i32; } \
         impl Limit for Counter { const MAX: i32 = 5; func base() -> i32 { 1 } } \
         impl Counter { \
             const ZERO: i32 = 0; \
             func make() -> Self { Self { hits: 0 } } \
             func from() -> Self { Self::make() } \
             func zero() -> i32 { Self::ZERO } \
             func limit() -> i32 { Self::MAX } \
             func bounded() -> i32 { Self::base() } \
         }",
    );
    assert!(fixture.codes().is_empty(), "{:?}", fixture.codes());
    let counter = type_def(&fixture, &hir, "Counter");
    let limit = trait_def(&fixture, &hir, "Limit");
    let make = method_def(&fixture, &hir, counter, "make");
    let zero = method_def(&fixture, &hir, counter, "zero");
    let limit_method = method_def(&fixture, &hir, counter, "limit");

    let from = method_def(&fixture, &hir, counter, "from");
    let from_body = body_of(&hir, from);
    let ExprKind::Call { callee, .. } = from_body.expr(tail(from_body)).kind.clone() else {
        panic!("expected a call");
    };
    assert!(matches!(
        path_res_at(from_body, callee),
        Res::Function(function) if function == make
    ));

    let zero_body = body_of(&hir, zero);
    assert!(matches!(
        path_res_at(zero_body, tail(zero_body)),
        Res::AssocConst { constant, .. } if constant == method_def_const(&fixture, &hir, counter, "ZERO")
    ));

    let limit_body = body_of(&hir, limit_method);
    let Res::AssocConst { trait_ref, .. } = path_res_at(limit_body, tail(limit_body)) else {
        panic!("expected `Self::MAX` to read the trait constant");
    };
    assert_eq!(
        trait_ref
            .expect("the constant comes from a trait")
            .trait_def,
        limit
    );

    let bounded = method_def(&fixture, &hir, counter, "bounded");
    let bounded_body = body_of(&hir, bounded);
    let ExprKind::Call { callee, .. } = bounded_body.expr(tail(bounded_body)).kind.clone() else {
        panic!("expected a call");
    };
    assert!(matches!(
        path_res_at(bounded_body, callee),
        Res::Function(_) | Res::TraitFunction { .. } | Res::InferredTraitFunction { .. }
    ));
    assert_invariants(&fixture, &hir);
}

fn method_def_const(fixture: &Fixture, hir: &crate::Hir, owner: DefId, name: &str) -> DefId {
    let symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::AssocConst && data.parent == Some(owner) && data.name == symbol
        })
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no associated constant `{name}`"))
}

#[test]
fn self_associated_values_work_for_primitives_and_non_nominal_trait_impls() {
    let (fixture, hir) = lower_clean(
        "trait Value { const N: i32; func read() -> i32; } \
         impl Value for i32 { \
             const N: i32 = 3; \
             func read() -> i32 { Self::N } \
         } \
         struct Counter { hits: i32 } \
         trait Tag { const MARK: i32; func mark() -> i32; } \
         impl Tag for *Counter { \
             const MARK: i32 = 4; \
             func mark() -> i32 { Self::MARK } \
         }",
    );
    assert!(fixture.codes().is_empty(), "{:?}", fixture.codes());
    let value = trait_def(&fixture, &hir, "Value");
    let read = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Function
                && data.parent.map(|parent| hir.definitions().kind(parent)) == Some(DefKind::Impl)
                && fixture.symbol(data.name) == "read"
        })
        .map(|(id, _)| id)
        .expect("the primitive impl defines read");
    let body = body_of(&hir, read);
    let Res::AssocConst { trait_ref, .. } = path_res_at(body, tail(body)) else {
        panic!("expected `Self::N`");
    };
    assert_eq!(
        trait_ref
            .expect("the primitive trait impl provides the constant")
            .trait_def,
        value
    );

    let tag = trait_def(&fixture, &hir, "Tag");
    let mark = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Function && fixture.symbol(data.name) == "mark")
        .map(|(id, _)| id)
        .expect("the reference impl defines mark");
    let body = body_of(&hir, mark);
    let Res::AssocConst { trait_ref, .. } = path_res_at(body, tail(body)) else {
        panic!("expected `Self::MARK`");
    };
    assert_eq!(
        trait_ref
            .expect("the trait impl provides the constant")
            .trait_def,
        tag
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn self_names_primitive_associated_items_inside_core() {
    fn files(entry: (&'static str, &'static str)) -> &'static [(&'static str, &'static str)] {
        Box::leak(Box::new([entry]))
    }
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: files((
                "num.sl",
                "impl i32 { \
                     const PINNED: i32 = 9; \
                     func answer() -> i32 { Self::PINNED } \
                     func call() -> i32 { Self::answer() } \
                 }",
            )),
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: files(("main.sl", "func main() -> i32 { i32::PINNED }")),
            exposed: &[],
            dependencies: &[("core", 0)],
        },
    ])
    .stdlib(0);
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let find = |name: &str| {
        hir.definitions()
            .iter_enumerated()
            .find(|(_, data)| data.kind == DefKind::Function && fixture.symbol(data.name) == name)
            .map(|(id, _)| id)
            .unwrap_or_else(|| panic!("no function `{name}`"))
    };
    let answer = find("answer");
    let pin = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::AssocConst && fixture.symbol(data.name) == "PINNED")
        .map(|(id, _)| id)
        .expect("the primitive impl declares PINNED");
    let body = body_of(&hir, answer);
    assert!(matches!(
        path_res_at(body, tail(body)),
        Res::AssocConst { constant, trait_ref: None, .. } if constant == pin
    ));
    let call = find("call");
    let body = body_of(&hir, call);
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    assert!(matches!(
        path_res_at(body, callee),
        Res::Function(function) if function == answer
    ));
}

#[test]
fn self_errors_are_specific_to_the_context() {
    let fixture = Fixture::new("trait Factory { func make() -> i32 { Self { hits: 0 } } }");
    let _ = fixture.lower();
    fixture.expect("E2128", "`Self` does not name a struct, enum, or union");

    let fixture = Fixture::new(
        "trait Factory { func check(self) -> i32 { match self { Self { hits } => hits } } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2128", "`Self` does not name a struct, enum, or union");

    let fixture =
        Fixture::new("struct Counter { hits: i32 } func main() -> Counter { Self { hits: 0 } }");
    let _ = fixture.lower();
    fixture.expect("E2059", "`Self` is only allowed in a trait or impl context");

    let fixture = Fixture::new("struct Counter { hits: i32 } func main() -> i32 { Self::MAX }");
    let _ = fixture.lower();
    fixture.expect("E2059", "`Self` is only allowed in a trait or impl context");

    let fixture = Fixture::new(
        "struct Counter { hits: i32 } \
         trait Tag { func label() -> i32; } \
         impl Tag for *Counter { func label() -> i32 { Self { hits: 0 } } }",
    );
    let _ = fixture.lower();
    fixture.expect(
        "E2128",
        "`Self` names `*Counter`, which is not a struct, enum, or union",
    );

    let fixture = Fixture::new(
        "struct Counter { hits: i32 } \
         impl Counter { func bad() -> Self { Self::<i32> { hits: 0 } } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2053", "`Self` does not take type arguments");

    let fixture = Fixture::new(
        "enum Mode { On } \
         impl Mode { func bad() -> i32 { match 1 { Self::Off => 0 } } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2032", "has no variant `Off`");

    let fixture = Fixture::new(
        "struct Point { x: i32 } \
         impl Point { func bad() -> i32 { match 1 { Self { y } => y } } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2046", "has no field `y`");
}
