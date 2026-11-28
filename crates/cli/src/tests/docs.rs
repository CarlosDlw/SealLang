//! Documentation rendering tests.
//!
//! The CLI end-to-end tests cover snapshot generation; these tests keep the
//! rendering contract independent from the compiler.

use seal_api::{ApiField, ApiItem, ApiModule, ApiSnapshot};

fn snapshot() -> ApiSnapshot {
    ApiSnapshot {
        version: seal_api::FORMAT,
        package: "demo".to_owned(),
        package_version: "1.0.0".to_owned(),
        target: "x86_64-unknown-linux-gnu".to_owned(),
        modules: vec![ApiModule {
            path: "root".to_owned(),
            exposed: true,
            package: 0,
            docs: Some("The root module.".to_owned()),
        }],
        items: vec![
            ApiItem {
                name: "Point".to_owned(),
                kind: "struct".to_owned(),
                module: "root".to_owned(),
                canonical: None,
                visibility: "public".to_owned(),
                cfg: Some("target.os == \"linux\"".to_owned()),
                signature: None,
                generics: Vec::new(),
                associated_types: Vec::new(),
                fields: vec![ApiField {
                    name: Some("x".to_owned()),
                    ty: "i32".to_owned(),
                    visibility: "public".to_owned(),
                    docs: Some("The x coordinate.".to_owned()),
                    deprecated: None,
                }],
                variants: Vec::new(),
                docs: Some("A point.".to_owned()),
                deprecated: None,
                layout: Some(seal_api::ApiLayout { size: 4, align: 4 }),
                implementations: Vec::new(),
                ..ApiItem::default()
            },
            ApiItem {
                name: "Value".to_owned(),
                kind: "union".to_owned(),
                module: "root".to_owned(),
                canonical: None,
                visibility: "public".to_owned(),
                cfg: None,
                signature: None,
                generics: Vec::new(),
                associated_types: Vec::new(),
                fields: vec![
                    ApiField {
                        name: Some("float".to_owned()),
                        ty: "f32".to_owned(),
                        visibility: "public".to_owned(),
                        docs: Some("The float interpretation.".to_owned()),
                        deprecated: None,
                    },
                    ApiField {
                        name: Some("integer".to_owned()),
                        ty: "u32".to_owned(),
                        visibility: "public".to_owned(),
                        docs: Some("The integer interpretation.".to_owned()),
                        deprecated: None,
                    },
                ],
                variants: Vec::new(),
                docs: Some("One word, two interpretations.".to_owned()),
                deprecated: None,
                layout: Some(seal_api::ApiLayout { size: 4, align: 4 }),
                implementations: Vec::new(),
                ..ApiItem::default()
            },
        ],
    }
}

#[test]
fn documentation_contains_docs_cfg_and_layout() {
    let documentation = seal_doc::Documentation::from_snapshot(&snapshot());
    let json = seal_doc::render_json(&documentation).expect("JSON");
    assert!(json.contains("A point."));
    assert!(json.contains("target.os"));
    assert!(json.contains("\"size\": 4"));
    let html = seal_doc::render_html(&documentation);
    assert!(html.contains("The root module."));
    assert!(html.contains("The x coordinate."));
    assert!(html.contains("root.html"));
}

#[test]
fn documentation_preserves_the_union_kind() {
    let documentation = seal_doc::Documentation::from_snapshot(&snapshot());
    let json: serde_json::Value =
        serde_json::from_str(&seal_doc::render_json(&documentation).expect("JSON"))
            .expect("the rendered documentation is JSON");
    let items = json["modules"]
        .as_array()
        .expect("modules")
        .iter()
        .flat_map(|module| module["items"].as_array().expect("items"))
        .collect::<Vec<&serde_json::Value>>();
    let value = items
        .iter()
        .find(|item| item["name"] == "Value")
        .expect("the union is documented");
    assert_eq!(value["kind"], "union");
    assert_eq!(value["fields"][0]["name"], "float");
    assert_eq!(value["fields"][1]["ty"], "u32");
    assert_eq!(value["layout"]["size"], 4);
    assert!(
        value.get("variants").is_none(),
        "a union is documented without variants: {value:#?}"
    );

    let html = seal_doc::render_html(&documentation);
    assert!(
        html.contains("<a href=\"root.html#Value\">Value</a> <span class=\"kind\">union</span>"),
        "{html}"
    );
    assert!(html.contains("The integer interpretation."), "{html}");
    assert!(!html.contains("Variants"), "{html}");
}

#[test]
fn documentation_json_is_deterministic() {
    let documentation = seal_doc::Documentation::from_snapshot(&snapshot());
    assert_eq!(
        seal_doc::render_json(&documentation).expect("JSON"),
        seal_doc::render_json(&documentation).expect("JSON")
    );
}
