//! Union lowering, field validation, and the union API surface.

use seal_def::{DefId, DefKind};
use seal_ty::{AdtKind, TyKind};

use crate::CfgEnvironment;

use super::support::{Fixture, function, lower_clean, tail};
use crate::{ExprKind, Hir, Res};

fn union_def(fixture: &Fixture, hir: &Hir, name: &str) -> DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Union && fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no union named `{name}`"))
}

#[test]
fn a_union_declaration_registers_an_aggregate_with_its_fields() {
    let (fixture, hir) = lower_clean("union Value { integer: u32, float: f32 } func main() {}");
    let definition = union_def(&fixture, &hir, "Value");
    let adt = hir.adt(definition).expect("the union has an aggregate");
    let data = hir.ty_ctxt().adt(adt);
    assert_eq!(data.kind, AdtKind::Union);
    assert!(data.is_union());
    assert!(!data.is_struct());
    assert!(data.variants.is_empty());
    assert_eq!(data.fields.len(), 2);
    assert_eq!(
        fixture.symbol(data.fields[0].name.expect("named field")),
        "integer"
    );
    assert_eq!(
        fixture.symbol(data.fields[1].name.expect("named field")),
        "float"
    );

    let field = hir.definitions().get(data.fields[0].def);
    assert_eq!(field.kind, DefKind::Field);
    assert_eq!(field.parent, Some(definition));
    assert!(matches!(
        hir.ty_ctxt().kind(data.fields[0].ty),
        TyKind::Uint(_)
    ));
}

#[test]
fn a_generic_union_substitutes_its_field_types() {
    let (fixture, hir) = lower_clean(
        "union Slot<T: Copy> where T: Copy { value: T } \
         func main() -> Slot<u32> { Slot { value: 7u32 } }",
    );
    let definition = union_def(&fixture, &hir, "Slot");
    let adt = hir.adt(definition).expect("the union has an aggregate");
    let data = hir.ty_ctxt().adt(adt);
    assert!(matches!(
        hir.ty_ctxt().kind(data.fields[0].ty),
        TyKind::Param(_)
    ));

    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Struct {
        adt: literal,
        fields,
        ..
    } = body.expr(tail(body)).kind.clone()
    else {
        panic!("expected a union literal");
    };
    assert_eq!(literal, definition);
    assert_eq!(fields.len(), 1);
    assert_eq!(fixture.symbol(hir.definitions().name(fields[0].0)), "value");
}

#[test]
fn union_shorthand_initializers_resolve_the_value_binding() {
    let (fixture, hir) = lower_clean(
        "union Value { integer: u32 } \
         func main(integer: u32) -> Value { Value { integer } }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Struct { fields, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a union literal");
    };
    assert_eq!(fields.len(), 1);
    let ExprKind::Path {
        res: Res::Local(resolved),
        ..
    } = body.expr(fields[0].1).kind.clone()
    else {
        panic!("a shorthand union field value resolves to a local");
    };
    assert_eq!(resolved, body.params[0].def);

    let fixture = Fixture::new(
        "union Value { integer: u32, float: f32 } \
         func main(integer: u32, float: f32) -> Value { Value { integer, float } }",
    );
    let _ = fixture.lower();
    fixture.expect("E2111", "initializes 2 field(s)");
}

#[test]
fn a_union_literal_resolves_its_one_field() {
    let (fixture, hir) = lower_clean(
        "union Value { integer: u32, float: f32 } \
         func main() -> Value { Value { float: 1.5 } }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Struct { fields, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a union literal");
    };
    assert_eq!(fields.len(), 1);
    assert_eq!(fixture.symbol(hir.definitions().name(fields[0].0)), "float");
}

#[test]
fn duplicate_field_names_are_rejected() {
    let fixture = Fixture::new("union Dup { a: u32, a: f32 } func main() {}");
    let _ = fixture.lower();
    fixture.expect("E2006", "declared twice");
}

#[test]
fn an_empty_union_is_rejected() {
    let fixture = Fixture::new("union Empty {} func main() {}");
    let _ = fixture.lower();
    fixture.expect("E2110", "declares no fields");
}

#[test]
fn a_recursive_union_field_is_rejected_but_a_pointer_is_accepted() {
    let fixture = Fixture::new("union Node { next: Node } func main() {}");
    let _ = fixture.lower();
    fixture.expect("E3016", "recursive by value");

    let (fixture, hir) = lower_clean("union Node { next: *raw Node, value: u32 } func main() {}");
    let definition = union_def(&fixture, &hir, "Node");
    let adt = hir.adt(definition).expect("the union has an aggregate");
    assert_eq!(hir.ty_ctxt().adt(adt).fields.len(), 2);
}

#[test]
fn an_unsized_union_field_is_rejected() {
    let fixture = Fixture::new("union Text { body: [u8] } func main() {}");
    let _ = fixture.lower();
    fixture.expect("E3010", "unsized type");

    let fixture = Fixture::new(
        "struct Tail<T: ?Sized> { tail: T } \
         union Nested { body: Tail<[u8]>, word: u64 } func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect("E3010", "unsized type `Tail<[u8]>`");
}

#[test]
fn a_droppable_field_is_rejected_but_a_dropless_one_is_accepted() {
    let fixture = Fixture::new(
        "struct Holder { tag: u32 } \
         impl Drop for Holder { func drop(self: *mut Holder) {} } \
         union Value { holder: Holder } \
         func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2112", "may run a destructor");

    // A struct is droppable when one of its fields is.
    let fixture = Fixture::new(
        "struct Leaf { tag: u32 } \
         impl Drop for Leaf { func drop(self: *mut Leaf) {} } \
         struct Holder { leaf: Leaf } \
         union Value { holder: Holder } \
         func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect("E2112", "may run a destructor");

    let (fixture, hir) = lower_clean(
        "struct Pair { x: u32, y: u32 } \
         union Value { pair: Pair, bytes: [u8; 4], pair_tuple: (u32, u32) } \
         func main() {}",
    );
    let definition = union_def(&fixture, &hir, "Value");
    let adt = hir.adt(definition).expect("the union has an aggregate");
    assert_eq!(hir.ty_ctxt().adt(adt).fields.len(), 3);
}

#[test]
fn a_parameter_field_requires_a_copy_bound() {
    let fixture = Fixture::new("union Slot<T> { value: T } func main() {}");
    let _ = fixture.lower();
    fixture.expect("E2112", "may run a destructor");

    let (fixture, hir) = lower_clean("union Slot<T: Copy> { value: T } func main() {}");
    let definition = union_def(&fixture, &hir, "Slot");
    assert!(hir.adt(definition).is_some());
}

#[test]
fn a_nested_union_is_accepted() {
    let (fixture, hir) = lower_clean(
        "union Inner { value: u32 } \
         union Outer { inner: Inner, tag: u32 } \
         func main() {}",
    );
    let inner = union_def(&fixture, &hir, "Inner");
    let outer = union_def(&fixture, &hir, "Outer");
    let outer_adt = hir.adt(outer).expect("the outer union has an aggregate");
    let field_ty = hir.ty_ctxt().adt(outer_adt).fields[0].ty;
    let TyKind::Adt { adt, .. } = hir.ty_ctxt().kind(field_ty) else {
        panic!("expected a nested aggregate field");
    };
    assert_eq!(
        adt,
        hir.adt(inner).expect("the inner union has an aggregate")
    );
}

#[test]
fn a_union_alias_constructs_the_underlying_union() {
    let (fixture, hir) = lower_clean(
        "union Value { integer: u32 } \
         type Alias = Value; \
         func main() -> Alias { Alias { integer: 1u32 } }",
    );
    let (_, body) = function(&fixture, &hir, "main");
    let ExprKind::Struct { adt, fields, .. } = body.expr(tail(body)).kind.clone() else {
        panic!("expected a union literal through the alias");
    };
    assert_eq!(fixture.symbol(hir.definitions().name(adt)), "Value");
    assert_eq!(fields.len(), 1);
}

#[test]
fn copy_and_drop_impls_follow_the_aggregate_rules() {
    let (fixture, hir) = lower_clean(
        "union Value { integer: u32 } \
         impl Copy for Value {} \
         func main() {}",
    );
    assert!(fixture.diagnostics().is_empty());
    let definition = union_def(&fixture, &hir, "Value");
    let adt = hir.adt(definition).expect("the union has an aggregate");
    assert!(hir.ty_ctxt().is_copy(hir.ty_ctxt().adt_ty(adt)));

    let fixture = Fixture::new(
        "union Value { integer: u32 } \
         impl Copy for Value {} \
         impl Drop for Value { func drop(self: *mut Value) {} } \
         func main() {}",
    );
    let _ = fixture.lower();
    fixture.expect(
        "E3068",
        "cannot implement `Copy` because it implements `Drop`",
    );

    let (fixture, hir) = lower_clean(
        "union Value { integer: u32 } \
         impl Drop for Value { func drop(self: *mut Value) {} } \
         func main() {}",
    );
    let definition = union_def(&fixture, &hir, "Value");
    assert!(
        hir.ty_ctxt()
            .drop_method(hir.adt(definition).expect("aggregate"))
            .is_some()
    );
}

#[test]
fn a_public_union_and_its_public_fields_are_api() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "public union Value { public integer: u32, private float: f32 } \
         func main() {}",
    )]);
    let hir = fixture.lower_package();
    fixture.assert_clean();
    let definition = union_def(&fixture, &hir, "Value");
    assert!(hir.is_public_api(definition));
    let adt = hir.adt(definition).expect("the union has an aggregate");
    let fields = hir.ty_ctxt().adt(adt).fields.clone();
    assert_eq!(
        hir.definitions().get(fields[0].def).visibility,
        seal_def::Visibility::Public
    );
    assert_eq!(
        hir.definitions().get(fields[1].def).visibility,
        seal_def::Visibility::Private
    );
}

#[test]
fn a_disabled_union_is_not_lowered() {
    let fixture = Fixture::package(&[(
        "main.sl",
        "cfg(target.os == \"windows\") union Hidden { value: u32 }\n\
         union Visible { value: u32 }\n\
         func main() {}",
    )]);
    let hir = fixture.lower_package_with_cfg(CfgEnvironment::default());
    fixture.assert_clean();
    assert!(
        hir.definitions()
            .iter()
            .all(|definition| definition.kind != DefKind::Union
                || fixture.symbol(definition.name) != "Hidden")
    );
    let visible = union_def(&fixture, &hir, "Visible");
    assert!(hir.definitions().get(visible).cfg.is_none());
}

#[test]
fn deprecation_metadata_is_recorded_on_unions_and_their_fields() {
    let (fixture, hir) = lower_clean(
        "deprecated(since: \"0.2.0\") union Value { \
           deprecated(since: \"0.3.0\") integer: u32, \
         } \
         func main() {}",
    );
    let definition = union_def(&fixture, &hir, "Value");
    let deprecation = hir
        .definitions()
        .get(definition)
        .deprecated
        .expect("the union is deprecated");
    assert_eq!(fixture.symbol(deprecation.since), "0.2.0");
    let adt = hir.adt(definition).expect("the union has an aggregate");
    let field = hir.ty_ctxt().adt(adt).fields[0].def;
    assert!(hir.definitions().get(field).deprecated.is_some());
}
