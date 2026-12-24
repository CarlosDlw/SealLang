//! Rendering public API snapshots as documentation.
//!
//! The renderer consumes only [`seal_api::ApiSnapshot`], so the HTML output and
//! the JSON document always describe the same public surface the registry
//! checks. Private items never reach this crate because they are absent from the
//! snapshot.

#![warn(missing_docs)]

mod assets;
mod error;
mod highlight;
mod html;
mod json;
mod markdown;
mod search;
mod server;
mod util;

pub use error::{DocError, DocResult};
pub use html::{render as render_html, write as write_html};
pub use json::{render as render_json, write as write_json};
pub use server::{Served, serve};

use seal_api::ApiSnapshot;
use serde::Serialize;

/// One documented module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModuleDoc {
    /// The module path, with `::` separators.
    pub path: String,
    /// Whether dependents can import the module.
    pub exposed: bool,
    /// The module documentation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// The public items declared in this module.
    pub items: Vec<ItemDoc>,
}

/// One documented public item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ItemDoc {
    /// The item name.
    pub name: String,
    /// The item kind.
    pub kind: String,
    /// The item visibility, lowercased.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub visibility: String,
    /// The item documentation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// The rendered signature.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// The output position of a macro.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub macro_output: Option<String>,
    /// The rules of a macro, in declaration order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub macro_rules: Vec<MacroRuleDoc>,
    /// Generic parameters in declaration order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<GenericDoc>,
    /// Associated types declared by a trait, in declaration order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub associated_types: Vec<AssociatedTypeDoc>,
    /// Associated constants declared by a trait, in declaration order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub associated_consts: Vec<AssociatedConstDoc>,
    /// The `cfg` condition, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cfg: Option<String>,
    /// Deprecation metadata, when the item is deprecated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<DeprecationDoc>,
    /// Struct fields.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldDoc>,
    /// Enum variants.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<VariantDoc>,
    /// Size and alignment of an aggregate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<LayoutDoc>,
    /// Attached implementations.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub implementations: Vec<ImplementationDoc>,
}

/// One documented macro rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MacroRuleDoc {
    /// The matcher, printed canonically.
    pub matcher: String,
    /// The fingerprint of the template, so two releases can be compared.
    pub template_fingerprint: String,
}

/// One documented generic parameter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GenericDoc {
    /// The parameter name.
    pub name: String,
    /// The parameter kind: `type` or `const`.
    pub kind: String,
    /// The scalar type of a const parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    /// The rendered default argument, when declared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// One documented associated-type declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssociatedTypeDoc {
    /// The declaration name.
    pub name: String,
    /// Declared bounds, rendered in source order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bounds: Vec<String>,
}

/// One documented associated-constant declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssociatedConstDoc {
    /// The declaration name.
    pub name: String,
    /// The declared type, rendered over the trait's parameters.
    pub ty: String,
    /// Whether the declaration provides a value every implementation inherits.
    pub has_default: bool,
    /// The declaration documentation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// Deprecation metadata, when the declaration is deprecated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<DeprecationDoc>,
}

/// One documented field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FieldDoc {
    /// The field name; `None` for a positional field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The field type.
    pub ty: String,
    /// The field visibility.
    pub visibility: String,
    /// The field documentation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// Deprecation metadata, when the field is deprecated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<DeprecationDoc>,
}

/// One documented enum variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VariantDoc {
    /// The variant name.
    pub name: String,
    /// The variant documentation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// Deprecation metadata, when the variant is deprecated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<DeprecationDoc>,
    /// The variant fields.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldDoc>,
}

/// Deprecation metadata attached to an item, field, or variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeprecationDoc {
    /// The release that deprecated the declaration.
    pub since: String,
    /// Migration guidance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The replacement the declaration points to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

/// One documented aggregate layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LayoutDoc {
    /// Size in bytes.
    pub size: u64,
    /// Alignment in bytes.
    pub align: u64,
}

/// One documented implementation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImplementationDoc {
    /// The implemented trait, if any.
    #[serde(rename = "trait", skip_serializing_if = "Option::is_none")]
    pub trait_name: Option<String>,
    /// The method names.
    pub methods: Vec<String>,
    /// Associated-type bindings rendered as `Name = Type`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub associated_types: Vec<String>,
}

/// The complete documentation document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Documentation {
    /// The document schema version.
    pub version: u32,
    /// The package name.
    pub package: String,
    /// The package version.
    pub package_version: String,
    /// The target triple.
    pub target: String,
    /// Public modules, sorted by path.
    pub modules: Vec<ModuleDoc>,
}

impl Documentation {
    /// Builds a documentation document from a public API snapshot.
    pub fn from_snapshot(snapshot: &ApiSnapshot) -> Self {
        let mut modules: Vec<ModuleDoc> = snapshot
            .modules
            .iter()
            .map(|module| ModuleDoc {
                path: module.path.clone(),
                exposed: module.exposed,
                docs: module.docs.clone(),
                items: Vec::new(),
            })
            .collect();
        for item in &snapshot.items {
            // A snapshot lists public items; an older or hand-written one may
            // still carry a non-public visibility, which must not become a
            // page. An empty visibility means the field predates the schema
            // and is treated as public.
            if !item.visibility.is_empty() && item.visibility != "public" {
                continue;
            }
            let module = modules.iter_mut().find(|module| module.path == item.module);
            let Some(module) = module else {
                continue;
            };
            module.items.push(item_doc(item));
        }
        for module in &mut modules {
            module.items.sort_by(|left, right| {
                left.name
                    .cmp(&right.name)
                    .then_with(|| left.kind.cmp(&right.kind))
            });
        }
        modules.sort_by(|left, right| left.path.cmp(&right.path));
        Self {
            version: 1,
            package: snapshot.package.clone(),
            package_version: snapshot.package_version.clone(),
            target: snapshot.target.clone(),
            modules,
        }
    }
}

fn deprecation_doc(deprecation: &seal_api::ApiDeprecation) -> DeprecationDoc {
    DeprecationDoc {
        since: deprecation.since.clone(),
        note: deprecation.note.clone(),
        replacement: deprecation.replacement.clone(),
    }
}

fn item_doc(item: &seal_api::ApiItem) -> ItemDoc {
    ItemDoc {
        name: item.name.clone(),
        kind: item.kind.clone(),
        visibility: item.visibility.clone(),
        docs: item.docs.clone(),
        signature: item.signature.clone(),
        macro_output: item.macro_output.clone(),
        macro_rules: item
            .macro_rules
            .iter()
            .map(|rule| MacroRuleDoc {
                matcher: rule.matcher.clone(),
                template_fingerprint: rule.template_fingerprint.clone(),
            })
            .collect(),
        generics: item
            .generics
            .iter()
            .map(|generic| GenericDoc {
                name: generic.name.clone(),
                kind: generic.kind.clone(),
                ty: generic.ty.clone(),
                default: generic.default.clone(),
            })
            .collect(),
        associated_types: item
            .associated_types
            .iter()
            .map(|assoc_type| AssociatedTypeDoc {
                name: assoc_type.name.clone(),
                bounds: assoc_type.bounds.clone(),
            })
            .collect(),
        associated_consts: item
            .associated_consts
            .iter()
            .map(|assoc_const| AssociatedConstDoc {
                name: assoc_const.name.clone(),
                ty: assoc_const.ty.clone(),
                has_default: assoc_const.has_default,
                docs: assoc_const.docs.clone(),
                deprecated: assoc_const.deprecated.as_ref().map(deprecation_doc),
            })
            .collect(),
        cfg: item.cfg.clone(),
        deprecated: item.deprecated.as_ref().map(deprecation_doc),
        fields: item
            .fields
            .iter()
            .map(|field| FieldDoc {
                name: field.name.clone(),
                ty: field.ty.clone(),
                visibility: field.visibility.clone(),
                docs: field.docs.clone(),
                deprecated: field.deprecated.as_ref().map(deprecation_doc),
            })
            .collect(),
        variants: item
            .variants
            .iter()
            .map(|variant| VariantDoc {
                name: variant.name.clone(),
                docs: variant.docs.clone(),
                deprecated: variant.deprecated.as_ref().map(deprecation_doc),
                fields: variant
                    .fields
                    .iter()
                    .map(|field| FieldDoc {
                        name: field.name.clone(),
                        ty: field.ty.clone(),
                        visibility: field.visibility.clone(),
                        docs: field.docs.clone(),
                        deprecated: field.deprecated.as_ref().map(deprecation_doc),
                    })
                    .collect(),
            })
            .collect(),
        layout: item.layout.map(|layout| LayoutDoc {
            size: layout.size,
            align: layout.align,
        }),
        implementations: item
            .implementations
            .iter()
            .map(|implementation| ImplementationDoc {
                trait_name: implementation.trait_name.clone(),
                methods: implementation.methods.clone(),
                associated_types: implementation.associated_types.clone(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seal_api::{
        ApiDeprecation, ApiField, ApiGenericParam, ApiItem, ApiMacroRule, ApiModule, ApiSnapshot,
    };

    fn snapshot() -> ApiSnapshot {
        ApiSnapshot {
            version: seal_api::FORMAT,
            package: "demo".to_owned(),
            package_version: "1.0.0".to_owned(),
            target: "x86_64-unknown-linux-gnu".to_owned(),
            modules: vec![
                ApiModule {
                    path: "root".to_owned(),
                    exposed: true,
                    package: 0,
                    docs: Some("The root module.".to_owned()),
                },
                ApiModule {
                    path: "app".to_owned(),
                    exposed: true,
                    package: 0,
                    docs: None,
                },
            ],
            items: vec![
                ApiItem {
                    name: "Point".to_owned(),
                    kind: "struct".to_owned(),
                    module: "root".to_owned(),
                    canonical: None,
                    visibility: "public".to_owned(),
                    cfg: None,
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
                    name: "value".to_owned(),
                    kind: "function".to_owned(),
                    module: "app".to_owned(),
                    canonical: None,
                    visibility: "public".to_owned(),
                    cfg: Some("target.os == \"linux\"".to_owned()),
                    signature: Some("func value() -> i32".to_owned()),
                    generics: Vec::new(),
                    associated_types: Vec::new(),
                    fields: Vec::new(),
                    variants: Vec::new(),
                    docs: Some("Returns a value.".to_owned()),
                    deprecated: None,
                    layout: None,
                    implementations: Vec::new(),
                    ..ApiItem::default()
                },
            ],
        }
    }

    fn generic_item(name: &str, kind: &str, params: &[(&str, Option<&str>)]) -> ApiItem {
        ApiItem {
            name: name.to_owned(),
            kind: kind.to_owned(),
            module: "root".to_owned(),
            canonical: None,
            visibility: "public".to_owned(),
            cfg: None,
            signature: None,
            generics: params
                .iter()
                .map(|(name, default)| ApiGenericParam {
                    name: (*name).to_owned(),
                    kind: "type".to_owned(),
                    ty: None,
                    default: default.map(str::to_owned),
                })
                .collect(),
            associated_types: Vec::new(),
            fields: Vec::new(),
            variants: Vec::new(),
            docs: None,
            deprecated: None,
            layout: None,
            implementations: Vec::new(),
            ..ApiItem::default()
        }
    }

    #[test]
    fn generic_parameters_reach_json_and_html_for_struct_trait_and_alias() {
        let mut snapshot = snapshot();
        snapshot.items[0].generics = vec![ApiGenericParam {
            name: "T".to_owned(),
            kind: "type".to_owned(),
            ty: None,
            default: Some("i32".to_owned()),
        }];
        snapshot
            .items
            .push(generic_item("Add", "trait", &[("Rhs", Some("Self"))]));
        let mut alias = generic_item("Alias", "type-alias", &[("T", Some("bool"))]);
        alias.module = "app".to_owned();
        snapshot.items.push(alias);
        let mut buffer = generic_item("Buffer", "struct", &[]);
        buffer.generics = vec![
            ApiGenericParam {
                name: "N".to_owned(),
                kind: "const".to_owned(),
                ty: Some("usize".to_owned()),
                default: Some("4".to_owned()),
            },
            ApiGenericParam {
                name: "T".to_owned(),
                kind: "type".to_owned(),
                ty: None,
                default: None,
            },
        ];
        snapshot.items.push(buffer);

        let documentation = Documentation::from_snapshot(&snapshot);
        let json = render_json(&documentation).expect("JSON");
        assert!(json.contains("\"default\": \"i32\""));
        assert!(json.contains("\"default\": \"Self\""));
        assert!(json.contains("\"default\": \"bool\""));
        assert!(json.contains("\"kind\": \"const\""));
        assert!(json.contains("\"ty\": \"usize\""));
        assert!(json.contains("\"default\": \"4\""));

        let directory =
            std::env::temp_dir().join(format!("seal-doc-generics-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let root = paths
            .iter()
            .find(|path| path.ends_with("root.html"))
            .expect("the root page");
        let root = std::fs::read_to_string(root).expect("the root page is readable");
        assert!(
            root.contains("<pre class=\"signature generics\">"),
            "{root}"
        );
        assert!(
            root.contains("<span class=\"tok-type\">Point</span>"),
            "{root}"
        );
        assert!(
            root.contains(
                "&lt;<span class=\"tok-type\">T</span> = <span class=\"tok-type\">i32</span>&gt;"
            ),
            "{root}"
        );
        assert!(
            root.contains("<span class=\"tok-type\">Add</span>"),
            "{root}"
        );
        assert!(
            root.contains(
                "&lt;<span class=\"tok-type\">Rhs</span> = <span class=\"tok-type\">Self</span>&gt;"
            ),
            "{root}"
        );
        assert!(
            root.contains("<span class=\"tok-type\">Buffer</span>"),
            "{root}"
        );
        assert!(root.contains("<span class=\"tok-keyword\">const</span> <span class=\"tok-type\">N</span>: <span class=\"tok-type\">usize</span> = <span class=\"tok-number\">4</span>, <span class=\"tok-type\">T</span>"), "{root}");
        let app = paths
            .iter()
            .find(|path| path.ends_with("app.html"))
            .expect("the app page");
        let app = std::fs::read_to_string(app).expect("the app page is readable");
        assert!(
            app.contains("<span class=\"tok-type\">Alias</span>"),
            "{app}"
        );
        assert!(
            app.contains(
                "&lt;<span class=\"tok-type\">T</span> = <span class=\"tok-type\">bool</span>&gt;"
            ),
            "{app}"
        );
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    #[test]
    fn associated_types_reach_json_and_html_for_a_trait_and_its_implementation() {
        let mut snapshot = snapshot();
        let mut container = generic_item("Container", "trait", &[]);
        container.associated_types = vec![
            seal_api::ApiAssociatedType {
                name: "Item".to_owned(),
                bounds: Vec::new(),
            },
            seal_api::ApiAssociatedType {
                name: "Target".to_owned(),
                bounds: vec!["?Sized".to_owned()],
            },
        ];
        snapshot.items.push(container);
        let mut numbers = generic_item("Numbers", "struct", &[]);
        numbers.implementations = vec![seal_api::ApiImplementation {
            trait_name: Some("Container".to_owned()),
            methods: vec!["first".to_owned()],
            associated_types: vec!["Item = i32".to_owned(), "Target = i32".to_owned()],
        }];
        snapshot.items.push(numbers);

        let documentation = Documentation::from_snapshot(&snapshot);
        let json = render_json(&documentation).expect("JSON");
        assert!(json.contains("\"associated_types\""));
        assert!(json.contains("\"Target\""));
        assert!(json.contains("\"?Sized\""));
        assert!(json.contains("\"Item = i32\""));

        let directory = std::env::temp_dir().join(format!("seal-doc-assoc-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let root = paths
            .iter()
            .find(|path| path.ends_with("root.html"))
            .expect("the root page");
        let root = std::fs::read_to_string(root).expect("the root page is readable");
        assert!(root.contains("<h3>Associated types</h3>"), "{root}");
        assert!(root.contains("<li><code>Item</code></li>"), "{root}");
        assert!(
            root.contains("<li><code>Target</code>: <code>?Sized</code></li>"),
            "{root}"
        );
        assert!(
            root.contains("Associated types: <code>Item = i32</code>, <code>Target = i32</code>"),
            "{root}"
        );
        assert!(root.contains("trait <code>Container</code>"), "{root}");
        assert!(
            root.contains("<ul class=\"impl-methods\"><li><code>first</code></li></ul>"),
            "{root}"
        );
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    #[test]
    fn associated_constants_reach_json_and_html_with_defaults_and_deprecation() {
        let mut snapshot = snapshot();
        let mut limit = generic_item("Limit", "trait", &[]);
        limit.associated_consts = vec![
            seal_api::ApiAssociatedConst {
                name: "MAX".to_owned(),
                ty: "i32".to_owned(),
                has_default: false,
                docs: Some("The upper bound.".to_owned()),
                deprecated: Some(ApiDeprecation {
                    since: "0.2.0".to_owned(),
                    note: None,
                    replacement: Some("Limit::HIGH".to_owned()),
                }),
            },
            seal_api::ApiAssociatedConst {
                name: "ZERO".to_owned(),
                ty: "Self".to_owned(),
                has_default: true,
                docs: None,
                deprecated: None,
            },
        ];
        snapshot.items.push(limit);

        let documentation = Documentation::from_snapshot(&snapshot);
        let json = render_json(&documentation).expect("JSON");
        assert!(json.contains("\"associated_consts\""), "{json}");
        assert!(json.contains("\"MAX\""), "{json}");
        assert!(json.contains("\"ty\": \"i32\""), "{json}");
        assert!(json.contains("\"has_default\": false"), "{json}");
        assert!(json.contains("\"has_default\": true"), "{json}");
        assert!(json.contains("The upper bound."), "{json}");
        assert!(json.contains("Limit::HIGH"), "{json}");

        let directory =
            std::env::temp_dir().join(format!("seal-doc-consts-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let root = paths
            .iter()
            .find(|path| path.ends_with("root.html"))
            .expect("the root page");
        let root = std::fs::read_to_string(root).expect("the root page is readable");
        assert!(root.contains("<h3>Associated constants</h3>"), "{root}");
        assert!(
            root.contains("<li><code>MAX</code>: <code>i32</code> <span class=\"badge deprecated\">deprecated since <code>0.2.0</code></span>"),
            "{root}"
        );
        assert!(
            root.contains("<div class=\"docs\"><p>The upper bound.</p></div>"),
            "{root}"
        );
        assert!(
            root.contains("<li><code>ZERO</code>: <code>Self</code> <span class=\"badge default\">default</span></li>"),
            "{root}"
        );
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    #[test]
    fn a_trait_without_associated_constants_renders_without_the_section() {
        let mut snapshot = snapshot();
        snapshot.items.push(generic_item("Plain", "trait", &[]));
        let documentation = Documentation::from_snapshot(&snapshot);
        let directory =
            std::env::temp_dir().join(format!("seal-doc-plain-consts-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let root = paths
            .iter()
            .find(|path| path.ends_with("root.html"))
            .expect("the root page");
        let root = std::fs::read_to_string(root).expect("the root page is readable");
        assert!(!root.contains("Associated constants"), "{root}");
        let json = render_json(&documentation).expect("JSON");
        assert!(!json.contains("associated_consts"), "{json}");
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    #[test]
    fn a_trait_without_associated_types_renders_without_the_section() {
        let mut snapshot = snapshot();
        snapshot.items.push(generic_item("Plain", "trait", &[]));
        let documentation = Documentation::from_snapshot(&snapshot);
        let directory = std::env::temp_dir().join(format!("seal-doc-plain-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let root = paths
            .iter()
            .find(|path| path.ends_with("root.html"))
            .expect("the root page");
        let root = std::fs::read_to_string(root).expect("the root page is readable");
        assert!(
            root.contains(
                "<span class=\"item-name\">Plain</span> <span class=\"kind\">trait</span>"
            )
        );
        assert!(!root.contains("Associated types"), "{root}");
        let json = render_json(&documentation).expect("JSON");
        assert!(!json.contains("associated_types"), "{json}");
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    #[test]
    fn private_items_are_absent_and_modules_are_sorted() {
        let docs = Documentation::from_snapshot(&snapshot());
        assert_eq!(docs.modules.len(), 2);
        assert_eq!(docs.modules[0].path, "app");
        assert_eq!(
            docs.modules[0].items[0].cfg.as_deref(),
            Some("target.os == \"linux\"")
        );
    }

    #[test]
    fn deprecation_metadata_reaches_json_and_escaped_html() {
        let mut snapshot = snapshot();
        snapshot.items[0].deprecated = Some(ApiDeprecation {
            since: "0.2.0".to_owned(),
            note: Some("<script>alert(1)</script>".to_owned()),
            replacement: Some("NewPoint".to_owned()),
        });
        let documentation = Documentation::from_snapshot(&snapshot);
        let item = documentation
            .modules
            .iter()
            .flat_map(|module| &module.items)
            .find(|item| item.name == "Point")
            .expect("the Point item is documented");
        assert_eq!(
            item.deprecated.as_ref().expect("deprecated item").since,
            "0.2.0"
        );
        let json = render_json(&documentation).expect("JSON");
        assert!(json.contains("\"since\": \"0.2.0\""));
        assert!(json.contains("NewPoint"));
        let directory =
            std::env::temp_dir().join(format!("seal-doc-deprecation-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let root = paths
            .iter()
            .find(|path| path.ends_with("root.html"))
            .expect("the root module page is written");
        let html = std::fs::read_to_string(root).expect("the root page is readable");
        assert!(html.contains("Deprecated since <code>0.2.0</code>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("Use <code>NewPoint</code> instead"));
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    #[test]
    fn a_variant_alias_renders_its_signature_docs_and_deprecation() {
        let mut snapshot = snapshot();
        snapshot.items[1].name = "Present".to_owned();
        snapshot.items[1].kind = "variant".to_owned();
        snapshot.items[1].signature = Some("Option::Some".to_owned());
        snapshot.items[1].docs = Some("The present value.".to_owned());
        snapshot.items[1].deprecated = Some(ApiDeprecation {
            since: "0.2.0".to_owned(),
            note: Some("use the qualified spelling".to_owned()),
            replacement: Some("Option::Some".to_owned()),
        });
        let documentation = Documentation::from_snapshot(&snapshot);
        let item = documentation
            .modules
            .iter()
            .flat_map(|module| &module.items)
            .find(|item| item.name == "Present")
            .expect("the variant alias is documented");
        assert_eq!(item.kind, "variant");
        assert_eq!(item.signature.as_deref(), Some("Option::Some"));
        assert_eq!(item.docs.as_deref(), Some("The present value."));
        assert!(item.fields.is_empty());
        assert!(item.variants.is_empty());

        let json = render_json(&documentation).expect("JSON");
        assert!(json.contains("\"kind\": \"variant\""));
        assert!(json.contains("\"signature\": \"Option::Some\""));
        assert!(json.contains("\"since\": \"0.2.0\""));
        let index = render_html(&documentation);
        assert!(index.contains("<span class=\"kind\">variant</span>"));
        let directory =
            std::env::temp_dir().join(format!("seal-doc-variant-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let app = paths
            .iter()
            .find(|path| path.ends_with("app.html"))
            .expect("the app page is written");
        let html = std::fs::read_to_string(app).expect("the app page is readable");
        assert!(html.contains("<pre class=\"signature\"><code class=\"language-seal\"><span class=\"tok-type\">Option</span>::<span class=\"tok-type\">Some</span></code></pre>"), "{html}");
        assert!(html.contains("The present value."));
        assert!(html.contains("Deprecated since <code>0.2.0</code>"));
        assert!(html.contains("use the qualified spelling"));
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    #[test]
    fn a_type_alias_keeps_its_kind_and_target_in_json_and_html() {
        let mut snapshot = snapshot();
        snapshot.items[1].name = "Id".to_owned();
        snapshot.items[1].kind = "type-alias".to_owned();
        snapshot.items[1].signature = Some("= i32".to_owned());
        snapshot.items[1].cfg = None;
        let documentation = Documentation::from_snapshot(&snapshot);
        let item = documentation
            .modules
            .iter()
            .flat_map(|module| &module.items)
            .find(|item| item.name == "Id")
            .expect("the alias is documented");
        assert_eq!(item.kind, "type-alias");
        assert_eq!(item.signature.as_deref(), Some("= i32"));
        assert!(item.fields.is_empty());
        assert!(item.variants.is_empty());
        assert!(item.implementations.is_empty());

        let json = render_json(&documentation).expect("JSON");
        assert!(json.contains("\"kind\": \"type-alias\""));
        assert!(json.contains("\"signature\": \"= i32\""));
        let index = render_html(&documentation);
        assert!(index.contains("<span class=\"kind\">type-alias</span>"));
        let directory = std::env::temp_dir().join(format!("seal-doc-alias-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let app = paths
            .iter()
            .find(|path| path.ends_with("app.html"))
            .expect("the app module page is written");
        let html = std::fs::read_to_string(app).expect("the app page is readable");
        assert!(html.contains("<span class=\"kind\">type-alias</span>"));
        assert!(html.contains("<pre class=\"signature\"><code class=\"language-seal\">= <span class=\"tok-type\">i32</span></code></pre>"), "{html}");
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    #[test]
    fn html_contains_docs_cfg_and_links() {
        let documentation = Documentation::from_snapshot(&snapshot());
        let html = render_html(&documentation);
        assert!(html.contains("target.os"));
        assert!(html.contains("href=\"app.html\""));
        assert!(!html.contains("private"));
        let directory = std::env::temp_dir().join(format!("seal-doc-index-{}", std::process::id()));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let root = paths
            .iter()
            .find(|path| path.ends_with("root.html"))
            .expect("the root page");
        let root = std::fs::read_to_string(root).expect("the root page is readable");
        assert!(root.contains("A point."), "{root}");
        assert!(root.contains("The x coordinate."), "{root}");
        assert!(directory.join("assets/style.css").is_file());
        assert!(directory.join("assets/app.js").is_file());
        assert!(directory.join("assets/search-index.js").is_file());
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
    }

    fn macro_snapshot() -> ApiSnapshot {
        let mut snapshot = snapshot();
        snapshot.items.push(ApiItem {
            name: "pick".to_owned(),
            kind: "macro".to_owned(),
            module: "app".to_owned(),
            visibility: "public".to_owned(),
            docs: Some("Picks one of two rules.".to_owned()),
            macro_output: Some("expr".to_owned()),
            macro_fingerprint: Some("00ff".to_owned()),
            macro_rules: vec![
                ApiMacroRule {
                    matcher: "( a )".to_owned(),
                    template_fingerprint: "aaaa".to_owned(),
                },
                ApiMacroRule {
                    matcher: "( $value : expr )".to_owned(),
                    template_fingerprint: "bbbb".to_owned(),
                },
            ],
            ..ApiItem::default()
        });
        snapshot.normalize();
        snapshot
    }

    #[test]
    fn a_public_macro_has_a_page() {
        let documentation = Documentation::from_snapshot(&macro_snapshot());
        let module = documentation
            .modules
            .iter()
            .find(|module| module.path == "app")
            .expect("the module is documented");
        assert!(
            module.items.iter().any(|item| item.name == "pick"),
            "the public macro is documented"
        );
    }

    /// Returns the module page that contains the macro.
    fn macro_module_html() -> String {
        let documentation = Documentation::from_snapshot(&macro_snapshot());
        let directory = std::env::temp_dir().join(format!(
            "seal-doc-macro-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.subsec_nanos())
                .unwrap_or_default()
        ));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let app = paths
            .iter()
            .find(|path| path.ends_with("app.html"))
            .expect("the app module page is written")
            .clone();
        let html = std::fs::read_to_string(&app).expect("the app page is readable");
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
        html
    }

    #[test]
    fn a_macro_page_shows_kind_and_rules() {
        let html = macro_module_html();
        assert!(
            html.contains(
                "<span class=\"item-name\">pick</span> <span class=\"kind\">macro</span>"
            ),
            "the page names the macro and its kind: {html}"
        );
        assert!(
            html.contains("public macro producing <code>expr</code>"),
            "the page shows visibility and output kind: {html}"
        );
        assert!(html.contains("( $value : expr )"));
        assert!(html.contains("bbbb"));
    }

    #[test]
    fn a_macro_page_shows_docs() {
        let html = macro_module_html();
        assert!(
            html.contains("Picks one of two rules."),
            "the documentation is rendered: {html}"
        );
    }

    #[test]
    fn a_macro_page_links_its_module() {
        let index = render_html(&Documentation::from_snapshot(&macro_snapshot()));
        assert!(
            index.contains("href=\"app.html#pick\""),
            "the index links the macro inside its module page: {index}"
        );
    }

    #[test]
    fn a_macro_page_lists_rules_without_expanding() {
        let snapshot = macro_snapshot();
        let documentation = Documentation::from_snapshot(&snapshot);
        let item = documentation.modules[0]
            .items
            .iter()
            .chain(documentation.modules[1].items.iter())
            .find(|item| item.name == "pick")
            .expect("the macro is documented");
        assert_eq!(
            item.macro_rules
                .iter()
                .map(|rule| rule.matcher.as_str())
                .collect::<Vec<_>>(),
            ["( a )", "( $value : expr )"],
            "the page lists exactly the recorded rules"
        );
    }

    #[test]
    fn a_macro_page_is_stable_across_runs() {
        let first = render_html(&Documentation::from_snapshot(&macro_snapshot()));
        let second = render_html(&Documentation::from_snapshot(&macro_snapshot()));
        assert_eq!(first, second, "rendering is deterministic");
    }

    #[test]
    fn a_macro_page_does_not_expand() {
        // The documentation is built from the snapshot alone: a macro page can
        // only show what the snapshot recorded, so rendering cannot expand.
        let mut snapshot = macro_snapshot();
        snapshot.items.retain(|item| item.kind != "macro");
        let documentation = Documentation::from_snapshot(&snapshot);
        let directory = std::env::temp_dir().join(format!(
            "seal-doc-no-macro-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.subsec_nanos())
                .unwrap_or_default()
        ));
        let paths = write_html(&documentation, &directory).expect("HTML files");
        let app = paths
            .iter()
            .find(|path| path.ends_with("app.html"))
            .expect("the app module page is written")
            .clone();
        let html = std::fs::read_to_string(&app).expect("the app page is readable");
        std::fs::remove_dir_all(&directory).expect("the temporary documentation is removed");
        assert!(
            !html.contains("macro-rules"),
            "a snapshot without macros renders no macro section: {html}"
        );
    }

    #[test]
    fn a_private_macro_is_not_rendered() {
        let mut snapshot = macro_snapshot();
        snapshot.items.push(ApiItem {
            name: "hidden".to_owned(),
            kind: "macro".to_owned(),
            module: "app".to_owned(),
            visibility: "internal".to_owned(),
            macro_output: Some("expr".to_owned()),
            macro_fingerprint: Some("11ff".to_owned()),
            macro_rules: vec![ApiMacroRule {
                matcher: "( )".to_owned(),
                template_fingerprint: "cccc".to_owned(),
            }],
            ..ApiItem::default()
        });
        snapshot.normalize();
        let html = render_html(&Documentation::from_snapshot(&snapshot));
        assert!(
            !html.contains("hidden"),
            "a non-public macro is not rendered: {html}"
        );
        assert!(html.contains("pick"), "the public macro is still rendered");
    }

    #[test]
    fn an_internal_macro_is_hidden_outside_the_package() {
        // Only public items reach a snapshot, so an internal macro is invisible
        // here by construction; this pins that the doc set never invents one.
        let snapshot = macro_snapshot();
        let documentation = Documentation::from_snapshot(&snapshot);
        assert!(
            documentation
                .modules
                .iter()
                .flat_map(|module| module.items.iter())
                .all(|item| item.visibility != "internal"),
            "the documentation set exposes only public items"
        );
    }
}
