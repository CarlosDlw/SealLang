//! Resolution of associated constants through qualified paths.
//!
//! A constant is a value, so it shares the value namespace with an associated
//! function: the tests below cover each spelling the language accepts, the
//! precedence between an inherent constant and a trait constant, and the two
//! ways a name can be unresolvable.

use seal_def::{DefId, DefKind};
use seal_symbol::Symbol;
use seal_ty::TyKind;

use crate::{ExprKind, Res, TraitConstLookup};

use super::support::{
    Fixture, PackageSpec, assert_invariants, function, lower_clean, path_res, tail,
};

const LIMIT: &str = "\
trait Limit { \
    const MAX: i32; \
    const MIN: i32 = 0; \
} \
struct Counter { hits: i32 } \
impl Limit for Counter { const MAX: i32 = 100; }";

#[test]
fn an_inherent_constant_resolves_through_its_type() {
    let (fixture, hir) = lower_clean(
        "struct Counter { hits: i32 } \
         impl Counter { const ZERO: i32 = 0; } \
         func main() -> i32 { Counter::ZERO }",
    );
    let counter = type_named(&fixture, &hir, "Counter");
    let zero = const_named(&fixture, &hir, counter, "ZERO");
    let (_, body) = function(&fixture, &hir, "main");
    let Res::AssocConst {
        constant,
        self_ty,
        trait_ref,
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    assert_eq!(constant, zero);
    assert_eq!(trait_ref, None, "an inherent constant has no trait");
    assert_eq!(adt_def(&hir, self_ty), counter);
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_implementation_constant_resolves_through_the_implemented_trait() {
    let (fixture, hir) = lower_clean(&format!("{LIMIT} func main() -> i32 {{ Counter::MAX }}"));
    let counter = type_named(&fixture, &hir, "Counter");
    let limit = trait_named(&fixture, &hir, "Limit");
    let max = const_named(&fixture, &hir, counter, "MAX");
    let (_, body) = function(&fixture, &hir, "main");
    let Res::AssocConst {
        constant,
        self_ty,
        trait_ref,
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    assert_eq!(constant, max, "the implementation defines the value");
    assert_eq!(adt_def(&hir, self_ty), counter);
    let trait_ref = trait_ref.expect("the constant belongs to a trait");
    assert_eq!(trait_ref.trait_def, limit);
    assert_eq!(adt_def(&hir, trait_ref.self_ty), counter);
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_inherited_default_resolves_to_the_trait_declaration() {
    let (fixture, hir) = lower_clean(&format!("{LIMIT} func main() -> i32 {{ Counter::MIN }}"));
    let limit = trait_named(&fixture, &hir, "Limit");
    let declaration = hir
        .trait_const(limit, fixture.interner.intern("MIN"))
        .expect("the trait declares MIN");
    let (_, body) = function(&fixture, &hir, "main");
    let Res::AssocConst {
        constant,
        trait_ref,
        ..
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    assert_eq!(constant, declaration, "the value comes from the default");
    assert_eq!(
        trait_ref
            .expect("the constant belongs to a trait")
            .trait_def,
        limit
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn self_names_a_constant_inside_a_trait_body() {
    let (fixture, hir) = lower_clean(
        "trait Limit { \
             const MAX: i32; \
             func doubled() -> i32 { Self::MAX * 2 } \
         }",
    );
    let limit = trait_named(&fixture, &hir, "Limit");
    let declaration = hir
        .trait_const(limit, fixture.interner.intern("MAX"))
        .expect("the trait declares MAX");
    let doubled = hir
        .trait_definition(limit)
        .and_then(|definition| {
            definition
                .method(fixture.interner.intern("doubled"))
                .map(|method| method.def)
        })
        .expect("the trait declares doubled");
    let body = hir.body_of(doubled).expect("the default has a body");
    let ExprKind::Binary { lhs, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected `Self::MAX * 2`");
    };
    let Res::AssocConst {
        constant,
        trait_ref,
        ..
    } = path_res(body, lhs)
    else {
        panic!("expected an associated constant read");
    };
    assert_eq!(constant, declaration);
    assert_eq!(
        trait_ref.expect("the read is symbolic").trait_def,
        limit,
        "the read selects the implementation's value"
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_type_parameter_names_a_constant_through_its_bound() {
    let (fixture, hir) = lower_clean(&format!(
        "{LIMIT} func read<T: Limit>() -> i32 {{ T::MAX }} func main() -> i32 {{ 0 }}"
    ));
    let (_, body) = function(&fixture, &hir, "read");
    let Res::AssocConst {
        self_ty, trait_ref, ..
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    assert!(
        matches!(hir.ty_ctxt().kind(self_ty), TyKind::Param(_)),
        "the qualifier stays the parameter"
    );
    assert!(
        trait_ref.is_some(),
        "the bound supplies the trait the value is selected through"
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn the_trait_qualified_form_names_a_constant() {
    let (fixture, hir) = lower_clean(&format!(
        "{LIMIT} func main() -> i32 {{ <Counter as Limit>::MAX }}"
    ));
    let counter = type_named(&fixture, &hir, "Counter");
    let limit = trait_named(&fixture, &hir, "Limit");
    let (_, body) = function(&fixture, &hir, "main");
    let Res::AssocConst {
        constant,
        self_ty,
        trait_ref,
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    assert_eq!(adt_def(&hir, self_ty), counter);
    let trait_ref = trait_ref.expect("the trait is written explicitly");
    assert_eq!(trait_ref.trait_def, limit);
    assert_eq!(
        constant,
        hir.trait_const(limit, fixture.interner.intern("MAX"))
            .expect("the trait declares MAX")
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn the_trait_qualified_form_names_an_associated_function() {
    let (fixture, hir) = lower_clean(
        "trait Limit { func zero() -> i32; } \
         struct Counter { hits: i32 } \
         impl Limit for Counter { func zero() -> i32 { 0 } } \
         func main() -> i32 { <Counter as Limit>::zero() }",
    );
    let limit = trait_named(&fixture, &hir, "Limit");
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    let Res::TraitFunction { trait_ref, .. } = path_res(body, callee) else {
        panic!("expected a symbolic trait function");
    };
    assert_eq!(trait_ref.trait_def, limit);
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_inherent_constant_wins_over_a_trait_constant() {
    let (fixture, hir) = lower_clean(
        "trait Limit { const MAX: i32; } \
         struct Counter { hits: i32 } \
         impl Limit for Counter { const MAX: i32 = 1; } \
         impl Counter { const MAX: i32 = 2; } \
         func main() -> i32 { Counter::MAX }",
    );
    let counter = type_named(&fixture, &hir, "Counter");
    let candidates = hir.inherent_consts(counter, fixture.interner.intern("MAX"));
    assert_eq!(candidates.len(), 1, "the inherent constant is registered");
    let inherent = candidates[0];
    let (_, body) = function(&fixture, &hir, "main");
    let Res::AssocConst {
        constant,
        trait_ref,
        ..
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    assert_eq!(constant, inherent);
    assert_eq!(trait_ref, None);
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_inherent_constant_wins_over_two_ambiguous_traits() {
    let (fixture, hir) = lower_clean(
        "trait Left { const MAX: i32; } \
         trait Right { const MAX: i32; } \
         struct Counter { hits: i32 } \
         impl Left for Counter { const MAX: i32 = 1; } \
         impl Right for Counter { const MAX: i32 = 2; } \
         impl Counter { const MAX: i32 = 3; } \
         func main() -> i32 { Counter::MAX }",
    );
    let counter = type_named(&fixture, &hir, "Counter");
    let inherent = hir.inherent_consts(counter, fixture.interner.intern("MAX"))[0];
    let (_, body) = function(&fixture, &hir, "main");
    let Res::AssocConst {
        constant,
        trait_ref,
        ..
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    assert_eq!(
        constant, inherent,
        "the inherent member shadows both traits"
    );
    assert_eq!(trait_ref, None);
    assert_invariants(&fixture, &hir);
}

#[test]
fn two_traits_declaring_one_constant_are_ambiguous() {
    let fixture = Fixture::new(
        "trait Left { const MAX: i32; } \
         trait Right { const MAX: i32; } \
         struct Counter { hits: i32 } \
         impl Left for Counter { const MAX: i32 = 1; } \
         impl Right for Counter { const MAX: i32 = 2; } \
         func main() -> i32 { Counter::MAX }",
    );
    let _ = fixture.lower();
    fixture.expect("E2028", "declared by more than one trait");
    expect_help(&fixture, "`Left`, `Right`");
}

#[test]
fn a_constant_and_a_function_with_one_name_are_ambiguous() {
    let fixture = Fixture::new(
        "trait Left { const MAX: i32; } \
         trait Right { func MAX() -> i32 { 2 } } \
         struct Counter { hits: i32 } \
         impl Left for Counter { const MAX: i32 = 1; } \
         impl Right for Counter { } \
         func main() -> i32 { Counter::MAX }",
    );
    let _ = fixture.lower();
    fixture.expect("E2028", "declared by more than one trait");
}

#[test]
fn an_unknown_qualified_name_is_reported() {
    let fixture =
        Fixture::new("struct Counter { hits: i32 } func main() -> i32 { Counter::MISSING }");
    let _ = fixture.lower();
    fixture.expect("E2018", "has no associated constant or function `MISSING`");
}

#[test]
fn a_trait_qualified_unknown_name_names_the_trait() {
    let fixture = Fixture::new(&format!(
        "{LIMIT} func main() -> i32 {{ <Counter as Limit>::MISSING }}"
    ));
    let _ = fixture.lower();
    fixture.expect(
        "E2018",
        "the trait `Limit` has no associated constant or function `MISSING`",
    );
}

#[test]
fn self_outside_an_owner_is_reported() {
    let fixture = Fixture::new("func main() -> i32 { Self::MAX }");
    let _ = fixture.lower();
    fixture.expect(
        "E2018",
        "`Self` names an associated value only inside a trait body",
    );
}

#[test]
fn a_configured_away_constant_is_not_found() {
    let fixture = Fixture::new(
        "trait Limit { const MAX: i32; } \
         struct Counter { hits: i32 } \
         impl Limit for Counter { @cfg(feature(\"extra\")) const MAX: i32 = 1; } \
         func main() -> i32 { Counter::MAX }",
    );
    let _ = fixture.lower();
    fixture.expect("E2018", "has no associated constant or function `MAX`");
}

#[test]
fn a_deprecated_constant_read_warns() {
    let fixture = Fixture::new(
        "struct Counter { hits: i32 } \
         impl Counter { @deprecated(since: \"0.2.0\") const ZERO: i32 = 0; } \
         func main() -> i32 { Counter::ZERO }",
    );
    let _ = fixture.lower();
    expect_deprecation(&fixture, "`ZERO` is deprecated since 0.2.0");
}

#[test]
fn a_qualified_method_call_requires_a_receiver_argument() {
    let fixture = Fixture::new(
        "trait Limit { func get(self: *Self) -> i32; } \
         struct Counter { hits: i32 } \
         impl Limit for Counter { func get(self: *Counter) -> i32 { (*self).hits } } \
         func main() -> i32 { <Counter as Limit>::get() }",
    );
    let _ = fixture.lower();
    fixture.expect("E3008", "requires a receiver argument");
}

#[test]
fn the_four_lookup_outcomes_are_reported_by_the_registry() {
    let (fixture, hir) = lower_clean(&format!(
        "{LIMIT} trait Other {{ const OTHER: i32; }} impl Other for Counter {{ const OTHER: i32 = 7; }}"
    ));
    let counter = type_named(&fixture, &hir, "Counter");
    let other = trait_named(&fixture, &hir, "Other");
    assert!(matches!(
        hir.trait_const_of(counter, fixture.interner.intern("MAX")),
        TraitConstLookup::Found { .. }
    ));
    assert!(matches!(
        hir.trait_const_of(counter, fixture.interner.intern("MIN")),
        TraitConstLookup::Default { .. }
    ));
    assert!(matches!(
        hir.trait_const_of(counter, fixture.interner.intern("OTHER")),
        TraitConstLookup::Found { .. }
    ));
    assert!(matches!(
        hir.trait_const_of(counter, fixture.interner.intern("MISSING")),
        TraitConstLookup::Missing
    ));
    assert_eq!(
        hir.trait_const_of(counter, fixture.interner.intern("MIN"))
            .trait_def(),
        Some(trait_named(&fixture, &hir, "Limit"))
    );
    assert_eq!(
        hir.trait_const_of(counter, fixture.interner.intern("OTHER"))
            .trait_def(),
        Some(other)
    );
    assert_invariants(&fixture, &hir);
}

fn type_named(fixture: &Fixture, hir: &crate::Hir, name: &str) -> DefId {
    let symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Struct && data.name == symbol)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no struct named `{name}`"))
}

fn trait_named(fixture: &Fixture, hir: &crate::Hir, name: &str) -> DefId {
    let symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Trait && data.name == symbol)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no trait named `{name}`"))
}

fn const_named(fixture: &Fixture, hir: &crate::Hir, type_def: DefId, name: &str) -> DefId {
    let symbol: Symbol = fixture.interner.intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::AssocConst && data.parent == Some(type_def) && data.name == symbol
        })
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no associated constant named `{name}`"))
}

#[test]
fn a_trait_declaration_carries_the_type_each_implementation_must_repeat() {
    let (fixture, hir) = lower_clean(LIMIT);
    let limit = trait_named(&fixture, &hir, "Limit");
    let declaration = hir
        .ty_ctxt()
        .trait_def(limit)
        .and_then(|definition| {
            definition
                .assoc_const(fixture.interner.intern("MAX"))
                .copied()
        })
        .expect("the declaration is part of the trait's semantic record");
    assert_eq!(declaration.ty, hir.ty_ctxt().int_ty(seal_ty::IntTy::I32));
    assert_eq!(
        hir.ty_ctxt().assoc_const_trait(declaration.def),
        Some(limit)
    );
    assert_eq!(
        hir.ty_ctxt()
            .assoc_const_def(declaration.def)
            .map(|declared| declared.name),
        Some(fixture.interner.intern("MAX"))
    );
    let names: Vec<&str> = hir
        .ty_ctxt()
        .trait_def(limit)
        .map(|definition| {
            definition
                .assoc_consts
                .iter()
                .map(|declared| fixture.interner.resolve(declared.name))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(names, vec!["MAX", "MIN"], "declaration order is kept");
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_declaration_of_type_self_is_lowered_in_the_trait_environment() {
    let (fixture, hir) = lower_clean("trait Zero { const ZERO: Self; }");
    let zero = trait_named(&fixture, &hir, "Zero");
    let declared = hir
        .ty_ctxt()
        .trait_def(zero)
        .and_then(|definition| {
            definition
                .assoc_const(fixture.interner.intern("ZERO"))
                .copied()
        })
        .expect("the declaration is registered");
    assert!(
        matches!(hir.ty_ctxt().kind(declared.ty), TyKind::Param(_)),
        "`Self` stays the trait's own parameter, got {:?}",
        hir.ty_ctxt().kind(declared.ty)
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_implementation_publishes_its_definitions_in_declaration_order() {
    let (fixture, hir) = lower_clean(
        "trait Limit { const MAX: i32; const MIN: i32 = 0; } \
         struct Counter { hits: i32 } \
         impl Limit for Counter { const MIN: i32 = 1; const MAX: i32 = 100; }",
    );
    let limit = trait_named(&fixture, &hir, "Limit");
    let implementation = hir
        .trait_impls()
        .into_iter()
        .next()
        .expect("the implementation is registered");
    let declared: Vec<&str> = implementation
        .assoc_consts
        .iter()
        .map(|(declaration, _)| {
            fixture
                .interner
                .resolve(hir.definitions().name(*declaration))
        })
        .collect();
    assert_eq!(
        declared,
        vec!["MAX", "MIN"],
        "the map follows the trait's declaration order, not the impl's"
    );
    for (_, definition) in &implementation.assoc_consts {
        assert_eq!(hir.definitions().kind(*definition), DefKind::AssocConst);
    }
    let max = hir
        .trait_const(limit, fixture.interner.intern("MAX"))
        .expect("the trait declares `MAX`");
    assert_eq!(
        implementation.assoc_const_declaration(
            implementation
                .assoc_const(max)
                .expect("the impl defines `MAX`")
        ),
        Some(max)
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_implementation_must_define_a_declaration_without_a_default() {
    let fixture = Fixture::new(
        "trait Limit { const MAX: i32; } \
         struct Counter { hits: i32 } \
         impl Limit for Counter {}",
    );
    let hir = fixture.lower();
    fixture.expect(
        "E3138",
        "requires the associated constant `MAX`, which `Counter` does not define",
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_definition_the_trait_does_not_declare_is_reported() {
    let fixture = Fixture::new(
        "trait Limit { const MAX: i32; } \
         struct Counter { hits: i32 } \
         impl Limit for Counter { const MAX: i32 = 1; const OTHER: i32 = 2; }",
    );
    let hir = fixture.lower();
    fixture.expect(
        "E3139",
        "the trait `Limit` does not declare the associated constant `OTHER`",
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn a_concrete_projection_selects_the_implementation_that_answers_it() {
    let (fixture, hir) = lower_clean(&format!("{LIMIT} func main() -> i32 {{ Counter::MAX }}"));
    let counter = type_named(&fixture, &hir, "Counter");
    let max = const_named(&fixture, &hir, counter, "MAX");
    let (_, body) = function(&fixture, &hir, "main");
    let Res::AssocConst {
        constant,
        trait_ref,
        ..
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    let reference = seal_ty::ConstRef::Projection {
        constant,
        trait_ref: trait_ref.expect("the read goes through the trait"),
    };
    let instance = hir
        .const_instance(reference)
        .expect("the implementation answers the read");
    assert_eq!(
        instance.def, max,
        "the implementation defines the constant it answers with"
    );
    assert_invariants(&fixture, &hir);
}

#[test]
fn an_open_projection_over_a_parameter_selects_no_implementation() {
    let (fixture, hir) = lower_clean(&format!(
        "{LIMIT} func read<T: Limit>() -> i32 {{ T::MAX }}"
    ));
    let (_, body) = function(&fixture, &hir, "read");
    let Res::AssocConst {
        constant,
        trait_ref,
        ..
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    let reference = seal_ty::ConstRef::Projection {
        constant,
        trait_ref: trait_ref.expect("the read goes through the trait"),
    };
    assert_eq!(
        hir.const_instance(reference),
        None,
        "an open parameter has no implementation to answer the read"
    );
    assert_invariants(&fixture, &hir);
}

fn adt_def(hir: &crate::Hir, ty: seal_ty::TyId) -> DefId {
    match hir.ty_ctxt().kind(ty) {
        TyKind::Adt { adt, .. } => hir.ty_ctxt().adt(adt).def,
        other => panic!("expected an aggregate type, got {other:?}"),
    }
}

/// Asserts that one diagnostic carries a help text containing `fragment`.
fn expect_help(fixture: &Fixture, fragment: &str) {
    let diagnostics = fixture.diagnostics();
    assert!(
        diagnostics
            .iter()
            .flat_map(|diagnostic| diagnostic.helps())
            .any(|help| help.contains(fragment)),
        "expected a help containing {fragment:?}, got {:?}",
        diagnostics
            .iter()
            .flat_map(|diagnostic| diagnostic.helps())
            .collect::<Vec<_>>()
    );
}

/// Asserts that lowering reported a deprecation warning containing `fragment`.
fn expect_deprecation(fixture: &Fixture, fragment: &str) {
    let diagnostics = fixture.diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message().contains(fragment)),
        "expected a deprecation warning containing {fragment:?}, got {:?}",
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message().to_owned())
            .collect::<Vec<_>>()
    );
}

/// Builds a two-package fixture whose first package is named `core`.
fn with_core(source: &'static str, main: &'static str) -> Fixture {
    fn files(entry: (&'static str, &'static str)) -> &'static [(&'static str, &'static str)] {
        Box::leak(Box::new([entry]))
    }
    Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: files(("num.sl", source)),
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "app",
            files: files(("main.sl", main)),
            exposed: &[],
            dependencies: &[("core", 0)],
        },
    ])
    .stdlib(0)
}

#[test]
fn the_core_package_gives_a_primitive_an_inherent_constant() {
    let fixture = with_core(
        "impl i32 { const MAX: i32 = 42; }",
        "func main() -> i32 { i32::MAX }",
    );
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let max = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| fixture.interner.resolve(data.name) == "MAX")
        .map(|(id, _)| id)
        .expect("the constant is declared");
    let (_, body) = function(&fixture, &hir, "main");
    let Res::AssocConst {
        constant,
        trait_ref,
        ..
    } = path_res(body, tail(body))
    else {
        panic!("expected an associated constant read");
    };
    assert_eq!(constant, max);
    assert_eq!(trait_ref, None, "an inherent constant has no trait");
}

#[test]
fn a_standard_library_package_other_than_core_may_give_a_primitive_an_inherent_function() {
    fn files(entry: (&'static str, &'static str)) -> &'static [(&'static str, &'static str)] {
        Box::leak(Box::new([entry]))
    }
    let fixture = Fixture::from_packages(&[
        PackageSpec {
            name: "core",
            files: files(("lib.sl", "// the core package is present and empty")),
            exposed: &[],
            dependencies: &[],
        },
        PackageSpec {
            name: "std",
            files: files((
                "lib.sl",
                "impl i32 { func doubled(self: *i32) -> i32 { *self * 2 } }",
            )),
            exposed: &[],
            dependencies: &[("core", 0)],
        },
        PackageSpec {
            name: "app",
            files: files(("main.sl", "func main() -> i32 { 21.doubled() }")),
            exposed: &[],
            dependencies: &[("std", 1)],
        },
    ])
    .stdlib(0)
    .stdlib(1);
    let _ = fixture.lower_packages();
    fixture.assert_clean();
}

#[test]
fn the_core_package_gives_a_primitive_an_inherent_function() {
    let fixture = with_core(
        "impl i32 { func answer() -> i32 { 42 } }",
        "func main() -> i32 { i32::answer() }",
    );
    let hir = fixture.lower_packages();
    fixture.assert_clean();
    let answer = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| fixture.interner.resolve(data.name) == "answer")
        .map(|(id, _)| id)
        .expect("the function is declared");
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Call { callee, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a call");
    };
    let Res::Function(function) = path_res(body, callee) else {
        panic!("expected an associated function read");
    };
    assert_eq!(function, answer);
}

#[test]
fn another_package_cannot_give_a_primitive_an_inherent_impl() {
    let fixture = Fixture::from_packages(&[PackageSpec {
        name: "app",
        files: &[(
            "main.sl",
            "impl i32 { const MAX: i32 = 42; }\nfunc main() -> i32 { i32::MAX }",
        )],
        exposed: &[],
        dependencies: &[],
    }]);
    let _ = fixture.lower_packages();
    fixture.expect(
        "E2082",
        "inherent implementations for `i32` may only be declared in a standard-library package",
    );
    fixture.expect("E2018", "has no associated function or constant `MAX`");
}
