//! The versioned public-API snapshot exchanged by the driver and registry.
//!
//! The snapshot is data, not a stable ABI. It records every public module, item,
//! signature, generic parameter, associated type, struct field, and enum variant
//! so a registry can detect a breaking change before publishing. Unknown fields are preserved on read and ignored on
//! write, and the digest is computed over the normalized document.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{ApiError, ApiResult};

/// The only snapshot schema this crate understands.
pub const FORMAT: u32 = 4;

/// One public module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiModule {
    /// The module path, with `::` separators.
    pub path: String,
    /// Whether the module is exposed to dependent packages.
    #[serde(default)]
    pub exposed: bool,
    /// The package index the module belongs to.
    #[serde(default)]
    pub package: usize,
    /// Documentation attached to the module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
}

/// Deprecation metadata attached to a public item, field, or variant.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiDeprecation {
    /// The release in which the declaration was deprecated.
    pub since: String,
    /// Optional migration guidance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Optional replacement the declaration points to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

impl ApiDeprecation {
    fn validate(&self, owner: &str) -> ApiResult<()> {
        if self.since.is_empty()
            || self.note.as_deref().is_some_and(str::is_empty)
            || self.replacement.as_deref().is_some_and(str::is_empty)
        {
            return Err(ApiError::snapshot(format!(
                "`{owner}` has an empty deprecation value"
            )));
        }
        let invalid = self.since.chars().any(char::is_control)
            || self
                .note
                .as_deref()
                .is_some_and(|note| note.chars().any(char::is_control))
            || self
                .replacement
                .as_deref()
                .is_some_and(|replacement| replacement.chars().any(char::is_control));
        if invalid {
            return Err(ApiError::snapshot(format!(
                "`{owner}` has a deprecation value with control characters"
            )));
        }
        Ok(())
    }
}

/// One rule of a macro, as tools see it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiMacroRule {
    /// The matcher, printed canonically with its delimiters.
    pub matcher: String,
    /// The fingerprint of the template and its captures.
    pub template_fingerprint: String,
}

/// One public field.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiField {
    /// The declared field name; `None` for a positional variant field.
    #[serde(default)]
    pub name: Option<String>,
    /// The rendered field type.
    pub ty: String,
    /// The field visibility, lowercased.
    #[serde(default)]
    pub visibility: String,
    /// Documentation attached to the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// Deprecation metadata, when the field is deprecated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<ApiDeprecation>,
}

/// One declared generic parameter.
///
/// Parameters stay in declaration order because a default may refer to an
/// earlier parameter and because every use site supplies them positionally.
/// A type parameter has kind `type`; a const parameter has kind `const` and
/// records the rendered scalar type it accepts. Both kinds may declare a
/// default argument, rendered in source syntax.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiGenericParam {
    /// The source-level parameter name.
    pub name: String,
    /// The parameter kind: `type` or `const`.
    #[serde(default = "default_generic_kind")]
    pub kind: String,
    /// The rendered scalar type of a const parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    /// The rendered default argument, when the parameter declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// Returns the default generic parameter kind for snapshots written before
/// the kind field existed.
fn default_generic_kind() -> String {
    "type".to_owned()
}

impl ApiGenericParam {
    fn normalize(&mut self) {
        self.name = self.name.trim().to_owned();
        self.kind = self.kind.trim().to_owned();
        if let Some(ty) = &mut self.ty {
            *ty = ty.trim().to_owned();
        }
        if let Some(default) = &mut self.default {
            *default = default.trim().to_owned();
        }
    }

    fn validate(&self, owner: &str) -> ApiResult<()> {
        if self.name.is_empty()
            || self
                .name
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(ApiError::snapshot(format!(
                "`{owner}` has an empty or invalid generic parameter name"
            )));
        }
        match self.kind.as_str() {
            "type" => {
                if self.ty.is_some() {
                    return Err(ApiError::snapshot(format!(
                        "the type parameter `{}` of `{owner}` declares a const type",
                        self.name
                    )));
                }
            }
            "const" => {
                let Some(ty) = &self.ty else {
                    return Err(ApiError::snapshot(format!(
                        "the const parameter `{}` of `{owner}` has no scalar type",
                        self.name
                    )));
                };
                if ty.is_empty() || ty.chars().any(char::is_control) {
                    return Err(ApiError::snapshot(format!(
                        "the const parameter `{}` of `{owner}` has an empty or invalid scalar type",
                        self.name
                    )));
                }
            }
            kind => {
                return Err(ApiError::snapshot(format!(
                    "the generic parameter `{}` of `{owner}` has the unknown kind `{kind}`",
                    self.name
                )));
            }
        }
        if let Some(default) = &self.default {
            if default.is_empty() || default.chars().any(char::is_control) {
                return Err(ApiError::snapshot(format!(
                    "the generic parameter `{}` of `{owner}` has an empty or invalid default",
                    self.name
                )));
            }
        }
        Ok(())
    }
}

/// One associated type declared by a public trait.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiAssociatedType {
    /// The declaration name.
    pub name: String,
    /// Declared bounds, rendered in source order; empty when unbounded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bounds: Vec<String>,
}

impl ApiAssociatedType {
    fn normalize(&mut self) {
        self.name = self.name.trim().to_owned();
        for bound in &mut self.bounds {
            *bound = bound.trim().to_owned();
        }
    }

    fn validate(&self, owner: &str) -> ApiResult<()> {
        if self.name.is_empty()
            || self
                .name
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(ApiError::snapshot(format!(
                "`{owner}` declares an associated type with an empty or invalid name"
            )));
        }
        if self
            .bounds
            .iter()
            .any(|bound| bound.is_empty() || bound.chars().any(char::is_control))
        {
            return Err(ApiError::snapshot(format!(
                "the associated type `{}` of `{owner}` has an empty or invalid bound",
                self.name
            )));
        }
        Ok(())
    }
}

/// One associated constant declared by a public trait.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiAssociatedConst {
    /// The declaration name.
    pub name: String,
    /// The declared type, rendered over the trait's parameters.
    pub ty: String,
    /// Whether the declaration provides a default value.
    ///
    /// A required declaration has none, so every implementation must define it;
    /// a defaulted one may be inherited. The value itself is not part of the
    /// public surface, because a consumer cannot name it without a type.
    #[serde(default)]
    pub has_default: bool,
    /// Documentation attached to the declaration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// Deprecation metadata, when the declaration is deprecated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<ApiDeprecation>,
}

impl ApiAssociatedConst {
    fn normalize(&mut self) {
        self.name = self.name.trim().to_owned();
        self.ty = self.ty.trim().to_owned();
        if let Some(docs) = &mut self.docs {
            *docs = docs.trim().to_owned();
        }
    }

    fn validate(&self, owner: &str) -> ApiResult<()> {
        if self.name.is_empty()
            || self
                .name
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(ApiError::snapshot(format!(
                "`{owner}` declares an associated constant with an empty or invalid name"
            )));
        }
        if self.ty.is_empty() || self.ty.chars().any(char::is_control) {
            return Err(ApiError::snapshot(format!(
                "the associated constant `{}` of `{owner}` has an empty or invalid type",
                self.name
            )));
        }
        if let Some(docs) = &self.docs {
            if docs.is_empty() || docs.chars().any(char::is_control) {
                return Err(ApiError::snapshot(format!(
                    "the associated constant `{}` of `{owner}` has empty or invalid documentation",
                    self.name
                )));
            }
        }
        if let Some(deprecated) = &self.deprecated {
            deprecated.validate(&format!("{owner}::{}", self.name))?;
        }
        Ok(())
    }
}

/// One public enum variant.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiVariant {
    /// The variant name.
    pub name: String,
    /// Fields in canonical (name) order.
    #[serde(default)]
    pub fields: Vec<ApiField>,
    /// Documentation attached to the variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// Deprecation metadata, when the variant is deprecated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<ApiDeprecation>,
}

/// Size and alignment of an aggregate, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApiLayout {
    /// Size in bytes, including padding.
    pub size: u64,
    /// Alignment in bytes.
    pub align: u64,
}

/// One implementation attached to an aggregate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiImplementation {
    /// The implemented trait, or `None` for an inherent implementation.
    #[serde(default, rename = "trait", skip_serializing_if = "Option::is_none")]
    pub trait_name: Option<String>,
    /// Method names in declaration order.
    #[serde(default)]
    pub methods: Vec<String>,
    /// Associated-type bindings rendered as `Name = Type`, sorted by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub associated_types: Vec<String>,
}

/// One public item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiItem {
    /// The item name.
    pub name: String,
    /// The item kind, such as `function`, `struct`, or `enum`.
    pub kind: String,
    /// The declaring module path.
    pub module: String,
    /// The canonical `module::name` target of a re-exported item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical: Option<String>,
    /// The item visibility, lowercased.
    #[serde(default)]
    pub visibility: String,
    /// The source `cfg` condition, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cfg: Option<String>,
    /// The rendered signature for functions, methods, and globals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// The output position of a macro: `expr`, `ty`, `pat`, `stmt`, or `item`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macro_output: Option<String>,
    /// The stable fingerprint of a macro definition.
    ///
    /// It covers the kind, the name, the visibility, and every rule in order,
    /// so a doc-only change keeps it and any change a call could observe
    /// changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macro_fingerprint: Option<String>,
    /// The rules of a macro, in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub macro_rules: Vec<ApiMacroRule>,
    /// Declared generic parameters in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<ApiGenericParam>,
    /// Associated types declared by a public trait, in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub associated_types: Vec<ApiAssociatedType>,
    /// Associated constants declared by a public trait, in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub associated_consts: Vec<ApiAssociatedConst>,
    /// Public struct fields in canonical (name) order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<ApiField>,
    /// Enum variants in canonical (name) order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<ApiVariant>,
    /// Documentation attached to the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<String>,
    /// Deprecation metadata, when the item is deprecated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<ApiDeprecation>,
    /// Aggregate layout, when the item is a sized struct or enum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<ApiLayout>,
    /// Inherent and trait implementations attached to the item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub implementations: Vec<ApiImplementation>,
}

/// The complete public-API snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiSnapshot {
    /// The snapshot schema version.
    pub version: u32,
    /// The package name.
    pub package: String,
    /// The package version.
    #[serde(default)]
    pub package_version: String,
    /// The target triple the snapshot was produced for.
    pub target: String,
    /// Public modules, sorted by path.
    #[serde(default)]
    pub modules: Vec<ApiModule>,
    /// Public items, sorted by module and name.
    #[serde(default)]
    pub items: Vec<ApiItem>,
}

impl ApiSnapshot {
    /// Parses and validates a snapshot document.
    pub fn parse(bytes: &[u8]) -> ApiResult<Self> {
        let snapshot: Self = serde_json::from_slice(bytes)
            .map_err(|error| ApiError::snapshot(format!("invalid API snapshot: {error}")))?;
        snapshot.validate()?;
        Ok(snapshot)
    }

    /// Reads a snapshot from disk.
    pub fn read(path: &std::path::Path) -> ApiResult<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            ApiError::snapshot(format!("cannot read `{}`: {error}", path.display()))
        })?;
        Self::parse(&bytes)
    }

    /// Validates schema, identity, and key uniqueness.
    pub fn validate(&self) -> ApiResult<()> {
        if self.version != FORMAT {
            return Err(ApiError::snapshot(format!(
                "the API snapshot uses version {}, but this tool understands {FORMAT}; regenerate it with the current compiler using `seal api --json`",
                self.version
            )));
        }
        if self.package.is_empty() || self.package.chars().any(char::is_control) {
            return Err(ApiError::snapshot(
                "the API snapshot has an empty or invalid package name",
            ));
        }
        if self.target.is_empty() {
            return Err(ApiError::snapshot(
                "the API snapshot has an empty target triple",
            ));
        }
        let mut modules = std::collections::BTreeSet::new();
        for module in &self.modules {
            if module.path.is_empty() || !modules.insert(module.path.as_str()) {
                return Err(ApiError::snapshot(format!(
                    "the API snapshot declares the module `{}` twice or with an empty path",
                    module.path
                )));
            }
        }
        let mut keys = std::collections::BTreeSet::new();
        for item in &self.items {
            if item.name.is_empty() || item.module.is_empty() || item.kind.is_empty() {
                return Err(ApiError::snapshot(
                    "an API item has an empty name, kind, or module",
                ));
            }
            if !known_kind(&item.kind) {
                return Err(ApiError::snapshot(format!(
                    "the API item `{}` has the unknown kind `{}`",
                    item.key(),
                    item.kind
                )));
            }
            if !keys.insert(item.key()) {
                return Err(ApiError::snapshot(format!(
                    "the API snapshot declares `{}` twice",
                    item.key()
                )));
            }
            if item.kind == "macro" {
                if item.macro_output.is_none() || item.macro_fingerprint.is_none() {
                    return Err(ApiError::snapshot(format!(
                        "the macro `{}` has no output kind or fingerprint",
                        item.key()
                    )));
                }
                if item.macro_rules.is_empty() {
                    return Err(ApiError::snapshot(format!(
                        "the macro `{}` has no rules",
                        item.key()
                    )));
                }
                for rule in &item.macro_rules {
                    if rule.matcher.trim().is_empty() || rule.template_fingerprint.is_empty() {
                        return Err(ApiError::snapshot(format!(
                            "the macro `{}` has a rule with no matcher or fingerprint",
                            item.key()
                        )));
                    }
                }
            }
            if let Some(deprecated) = &item.deprecated {
                deprecated.validate(&item.key())?;
            }
            let mut generic_names = std::collections::BTreeSet::new();
            let mut default_seen = false;
            for generic in &item.generics {
                generic.validate(&item.key())?;
                if !generic_names.insert(generic.name.as_str()) {
                    return Err(ApiError::snapshot(format!(
                        "`{}` declares the generic parameter `{}` twice",
                        item.key(),
                        generic.name
                    )));
                }
                if default_seen && generic.default.is_none() {
                    return Err(ApiError::snapshot(format!(
                        "`{}` declares the generic parameter `{}` after a defaulted parameter",
                        item.key(),
                        generic.name
                    )));
                }
                default_seen |= generic.default.is_some();
            }
            let mut associated_types = std::collections::BTreeSet::new();
            for assoc_type in &item.associated_types {
                assoc_type.validate(&item.key())?;
                if !associated_types.insert(assoc_type.name.as_str()) {
                    return Err(ApiError::snapshot(format!(
                        "`{}` declares the associated type `{}` twice",
                        item.key(),
                        assoc_type.name
                    )));
                }
            }
            let mut associated_consts = std::collections::BTreeSet::new();
            for assoc_const in &item.associated_consts {
                assoc_const.validate(&item.key())?;
                // A constant and a type are different namespaces, so a trait may
                // declare `type Item;` and `const Item: i32;` side by side.
                if !associated_consts.insert(assoc_const.name.as_str()) {
                    return Err(ApiError::snapshot(format!(
                        "`{}` declares the associated constant `{}` twice",
                        item.key(),
                        assoc_const.name
                    )));
                }
            }
            for implementation in &item.implementations {
                let owner = implementation.trait_name.as_deref().unwrap_or("inherent");
                let mut bindings = std::collections::BTreeSet::new();
                for binding in &implementation.associated_types {
                    let Some((name, ty)) = split_binding(binding) else {
                        return Err(ApiError::snapshot(format!(
                            "the implementation `{owner}` of `{}` has the malformed binding `{binding}`",
                            item.key()
                        )));
                    };
                    if name.is_empty()
                        || ty.is_empty()
                        || name
                            .chars()
                            .any(|character| character.is_whitespace() || character.is_control())
                        || ty.chars().any(char::is_control)
                    {
                        return Err(ApiError::snapshot(format!(
                            "the implementation `{owner}` of `{}` has an empty or invalid binding `{binding}`",
                            item.key()
                        )));
                    }
                    if !bindings.insert(name) {
                        return Err(ApiError::snapshot(format!(
                            "the implementation `{owner}` of `{}` binds the associated type `{name}` twice",
                            item.key()
                        )));
                    }
                }
            }
            let mut fields = std::collections::BTreeSet::new();
            for field in &item.fields {
                if let Some(deprecated) = &field.deprecated {
                    deprecated.validate(&format!("{} field", item.key()))?;
                }
                let name = field.name.clone().unwrap_or_else(|| "#".to_owned());
                if !fields.insert(name.clone()) {
                    return Err(ApiError::snapshot(format!(
                        "`{}` declares the field `{name}` twice",
                        item.key()
                    )));
                }
            }
            let mut variants = std::collections::BTreeSet::new();
            for variant in &item.variants {
                if variant.name.is_empty() || !variants.insert(variant.name.as_str()) {
                    return Err(ApiError::snapshot(format!(
                        "`{}` declares an empty or duplicate variant",
                        item.key()
                    )));
                }
                if let Some(deprecated) = &variant.deprecated {
                    deprecated.validate(&format!("{}::{}", item.key(), variant.name))?;
                }
                let mut names = std::collections::BTreeSet::new();
                for field in &variant.fields {
                    if let Some(deprecated) = &field.deprecated {
                        deprecated.validate(&format!("{}::{} field", item.key(), variant.name))?;
                    }
                    let name = field.name.clone().unwrap_or_else(|| "#".to_owned());
                    if !names.insert(name.clone()) {
                        return Err(ApiError::snapshot(format!(
                            "the variant `{}::{}` declares the field `{name}` twice",
                            item.key(),
                            variant.name
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns the items keyed by module, name, and kind.
    pub fn item_map(&self) -> BTreeMap<String, &ApiItem> {
        self.items.iter().map(|item| (item.key(), item)).collect()
    }

    /// Returns the modules keyed by path.
    pub fn module_map(&self) -> BTreeMap<&str, &ApiModule> {
        self.modules
            .iter()
            .map(|module| (module.path.as_str(), module))
            .collect()
    }

    /// Returns the canonical JSON bytes used for hashing.
    pub fn canonical_bytes(&self) -> ApiResult<Vec<u8>> {
        let value = serde_json::to_value(self).map_err(|error| {
            ApiError::snapshot(format!("cannot encode the API snapshot: {error}"))
        })?;
        Ok(canonical_json(&value))
    }

    /// Returns the `sha256:<hex>` digest of the canonical document.
    pub fn hash(&self) -> ApiResult<String> {
        let bytes = self.canonical_bytes()?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
    }

    /// Sorts modules and items deterministically.
    pub fn normalize(&mut self) {
        self.modules
            .sort_by(|left, right| left.path.cmp(&right.path));
        for item in &mut self.items {
            // Generic parameters keep declaration order: defaults are positional
            // and may refer to earlier parameters.
            for generic in &mut item.generics {
                generic.normalize();
            }
            // Declarations keep source order: a consumer reads them in the
            // order the trait lists them. Bindings are a set, so they sort.
            for assoc_type in &mut item.associated_types {
                assoc_type.normalize();
            }
            for assoc_const in &mut item.associated_consts {
                assoc_const.normalize();
            }
            item.fields.sort();
            item.variants.sort();
            // Rules keep declaration order: the first match wins, so order is
            // part of the meaning. Only the rendered matcher is normalized.
            for rule in &mut item.macro_rules {
                rule.matcher = rule.matcher.trim().to_owned();
            }
            item.implementations.sort_by(|left, right| {
                left.trait_name
                    .cmp(&right.trait_name)
                    .then_with(|| left.methods.cmp(&right.methods))
                    .then_with(|| left.associated_types.cmp(&right.associated_types))
            });
            for implementation in &mut item.implementations {
                for binding in &mut implementation.associated_types {
                    *binding = binding.trim().to_owned();
                }
                implementation.associated_types.sort();
            }
            for variant in &mut item.variants {
                variant.fields.sort();
            }
        }
        self.items.sort_by(|left, right| {
            left.module
                .cmp(&right.module)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.kind.cmp(&right.kind))
        });
    }
}

impl ApiItem {
    /// Returns the stable identity of the item.
    pub fn key(&self) -> String {
        format!("{}::{}#{}", self.module, self.name, self.kind)
    }
}

/// Splits a rendered `Name = Type` binding at the separator this crate writes.
///
/// The binding text is produced by the compiler, so the first separator is
/// always the one between the name and the definition; a nested binding inside
/// a `dyn` type comes later in the string.
fn split_binding(binding: &str) -> Option<(&str, &str)> {
    binding.split_once(" = ")
}

/// Returns whether `kind` is one of the item kinds the snapshot schema defines.
fn known_kind(kind: &str) -> bool {
    matches!(
        kind,
        "function"
            | "struct"
            | "union"
            | "enum"
            | "variant"
            | "trait"
            | "const"
            | "static"
            | "extern-function"
            | "extern-static"
            | "opaque-type"
            | "type-alias"
            | "macro"
    )
}

fn canonical_json(value: &serde_json::Value) -> Vec<u8> {
    let mut output = String::new();
    write_canonical(value, &mut output);
    output.into_bytes()
}

fn write_canonical(value: &serde_json::Value, output: &mut String) {
    match value {
        serde_json::Value::Null => output.push_str("null"),
        serde_json::Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        serde_json::Value::Number(number) => output.push_str(&number.to_string()),
        serde_json::Value::String(value) => output
            .push_str(&serde_json::to_string(value).expect("a JSON string is always serializable")),
        serde_json::Value::Array(values) => {
            output.push('[');
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_canonical(value, output);
            }
            output.push(']');
        }
        serde_json::Value::Object(values) => {
            output.push('{');
            let mut entries: Vec<_> = values.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                output.push_str(
                    &serde_json::to_string(key).expect("a JSON key is always serializable"),
                );
                output.push(':');
                write_canonical(value, output);
            }
            output.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> ApiSnapshot {
        ApiSnapshot {
            version: FORMAT,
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
                name: "Point".to_owned(),
                kind: "struct".to_owned(),
                module: "root".to_owned(),
                canonical: None,
                visibility: "public".to_owned(),
                cfg: None,
                signature: None,
                generics: Vec::new(),
                associated_types: Vec::new(),
                associated_consts: Vec::new(),
                fields: vec![ApiField {
                    name: Some("x".to_owned()),
                    ty: "i32".to_owned(),
                    visibility: "public".to_owned(),
                    docs: None,
                    deprecated: None,
                }],
                variants: Vec::new(),
                docs: None,
                deprecated: None,
                layout: None,
                implementations: Vec::new(),
                macro_output: None,
                macro_fingerprint: None,
                macro_rules: Vec::new(),
            }],
        }
    }

    #[test]
    fn a_snapshot_round_trips_and_hashes_deterministically() {
        let snapshot = snapshot();
        let bytes = snapshot.canonical_bytes().unwrap();
        let parsed = ApiSnapshot::parse(&bytes).unwrap();
        assert_eq!(parsed, snapshot);
        assert_eq!(snapshot.hash().unwrap(), parsed.hash().unwrap());
        assert!(snapshot.hash().unwrap().starts_with("sha256:"));
    }

    #[test]
    fn generic_parameters_round_trip_in_declaration_order() {
        let mut snapshot = snapshot();
        snapshot.items.extend([
            generic_item("Pair", "struct", &[("T", None), ("U", Some("i32"))]),
            generic_item("Maybe", "enum", &[("T", None), ("E", Some("()"))]),
            generic_item("Add", "trait", &[("Rhs", Some("Self"))]),
            generic_item("PairAlias", "type-alias", &[("T", Some("bool"))]),
        ]);
        snapshot.normalize();
        let bytes = snapshot.canonical_bytes().unwrap();
        let parsed = ApiSnapshot::parse(&bytes).unwrap();
        assert_eq!(parsed, snapshot);
        assert_eq!(snapshot.hash().unwrap(), parsed.hash().unwrap());

        let item = parsed.item_map();
        let pair = item.get("root::Pair#struct").expect("the struct");
        assert_eq!(pair.generics.len(), 2);
        assert_eq!(pair.generics[0].name, "T");
        assert_eq!(pair.generics[0].default, None);
        assert_eq!(pair.generics[1].name, "U");
        assert_eq!(pair.generics[1].default.as_deref(), Some("i32"));
        assert_eq!(
            item.get("root::Add#trait").expect("the trait").generics[0]
                .default
                .as_deref(),
            Some("Self")
        );
        assert_eq!(
            item.get("root::PairAlias#type-alias")
                .expect("the alias")
                .generics[0]
                .default
                .as_deref(),
            Some("bool")
        );
        assert!(
            item.get("root::Point#struct")
                .expect("the non-generic struct")
                .generics
                .is_empty()
        );
    }

    #[test]
    fn invalid_generic_parameters_are_rejected() {
        let mut duplicate = snapshot();
        duplicate.items[0].generics = vec![
            ApiGenericParam {
                name: "T".to_owned(),
                kind: "type".to_owned(),
                ty: None,
                default: None,
            },
            ApiGenericParam {
                name: "T".to_owned(),
                kind: "type".to_owned(),
                ty: None,
                default: None,
            },
        ];
        assert!(duplicate.validate().is_err());

        let mut trailing_plain = snapshot();
        trailing_plain.items[0].generics = vec![
            ApiGenericParam {
                name: "T".to_owned(),
                kind: "type".to_owned(),
                ty: None,
                default: Some("i32".to_owned()),
            },
            ApiGenericParam {
                name: "U".to_owned(),
                kind: "type".to_owned(),
                ty: None,
                default: None,
            },
        ];
        assert!(trailing_plain.validate().is_err());

        let mut empty_default = snapshot();
        empty_default.items[0].generics = vec![ApiGenericParam {
            name: "T".to_owned(),
            kind: "type".to_owned(),
            ty: None,
            default: Some(String::new()),
        }];
        assert!(empty_default.validate().is_err());
    }

    #[test]
    fn const_generic_parameters_round_trip_kind_type_and_default() {
        let mut snapshot = snapshot();
        snapshot.items[0].generics = vec![
            ApiGenericParam {
                name: "T".to_owned(),
                kind: "type".to_owned(),
                ty: None,
                default: None,
            },
            ApiGenericParam {
                name: "N".to_owned(),
                kind: "const".to_owned(),
                ty: Some("usize".to_owned()),
                default: Some("4".to_owned()),
            },
            ApiGenericParam {
                name: "Flag".to_owned(),
                kind: "const".to_owned(),
                ty: Some("bool".to_owned()),
                default: Some("true".to_owned()),
            },
        ];
        snapshot.normalize();
        let bytes = snapshot.canonical_bytes().unwrap();
        let parsed = ApiSnapshot::parse(&bytes).unwrap();
        assert_eq!(parsed, snapshot);
        assert_eq!(snapshot.hash().unwrap(), parsed.hash().unwrap());
        let item = parsed.item_map();
        let point = item.get("root::Point#struct").expect("the struct");
        assert_eq!(point.generics[0].kind, "type");
        assert_eq!(point.generics[0].ty, None);
        assert_eq!(point.generics[1].kind, "const");
        assert_eq!(point.generics[1].ty.as_deref(), Some("usize"));
        assert_eq!(point.generics[1].default.as_deref(), Some("4"));
        assert_eq!(point.generics[2].kind, "const");
        assert_eq!(point.generics[2].ty.as_deref(), Some("bool"));
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"kind\":\"const\""), "{text}");
        assert!(text.contains("\"ty\":\"usize\""), "{text}");
        assert!(text.contains("\"default\":\"4\""), "{text}");

        let mut invalid_kind = snapshot.clone();
        invalid_kind.items[0].generics[0].kind = "lifetime".to_owned();
        assert!(invalid_kind.validate().is_err());

        let mut missing_type = snapshot.clone();
        missing_type.items[0].generics[1].ty = None;
        assert!(missing_type.validate().is_err());

        let mut type_with_scalar = snapshot.clone();
        type_with_scalar.items[0].generics[0].ty = Some("usize".to_owned());
        assert!(type_with_scalar.validate().is_err());

        let mut empty_type = snapshot;
        empty_type.items[0].generics[1].ty = Some(String::new());
        assert!(empty_type.validate().is_err());
    }

    #[test]
    fn a_generic_without_a_kind_parses_as_a_type_parameter() {
        let record = serde_json::from_str::<ApiGenericParam>("{\"name\":\"T\"}")
            .expect("the name is enough for a type parameter");
        assert_eq!(record.kind, "type");
        assert_eq!(record.ty, None);
    }

    #[test]
    fn deprecation_metadata_round_trips_and_is_validated() {
        let mut snapshot = snapshot();
        snapshot.items[0].deprecated = Some(ApiDeprecation {
            since: "0.2.0".to_owned(),
            note: Some("use NewPoint".to_owned()),
            replacement: Some("NewPoint".to_owned()),
        });
        let bytes = snapshot.canonical_bytes().unwrap();
        let parsed = ApiSnapshot::parse(&bytes).unwrap();
        assert_eq!(parsed, snapshot);
        assert!(String::from_utf8(bytes).unwrap().contains("\"deprecated\""));

        let mut invalid = snapshot;
        invalid.items[0]
            .deprecated
            .as_mut()
            .expect("deprecation")
            .note = Some(String::new());
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn an_unknown_schema_is_rejected() {
        let text = br#"{"version": 9, "package": "demo", "target": "x"}"#;
        let error = ApiSnapshot::parse(text).unwrap_err();
        assert_eq!(error.code(), "E8090");
    }

    #[test]
    fn an_older_schema_is_rejected_with_regeneration_guidance() {
        let snapshot = snapshot();
        let mut value = serde_json::to_value(&snapshot).unwrap();
        value["version"] = serde_json::json!(3);
        let error = ApiSnapshot::parse(&serde_json::to_vec(&value).unwrap()).unwrap_err();
        assert_eq!(error.code(), "E8090");
        assert!(error.message().contains("version 3"));
        assert!(error.message().contains("understands 4"));
        assert!(error.message().contains("seal api --json"));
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
            associated_consts: Vec::new(),
            fields: Vec::new(),
            variants: Vec::new(),
            docs: None,
            deprecated: None,
            layout: None,
            implementations: Vec::new(),
            macro_output: None,
            macro_fingerprint: None,
            macro_rules: Vec::new(),
        }
    }

    #[test]
    fn associated_types_round_trip_in_declaration_order_with_bounds() {
        let mut snapshot = snapshot();
        let mut assoc = generic_item("Container", "trait", &[]);
        assoc.associated_types = vec![
            ApiAssociatedType {
                name: "Item".to_owned(),
                bounds: Vec::new(),
            },
            ApiAssociatedType {
                name: "Target".to_owned(),
                bounds: vec!["?Sized".to_owned(), "Copy".to_owned()],
            },
        ];
        snapshot.items.push(assoc);
        snapshot.normalize();
        let bytes = snapshot.canonical_bytes().unwrap();
        let parsed = ApiSnapshot::parse(&bytes).unwrap();
        assert_eq!(parsed, snapshot);
        let item = parsed.item_map();
        let container = item.get("root::Container#trait").expect("the trait");
        assert_eq!(container.associated_types.len(), 2);
        assert_eq!(container.associated_types[0].name, "Item");
        assert!(container.associated_types[0].bounds.is_empty());
        assert_eq!(container.associated_types[1].name, "Target");
        assert_eq!(container.associated_types[1].bounds, ["?Sized", "Copy"]);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"associated_types\""));
        assert!(text.contains("\"bounds\":[\"?Sized\",\"Copy\"]"));
    }

    #[test]
    fn an_empty_associated_type_list_is_omitted_from_json() {
        let bytes = snapshot().canonical_bytes().unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("associated_types"), "{text}");
    }

    #[test]
    fn invalid_associated_types_are_rejected() {
        let mut duplicate = snapshot();
        duplicate.items[0].associated_types = vec![
            ApiAssociatedType {
                name: "Item".to_owned(),
                bounds: Vec::new(),
            },
            ApiAssociatedType {
                name: "Item".to_owned(),
                bounds: Vec::new(),
            },
        ];
        assert!(duplicate.validate().is_err());

        let mut empty_name = snapshot();
        empty_name.items[0].associated_types = vec![ApiAssociatedType {
            name: String::new(),
            bounds: Vec::new(),
        }];
        assert!(empty_name.validate().is_err());

        let mut empty_bound = snapshot();
        empty_bound.items[0].associated_types = vec![ApiAssociatedType {
            name: "Item".to_owned(),
            bounds: vec![String::new()],
        }];
        assert!(empty_bound.validate().is_err());
    }

    #[test]
    fn associated_constants_round_trip_in_declaration_order_with_types() {
        let mut snapshot = snapshot();
        let mut owner = generic_item("Limit", "trait", &[]);
        owner.associated_consts = vec![
            ApiAssociatedConst {
                name: " MAX ".to_owned(),
                ty: " i32 ".to_owned(),
                has_default: false,
                docs: Some(" The upper bound. ".to_owned()),
                deprecated: Some(ApiDeprecation {
                    since: "0.2.0".to_owned(),
                    note: None,
                    replacement: None,
                }),
            },
            ApiAssociatedConst {
                name: "ZERO".to_owned(),
                ty: "Self".to_owned(),
                has_default: true,
                docs: None,
                deprecated: None,
            },
        ];
        snapshot.items.push(owner);
        snapshot.normalize();
        let bytes = snapshot.canonical_bytes().unwrap();
        let parsed = ApiSnapshot::parse(&bytes).unwrap();
        assert_eq!(parsed, snapshot);
        let items = parsed.item_map();
        let limit = items.get("root::Limit#trait").expect("the trait");
        assert_eq!(limit.associated_consts.len(), 2);
        assert_eq!(limit.associated_consts[0].name, "MAX");
        assert_eq!(limit.associated_consts[0].ty, "i32");
        assert!(!limit.associated_consts[0].has_default);
        assert_eq!(
            limit.associated_consts[0].docs.as_deref(),
            Some("The upper bound.")
        );
        assert_eq!(
            limit.associated_consts[0]
                .deprecated
                .as_ref()
                .expect("deprecation")
                .since,
            "0.2.0"
        );
        assert_eq!(limit.associated_consts[1].name, "ZERO");
        assert_eq!(limit.associated_consts[1].ty, "Self");
        assert!(limit.associated_consts[1].has_default);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"associated_consts\""));
        assert!(text.contains("\"has_default\":true"));
        assert!(text.contains("\"has_default\":false"));
    }

    #[test]
    fn an_empty_associated_constant_list_is_omitted_from_json() {
        let bytes = snapshot().canonical_bytes().unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("associated_consts"), "{text}");
    }

    #[test]
    fn a_snapshot_without_the_constant_field_still_parses() {
        let text = br#"{
            "version": 4,
            "package": "demo",
            "target": "x86_64-unknown-linux-gnu",
            "modules": [{"path": "root", "exposed": true, "package": 0}],
            "items": [{"name": "Limit", "kind": "trait", "module": "root"}]
        }"#;
        let snapshot = ApiSnapshot::parse(text).expect("an older snapshot parses");
        assert!(snapshot.items[0].associated_consts.is_empty());
    }

    #[test]
    fn a_constant_record_defaults_to_required() {
        let record =
            serde_json::from_str::<ApiAssociatedConst>("{\"name\":\"MAX\",\"ty\":\"i32\"}")
                .expect("the required fields are enough");
        assert!(!record.has_default);
        assert!(record.docs.is_none());
        assert!(record.deprecated.is_none());
    }

    #[test]
    fn invalid_associated_constants_are_rejected() {
        let mut duplicate = snapshot();
        duplicate.items[0].associated_consts = vec![constant("MAX", "i32"), constant("MAX", "u8")];
        let error = duplicate.validate().unwrap_err();
        assert!(
            error
                .message()
                .contains("declares the associated constant `MAX` twice")
        );

        let mut empty_name = snapshot();
        empty_name.items[0].associated_consts = vec![constant("", "i32")];
        assert!(empty_name.validate().is_err());

        let mut spaced_name = snapshot();
        spaced_name.items[0].associated_consts = vec![constant("MA X", "i32")];
        assert!(spaced_name.validate().is_err());

        let mut empty_type = snapshot();
        empty_type.items[0].associated_consts = vec![constant("MAX", "")];
        assert!(empty_type.validate().is_err());

        let mut empty_docs = snapshot();
        let mut record = constant("MAX", "i32");
        record.docs = Some(String::new());
        empty_docs.items[0].associated_consts = vec![record];
        assert!(empty_docs.validate().is_err());

        let mut invalid_deprecation = snapshot();
        let mut record = constant("MAX", "i32");
        record.deprecated = Some(ApiDeprecation {
            since: String::new(),
            note: None,
            replacement: None,
        });
        invalid_deprecation.items[0].associated_consts = vec![record];
        assert!(invalid_deprecation.validate().is_err());
    }

    #[test]
    fn a_constant_and_a_type_may_share_a_name() {
        let mut snapshot = snapshot();
        snapshot.items[0].associated_types = vec![ApiAssociatedType {
            name: "Item".to_owned(),
            bounds: Vec::new(),
        }];
        snapshot.items[0].associated_consts = vec![constant("Item", "i32")];
        snapshot.validate().expect("separate namespaces");
    }

    fn constant(name: &str, ty: &str) -> ApiAssociatedConst {
        ApiAssociatedConst {
            name: name.to_owned(),
            ty: ty.to_owned(),
            has_default: false,
            docs: None,
            deprecated: None,
        }
    }

    #[test]
    fn implementation_bindings_round_trip_sorted_and_are_validated() {
        let mut snapshot = snapshot();
        snapshot.items[0].implementations = vec![ApiImplementation {
            trait_name: Some("Container".to_owned()),
            methods: vec!["first".to_owned()],
            associated_types: vec!["Item = i32".to_owned(), "Extra = dyn Tr<A = u8>".to_owned()],
        }];
        snapshot.normalize();
        assert_eq!(
            snapshot.items[0].implementations[0].associated_types,
            ["Extra = dyn Tr<A = u8>", "Item = i32"]
        );
        let bytes = snapshot.canonical_bytes().unwrap();
        let parsed = ApiSnapshot::parse(&bytes).unwrap();
        assert_eq!(parsed, snapshot);

        let mut malformed = snapshot.clone();
        malformed.items[0].implementations[0].associated_types = vec!["Item".to_owned()];
        assert!(malformed.validate().is_err());

        let mut empty_type = snapshot.clone();
        empty_type.items[0].implementations[0].associated_types = vec!["Item = ".to_owned()];
        assert!(empty_type.validate().is_err());

        let mut duplicate = snapshot;
        duplicate.items[0].implementations[0].associated_types =
            vec!["Item = i32".to_owned(), "Item = u8".to_owned()];
        assert!(duplicate.validate().is_err());
    }

    #[test]
    fn duplicate_items_are_rejected() {
        let mut snapshot = snapshot();
        snapshot.items.push(snapshot.items[0].clone());
        assert!(snapshot.validate().is_err());
    }

    #[test]
    fn an_unknown_item_kind_is_rejected() {
        let mut snapshot = snapshot();
        snapshot.items[0].kind = "typedef".to_owned();
        let error = snapshot.validate().unwrap_err();
        assert!(error.message().contains("unknown kind `typedef`"));
    }

    #[test]
    fn hashing_ignores_field_order() {
        let first = snapshot();
        let mut second = snapshot();
        second.items[0].fields.push(ApiField {
            deprecated: None,
            name: Some("y".to_owned()),
            ty: "i64".to_owned(),
            visibility: "public".to_owned(),
            docs: None,
        });
        second.items[0].fields.sort();
        let mut third = snapshot();
        third.items[0].fields.insert(
            0,
            ApiField {
                name: Some("y".to_owned()),
                ty: "i64".to_owned(),
                visibility: "public".to_owned(),
                docs: None,
                deprecated: None,
            },
        );
        third.normalize();
        assert_eq!(second.hash().unwrap(), third.hash().unwrap());
        assert_ne!(first.hash().unwrap(), second.hash().unwrap());
    }
}
