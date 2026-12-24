//! HTML site rendering for `seal doc`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Component, Path};

use crate::assets::{APP_JS, STYLE};
use crate::highlight::code_block;
use crate::markdown;
use crate::search;
use crate::util::escape;
use crate::{DeprecationDoc, DocError, DocResult, Documentation, FieldDoc, ItemDoc, ModuleDoc};

const MANIFEST: &str = ".seal-doc-manifest";
const KIND_ORDER: &[&str] = &[
    "function",
    "method",
    "struct",
    "enum",
    "union",
    "trait",
    "type-alias",
    "const",
    "static",
    "macro",
];

/// Renders the complete documentation set and writes it below `directory`.
///
/// The returned paths are the HTML pages. The shared stylesheet, client script,
/// search index, and manifest are written beside them below `assets/`.
pub fn write(documentation: &Documentation, directory: &Path) -> DocResult<Vec<String>> {
    std::fs::create_dir_all(directory).map_err(|error| DocError::Io {
        path: directory.display().to_string(),
        message: error.to_string(),
    })?;
    let assets = directory.join("assets");
    std::fs::create_dir_all(&assets).map_err(|error| DocError::Io {
        path: assets.display().to_string(),
        message: error.to_string(),
    })?;
    let files = module_files(documentation);
    let mut pages = Vec::new();
    let mut generated = Vec::new();

    let index_path = directory.join("index.html");
    write_file(&index_path, &site_index(documentation, &files))?;
    pages.push(index_path.display().to_string());
    generated.push("index.html".to_owned());

    for module in &documentation.modules {
        let file = files
            .get(module.path.as_str())
            .expect("every module has a file name");
        let name = format!("{file}.html");
        let path = directory.join(&name);
        write_file(&path, &site_module(documentation, module, &files))?;
        pages.push(path.display().to_string());
        generated.push(name);
    }

    let style_name = "assets/style.css";
    write_file(&directory.join(style_name), STYLE)?;
    generated.push(style_name.to_owned());
    let app_name = "assets/app.js";
    write_file(&directory.join(app_name), APP_JS)?;
    generated.push(app_name.to_owned());
    let search_name = "assets/search-index.js";
    let search_js = search::render(documentation, &files)?;
    write_file(&directory.join(search_name), &search_js)?;
    generated.push(search_name.to_owned());

    let manifest_path = directory.join(MANIFEST);
    remove_stale_files(directory, &manifest_path, &generated)?;
    generated.sort();
    let mut manifest = generated.join("\n");
    manifest.push('\n');
    write_file(&manifest_path, &manifest)?;
    Ok(pages)
}

/// Renders the index page as a standalone HTML string.
pub fn render(documentation: &Documentation) -> String {
    let files = module_files(documentation);
    site_index(documentation, &files)
}

fn site_index(documentation: &Documentation, files: &BTreeMap<&str, String>) -> String {
    let item_count: usize = documentation
        .modules
        .iter()
        .map(|module| module.items.len())
        .sum();
    let mut body = String::new();
    let _ = write!(
        body,
        "<section class=\"hero\"><p class=\"eyebrow\">Package documentation</p>\
         <h1>{} <span class=\"version\">{}</span></h1>\
         <div class=\"hero-meta\"><span>Target</span><code>{}</code></div>\
         <div class=\"stats-grid\">\
         <div class=\"stat\"><span class=\"stat-value\">{}</span><span class=\"stat-label\">module(s)</span></div>\
         <div class=\"stat\"><span class=\"stat-value\">{}</span><span class=\"stat-label\">public item(s)</span></div>\
         </div></section>",
        escape(&documentation.package),
        escape(&documentation.package_version),
        escape(&documentation.target),
        documentation.modules.len(),
        item_count
    );
    let _ = writeln!(
        body,
        "<section aria-labelledby=\"modules-heading\"><div class=\"section-heading\">\
         <h2 id=\"modules-heading\">Modules</h2><span class=\"count\">{}</span></div>\
         <div class=\"module-grid\">",
        documentation.modules.len()
    );
    for module in &documentation.modules {
        let file = files
            .get(module.path.as_str())
            .expect("every module has a file name");
        let _ = write!(
            body,
            "<article class=\"module-card\" id=\"module-{}\">\
             <div class=\"module-card-header\"><h3><a href=\"{file}.html\"><code>{}</code></a></h3>\
             <div class=\"item-badges\">",
            anchor(&module.path),
            escape(&module.path)
        );
        if !module.exposed {
            body.push_str("<span class=\"badge internal\">internal</span>");
        }
        let _ = write!(
            body,
            "<span class=\"pill\">{} item(s)</span></div></div>",
            module.items.len()
        );
        if let Some(docs) = &module.docs {
            let _ = write!(body, "<div class=\"docs\">{}</div>", markdown::render(docs));
        }
        if !module.items.is_empty() {
            body.push_str("<ul class=\"index-items\">");
            for item in &module.items {
                let _ = write!(
                    body,
                    "<li class=\"index-item\"><a href=\"{file}.html#{}\">{}</a>\
                     <span class=\"kind\">{}</span>",
                    anchor(&item.name),
                    escape(&item.name),
                    escape(&item.kind)
                );
                if let Some(cfg) = &item.cfg {
                    let _ = write!(
                        body,
                        " <span class=\"badge\"><code>cfg({})</code></span>",
                        escape(cfg)
                    );
                }
                if let Some(deprecation) = &item.deprecated {
                    let _ = write!(
                        body,
                        " <span class=\"badge deprecated\">deprecated since <code>{}</code></span>",
                        escape(&deprecation.since)
                    );
                }
                body.push_str("</li>");
            }
            body.push_str("</ul>");
        }
        body.push_str("</article>");
    }
    body.push_str("</div></section>");
    site_page(
        documentation,
        files,
        &format!(
            "{} {}",
            documentation.package, documentation.package_version
        ),
        None,
        None,
        &body,
    )
}

fn site_module(
    documentation: &Documentation,
    module: &ModuleDoc,
    files: &BTreeMap<&str, String>,
) -> String {
    let mut body = String::new();
    let _ = write!(
        body,
        "<nav class=\"breadcrumb\" aria-label=\"Breadcrumb\"><a href=\"index.html\">{}</a>\
         <span class=\"crumb-sep\">/</span><span>{}</span></nav>\
         <header class=\"page-header\"><p class=\"eyebrow\">Module</p>\
         <h1><code>{}</code></h1>\
         <div class=\"item-badges\"><span class=\"pill\">{} item(s)</span>",
        escape(&documentation.package),
        escape(&module.path),
        escape(&module.path),
        module.items.len()
    );
    if !module.exposed {
        body.push_str("<span class=\"badge internal\">internal</span>");
    }
    body.push_str("</div>");
    if let Some(docs) = &module.docs {
        let _ = write!(body, "<div class=\"docs\">{}</div>", markdown::render(docs));
    }
    body.push_str("</header>");

    let mut item_names = BTreeSet::new();
    for item in &module.items {
        item_names.insert(item.name.as_str());
    }
    let groups = group_items(module);
    if groups.is_empty() {
        body.push_str("<p class=\"empty-state\">This module exposes no documented items.</p>");
    } else {
        for (kind, items) in groups {
            let kind_slug = anchor(kind);
            let _ = write!(
                body,
                "<section class=\"kind-group\" id=\"kind-{kind_slug}\" aria-labelledby=\"kind-title-{kind_slug}\">\
                 <div class=\"group-heading\"><h2 id=\"kind-title-{kind_slug}\">{}</h2>\
                 <span class=\"count\">{}</span></div>",
                escape(&kind_label(kind)),
                items.len()
            );
            for item in items {
                render_item(&mut body, item, &item_names);
            }
            body.push_str("</section>");
        }
    }
    site_page(
        documentation,
        files,
        &format!("{} - {}", documentation.package, module.path),
        Some(&module.path),
        Some(module),
        &body,
    )
}

fn site_page(
    documentation: &Documentation,
    files: &BTreeMap<&str, String>,
    title: &str,
    active_module: Option<&str>,
    module: Option<&ModuleDoc>,
    body: &str,
) -> String {
    let sidebar = sidebar(documentation, files, active_module, module);
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n\
         <title>{}</title>\n<link rel=\"stylesheet\" href=\"assets/style.css\">\n\
         <script src=\"assets/search-index.js\" defer></script>\n\
         <script src=\"assets/app.js\" defer></script>\n</head>\n<body>\n\
         <a class=\"skip-link\" href=\"#main\">Skip to content</a>\n\
         <header class=\"site-header\">\n\
         <button class=\"icon-button nav-toggle\" id=\"nav-toggle\" type=\"button\" \
         aria-label=\"Toggle navigation\" aria-controls=\"sidebar\" aria-expanded=\"false\">☰</button>\n\
         <a class=\"brand\" href=\"index.html\"><span class=\"brand-mark\">§</span>\
         <span class=\"brand-name\">{}</span></a>\n\
         <div class=\"header-meta\"><span class=\"pill\">v{}</span><span class=\"pill\">{}</span></div>\n\
         <div class=\"search\" role=\"search\"><input id=\"doc-search\" type=\"search\" \
         placeholder=\"Search items…\" aria-label=\"Search documentation\" \
         aria-controls=\"search-results\" aria-expanded=\"false\" autocomplete=\"off\">\
         <kbd>/</kbd><div id=\"search-results\" class=\"search-results\" role=\"region\" \
         aria-label=\"Search results\"></div></div>\n\
         <button class=\"icon-button theme-toggle\" id=\"theme-toggle\" type=\"button\" \
         aria-label=\"Toggle color theme\">◐</button>\n</header>\n\
         <div class=\"site-body\">\n<aside class=\"sidebar\" id=\"sidebar\">\n{}</aside>\n\
         <div class=\"sidebar-backdrop\" id=\"sidebar-backdrop\"></div>\n\
         <main id=\"main\" class=\"content\" tabindex=\"-1\">\n{}\n\
         <footer class=\"site-footer\"><span>{} {}</span> · <span>{}</span></footer>\n\
         </main>\n</div>\n</body>\n</html>\n",
        escape(title),
        escape(&documentation.package),
        escape(&documentation.package_version),
        escape(&documentation.target),
        sidebar,
        body,
        escape(&documentation.package),
        escape(&documentation.package_version),
        escape(&documentation.target),
    )
}

fn sidebar(
    documentation: &Documentation,
    files: &BTreeMap<&str, String>,
    active_module: Option<&str>,
    module: Option<&ModuleDoc>,
) -> String {
    let mut output = String::from(
        "<nav class=\"sidebar-nav\" aria-label=\"Documentation\">\
         <a class=\"nav-link nav-home",
    );
    if active_module.is_none() {
        output.push_str(" is-active");
    }
    output.push_str(
        "\" href=\"index.html\">Overview</a><div class=\"nav-section\">\
         <div class=\"nav-heading\">Modules</div><ul class=\"sidebar-list\">",
    );
    for module in &documentation.modules {
        let file = files
            .get(module.path.as_str())
            .expect("every module has a file name");
        let active = active_module == Some(module.path.as_str());
        let _ = write!(
            output,
            "<li><a class=\"nav-link{}\" href=\"{file}.html\"><code>{}</code></a></li>",
            if active { " is-active" } else { "" },
            escape(&module.path)
        );
    }
    output.push_str("</ul></div>");
    if let Some(module) = module {
        let groups = group_items(module);
        if !groups.is_empty() {
            output.push_str(
                "<div class=\"nav-section\"><div class=\"nav-heading\">In this module</div>",
            );
            for (kind, items) in groups {
                let _ = write!(
                    output,
                    "<div class=\"sidebar-subhead\">{}</div><ul class=\"sidebar-list\">",
                    escape(&kind_label(kind))
                );
                for item in items {
                    let _ = write!(
                        output,
                        "<li><a class=\"nav-link\" href=\"#{}\">{}</a></li>",
                        anchor(&item.name),
                        escape(&item.name)
                    );
                }
                output.push_str("</ul>");
            }
            output.push_str("</div>");
        }
    }
    output.push_str("</nav>");
    output
}

fn group_items(module: &ModuleDoc) -> Vec<(&str, Vec<&ItemDoc>)> {
    let mut groups: BTreeMap<&str, Vec<&ItemDoc>> = BTreeMap::new();
    for item in &module.items {
        groups.entry(item.kind.as_str()).or_default().push(item);
    }
    let mut groups: Vec<(&str, Vec<&ItemDoc>)> = groups.into_iter().collect();
    groups.sort_by(|(left, _), (right, _)| {
        kind_rank(left)
            .cmp(&kind_rank(right))
            .then_with(|| left.cmp(right))
    });
    for (_, items) in &mut groups {
        items.sort_by(|left, right| left.name.cmp(&right.name));
    }
    groups
}

fn kind_rank(kind: &str) -> usize {
    KIND_ORDER
        .iter()
        .position(|candidate| *candidate == kind)
        .unwrap_or(KIND_ORDER.len())
}

fn kind_label(kind: &str) -> String {
    match kind {
        "function" => "Functions".to_owned(),
        "method" => "Methods".to_owned(),
        "struct" => "Structs".to_owned(),
        "enum" => "Enums".to_owned(),
        "union" => "Unions".to_owned(),
        "trait" => "Traits".to_owned(),
        "type-alias" => "Type aliases".to_owned(),
        "const" => "Constants".to_owned(),
        "static" => "Statics".to_owned(),
        "macro" => "Macros".to_owned(),
        other => {
            let mut label = other.replace('-', " ");
            if let Some(first) = label.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            label.push('s');
            label
        }
    }
}

fn render_generics(body: &mut String, item: &ItemDoc) {
    if item.generics.is_empty() {
        return;
    }
    let mut text = item.name.clone();
    text.push('<');
    for (index, generic) in item.generics.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        if generic.kind == "const" {
            text.push_str("const ");
            text.push_str(&generic.name);
            if let Some(ty) = &generic.ty {
                text.push_str(": ");
                text.push_str(ty);
            }
        } else {
            text.push_str(&generic.name);
        }
        if let Some(default) = &generic.default {
            text.push_str(" = ");
            text.push_str(default);
        }
    }
    text.push('>');
    let _ = writeln!(body, "{}", code_block("seal", &text, "signature generics"));
}

fn render_item(body: &mut String, item: &ItemDoc, item_names: &BTreeSet<&str>) {
    let id = anchor(&item.name);
    let _ = writeln!(
        body,
        "<article class=\"item\" id=\"{id}\">\
         <div class=\"item-header\"><h3><span class=\"item-name\">{}</span> \
         <span class=\"kind\">{}</span></h3>\
         <a class=\"permalink\" href=\"#{id}\" aria-label=\"Permalink to {}\" title=\"Permalink\">#</a></div>",
        escape(&item.name),
        escape(&item.kind),
        escape(&item.name)
    );
    let mut badges = String::new();
    if let Some(cfg) = &item.cfg {
        let _ = write!(
            badges,
            "<span class=\"badge cfg\">cfg({})</span>",
            escape(cfg)
        );
    }
    if let Some(layout) = item.layout {
        let _ = write!(
            badges,
            "<span class=\"badge\">{} B · align {}</span>",
            layout.size, layout.align
        );
    }
    if !badges.is_empty() {
        let _ = writeln!(body, "<div class=\"item-badges\">{badges}</div>");
    }
    render_generics(body, item);
    if let Some(signature) = &item.signature {
        let _ = writeln!(body, "{}", code_block("seal", signature, "signature"));
    }
    if item.kind == "macro" {
        let visibility = if item.visibility.is_empty() {
            "public"
        } else {
            item.visibility.as_str()
        };
        let output = item.macro_output.as_deref().unwrap_or("unknown");
        let _ = writeln!(
            body,
            "<p class=\"doc-meta macro\">{} macro producing <code>{}</code></p>",
            escape(visibility),
            escape(output)
        );
        if !item.macro_rules.is_empty() {
            body.push_str(
                "<section class=\"member-section\"><h3>Rules</h3><ol class=\"macro-rules\">",
            );
            for rule in &item.macro_rules {
                let _ = write!(
                    body,
                    "<li><code>{}</code> <span class=\"fingerprint\">{}</span></li>",
                    escape(&rule.matcher),
                    escape(&rule.template_fingerprint)
                );
            }
            body.push_str("</ol></section>");
        }
    }
    if let Some(docs) = &item.docs {
        let _ = writeln!(body, "<div class=\"docs\">{}</div>", markdown::render(docs));
    }
    if let Some(deprecation) = &item.deprecated {
        render_deprecation(body, deprecation);
    }
    if let Some(layout) = item.layout {
        let _ = writeln!(
            body,
            "<p class=\"doc-meta layout\">Layout: {} byte(s), align {}</p>",
            layout.size, layout.align
        );
    }
    if !item.associated_types.is_empty() {
        body.push_str(
            "<section class=\"member-section\"><h3>Associated types</h3>\
             <ul class=\"member-list associated-types\">",
        );
        for assoc_type in &item.associated_types {
            let _ = write!(body, "<li><code>{}</code>", escape(&assoc_type.name));
            if !assoc_type.bounds.is_empty() {
                let _ = write!(
                    body,
                    ": <code>{}</code>",
                    escape(&assoc_type.bounds.join(" + "))
                );
            }
            body.push_str("</li>");
        }
        body.push_str("</ul></section>");
    }
    if !item.associated_consts.is_empty() {
        body.push_str(
            "<section class=\"member-section\"><h3>Associated constants</h3>\
             <ul class=\"member-list associated-consts\">",
        );
        for assoc_const in &item.associated_consts {
            let _ = write!(
                body,
                "<li><code>{}</code>: <code>{}</code>",
                escape(&assoc_const.name),
                escape(&assoc_const.ty)
            );
            if assoc_const.has_default {
                body.push_str(" <span class=\"badge default\">default</span>");
            }
            if let Some(deprecation) = &assoc_const.deprecated {
                let _ = write!(
                    body,
                    " <span class=\"badge deprecated\">deprecated since <code>{}</code></span>",
                    escape(&deprecation.since)
                );
            }
            if let Some(docs) = &assoc_const.docs {
                let _ = write!(body, "<div class=\"docs\">{}</div>", markdown::render(docs));
            }
            body.push_str("</li>");
        }
        body.push_str("</ul></section>");
    }
    if !item.fields.is_empty() {
        body.push_str(
            "<section class=\"member-section\"><h3>Fields</h3>\
             <ul class=\"member-list fields\">",
        );
        for field in &item.fields {
            let name = field.name.as_deref().unwrap_or("#");
            let _ = write!(
                body,
                "<li><code>{}</code>: <code>{}</code>",
                escape(name),
                escape(&field.ty)
            );
            render_field_deprecation(body, field);
            if let Some(docs) = &field.docs {
                let _ = write!(body, "<div class=\"docs\">{}</div>", markdown::render(docs));
            }
            body.push_str("</li>");
        }
        body.push_str("</ul></section>");
    }
    if !item.variants.is_empty() {
        body.push_str(
            "<section class=\"member-section\"><h3>Variants</h3>\
             <ul class=\"member-list variants\">",
        );
        for variant in &item.variants {
            let _ = write!(body, "<li><code>{}</code>", escape(&variant.name));
            if let Some(deprecation) = &variant.deprecated {
                let _ = write!(
                    body,
                    " <span class=\"badge deprecated\">deprecated since <code>{}</code></span>",
                    escape(&deprecation.since)
                );
            }
            if let Some(docs) = &variant.docs {
                let _ = write!(body, "<div class=\"docs\">{}</div>", markdown::render(docs));
            }
            if !variant.fields.is_empty() {
                body.push_str("<ul class=\"member-list\">");
                for field in &variant.fields {
                    let name = field.name.as_deref().unwrap_or("#");
                    let _ = write!(
                        body,
                        "<li><code>{}</code>: <code>{}</code>",
                        escape(name),
                        escape(&field.ty)
                    );
                    render_field_deprecation(body, field);
                    if let Some(docs) = &field.docs {
                        let _ =
                            write!(body, "<div class=\"docs\">{}</div>", markdown::render(docs));
                    }
                    body.push_str("</li>");
                }
                body.push_str("</ul>");
            }
            body.push_str("</li>");
        }
        body.push_str("</ul></section>");
    }
    if !item.implementations.is_empty() {
        body.push_str(
            "<section class=\"member-section\"><h3>Implementations</h3>\
             <ul class=\"impl-list\">",
        );
        for implementation in &item.implementations {
            let target = implementation
                .trait_name
                .as_deref()
                .map(|name| format!("trait <code>{}</code>", escape(name)))
                .unwrap_or_else(|| "inherent".to_owned());
            let _ = write!(body, "<li><div class=\"impl-header\">{target}</div>");
            if !implementation.methods.is_empty() {
                body.push_str("<ul class=\"impl-methods\">");
                for method in &implementation.methods {
                    if item_names.contains(method.as_str()) {
                        let _ = write!(
                            body,
                            "<li><a href=\"#{}\"><code>{}</code></a></li>",
                            anchor(method),
                            escape(method)
                        );
                    } else {
                        let _ = write!(body, "<li><code>{}</code></li>", escape(method));
                    }
                }
                body.push_str("</ul>");
            }
            if !implementation.associated_types.is_empty() {
                let _ = write!(
                    body,
                    "<div class=\"doc-meta\">Associated types: {}</div>",
                    implementation
                        .associated_types
                        .iter()
                        .map(|binding| format!("<code>{}</code>", escape(binding)))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            body.push_str("</li>");
        }
        body.push_str("</ul></section>");
    }
    body.push_str("</article>");
}

/// Renders the full deprecation notice of an item.
fn render_deprecation(body: &mut String, deprecation: &DeprecationDoc) {
    let _ = write!(
        body,
        "<div class=\"notice deprecated\"><p class=\"deprecated\">Deprecated since <code>{}</code>",
        escape(&deprecation.since)
    );
    if let Some(note) = &deprecation.note {
        let _ = write!(body, ". {}", escape(note));
    }
    if let Some(replacement) = &deprecation.replacement {
        let _ = write!(body, ". Use <code>{}</code> instead", escape(replacement));
    }
    body.push_str(".</p></div>");
}

/// Renders the compact deprecation badge attached to a field.
fn render_field_deprecation(body: &mut String, field: &FieldDoc) {
    if let Some(deprecation) = &field.deprecated {
        let _ = write!(
            body,
            " <span class=\"badge deprecated\">deprecated since <code>{}</code></span>",
            escape(&deprecation.since)
        );
    }
}

fn write_file(path: &Path, contents: &str) -> DocResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| DocError::Io {
            path: parent.display().to_string(),
            message: error.to_string(),
        })?;
    }
    std::fs::write(path, contents).map_err(|error| DocError::Io {
        path: path.display().to_string(),
        message: error.to_string(),
    })
}

fn remove_stale_files(directory: &Path, manifest: &Path, generated: &[String]) -> DocResult<()> {
    let Ok(old) = std::fs::read_to_string(manifest) else {
        return Ok(());
    };
    let current: BTreeSet<&str> = generated.iter().map(String::as_str).collect();
    for relative in old.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if current.contains(relative) || !safe_relative(relative) {
            continue;
        }
        let path = directory.join(relative);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(DocError::Io {
                    path: path.display().to_string(),
                    message: error.to_string(),
                });
            }
        }
    }
    Ok(())
}

fn safe_relative(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    Path::new(path)
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
}

/// Returns one unique file stem per module, preserving sorted module order.
pub(crate) fn module_files(documentation: &Documentation) -> BTreeMap<&str, String> {
    let mut used = BTreeSet::new();
    let mut files = BTreeMap::new();
    for module in &documentation.modules {
        let base = module_file(module);
        let mut candidate = base.clone();
        let mut suffix = 1;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        files.insert(module.path.as_str(), candidate);
    }
    files
}

/// Returns a filesystem-safe module file stem.
fn module_file(module: &ModuleDoc) -> String {
    let mut output = String::new();
    for character in module.path.chars() {
        if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
            output.push(character);
        } else {
            output.push('_');
        }
    }
    if output.is_empty() {
        output.push_str("root");
    }
    output
}

/// Returns an HTML anchor for a name.
pub(crate) fn anchor(name: &str) -> String {
    let mut output = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
            output.push(character);
        } else {
            output.push('-');
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_files_are_safe_stems() {
        let module = ModuleDoc {
            path: "app::util".to_owned(),
            exposed: true,
            docs: None,
            items: Vec::new(),
        };
        assert_eq!(module_file(&module), "app__util");
    }

    #[test]
    fn stale_module_pages_are_removed_and_unrelated_files_stay() {
        let directory = std::env::temp_dir().join(format!(
            "seal-doc-stale-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.subsec_nanos())
                .unwrap_or_default()
        ));
        let keep = directory.join("keep.txt");
        std::fs::create_dir_all(&directory).expect("temporary directory");
        std::fs::write(&keep, "user file").expect("user file");
        let first = Documentation {
            version: 1,
            package: "demo".to_owned(),
            package_version: "1.0.0".to_owned(),
            target: "x86_64-unknown-linux".to_owned(),
            modules: ["root", "old"]
                .into_iter()
                .map(|path| ModuleDoc {
                    path: path.to_owned(),
                    exposed: true,
                    docs: None,
                    items: Vec::new(),
                })
                .collect(),
        };
        write(&first, &directory).expect("first write");
        assert!(directory.join("old.html").is_file());
        let kept: Vec<ModuleDoc> = first.modules.iter().take(1).cloned().collect();
        let second = Documentation {
            modules: kept,
            ..first
        };
        write(&second, &directory).expect("second write");
        assert!(!directory.join("old.html").exists());
        assert!(directory.join("root.html").is_file());
        assert_eq!(
            std::fs::read_to_string(&keep).expect("user file"),
            "user file"
        );
        std::fs::remove_dir_all(&directory).expect("cleanup");
    }

    #[test]
    fn unsafe_manifest_paths_are_ignored() {
        assert!(safe_relative("root.html"));
        assert!(safe_relative("assets/style.css"));
        assert!(!safe_relative("../outside.html"));
        assert!(!safe_relative("/etc/passwd"));
    }

    #[test]
    fn colliding_module_stems_get_distinct_files() {
        let documentation = Documentation {
            version: 1,
            package: "demo".to_owned(),
            package_version: "1.0.0".to_owned(),
            target: "x86_64-unknown-linux".to_owned(),
            modules: ["app::util", "app__util"]
                .into_iter()
                .map(|path| ModuleDoc {
                    path: path.to_owned(),
                    exposed: true,
                    docs: None,
                    items: Vec::new(),
                })
                .collect(),
        };
        let files = module_files(&documentation);
        assert_eq!(files["app::util"], "app__util");
        assert_eq!(files["app__util"], "app__util-1");
    }
}
