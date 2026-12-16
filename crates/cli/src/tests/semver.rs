//! API compatibility tests at the CLI boundary.

use seal_api::{
    ApiAssociatedType, ApiGenericParam, ApiImplementation, ApiItem, ApiModule, ApiSnapshot, Bump,
};

fn snapshot(signature: &str) -> ApiSnapshot {
    ApiSnapshot {
        version: seal_api::FORMAT,
        package: "demo".to_owned(),
        package_version: "1.0.0".to_owned(),
        target: "x86_64-unknown-linux-gnu".to_owned(),
        modules: vec![ApiModule {
            path: "root".to_owned(),
            exposed: true,
            package: 0,
            docs: None,
        }],
        items: vec![ApiItem {
            name: "value".to_owned(),
            kind: "function".to_owned(),
            module: "root".to_owned(),
            canonical: None,
            visibility: "public".to_owned(),
            cfg: None,
            signature: Some(signature.to_owned()),
            generics: Vec::new(),
            associated_types: Vec::new(),
            fields: Vec::new(),
            variants: Vec::new(),
            docs: None,
            deprecated: None,
            layout: None,
            implementations: Vec::new(),
            ..ApiItem::default()
        }],
    }
}

fn generic_snapshot(params: &[(&str, Option<&str>)]) -> ApiSnapshot {
    let mut snapshot = snapshot("func value() -> i32");
    snapshot.items[0].generics = params
        .iter()
        .map(|(name, default)| ApiGenericParam {
            name: (*name).to_owned(),
            kind: "type".to_owned(),
            ty: None,
            default: default.map(str::to_owned),
        })
        .collect();
    snapshot
}

#[test]
fn a_changed_default_is_breaking_and_an_added_default_is_minor() {
    let added = seal_api::check(
        &generic_snapshot(&[("T", None)]),
        &generic_snapshot(&[("T", Some("i32"))]),
    )
    .expect("compatible snapshots");
    assert_eq!(added.required_bump(), Bump::Minor);
    assert_eq!(added.minor[0].kind, "default-added");

    let changed = seal_api::check(
        &generic_snapshot(&[("T", Some("i32"))]),
        &generic_snapshot(&[("T", Some("i64"))]),
    )
    .expect("compatible snapshots");
    assert_eq!(changed.required_bump(), Bump::Major);
    assert_eq!(changed.breaking[0].kind, "default-changed");
}

#[test]
fn a_signature_change_is_breaking() {
    let diff = seal_api::check(
        &snapshot("func value() -> i32"),
        &snapshot("func value() -> i64"),
    )
    .expect("compatible snapshots");
    assert_eq!(diff.required_bump(), Bump::Major);
}

fn trait_snapshot(bounds: &[&str]) -> ApiSnapshot {
    let mut snapshot = snapshot("func value() -> i32");
    snapshot.items[0].name = "Container".to_owned();
    snapshot.items[0].kind = "trait".to_owned();
    snapshot.items[0].signature = None;
    snapshot.items[0].associated_types = vec![ApiAssociatedType {
        name: "Item".to_owned(),
        bounds: bounds.iter().map(|bound| (*bound).to_owned()).collect(),
    }];
    snapshot
}

fn implementation_snapshot(bindings: &[&str]) -> ApiSnapshot {
    let mut snapshot = snapshot("func value() -> i32");
    snapshot.items[0].implementations = vec![ApiImplementation {
        trait_name: Some("Container".to_owned()),
        methods: Vec::new(),
        associated_types: bindings
            .iter()
            .map(|binding| (*binding).to_owned())
            .collect(),
    }];
    snapshot
}

#[test]
fn a_changed_associated_type_bound_is_breaking() {
    let diff = seal_api::check(&trait_snapshot(&["Copy"]), &trait_snapshot(&["?Sized"]))
        .expect("compatible snapshots");
    assert_eq!(diff.required_bump(), Bump::Major);
    assert_eq!(diff.breaking[0].kind, "associated-type-bound-changed");
}

#[test]
fn an_added_binding_is_minor_and_a_changed_binding_is_breaking() {
    let added = seal_api::check(
        &implementation_snapshot(&[]),
        &implementation_snapshot(&["Item = i32"]),
    )
    .expect("compatible snapshots");
    assert_eq!(added.required_bump(), Bump::Minor);
    assert_eq!(added.minor[0].kind, "associated-type-binding-added");

    let changed = seal_api::check(
        &implementation_snapshot(&["Item = i32"]),
        &implementation_snapshot(&["Item = u8"]),
    )
    .expect("compatible snapshots");
    assert_eq!(changed.required_bump(), Bump::Major);
    assert_eq!(changed.breaking[0].kind, "associated-type-binding-changed");

    let removed = seal_api::check(
        &implementation_snapshot(&["Item = i32"]),
        &implementation_snapshot(&[]),
    )
    .expect("compatible snapshots");
    assert_eq!(removed.required_bump(), Bump::Major);
    assert_eq!(removed.breaking[0].kind, "associated-type-binding-removed");
}

#[test]
fn identical_snapshots_need_a_patch() {
    let diff = seal_api::check(
        &snapshot("func value() -> i32"),
        &snapshot("func value() -> i32"),
    )
    .expect("compatible snapshots");
    assert!(diff.is_empty());
    assert_eq!(diff.required_bump(), Bump::Patch);
}
