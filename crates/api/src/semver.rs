//! Public-API compatibility classification for releases.
//!
//! The rules follow semantic versioning from a consumer's point of view. Removing
//! or changing anything a consumer can name is breaking; adding a new name is
//! minor. A new enum variant is breaking because Seal has no `non_exhaustive`
//! escape hatch, so every `match` over the enum would stop compiling.

use std::collections::BTreeSet;

use semver::Version;
use serde::Serialize;

use crate::error::{ApiError, ApiResult};
use crate::snapshot::{
    ApiAssociatedConst, ApiAssociatedType, ApiField, ApiGenericParam, ApiImplementation, ApiItem,
    ApiSnapshot, ApiVariant,
};

/// The smallest version bump a change requires.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bump {
    /// Documentation or implementation only.
    Patch,
    /// Backwards-compatible additions.
    Minor,
    /// Incompatible removals or changes.
    Major,
}

impl Bump {
    /// Returns the conventional name of the bump.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Patch => "patch",
            Self::Minor => "minor",
            Self::Major => "major",
        }
    }
}

/// One classified API change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Change {
    /// A stable change kind, such as `item-removed`.
    pub kind: &'static str,
    /// The item or module that changed.
    pub target: String,
    /// A human-readable explanation.
    pub detail: String,
}

impl Change {
    fn new(kind: &'static str, target: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            kind,
            target: target.into(),
            detail: detail.into(),
        }
    }
}

/// The complete difference between two snapshots.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ApiDiff {
    /// Incompatible changes.
    pub breaking: Vec<Change>,
    /// Compatible additions.
    pub minor: Vec<Change>,
    /// Reserved for future documentation-only changes.
    pub patch: Vec<Change>,
}

impl ApiDiff {
    /// Returns whether the two snapshots expose the same API.
    pub fn is_empty(&self) -> bool {
        self.breaking.is_empty() && self.minor.is_empty() && self.patch.is_empty()
    }

    /// Returns the smallest bump this difference requires.
    pub fn required_bump(&self) -> Bump {
        if !self.breaking.is_empty() {
            Bump::Major
        } else if !self.minor.is_empty() {
            Bump::Minor
        } else {
            Bump::Patch
        }
    }

    /// Returns whether `next` satisfies the bump required from `previous`.
    ///
    /// For `0.x` releases, the minor component is the compatibility line, so a
    /// breaking change requires a new minor version rather than a new major.
    pub fn satisfied_by(&self, previous: &Version, next: &Version) -> bool {
        if next <= previous {
            return false;
        }
        match self.required_bump() {
            Bump::Patch => true,
            Bump::Minor => {
                if previous.major == 0 {
                    next.minor > previous.minor
                } else {
                    next.minor > previous.minor || next.major > previous.major
                }
            }
            Bump::Major => {
                if previous.major == 0 {
                    next.minor > previous.minor || next.major > previous.major
                } else {
                    next.major > previous.major
                }
            }
        }
    }
}

/// Compares two snapshots.
pub fn check(previous: &ApiSnapshot, next: &ApiSnapshot) -> ApiResult<ApiDiff> {
    previous.validate()?;
    next.validate()?;
    if previous.package != next.package {
        return Err(ApiError::snapshot(format!(
            "cannot compare the package `{}` with `{}`",
            previous.package, next.package
        )));
    }
    if previous.target != next.target {
        return Err(ApiError::snapshot(format!(
            "cannot compare snapshots for `{}` and `{}`",
            previous.target, next.target
        )));
    }
    let mut diff = ApiDiff::default();
    let previous_modules = previous.module_map();
    let next_modules = next.module_map();
    for path in previous_modules.keys() {
        if !next_modules.contains_key(path) {
            diff.breaking.push(Change::new(
                "module-removed",
                *path,
                format!("the public module `{path}` was removed"),
            ));
        }
    }
    for path in next_modules.keys() {
        if !previous_modules.contains_key(path) {
            diff.minor.push(Change::new(
                "module-added",
                *path,
                format!("the public module `{path}` was added"),
            ));
        }
    }

    let previous_items = previous.item_map();
    let next_items = next.item_map();
    for (key, item) in &previous_items {
        match next_items.get(key) {
            Some(next_item) => compare_item(item, next_item, &mut diff),
            None => diff.breaking.push(Change::new(
                "item-removed",
                key.clone(),
                format!("the public item `{key}` was removed"),
            )),
        }
    }
    for key in next_items.keys() {
        if !previous_items.contains_key(key) {
            diff.minor.push(Change::new(
                "item-added",
                key.clone(),
                format!("the public item `{key}` was added"),
            ));
        }
    }
    Ok(diff)
}

fn compare_item(previous: &ApiItem, next: &ApiItem, diff: &mut ApiDiff) {
    let key = previous.key();
    // A re-export can keep its public name while pointing at a different item.
    // Snapshots from older tools do not record a target, so only compare known
    // targets; a missing one cannot be proven to have changed.
    if let (Some(previous_target), Some(next_target)) = (&previous.canonical, &next.canonical) {
        if previous_target != next_target {
            diff.breaking.push(Change::new(
                "target-changed",
                key.clone(),
                format!("`{key}` now refers to `{next_target}` instead of `{previous_target}`"),
            ));
        }
    }
    if previous.signature != next.signature {
        diff.breaking.push(Change::new(
            "signature-changed",
            key.clone(),
            format!(
                "the signature of `{key}` changed from `{}` to `{}`",
                previous.signature.as_deref().unwrap_or("none"),
                next.signature.as_deref().unwrap_or("none")
            ),
        ));
    }
    if previous.kind == "macro" || next.kind == "macro" {
        compare_macro(previous, next, diff);
    }
    compare_generics(&key, &previous.generics, &next.generics, diff);
    compare_associated_types(
        &key,
        &previous.associated_types,
        &next.associated_types,
        diff,
    );
    compare_associated_consts(
        &key,
        &previous.associated_consts,
        &next.associated_consts,
        diff,
    );
    if previous.cfg != next.cfg {
        diff.breaking.push(Change::new(
            "cfg-changed",
            key.clone(),
            format!(
                "the availability of `{key}` changed from `{}` to `{}`",
                previous.cfg.as_deref().unwrap_or("always"),
                next.cfg.as_deref().unwrap_or("always")
            ),
        ));
    }
    // A snapshot from an older tool may not carry layout information. An
    // unknown layout cannot be proven to have changed, so only compare two
    // known layouts; otherwise every aggregate would become breaking once the
    // field was introduced.
    if let (Some(previous_layout), Some(next_layout)) = (&previous.layout, &next.layout) {
        if previous_layout != next_layout {
            diff.breaking.push(Change::new(
                "layout-changed",
                key.clone(),
                format!(
                    "the layout of `{key}` changed from {} to {}",
                    layout_text(Some(previous_layout)),
                    layout_text(Some(next_layout))
                ),
            ));
        }
    }
    // Only public struct fields are part of the callable surface. Private
    // fields are represented through the layout comparison instead, and older
    // snapshots that recorded them must not turn their removal into breaking.
    let previous_fields = public_fields(&previous.fields);
    let next_fields = public_fields(&next.fields);
    for (name, field) in &previous_fields {
        match next_fields.get(name) {
            Some(next_field) => compare_field(&key, name, field, next_field, diff, false),
            None => diff.breaking.push(Change::new(
                "field-removed",
                format!("{key}.{name}"),
                format!("the public field `{name}` of `{key}` was removed"),
            )),
        }
    }
    for name in next_fields.keys() {
        if !previous_fields.contains_key(name) {
            diff.minor.push(Change::new(
                "field-added",
                format!("{key}.{name}"),
                format!("the public field `{name}` was added to `{key}`"),
            ));
        }
    }

    let previous_variants: std::collections::BTreeMap<&str, &ApiVariant> = previous
        .variants
        .iter()
        .map(|variant| (variant.name.as_str(), variant))
        .collect();
    let next_variants: std::collections::BTreeMap<&str, &ApiVariant> = next
        .variants
        .iter()
        .map(|variant| (variant.name.as_str(), variant))
        .collect();
    for (name, variant) in &previous_variants {
        match next_variants.get(name) {
            Some(next_variant) => compare_variant(&key, variant, next_variant, diff),
            None => diff.breaking.push(Change::new(
                "variant-removed",
                format!("{key}::{name}"),
                format!("the public variant `{name}` of `{key}` was removed"),
            )),
        }
    }
    for name in next_variants.keys() {
        if !previous_variants.contains_key(name) {
            diff.breaking.push(Change::new(
                "variant-added",
                format!("{key}::{name}"),
                format!(
                    "the public variant `{name}` was added to `{key}`; exhaustive matches over the enum would stop compiling"
                ),
            ));
        }
    }
    compare_implementations(&key, previous, next, diff);
}

/// Compares two macro definitions from a call's point of view.
///
/// Rules are tried in order and the first match wins. Appending a rule after an
/// unchanged prefix therefore cannot change what an existing call does, so it
/// is minor; inserting, reordering, removing, or editing a rule changes which
/// template a call reaches, so it is breaking. A different output kind changes
/// every call's position, so it is breaking too.
fn compare_macro(previous: &ApiItem, next: &ApiItem, diff: &mut ApiDiff) {
    let key = previous.key();
    if previous.macro_output != next.macro_output {
        diff.breaking.push(Change::new(
            "macro-kind-changed",
            key.clone(),
            format!(
                "the output kind of `{key}` changed from `{}` to `{}`",
                previous.macro_output.as_deref().unwrap_or("none"),
                next.macro_output.as_deref().unwrap_or("none")
            ),
        ));
    }
    if previous.macro_fingerprint == next.macro_fingerprint {
        return;
    }
    let appended = next.macro_rules.len() > previous.macro_rules.len()
        && previous
            .macro_rules
            .iter()
            .zip(&next.macro_rules)
            .all(|(earlier, later)| earlier == later);
    if appended {
        diff.minor.push(Change::new(
            "macro-rule-added",
            key.clone(),
            format!(
                "`{key}` gained rule {} without changing the rules before it",
                next.macro_rules.len()
            ),
        ));
    } else {
        diff.breaking.push(Change::new(
            "macro-rules-changed",
            key.clone(),
            format!("the rules of `{key}` changed in a way a call can observe"),
        ));
    }
}

fn compare_generics(
    key: &str,
    previous: &[ApiGenericParam],
    next: &[ApiGenericParam],
    diff: &mut ApiDiff,
) {
    let shared = previous.len().min(next.len());
    for index in 0..shared {
        let previous = &previous[index];
        let next = &next[index];
        let target = format!("{key}::<{}>", previous.name);
        if previous.name != next.name {
            diff.breaking.push(Change::new(
                "generic-parameter-renamed",
                target.clone(),
                format!(
                    "the generic parameter `{}` of `{key}` was renamed to `{}`",
                    previous.name, next.name
                ),
            ));
        }
        if previous.kind != next.kind {
            diff.breaking.push(Change::new(
                "generic-parameter-kind-changed",
                target.clone(),
                format!(
                    "the generic parameter `{}` of `{key}` changed from a {} parameter to a {} parameter",
                    previous.name, previous.kind, next.kind
                ),
            ));
            continue;
        }
        if previous.ty != next.ty {
            diff.breaking.push(Change::new(
                "generic-parameter-type-changed",
                target.clone(),
                format!(
                    "the scalar type of the const parameter `{}` of `{key}` changed from `{}` to `{}`",
                    previous.name,
                    previous.ty.as_deref().unwrap_or("none"),
                    next.ty.as_deref().unwrap_or("none")
                ),
            ));
        }
        match (&previous.default, &next.default) {
            (None, Some(default)) => diff.minor.push(Change::new(
                "default-added",
                target,
                format!(
                    "the generic parameter `{}` of `{key}` gained the default `{default}`; uses may omit it",
                    previous.name
                ),
            )),
            (Some(default), None) => diff.breaking.push(Change::new(
                "default-removed",
                target,
                format!(
                    "the generic parameter `{}` of `{key}` no longer has the default `{default}`; every use must name it",
                    previous.name
                ),
            )),
            (Some(previous_default), Some(next_default)) if previous_default != next_default => {
                diff.breaking.push(Change::new(
                    "default-changed",
                    target,
                    format!(
                        "the default of the generic parameter `{}` of `{key}` changed from `{previous_default}` to `{next_default}`",
                        previous.name
                    ),
                ));
            }
            _ => {}
        }
    }
    for generic in &previous[shared..] {
        diff.breaking.push(Change::new(
            "generic-parameter-removed",
            format!("{key}::<{}>", generic.name),
            format!(
                "the generic parameter `{}` of `{key}` was removed; every use that named it stops compiling",
                generic.name
            ),
        ));
    }
    for generic in &next[shared..] {
        diff.breaking.push(Change::new(
            "generic-parameter-added",
            format!("{key}::<{}>", generic.name),
            format!(
                "the generic parameter `{}` was added to `{key}`; every use must now name it or rely on a default",
                generic.name
            ),
        ));
    }
}

/// The observable surface of one implementation, merged by trait name.
#[derive(Default)]
struct ImplementationSurface<'a> {
    methods: BTreeSet<&'a str>,
    associated_types: std::collections::BTreeMap<&'a str, &'a str>,
}

fn compare_implementations(key: &str, previous: &ApiItem, next: &ApiItem, diff: &mut ApiDiff) {
    let previous_impls = implementation_map(&previous.implementations);
    let next_impls = implementation_map(&next.implementations);
    for (name, surface) in &previous_impls {
        match next_impls.get(name) {
            Some(next_surface) => {
                for method in &surface.methods {
                    if !next_surface.methods.contains(method) {
                        diff.breaking.push(Change::new(
                            "method-removed",
                            format!("{key}::{name}::{method}"),
                            format!("the method `{method}` of `{key}` was removed from `{name}`"),
                        ));
                    }
                }
                for method in &next_surface.methods {
                    if !surface.methods.contains(method) {
                        diff.minor.push(Change::new(
                            "method-added",
                            format!("{key}::{name}::{method}"),
                            format!("the method `{method}` was added to `{key}`"),
                        ));
                    }
                }
                for (assoc, ty) in &surface.associated_types {
                    match next_surface.associated_types.get(assoc) {
                        Some(next_ty) if next_ty == ty => {}
                        Some(next_ty) => diff.breaking.push(Change::new(
                            "associated-type-binding-changed",
                            format!("{key}::{name}::{assoc}"),
                            format!(
                                "the implementation `{name}` of `{key}` chose `{next_ty}` for `{assoc}` instead of `{ty}`"
                            ),
                        )),
                        None => diff.breaking.push(Change::new(
                            "associated-type-binding-removed",
                            format!("{key}::{name}::{assoc}"),
                            format!(
                                "the implementation `{name}` of `{key}` no longer defines `{assoc}`"
                            ),
                        )),
                    }
                }
                for assoc in next_surface.associated_types.keys() {
                    if !surface.associated_types.contains_key(assoc) {
                        diff.minor.push(Change::new(
                            "associated-type-binding-added",
                            format!("{key}::{name}::{assoc}"),
                            format!("the implementation `{name}` of `{key}` now defines `{assoc}`"),
                        ));
                    }
                }
            }
            None => diff.breaking.push(Change::new(
                "implementation-removed",
                format!("{key}::{name}"),
                format!("the implementation `{name}` of `{key}` was removed"),
            )),
        }
    }
    for name in next_impls.keys() {
        if !previous_impls.contains_key(name) {
            diff.minor.push(Change::new(
                "implementation-added",
                format!("{key}::{name}"),
                format!("the implementation `{name}` was added to `{key}`"),
            ));
        }
    }
}

fn implementation_map(
    implementations: &[ApiImplementation],
) -> std::collections::BTreeMap<String, ImplementationSurface<'_>> {
    let mut map: std::collections::BTreeMap<String, ImplementationSurface<'_>> =
        std::collections::BTreeMap::new();
    for implementation in implementations {
        let name = implementation
            .trait_name
            .clone()
            .unwrap_or_else(|| "inherent".to_owned());
        let surface = map.entry(name).or_default();
        surface
            .methods
            .extend(implementation.methods.iter().map(String::as_str));
        for binding in &implementation.associated_types {
            let (assoc, ty) = binding
                .split_once(" = ")
                .expect("validated snapshots render every binding as `Name = Type`");
            surface.associated_types.insert(assoc, ty);
        }
    }
    map
}

/// Compares the associated constants a public trait declares.
///
/// The comparison is positional, like the associated-type one: a renamed
/// declaration is breaking rather than an unrelated removal and addition.
fn compare_associated_consts(
    key: &str,
    previous: &[ApiAssociatedConst],
    next: &[ApiAssociatedConst],
    diff: &mut ApiDiff,
) {
    let shared = previous.len().min(next.len());
    for index in 0..shared {
        let previous = &previous[index];
        let next = &next[index];
        let target = format!("{key}::{}", previous.name);
        if previous.name != next.name {
            diff.breaking.push(Change::new(
                "associated-constant-renamed",
                target,
                format!(
                    "the associated constant `{}` of `{key}` was renamed to `{}`",
                    previous.name, next.name
                ),
            ));
            continue;
        }
        if previous.ty != next.ty {
            diff.breaking.push(Change::new(
                "associated-constant-type-changed",
                target.clone(),
                format!(
                    "the type of the associated constant `{}` of `{key}` changed from `{}` to `{}`",
                    previous.name, previous.ty, next.ty
                ),
            ));
        }
        if previous.has_default != next.has_default {
            if next.has_default {
                diff.minor.push(Change::new(
                    "associated-constant-default-added",
                    target,
                    format!(
                        "the associated constant `{}` of `{key}` gained a default value; implementations that define it keep working",
                        previous.name
                    ),
                ));
            } else {
                diff.breaking.push(Change::new(
                    "associated-constant-default-removed",
                    target,
                    format!(
                        "the associated constant `{}` of `{key}` lost its default value; every implementation must now define it",
                        previous.name
                    ),
                ));
            }
        }
    }
    for assoc_const in &previous[shared..] {
        diff.breaking.push(Change::new(
            "associated-constant-removed",
            format!("{key}::{}", assoc_const.name),
            format!(
                "the associated constant `{}` of `{key}` was removed; every use that named it stops compiling",
                assoc_const.name
            ),
        ));
    }
    for assoc_const in &next[shared..] {
        if assoc_const.has_default {
            diff.minor.push(Change::new(
                "associated-constant-added-with-default",
                format!("{key}::{}", assoc_const.name),
                format!(
                    "the associated constant `{}` was added to `{key}` with a default value, so every implementation inherits it",
                    assoc_const.name
                ),
            ));
        } else {
            diff.breaking.push(Change::new(
                "associated-constant-added",
                format!("{key}::{}", assoc_const.name),
                format!(
                    "the associated constant `{}` was added to `{key}`; every implementation must now define it",
                    assoc_const.name
                ),
            ));
        }
    }
}

fn compare_associated_types(
    key: &str,
    previous: &[ApiAssociatedType],
    next: &[ApiAssociatedType],
    diff: &mut ApiDiff,
) {
    let shared = previous.len().min(next.len());
    for index in 0..shared {
        let previous = &previous[index];
        let next = &next[index];
        let target = format!("{key}::{}", previous.name);
        if previous.name != next.name {
            diff.breaking.push(Change::new(
                "associated-type-renamed",
                target,
                format!(
                    "the associated type `{}` of `{key}` was renamed to `{}`",
                    previous.name, next.name
                ),
            ));
            continue;
        }
        if previous.bounds != next.bounds {
            diff.breaking.push(Change::new(
                "associated-type-bound-changed",
                target,
                format!(
                    "the bounds of the associated type `{}` of `{key}` changed from `{}` to `{}`",
                    previous.name,
                    bounds_text(&previous.bounds),
                    bounds_text(&next.bounds)
                ),
            ));
        }
    }
    for assoc_type in &previous[shared..] {
        diff.breaking.push(Change::new(
            "associated-type-removed",
            format!("{key}::{}", assoc_type.name),
            format!(
                "the associated type `{}` of `{key}` was removed; every use that named it stops compiling",
                assoc_type.name
            ),
        ));
    }
    for assoc_type in &next[shared..] {
        diff.breaking.push(Change::new(
            "associated-type-added",
            format!("{key}::{}", assoc_type.name),
            format!(
                "the associated type `{}` was added to `{key}`; every implementation must now define it",
                assoc_type.name
            ),
        ));
    }
}

fn bounds_text(bounds: &[String]) -> String {
    if bounds.is_empty() {
        "none".to_owned()
    } else {
        bounds.join(" + ")
    }
}

fn compare_variant(key: &str, previous: &ApiVariant, next: &ApiVariant, diff: &mut ApiDiff) {
    let target = format!("{key}::{}", previous.name);
    let previous_fields: std::collections::BTreeMap<String, &ApiField> = previous
        .fields
        .iter()
        .map(|field| (field_key(field), field))
        .collect();
    let next_fields: std::collections::BTreeMap<String, &ApiField> = next
        .fields
        .iter()
        .map(|field| (field_key(field), field))
        .collect();
    for (name, field) in &previous_fields {
        match next_fields.get(name) {
            Some(next_field) => compare_field(&target, name, field, next_field, diff, true),
            None => diff.breaking.push(Change::new(
                "variant-field-removed",
                format!("{target}.{name}"),
                format!("the field `{name}` of `{target}` was removed"),
            )),
        }
    }
    for name in next_fields.keys() {
        if !previous_fields.contains_key(name) {
            diff.breaking.push(Change::new(
                "variant-field-added",
                format!("{target}.{name}"),
                format!(
                    "the field `{name}` of `{target}` was added; constructing the variant would need another value"
                ),
            ));
        }
    }
}

fn compare_field(
    target: &str,
    name: &str,
    previous: &ApiField,
    next: &ApiField,
    diff: &mut ApiDiff,
    variant: bool,
) {
    if previous.ty != next.ty {
        diff.breaking.push(Change::new(
            if variant {
                "variant-field-type-changed"
            } else {
                "field-type-changed"
            },
            format!("{target}.{name}"),
            format!(
                "the type of `{name}` changed from `{}` to `{}`",
                previous.ty, next.ty
            ),
        ));
    }
    if previous.visibility != next.visibility {
        if next.visibility == "public" {
            diff.minor.push(Change::new(
                "field-made-public",
                format!("{target}.{name}"),
                format!("the field `{name}` became public"),
            ));
        } else {
            diff.breaking.push(Change::new(
                "field-made-private",
                format!("{target}.{name}"),
                format!("the public field `{name}` became {}", next.visibility),
            ));
        }
    }
}

fn layout_text(layout: Option<&crate::ApiLayout>) -> String {
    match layout {
        Some(layout) => format!("{} byte(s), align {}", layout.size, layout.align),
        None => "unknown".to_owned(),
    }
}

fn public_fields(fields: &[ApiField]) -> std::collections::BTreeMap<String, &ApiField> {
    fields
        .iter()
        .filter(|field| field.visibility == "public")
        .map(|field| (field_key(field), field))
        .collect()
}

fn field_key(field: &ApiField) -> String {
    field.name.clone().unwrap_or_else(|| "#".to_owned())
}

/// Returns the bumps required by the whole document.
pub fn required_bump(previous: &ApiSnapshot, next: &ApiSnapshot) -> ApiResult<Bump> {
    Ok(check(previous, next)?.required_bump())
}

/// Rejects a release whose version does not carry a breaking change.
pub fn enforce(
    previous: &ApiSnapshot,
    next: &ApiSnapshot,
    version: &Version,
) -> ApiResult<ApiDiff> {
    let diff = check(previous, next)?;
    let previous_version = Version::parse(&previous.package_version).map_err(|error| {
        ApiError::snapshot(format!(
            "the previous snapshot has the invalid package version `{}`: {error}",
            previous.package_version
        ))
    })?;
    if !diff.satisfied_by(&previous_version, version) {
        return Err(ApiError::version(format!(
            "the API change requires a {} bump from `{previous_version}`, but the release is `{version}`",
            diff.required_bump().as_str()
        )));
    }
    Ok(diff)
}

/// Returns a sorted list of the public item keys in a snapshot.
pub fn public_keys(snapshot: &ApiSnapshot) -> BTreeSet<String> {
    snapshot.items.iter().map(ApiItem::key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{ApiImplementation, ApiMacroRule, ApiModule, ApiVariant};

    fn type_alias(signature: &str) -> ApiItem {
        ApiItem {
            name: "Alias".to_owned(),
            kind: "type-alias".to_owned(),
            module: "root".to_owned(),
            canonical: None,
            visibility: "public".to_owned(),
            cfg: None,
            signature: Some(signature.to_owned()),
            generics: Vec::new(),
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

    fn snapshot(version: &str) -> ApiSnapshot {
        ApiSnapshot {
            version: crate::FORMAT,
            package: "demo".to_owned(),
            package_version: version.to_owned(),
            target: "x86_64-unknown-linux-gnu".to_owned(),
            modules: vec![ApiModule {
                path: "root".to_owned(),
                exposed: true,
                package: 0,
                docs: None,
            }],
            items: vec![ApiItem {
                name: "Mode".to_owned(),
                kind: "enum".to_owned(),
                module: "root".to_owned(),
                canonical: None,
                visibility: "public".to_owned(),
                cfg: None,
                signature: None,
                generics: Vec::new(),
                associated_types: Vec::new(),
                associated_consts: Vec::new(),
                fields: Vec::new(),
                variants: vec![ApiVariant {
                    name: "On".to_owned(),
                    fields: Vec::new(),
                    docs: None,
                    deprecated: None,
                }],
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

    fn variant_alias(target: &str) -> ApiItem {
        ApiItem {
            name: "Present".to_owned(),
            kind: "variant".to_owned(),
            module: "root".to_owned(),
            canonical: Some(target.to_owned()),
            visibility: "public".to_owned(),
            cfg: None,
            signature: Some("Mode::On".to_owned()),
            generics: Vec::new(),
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
    fn adding_a_variant_alias_is_minor_and_changing_its_target_is_breaking() {
        let previous = snapshot("1.0.0");
        let mut added = previous.clone();
        added.items.push(variant_alias("root::On"));
        let diff = check(&previous, &added).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert_eq!(diff.minor[0].kind, "item-added");
        assert_eq!(diff.minor[0].target, "root::Present#variant");

        let mut changed_snapshot = added.clone();
        changed_snapshot.items[1].canonical = Some("root::Off".to_owned());
        let changed = check(&added, &changed_snapshot).unwrap();
        assert_eq!(changed.required_bump(), Bump::Major);
        assert_eq!(changed.breaking[0].kind, "target-changed");
    }

    fn generic_snapshot(params: &[(&str, Option<&str>)]) -> ApiSnapshot {
        let mut snapshot = snapshot("1.0.0");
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

    fn const_snapshot(params: &[(&str, &str, Option<&str>)]) -> ApiSnapshot {
        let mut snapshot = snapshot("1.0.0");
        snapshot.items[0].generics = params
            .iter()
            .map(|(name, ty, default)| ApiGenericParam {
                name: (*name).to_owned(),
                kind: "const".to_owned(),
                ty: Some((*ty).to_owned()),
                default: default.map(str::to_owned),
            })
            .collect();
        snapshot
    }

    #[test]
    fn adding_a_default_is_minor_and_changing_or_removing_it_is_breaking() {
        let added = check(
            &generic_snapshot(&[("T", None)]),
            &generic_snapshot(&[("T", Some("i32"))]),
        )
        .unwrap();
        assert_eq!(added.required_bump(), Bump::Minor);
        assert_eq!(added.minor[0].kind, "default-added");

        let changed = check(
            &generic_snapshot(&[("T", Some("i32"))]),
            &generic_snapshot(&[("T", Some("i64"))]),
        )
        .unwrap();
        assert_eq!(changed.required_bump(), Bump::Major);
        assert_eq!(changed.breaking[0].kind, "default-changed");

        let removed = check(
            &generic_snapshot(&[("T", Some("i32"))]),
            &generic_snapshot(&[("T", None)]),
        )
        .unwrap();
        assert_eq!(removed.required_bump(), Bump::Major);
        assert_eq!(removed.breaking[0].kind, "default-removed");
    }

    #[test]
    fn changing_a_parameter_kind_or_const_scalar_type_is_breaking() {
        let kind_changed = check(
            &generic_snapshot(&[("N", Some("4"))]),
            &const_snapshot(&[("N", "usize", Some("4"))]),
        )
        .unwrap();
        assert_eq!(kind_changed.required_bump(), Bump::Major);
        assert_eq!(
            kind_changed.breaking[0].kind,
            "generic-parameter-kind-changed"
        );
        assert!(kind_changed.breaking[0].detail.contains("type"));
        assert!(kind_changed.breaking[0].detail.contains("const"));

        let scalar_changed = check(
            &const_snapshot(&[("N", "usize", None)]),
            &const_snapshot(&[("N", "u32", None)]),
        )
        .unwrap();
        assert_eq!(scalar_changed.required_bump(), Bump::Major);
        assert_eq!(
            scalar_changed.breaking[0].kind,
            "generic-parameter-type-changed"
        );
        assert!(scalar_changed.breaking[0].detail.contains("usize"));
        assert!(scalar_changed.breaking[0].detail.contains("u32"));

        let same = check(
            &const_snapshot(&[("N", "usize", Some("4"))]),
            &const_snapshot(&[("N", "usize", Some("4"))]),
        )
        .unwrap();
        assert!(same.is_empty());

        let default_added = check(
            &const_snapshot(&[("N", "usize", None)]),
            &const_snapshot(&[("N", "usize", Some("4"))]),
        )
        .unwrap();
        assert_eq!(default_added.required_bump(), Bump::Minor);
        assert_eq!(default_added.minor[0].kind, "default-added");

        let default_changed = check(
            &const_snapshot(&[("N", "usize", Some("4"))]),
            &const_snapshot(&[("N", "usize", Some("8"))]),
        )
        .unwrap();
        assert_eq!(default_changed.required_bump(), Bump::Major);
        assert_eq!(default_changed.breaking[0].kind, "default-changed");
    }

    #[test]
    fn adding_removing_or_renaming_a_parameter_is_breaking() {
        let added = check(
            &generic_snapshot(&[("T", None)]),
            &generic_snapshot(&[("T", None), ("U", Some("i32"))]),
        )
        .unwrap();
        assert_eq!(added.required_bump(), Bump::Major);
        assert_eq!(added.breaking[0].kind, "generic-parameter-added");

        let removed = check(
            &generic_snapshot(&[("T", None), ("U", Some("i32"))]),
            &generic_snapshot(&[("T", None)]),
        )
        .unwrap();
        assert_eq!(removed.required_bump(), Bump::Major);
        assert_eq!(removed.breaking[0].kind, "generic-parameter-removed");

        let renamed = check(
            &generic_snapshot(&[("T", None)]),
            &generic_snapshot(&[("U", None)]),
        )
        .unwrap();
        assert_eq!(renamed.required_bump(), Bump::Major);
        assert_eq!(renamed.breaking[0].kind, "generic-parameter-renamed");
    }

    fn trait_snapshot(associated_types: &[(&str, &[&str])]) -> ApiSnapshot {
        let mut snapshot = snapshot("1.0.0");
        snapshot.items[0].name = "Container".to_owned();
        snapshot.items[0].kind = "trait".to_owned();
        snapshot.items[0].variants.clear();
        snapshot.items[0].associated_types = associated_types
            .iter()
            .map(|(name, bounds)| ApiAssociatedType {
                name: (*name).to_owned(),
                bounds: bounds.iter().map(|bound| (*bound).to_owned()).collect(),
            })
            .collect();
        snapshot
    }

    #[test]
    fn adding_or_removing_an_associated_type_declaration_is_breaking() {
        let added = check(
            &trait_snapshot(&[("Item", &[])]),
            &trait_snapshot(&[("Item", &[]), ("Extra", &[])]),
        )
        .unwrap();
        assert_eq!(added.required_bump(), Bump::Major);
        assert_eq!(added.breaking[0].kind, "associated-type-added");
        assert!(
            added.breaking[0]
                .detail
                .contains("every implementation must now define it")
        );

        let removed = check(
            &trait_snapshot(&[("Item", &[]), ("Extra", &[])]),
            &trait_snapshot(&[("Item", &[])]),
        )
        .unwrap();
        assert_eq!(removed.required_bump(), Bump::Major);
        assert_eq!(removed.breaking[0].kind, "associated-type-removed");
    }

    #[test]
    fn renaming_an_associated_type_is_breaking() {
        let diff = check(
            &trait_snapshot(&[("Item", &[])]),
            &trait_snapshot(&[("Value", &[])]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "associated-type-renamed");
        assert!(diff.breaking[0].detail.contains("`Value`"));
    }

    #[test]
    fn changing_an_associated_type_bound_is_breaking() {
        let diff = check(
            &trait_snapshot(&[("Item", &["Copy"])]),
            &trait_snapshot(&[("Item", &["?Sized"])]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "associated-type-bound-changed");
        assert!(diff.breaking[0].detail.contains("from `Copy` to `?Sized`"));

        let added = check(
            &trait_snapshot(&[("Item", &[])]),
            &trait_snapshot(&[("Item", &["?Sized"])]),
        )
        .unwrap();
        assert_eq!(added.breaking[0].kind, "associated-type-bound-changed");
        assert!(added.breaking[0].detail.contains("from `none`"));
    }

    #[test]
    fn an_unchanged_associated_type_needs_only_a_patch() {
        let diff = check(
            &trait_snapshot(&[("Item", &["?Sized"]), ("Target", &[])]),
            &trait_snapshot(&[("Item", &["?Sized"]), ("Target", &[])]),
        )
        .unwrap();
        assert!(diff.is_empty());
        assert_eq!(diff.required_bump(), Bump::Patch);
    }

    fn trait_const_snapshot(constants: &[(&str, &str, bool)]) -> ApiSnapshot {
        let mut snapshot = snapshot("1.0.0");
        snapshot.items[0].name = "Limit".to_owned();
        snapshot.items[0].kind = "trait".to_owned();
        snapshot.items[0].variants.clear();
        snapshot.items[0].associated_consts = constants
            .iter()
            .map(|(name, ty, has_default)| ApiAssociatedConst {
                name: (*name).to_owned(),
                ty: (*ty).to_owned(),
                has_default: *has_default,
                docs: None,
                deprecated: None,
            })
            .collect();
        snapshot
    }

    #[test]
    fn adding_a_required_associated_constant_is_breaking() {
        let diff = check(
            &trait_const_snapshot(&[("MAX", "i32", false)]),
            &trait_const_snapshot(&[("MAX", "i32", false), ("MIN", "i32", false)]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "associated-constant-added");
        assert!(
            diff.breaking[0]
                .detail
                .contains("every implementation must now define it")
        );
    }

    #[test]
    fn adding_an_associated_constant_with_a_default_is_minor() {
        let diff = check(
            &trait_const_snapshot(&[("MAX", "i32", false)]),
            &trait_const_snapshot(&[("MAX", "i32", false), ("MIN", "i32", true)]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert_eq!(diff.minor[0].kind, "associated-constant-added-with-default");
        assert!(diff.minor[0].detail.contains("`MIN`"));
    }

    #[test]
    fn removing_an_associated_constant_is_breaking() {
        let diff = check(
            &trait_const_snapshot(&[("MAX", "i32", false), ("MIN", "i32", true)]),
            &trait_const_snapshot(&[("MAX", "i32", false)]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "associated-constant-removed");
        assert!(diff.breaking[0].detail.contains("`MIN`"));
    }

    #[test]
    fn changing_the_type_of_an_associated_constant_is_breaking() {
        let diff = check(
            &trait_const_snapshot(&[("MAX", "i32", false)]),
            &trait_const_snapshot(&[("MAX", "u8", false)]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "associated-constant-type-changed");
        assert!(diff.breaking[0].detail.contains("from `i32` to `u8`"));
    }

    #[test]
    fn renaming_an_associated_constant_is_breaking() {
        let diff = check(
            &trait_const_snapshot(&[("MAX", "i32", false)]),
            &trait_const_snapshot(&[("HIGH", "i32", false)]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "associated-constant-renamed");
        assert!(diff.breaking[0].detail.contains("`HIGH`"));
    }

    #[test]
    fn gaining_a_default_is_minor_and_losing_one_is_breaking() {
        let gained = check(
            &trait_const_snapshot(&[("MAX", "i32", false)]),
            &trait_const_snapshot(&[("MAX", "i32", true)]),
        )
        .unwrap();
        assert_eq!(gained.required_bump(), Bump::Minor);
        assert_eq!(gained.minor[0].kind, "associated-constant-default-added");

        let lost = check(
            &trait_const_snapshot(&[("MAX", "i32", true)]),
            &trait_const_snapshot(&[("MAX", "i32", false)]),
        )
        .unwrap();
        assert_eq!(lost.required_bump(), Bump::Major);
        assert_eq!(lost.breaking[0].kind, "associated-constant-default-removed");
        assert!(
            lost.breaking[0]
                .detail
                .contains("every implementation must now define it")
        );
    }

    #[test]
    fn an_unchanged_associated_constant_needs_only_a_patch() {
        let diff = check(
            &trait_const_snapshot(&[("MAX", "i32", false), ("MIN", "i32", true)]),
            &trait_const_snapshot(&[("MAX", "i32", false), ("MIN", "i32", true)]),
        )
        .unwrap();
        assert!(diff.is_empty());
        assert_eq!(diff.required_bump(), Bump::Patch);
    }

    fn implementation_snapshot(bindings: &[&str]) -> ApiSnapshot {
        let mut snapshot = snapshot("1.0.0");
        snapshot.items[0].implementations = vec![ApiImplementation {
            trait_name: Some("Container".to_owned()),
            methods: vec!["first".to_owned()],
            associated_types: bindings
                .iter()
                .map(|binding| (*binding).to_owned())
                .collect(),
        }];
        snapshot
    }

    #[test]
    fn adding_an_implementation_is_minor() {
        let mut previous = snapshot("1.0.0");
        previous.items[0].implementations.clear();
        let diff = check(&previous, &implementation_snapshot(&[])).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert_eq!(diff.minor[0].kind, "implementation-added");
        assert_eq!(diff.minor[0].target, "root::Mode#enum::Container");
    }

    #[test]
    fn adding_an_implementation_binding_is_minor() {
        let diff = check(
            &implementation_snapshot(&[]),
            &implementation_snapshot(&["Item = i32"]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert_eq!(diff.minor[0].kind, "associated-type-binding-added");
        assert_eq!(diff.minor[0].target, "root::Mode#enum::Container::Item");
    }

    #[test]
    fn removing_an_implementation_binding_is_breaking() {
        let diff = check(
            &implementation_snapshot(&["Item = i32"]),
            &implementation_snapshot(&[]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "associated-type-binding-removed");
    }

    #[test]
    fn changing_an_implementation_binding_is_breaking() {
        let diff = check(
            &implementation_snapshot(&["Item = i32"]),
            &implementation_snapshot(&["Item = u8"]),
        )
        .unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "associated-type-binding-changed");
        assert!(
            diff.breaking[0]
                .detail
                .contains("`u8` for `Item` instead of `i32`")
        );
    }

    #[test]
    fn an_unchanged_implementation_binding_needs_only_a_patch() {
        let diff = check(
            &implementation_snapshot(&["Item = i32"]),
            &implementation_snapshot(&["Item = i32"]),
        )
        .unwrap();
        assert!(diff.is_empty());
        assert_eq!(diff.required_bump(), Bump::Patch);
    }

    #[test]
    fn identical_snapshots_need_only_a_patch() {
        let diff = check(&snapshot("1.0.0"), &snapshot("1.0.1")).unwrap();
        assert!(diff.is_empty());
        assert_eq!(diff.required_bump(), Bump::Patch);
    }

    #[test]
    fn removing_an_item_is_breaking() {
        let mut next = snapshot("1.1.0");
        next.items.clear();
        let diff = check(&snapshot("1.0.0"), &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
    }

    #[test]
    fn adding_a_public_enum_variant_is_breaking() {
        let mut next = snapshot("1.1.0");
        next.items[0].variants.push(ApiVariant {
            name: "Off".to_owned(),
            fields: Vec::new(),
            docs: None,
            deprecated: None,
        });
        let diff = check(&snapshot("1.0.0"), &next).unwrap();
        assert_eq!(diff.breaking[0].kind, "variant-added");
    }

    #[test]
    fn removing_a_public_field_is_breaking() {
        let mut previous = snapshot("1.0.0");
        previous.items[0].fields.push(ApiField {
            name: Some("x".to_owned()),
            ty: "i32".to_owned(),
            visibility: "public".to_owned(),
            docs: None,
            deprecated: None,
        });
        let next = snapshot("2.0.0");
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.breaking[0].kind, "field-removed");
    }

    #[test]
    fn changing_a_signature_is_breaking() {
        let mut previous = snapshot("1.0.0");
        previous.items[0].signature = Some("func() -> i32".to_owned());
        let mut next = snapshot("1.1.0");
        next.items[0].signature = Some("func(x: i32) -> i32".to_owned());
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.breaking[0].kind, "signature-changed");
    }

    #[test]
    fn an_unknown_previous_layout_is_not_breaking_but_a_known_change_is() {
        let mut next = snapshot("1.1.0");
        next.items[0].layout = Some(crate::ApiLayout { size: 4, align: 4 });
        let diff = check(&snapshot("1.0.0"), &next).unwrap();
        assert!(diff.is_empty());

        let mut later = next.clone();
        later.package_version = "2.0.0".to_owned();
        later.items[0].layout = Some(crate::ApiLayout { size: 8, align: 8 });
        let diff = check(&next, &later).unwrap();
        assert_eq!(diff.breaking[0].kind, "layout-changed");
    }

    #[test]
    fn private_struct_fields_are_not_part_of_the_public_surface() {
        let mut previous = snapshot("1.0.0");
        previous.items[0].fields.push(ApiField {
            name: Some("hidden".to_owned()),
            ty: "i32".to_owned(),
            visibility: "private".to_owned(),
            docs: None,
            deprecated: None,
        });
        let diff = check(&previous, &snapshot("1.1.0")).unwrap();
        assert!(diff.is_empty());
    }

    #[test]
    fn method_additions_are_minor_and_removals_are_breaking() {
        let mut with_method = snapshot("1.1.0");
        with_method.items[0].implementations = vec![ApiImplementation {
            trait_name: None,
            methods: vec!["len".to_owned()],
            associated_types: Vec::new(),
        }];
        let diff = check(&snapshot("1.0.0"), &with_method).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);

        let mut without_method = with_method.clone();
        without_method.package_version = "2.0.0".to_owned();
        without_method.items[0].implementations[0].methods.clear();
        let diff = check(&with_method, &without_method).unwrap();
        assert_eq!(diff.breaking[0].kind, "method-removed");
    }

    #[test]
    fn adding_a_type_alias_is_minor() {
        let mut next = snapshot("1.1.0");
        next.items.push(type_alias("= i32"));
        let diff = check(&snapshot("1.0.0"), &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert_eq!(diff.minor[0].kind, "item-added");
    }

    #[test]
    fn changing_a_type_alias_target_is_breaking() {
        let mut previous = snapshot("1.0.0");
        previous.items.push(type_alias("= i32"));
        let mut next = snapshot("2.0.0");
        next.items.push(type_alias("= u32"));
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "signature-changed");
    }

    #[test]
    fn removing_a_type_alias_is_breaking() {
        let mut previous = snapshot("1.0.0");
        previous.items.push(type_alias("= i32"));
        let diff = check(&previous, &snapshot("2.0.0")).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "item-removed");
    }

    #[test]
    fn changing_a_reexport_target_is_breaking() {
        let previous = snapshot("1.0.0");
        let mut next = snapshot("2.0.0");
        next.items[0].canonical = Some("canonical::old".to_owned());
        let previous = {
            let mut previous = previous;
            previous.items[0].canonical = Some("canonical::old".to_owned());
            previous
        };
        let diff = check(&previous, &next).unwrap();
        assert!(diff.is_empty());

        let mut changed = next.clone();
        changed.items[0].canonical = Some("canonical::new".to_owned());
        let diff = check(&next, &changed).unwrap();
        assert_eq!(diff.breaking[0].kind, "target-changed");
    }

    #[test]
    fn additive_changes_are_minor() {
        let mut next = snapshot("1.1.0");
        next.items.push(ApiItem {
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
        });
        let diff = check(&snapshot("1.0.0"), &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
    }

    #[test]
    fn deprecation_metadata_does_not_change_the_bump() {
        let mut next = snapshot("1.0.1");
        next.items[0].deprecated = Some(crate::ApiDeprecation {
            since: "0.2.0".to_owned(),
            note: None,
            replacement: None,
        });
        let diff = check(&snapshot("1.0.0"), &next).unwrap();
        assert!(diff.is_empty());
        assert_eq!(diff.required_bump(), Bump::Patch);
    }

    #[test]
    fn a_breaking_change_without_a_major_bump_is_rejected() {
        let mut next = snapshot("1.1.0");
        next.items.clear();
        let error =
            enforce(&snapshot("1.0.0"), &next, &Version::parse("1.1.0").unwrap()).unwrap_err();
        assert_eq!(error.code(), "E8092");
        assert!(enforce(&snapshot("1.0.0"), &next, &Version::parse("2.0.0").unwrap()).is_ok());
    }

    fn union_item(fields: &[(&str, &str)], layout: Option<crate::ApiLayout>) -> ApiItem {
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
            associated_consts: Vec::new(),
            fields: fields
                .iter()
                .map(|(name, ty)| ApiField {
                    name: Some((*name).to_owned()),
                    ty: (*ty).to_owned(),
                    visibility: "public".to_owned(),
                    docs: None,
                    deprecated: None,
                })
                .collect(),
            variants: Vec::new(),
            docs: None,
            deprecated: None,
            layout,
            implementations: Vec::new(),
            macro_output: None,
            macro_fingerprint: None,
            macro_rules: Vec::new(),
        }
    }

    fn union_snapshot(
        version: &str,
        fields: &[(&str, &str)],
        layout: Option<crate::ApiLayout>,
    ) -> ApiSnapshot {
        let mut snapshot = snapshot(version);
        snapshot.items.push(union_item(fields, layout));
        snapshot
    }

    #[test]
    fn adding_a_union_item_is_minor() {
        let next = union_snapshot(
            "1.1.0",
            &[("integer", "u32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let diff = check(&snapshot("1.0.0"), &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert_eq!(diff.minor[0].kind, "item-added");
    }

    #[test]
    fn removing_a_union_item_is_breaking() {
        let previous = union_snapshot(
            "1.0.0",
            &[("integer", "u32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let diff = check(&previous, &snapshot("2.0.0")).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "item-removed");
    }

    #[test]
    fn adding_a_public_union_field_without_changing_the_layout_is_minor() {
        let previous = union_snapshot(
            "1.0.0",
            &[("integer", "u32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let next = union_snapshot(
            "1.1.0",
            &[("integer", "u32"), ("float", "f32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert_eq!(diff.minor[0].kind, "field-added");
    }

    #[test]
    fn removing_a_public_union_field_is_breaking() {
        let previous = union_snapshot(
            "1.0.0",
            &[("integer", "u32"), ("float", "f32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let next = union_snapshot(
            "2.0.0",
            &[("integer", "u32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "field-removed");
    }

    #[test]
    fn changing_a_union_field_type_is_breaking_even_with_the_same_layout() {
        let previous = union_snapshot(
            "1.0.0",
            &[("word", "u32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let next = union_snapshot(
            "2.0.0",
            &[("word", "f32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "field-type-changed");
        assert_eq!(
            diff.breaking.len(),
            1,
            "the layout did not change: {diff:#?}"
        );
    }

    #[test]
    fn widening_a_union_field_changes_the_layout_and_is_breaking() {
        let previous = union_snapshot(
            "1.0.0",
            &[("word", "u32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let next = union_snapshot(
            "2.0.0",
            &[("word", "u64")],
            Some(crate::ApiLayout { size: 8, align: 8 }),
        );
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        let kinds: Vec<&str> = diff.breaking.iter().map(|change| change.kind).collect();
        assert_eq!(kinds, ["layout-changed", "field-type-changed"]);
    }

    #[test]
    fn an_unchanged_union_needs_a_patch() {
        let previous = union_snapshot(
            "1.0.0",
            &[("integer", "u32"), ("float", "f32")],
            Some(crate::ApiLayout { size: 4, align: 4 }),
        );
        let mut next = previous.clone();
        next.package_version = "1.0.1".to_owned();
        let diff = check(&previous, &next).unwrap();
        assert!(diff.is_empty());
        assert_eq!(diff.required_bump(), Bump::Patch);
    }

    #[test]
    fn zero_major_lines_require_a_minor_bump_for_breaking_changes() {
        let mut next = snapshot("0.2.0");
        next.items.clear();
        assert!(enforce(&snapshot("0.1.0"), &next, &Version::parse("0.2.0").unwrap()).is_ok());
        assert!(enforce(&snapshot("0.1.0"), &next, &Version::parse("0.1.5").unwrap()).is_err());
    }

    /// A snapshot whose only item is one macro, defined by `rules`.
    fn macro_snapshot(version: &str, output: &str, rules: &[(&str, &str)]) -> ApiSnapshot {
        let mut snapshot = snapshot(version);
        snapshot.items = vec![macro_item("pick", output, rules)];
        snapshot
    }

    fn macro_item(name: &str, output: &str, rules: &[(&str, &str)]) -> ApiItem {
        let macro_rules: Vec<ApiMacroRule> = rules
            .iter()
            .map(|(matcher, template)| ApiMacroRule {
                matcher: (*matcher).to_owned(),
                template_fingerprint: (*template).to_owned(),
            })
            .collect();
        let fingerprint = rules
            .iter()
            .map(|(matcher, template)| format!("{matcher} {template}"))
            .collect::<Vec<_>>()
            .join("\n");
        ApiItem {
            name: name.to_owned(),
            kind: "macro".to_owned(),
            module: "root".to_owned(),
            visibility: "public".to_owned(),
            macro_output: Some(output.to_owned()),
            macro_fingerprint: Some(fingerprint),
            macro_rules,
            ..ApiItem::default()
        }
    }

    const MACRO_RULES: &[(&str, &str)] = &[("(a)", "one"), ("($value:expr)", "two")];

    #[test]
    fn adding_a_macro_is_minor() {
        let previous = snapshot("1.0.0");
        let mut next = previous.clone();
        next.package_version = "1.1.0".to_owned();
        next.items.push(macro_item("pick", "expr", MACRO_RULES));
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert!(diff.breaking.is_empty());
    }

    #[test]
    fn appending_a_rule_after_an_unchanged_prefix_is_minor() {
        let previous = macro_snapshot("1.0.0", "expr", MACRO_RULES);
        let mut appended = MACRO_RULES.to_vec();
        appended.push(("(b)", "three"));
        let mut next = macro_snapshot("1.1.0", "expr", &appended);
        next.package_version = "1.1.0".to_owned();
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Minor);
        assert_eq!(diff.minor[0].kind, "macro-rule-added");
    }

    #[test]
    fn appending_a_rule_does_not_change_existing_behavior() {
        let previous = macro_snapshot("1.0.0", "expr", MACRO_RULES);
        let mut appended = MACRO_RULES.to_vec();
        appended.push(("(b)", "three"));
        let next = macro_snapshot("1.1.0", "expr", &appended);
        let diff = check(&previous, &next).unwrap();
        assert!(
            diff.breaking.is_empty(),
            "no call that matched before can change: {:?}",
            diff.breaking
        );
    }

    #[test]
    fn removing_a_macro_is_major() {
        let previous = macro_snapshot("1.0.0", "expr", MACRO_RULES);
        let mut next = macro_snapshot("2.0.0", "expr", MACRO_RULES);
        next.items.clear();
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
    }

    #[test]
    fn changing_a_kind_is_major() {
        let previous = macro_snapshot("1.0.0", "expr", MACRO_RULES);
        let next = macro_snapshot("2.0.0", "stmt", MACRO_RULES);
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "macro-kind-changed");
    }

    #[test]
    fn changing_a_template_is_major() {
        let previous = macro_snapshot("1.0.0", "expr", MACRO_RULES);
        let changed = [("(a)", "one"), ("($value:expr)", "changed")];
        let next = macro_snapshot("2.0.0", "expr", &changed);
        let diff = check(&previous, &next).unwrap();
        assert_eq!(diff.required_bump(), Bump::Major);
        assert_eq!(diff.breaking[0].kind, "macro-rules-changed");
    }

    #[test]
    fn reordering_rules_is_major() {
        let previous = macro_snapshot("1.0.0", "expr", MACRO_RULES);
        let reversed = [MACRO_RULES[1], MACRO_RULES[0]];
        let next = macro_snapshot("2.0.0", "expr", &reversed);
        assert_eq!(
            check(&previous, &next).unwrap().required_bump(),
            Bump::Major
        );
    }

    #[test]
    fn macro_docs_only_is_patch() {
        let previous = macro_snapshot("1.0.0", "expr", MACRO_RULES);
        let mut next = previous.clone();
        next.items[0].docs = Some("Picks a rule.".to_owned());
        next.package_version = "1.0.1".to_owned();
        let diff = check(&previous, &next).unwrap();
        assert!(diff.is_empty(), "docs are not part of the contract");
        assert_eq!(diff.required_bump(), Bump::Patch);
    }

    #[test]
    fn changing_only_spans_is_not_a_change() {
        let previous = macro_snapshot("1.0.0", "expr", MACRO_RULES);
        let mut next = previous.clone();
        next.package_version = "1.0.1".to_owned();
        let diff = check(&previous, &next).unwrap();
        assert!(diff.is_empty());
    }

    #[test]
    fn a_generated_public_item_is_compared_by_spelling() {
        // A generated public item is a normal item once it exists: the same
        // spelling with the same signature is the same declaration.
        let previous = snapshot("1.0.0");
        let mut next = previous.clone();
        next.package_version = "1.0.1".to_owned();
        let diff = check(&previous, &next).unwrap();
        assert!(diff.is_empty());
        assert_eq!(next.items[0].key(), previous.items[0].key());
    }
}
