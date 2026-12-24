//! Search index generation for the static documentation site.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::{DocError, DocResult, Documentation};

/// Renders the client-side search index as a JavaScript assignment.
pub(crate) fn render(
    documentation: &Documentation,
    files: &BTreeMap<&str, String>,
) -> DocResult<String> {
    let mut entries = Vec::new();
    for module in &documentation.modules {
        let file = files
            .get(module.path.as_str())
            .expect("every module has a file name");
        entries.push(json!({
            "title": module.path,
            "kind": "module",
            "module": documentation.package,
            "url": format!("{file}.html"),
            "text": module.docs.clone().unwrap_or_default(),
        }));
        for item in &module.items {
            let mut text = item.docs.clone().unwrap_or_default();
            if let Some(signature) = &item.signature {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(signature);
            }
            if let Some(cfg) = &item.cfg {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(cfg);
            }
            entries.push(json!({
                "title": item.name,
                "kind": item.kind,
                "module": module.path,
                "url": format!("{file}.html#{}", crate::html::anchor(&item.name)),
                "text": text,
            }));
        }
    }
    let value: Value = json!({
        "package": documentation.package,
        "version": documentation.package_version,
        "target": documentation.target,
        "entries": entries,
    });
    let json = serde_json::to_string(&value)
        .map_err(|error| DocError::Json(format!("cannot serialize search index: {error}")))?;
    let json = json
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(format!("window.SEAL_DOC_SEARCH = {json};\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ItemDoc, ModuleDoc};

    #[test]
    fn search_index_contains_modules_and_items_with_safe_urls() {
        let documentation = Documentation {
            version: 1,
            package: "demo".to_owned(),
            package_version: "1.0.0".to_owned(),
            target: "x86_64-unknown-linux".to_owned(),
            modules: vec![ModuleDoc {
                path: "app".to_owned(),
                exposed: true,
                docs: Some("Module docs.".to_owned()),
                items: vec![ItemDoc {
                    name: "value".to_owned(),
                    kind: "function".to_owned(),
                    visibility: "public".to_owned(),
                    docs: Some("Returns one.".to_owned()),
                    signature: Some("func value() -> i32".to_owned()),
                    macro_output: None,
                    macro_rules: Vec::new(),
                    generics: Vec::new(),
                    associated_types: Vec::new(),
                    associated_consts: Vec::new(),
                    cfg: Some("target.os == \"linux\"".to_owned()),
                    deprecated: None,
                    fields: Vec::new(),
                    variants: Vec::new(),
                    layout: None,
                    implementations: Vec::new(),
                }],
            }],
        };
        let mut files = BTreeMap::new();
        files.insert("app", "app".to_owned());
        let script = render(&documentation, &files).expect("search index");
        assert!(script.starts_with("window.SEAL_DOC_SEARCH = "), "{script}");
        assert!(script.contains("\"url\":\"app.html\""), "{script}");
        assert!(script.contains("\"url\":\"app.html#value\""), "{script}");
        assert!(
            script.contains(
                "\"text\":\"Returns one. func value() -> i32 target.os == \\\"linux\\\"\""
            ),
            "{script}"
        );
        assert!(!script.contains("</script"), "{script}");
    }
}
