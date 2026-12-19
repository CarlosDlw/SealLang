//! Receiver resolution from source for incomplete code.
//!
//! A completion request is made while the buffer is invalid. When the syntax
//! error is the member access itself, type checking can leave the receiver's
//! subtree unchecked and the semantic snapshot holds no type for it. This
//! module resolves the receiver's written form instead: literals, locals,
//! fields, method calls, associated calls, and free-function calls, including
//! chains built from any of them.
//!
//! A call chain asks the same member walk the completion uses, so a method that
//! comes from a `Deref` step, a trait impl, a trait bound, or a declarationless
//! type answers a chain exactly as it answers the editor.

use std::collections::HashMap;

use seal_ide_db::{DeclKey, DefKind, ItemFacts, MemberKind, Namespace, RootDatabase};
use seal_vfs::{FileId, TextRange};

use crate::CancellationToken;

use super::details::{intrinsic_return, substitute_text, substitution_map, tuple_elements};
use super::pattern;
use super::resolve::{
    TypeInfo, item_facts, resolve_named_item_at, resolve_type_key_at, resolved_item_facts,
    visible_bindings,
};

/// The largest receiver chain resolved before giving up.
const MAX_DEPTH: usize = 32;

/// Resolves a receiver range from its source text.
pub(super) fn resolve(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    range: TextRange,
    cancel: &CancellationToken,
) -> Option<TypeInfo> {
    let raw = text.get(range.start as usize..range.end as usize)?.trim();
    let resolver = Resolver {
        db,
        file,
        text,
        cancel,
    };
    resolver.at(range.start, raw, 0)
}

/// Resolves written receiver expressions for one request.
struct Resolver<'a> {
    db: &'a RootDatabase,
    file: FileId,
    text: &'a str,
    cancel: &'a CancellationToken,
}

impl Resolver<'_> {
    /// Resolves one written receiver expression at `anchor`.
    fn at(&self, anchor: u32, raw: &str, depth: usize) -> Option<TypeInfo> {
        if depth > MAX_DEPTH || self.cancel.check().is_err() {
            return None;
        }
        if let Some(elements) = self.tuple(anchor, raw, depth) {
            let mut displays = Vec::with_capacity(elements.len());
            for element in elements {
                displays.push(element?);
            }
            return TypeInfo::new_at(self.db, self.file, &render_tuple(&displays), Some(anchor));
        }
        let raw = strip_parens(raw);
        if raw.is_empty() {
            return None;
        }
        if let Some(carried) = raw.strip_suffix('?') {
            let carrier = self.at(anchor, carried, depth + 1)?;
            return self.residual(&carrier, anchor);
        }
        if let Some(ty) = literal_type(raw) {
            return TypeInfo::new_at(self.db, self.file, &ty, Some(anchor));
        }
        if let Some(inner) = raw.strip_prefix('*') {
            let info = self.at(anchor, inner, depth + 1)?;
            let display = strip_one_reference(&info.display)?;
            return Some(TypeInfo {
                key: resolve_type_key_at(self.db, self.file, display, Some(anchor)),
                display: display.to_owned(),
            });
        }
        if raw.ends_with(')') {
            return self.call(anchor, raw, depth);
        }
        if let Some((owner, field)) = raw.rsplit_once('.') {
            let field = field.trim();
            if !owner.trim().is_empty() && !field.is_empty() {
                let info = self.at(anchor, owner, depth + 1)?;
                return self.field(&info, field, anchor);
            }
        }
        if let Some((owner, name)) = raw.rsplit_once("::") {
            let owner = owner.trim();
            let name = name.trim();
            if !owner.is_empty() && is_identifier(name) {
                if let Some(info) = self.associated_value(anchor, owner, name) {
                    return Some(info);
                }
            }
        }
        if raw.chars().all(seal_unicode::is_ident_continue) {
            if let Some(info) = self.local(anchor, raw, depth) {
                return Some(info);
            }
            if let Some(key) =
                resolve_named_item_at(self.db, self.file, raw, Namespace::Value, anchor)
                && let Some(item) = item_facts(self.db, key)
            {
                if item.kind == DefKind::Variant
                    && let Some(owner) = self.variant_owner(key)
                {
                    return Some(TypeInfo {
                        key: Some(owner.key),
                        display: owner.name,
                    });
                }
                if matches!(
                    item.kind,
                    DefKind::Const | DefKind::Static | DefKind::ExternStatic
                ) && let Some(ty) = item.ty.as_deref()
                {
                    return TypeInfo::new_at(self.db, self.file, ty, Some(anchor));
                }
            }
        }
        TypeInfo::new_at(self.db, self.file, raw, Some(anchor))
    }

    /// Resolves the value `?` yields from `carrier`.
    ///
    /// Propagation is the `Try<T, Residual>` protocol, whose `branch` returns
    /// `ControlFlow<Residual, T>`: the payload is the second argument of that
    /// `ControlFlow`, written by the implementation in terms of the carrier's
    /// own generics. Reading the `branch` fact therefore unwraps `Option` and
    /// `Result` and any carrier a package writes for the same protocol, with no
    /// special case for either standard type. The carrier's name is the
    /// fallback, because the two standard carriers keep their payload as the
    /// first argument even when the package facts hold no implementation to
    /// read.
    fn residual(&self, carrier: &TypeInfo, anchor: u32) -> Option<TypeInfo> {
        let display = carrier.display.trim();
        if let Some(key) = carrier.key
            && let Some(item) = resolved_item_facts(self.db, key)
        {
            let map = substitution_map(&item, display);
            for member in &item.members {
                if member.name != "branch"
                    || !matches!(
                        member.kind,
                        MemberKind::ImplMethod | MemberKind::TraitMethod
                    )
                {
                    continue;
                }
                let Some(returned) = member.return_ty.as_deref() else {
                    continue;
                };
                let returned = substitute_text(returned, &map, &member.generics);
                if let Some(output) = carried_output(&returned) {
                    return TypeInfo::new_at(self.db, self.file, output, Some(anchor));
                }
            }
        }
        let (head, arguments) = split_generic(display);
        if head != "Option" && head != "Result" {
            return None;
        }
        let payload = split_top_level(arguments?)?.into_iter().next()?;
        let payload = payload.trim();
        if payload.is_empty() {
            return None;
        }
        TypeInfo::new_at(self.db, self.file, payload, Some(anchor))
    }

    /// Resolves a call expression's result type.
    fn call(&self, anchor: u32, raw: &str, depth: usize) -> Option<TypeInfo> {
        let open = matching_open(raw)?;
        let (callee, turbofish) = split_trailing_turbofish(raw[..open].trim());
        let arguments = raw[open + 1..raw.len() - 1].trim();
        if let Some((owner, name)) = callee.rsplit_once("::") {
            let owner = owner.trim();
            let name = name.trim();
            if !owner.is_empty() && is_identifier(name) {
                if let Some(info) = self.variant_call(Some(owner), name, arguments, anchor, depth) {
                    return Some(info);
                }
                if let Some(info) = self.associated_return(owner, name, turbofish, anchor) {
                    return Some(info);
                }
            }
        }
        if let Some((owner, name)) = callee.rsplit_once('.') {
            let info = self.at(anchor, owner, depth + 1)?;
            return self.member_return(&info, name.trim(), turbofish, anchor);
        }
        let item = self.resolve_value(anchor, callee)?;
        if item.kind == DefKind::Variant {
            return self.variant_call(None, callee, arguments, anchor, depth);
        }
        let mut ret = item.return_ty.clone()?;
        if let Some(inner) = turbofish {
            let map = method_generic_map(&generic_names(&item.generics), Some(inner));
            ret = substitute_text(&ret, &map, &[]);
        }
        TypeInfo::new_at(self.db, self.file, &ret, Some(anchor))
    }

    /// Resolves a free function by name or through a module path.
    fn resolve_value(&self, anchor: u32, callee: &str) -> Option<ItemFacts> {
        let key = if callee.contains("::") {
            let segments: Vec<&str> = callee.split("::").map(str::trim).collect();
            super::super::paths::resolve_value_path(self.db, self.file, Some(anchor), &segments)
                .or_else(|| {
                    resolve_named_item_at(self.db, self.file, callee, Namespace::Value, anchor)
                })?
        } else {
            resolve_named_item_at(self.db, self.file, callee, Namespace::Value, anchor)?
        };
        item_facts(self.db, key)
    }

    /// Resolves an enum variant or an associated constant path.
    fn associated_value(&self, anchor: u32, owner: &str, name: &str) -> Option<TypeInfo> {
        if let Some(key) = resolve_type_key_at(self.db, self.file, owner, Some(anchor))
            && let Some(item) = resolved_item_facts(self.db, key)
            && let Some(member) = item.members.iter().find(|member| {
                member.name == name
                    && matches!(member.kind, MemberKind::Variant | MemberKind::AssocConst)
            })
        {
            if member.kind == MemberKind::Variant {
                return Some(TypeInfo {
                    key: Some(key),
                    display: item.name.clone(),
                });
            }
            let display_owner = owner.replace("::<", "<");
            let map = substitution_map(&item, &display_owner);
            let ty = substitute_text(member.ty.as_deref()?, &map, &member.generics);
            let mut info = TypeInfo::new_at(self.db, self.file, &ty, Some(anchor))?;
            if info.key.is_none() && ty.trim() == item.name {
                info.key = Some(key);
            }
            return Some(info);
        }
        for (key, members) in super::primitive_impl_entries(self.db, self.file) {
            let Some(map) = pattern::match_key(&key, owner.trim()) else {
                continue;
            };
            if let Some(member) = members.iter().find(|member| {
                member.name == name && !member.has_receiver && member.kind == MemberKind::AssocConst
            }) {
                let ty = substitute_text(member.ty.as_deref()?, &map, &member.generics);
                let info = TypeInfo::new_at(self.db, self.file, &ty, Some(anchor))?;
                return Some(info);
            }
        }
        None
    }

    /// Resolves a tuple-variant constructor call to its enum type.
    ///
    /// A variant is not a function declaration, so the package facts carry no
    /// return type for its constructor. The call's type is the enum that owns
    /// the variant, with the arguments inferred from the payload fields matched
    /// against the written call arguments. A parameter that cannot be inferred
    /// keeps its name in the rendered type instead of receiving a wrong
    /// argument.
    fn variant_call(
        &self,
        owner: Option<&str>,
        name: &str,
        arguments: &str,
        anchor: u32,
        depth: usize,
    ) -> Option<TypeInfo> {
        let (item, variant) = match owner {
            Some(owner) => {
                let key = resolve_type_key_at(self.db, self.file, owner, Some(anchor))?;
                let item = resolved_item_facts(self.db, key)?;
                let variant = item
                    .members
                    .iter()
                    .find(|member| member.kind == MemberKind::Variant && member.name == name)?
                    .clone();
                (item, variant)
            }
            None => {
                let key =
                    resolve_named_item_at(self.db, self.file, name, Namespace::Value, anchor)?;
                let item = self.variant_owner(key)?;
                let variant = item
                    .members
                    .iter()
                    .find(|member| member.key == key)?
                    .clone();
                (item, variant)
            }
        };
        let generics = generic_names(&item.generics);
        let mut map = HashMap::new();
        if let Some(parts) = split_top_level(arguments) {
            for (field, argument) in variant.fields.iter().zip(parts) {
                let Some(field_ty) = field.ty.as_deref() else {
                    continue;
                };
                let argument = argument.trim();
                if argument.is_empty() {
                    continue;
                }
                let Some(info) = self.at(anchor, argument, depth + 1) else {
                    continue;
                };
                unify_into(field_ty, &info.display, &generics, &mut map);
            }
        }
        let display = if generics.is_empty() {
            item.name
        } else {
            let arguments = generics
                .iter()
                .map(|name| map.get(name).cloned().unwrap_or_else(|| name.clone()))
                .collect::<Vec<_>>();
            format!("{}<{}>", item.name, arguments.join(", "))
        };
        TypeInfo::new_at(self.db, self.file, &display, Some(anchor))
    }

    /// Returns the enum that declares `key` as one of its variants.
    fn variant_owner(&self, key: DeclKey) -> Option<ItemFacts> {
        let package = self.db.project()?.package_of_file(key.file)?;
        let semantics = self.db.package_semantics(package)?;
        semantics
            .items()
            .map(|(_, item)| item)
            .find(|item| {
                item.kind == DefKind::Enum
                    && item
                        .members
                        .iter()
                        .any(|member| member.key == key && member.kind == MemberKind::Variant)
            })
            .cloned()
    }

    /// Resolves the return type of an associated function call.
    ///
    /// A type with a declaration owns its associated functions in its own
    /// facts. A declarationless type keeps them in the primitive table, where a
    /// key such as `*raw $T` matches the written owner.
    fn associated_return(
        &self,
        owner: &str,
        name: &str,
        turbofish: Option<&str>,
        anchor: u32,
    ) -> Option<TypeInfo> {
        if let Some(key) = resolve_type_key_at(self.db, self.file, owner, Some(anchor))
            && let Some(item) = resolved_item_facts(self.db, key)
        {
            let member = item.members.iter().find(|member| {
                member.name == name
                    && !member.has_receiver
                    && matches!(
                        member.kind,
                        MemberKind::ImplMethod | MemberKind::TraitMethod
                    )
            });
            if let Some(member) = member {
                let display_owner = owner.replace("::<", "<");
                let map = substitution_map(&item, &display_owner);
                let mut ret = substitute_text(member.return_ty.as_deref()?, &map, &member.generics);
                if let Some(inner) = turbofish {
                    let method_map =
                        method_generic_map(&generic_names(&member.generics), Some(inner));
                    ret = substitute_text(&ret, &method_map, &[]);
                }
                let mut info = TypeInfo::new_at(self.db, self.file, &ret, Some(anchor))?;
                if member.return_ty_key.is_some() {
                    info.key = member.return_ty_key;
                }
                return Some(info);
            }
        }
        for (key, members) in super::primitive_impl_entries(self.db, self.file) {
            let Some(map) = pattern::match_key(&key, owner.trim()) else {
                continue;
            };
            let member = members.iter().find(|member| {
                member.name == name
                    && !member.has_receiver
                    && matches!(
                        member.kind,
                        MemberKind::ImplMethod | MemberKind::TraitMethod
                    )
            })?;
            let ret = substitute_text(member.return_ty.as_deref()?, &map, &member.generics);
            let mut info = TypeInfo::new_at(self.db, self.file, &ret, Some(anchor))?;
            if member.return_ty_key.is_some() {
                info.key = member.return_ty_key;
            }
            return Some(info);
        }
        None
    }

    /// Resolves a method call's return type on a resolved receiver.
    ///
    /// The walk covers every member source the completion offers, so the result
    /// of a trait method, a `Deref` step, or a bounded type parameter keeps its
    /// type in a chain.
    fn member_return(
        &self,
        info: &TypeInfo,
        name: &str,
        turbofish: Option<&str>,
        anchor: u32,
    ) -> Option<TypeInfo> {
        self.cancel.check().ok()?;
        let parse = self.db.parse(self.file)?;
        let found = super::receiver_member_named(
            self.db,
            self.file,
            &parse,
            self.text,
            anchor,
            info,
            name,
            self.cancel,
        )
        .ok()?;
        if let Some((member, map)) = found {
            let mut ret = substitute_text(member.return_ty.as_deref()?, &map, &member.generics);
            if let Some(inner) = turbofish {
                let method_map = method_generic_map(&generic_names(&member.generics), Some(inner));
                ret = substitute_text(&ret, &method_map, &[]);
            }
            let mut info = TypeInfo::new_at(self.db, self.file, &ret, Some(anchor))?;
            if member.return_ty_key.is_some() {
                info.key = member.return_ty_key;
            }
            return Some(info);
        }
        // An intrinsic method belongs to the catalog, not to a declaration, so
        // the walk reports it to a catalog sink instead of a member.
        let display = info.display.trim();
        let (owner, shape) = super::details::method_shape(display)?;
        let (_, method) = seal_methods::methods_of(owner).find(|(_, method)| {
            method.name == name && seal_methods::method_applies(method, shape)
        })?;
        TypeInfo::new_at(
            self.db,
            self.file,
            &intrinsic_return(method.ret, display),
            Some(anchor),
        )
    }

    /// Resolves a field read's type on a resolved receiver.
    ///
    /// The walk follows `Deref`, so a field reached through a wrapper keeps its
    /// type exactly as the completion reaches it.
    fn field(&self, info: &TypeInfo, name: &str, anchor: u32) -> Option<TypeInfo> {
        let mut current = TypeInfo {
            key: info.key,
            display: info.display.clone(),
        };
        for _ in 0..8 {
            self.cancel.check().ok()?;
            if let Some(key) = current.key
                && let Some(item) = resolved_item_facts(self.db, key)
            {
                let map = substitution_map(&item, &current.display);
                if let Some(member) = item
                    .members
                    .iter()
                    .find(|member| member.kind == MemberKind::Field && member.name == name)
                {
                    let ty = substitute_text(member.ty.as_deref()?, &map, &member.generics);
                    return TypeInfo::new_at(self.db, self.file, &ty, Some(anchor));
                }
                if let Some(target) = item.deref_target.as_deref() {
                    let target = substitute_text(target, &map, &[]);
                    current = TypeInfo::new_at(self.db, self.file, &target, Some(anchor))?;
                    continue;
                }
            }
            break;
        }
        let index = name.parse::<usize>().ok()?;
        let elements = tuple_elements(&info.display)?;
        TypeInfo::new_at(self.db, self.file, elements.get(index)?, Some(anchor))
    }

    /// Resolves a local binding's type, including an unannotated initializer.
    fn local(&self, anchor: u32, name: &str, depth: usize) -> Option<TypeInfo> {
        let bindings = visible_bindings(self.db, self.file, self.text, anchor)?;
        let binding = bindings.iter().find(|binding| binding.name == name)?;
        if let Some(ty) = binding.declared_type.as_deref() {
            if let Some(info) = TypeInfo::new_at(self.db, self.file, ty, Some(anchor)) {
                return Some(info);
            }
        }
        let snapshot = self.db.semantic_snapshot(self.file)?;
        let local = snapshot
            .file
            .locals()
            .iter()
            .find(|local| local.range.start == binding.declaration_start)?;
        if let Some(ty) = local.ty.as_deref() {
            let mut info = TypeInfo::new_at(self.db, self.file, ty, Some(anchor))?;
            if local.ty_key.is_some() {
                info.key = local.ty_key;
            }
            return Some(info);
        }
        let initializer = local.initializer?;
        let raw = self
            .text
            .get(initializer.start as usize..initializer.end as usize)?;
        self.at(initializer.start, raw, depth + 1)
    }

    /// Resolves a tuple literal into its element types.
    ///
    /// Returns `None` when the expression is not a tuple. A tuple whose element
    /// cannot be typed yields elements with `None`, so the caller never
    /// mistakes the whole literal for a scalar.
    fn tuple(&self, anchor: u32, raw: &str, depth: usize) -> Option<Vec<Option<String>>> {
        let raw = raw.trim();
        if !raw.starts_with('(') || !raw.ends_with(')') || matching_open(raw) != Some(0) {
            return None;
        }
        let inner = &raw[1..raw.len() - 1];
        let parts = split_top_level(inner)?;
        if parts.len() < 2 {
            return None;
        }
        Some(
            parts
                .iter()
                .filter(|part| !part.trim().is_empty())
                .map(|part| self.at(anchor, part, depth + 1).map(|info| info.display))
                .collect(),
        )
    }
}

/// Returns the declared generic parameter names, without their bounds.
fn generic_names(generics: &[String]) -> Vec<String> {
    generics
        .iter()
        .map(|generic| {
            generic
                .split(':')
                .next()
                .unwrap_or(generic)
                .trim()
                .to_owned()
        })
        .filter(|name| !name.is_empty())
        .collect()
}

/// Records the generic arguments of an enum from one payload field and the
/// argument written at the call.
///
/// The matcher descends through references, arrays, slices, tuples, and generic
/// argument lists. It binds a parameter the first time it sees it and records
/// nothing on a mismatch.
fn unify_into(pattern: &str, actual: &str, generics: &[String], map: &mut HashMap<String, String>) {
    let pattern = pattern.trim();
    let actual = actual.trim();
    if pattern.is_empty() || actual.is_empty() {
        return;
    }
    if generics.iter().any(|name| name == pattern) {
        map.entry(pattern.to_owned())
            .or_insert_with(|| actual.to_owned());
        return;
    }
    if let Some(rest) = strip_pointer(pattern) {
        if let Some(actual_rest) = strip_pointer(actual) {
            unify_into(rest, actual_rest, generics, map);
        }
        return;
    }
    if let Some(inner) = strip_delimited(pattern, '[', ']') {
        if let Some(actual_inner) = strip_delimited(actual, '[', ']') {
            unify_into(
                inner.split(';').next().unwrap_or(inner),
                actual_inner.split(';').next().unwrap_or(actual_inner),
                generics,
                map,
            );
        }
        return;
    }
    if let Some(inner) = strip_delimited(pattern, '(', ')') {
        if let Some(actual_inner) = strip_delimited(actual, '(', ')') {
            if let (Some(parts), Some(actual_parts)) =
                (split_top_level(inner), split_top_level(actual_inner))
            {
                for (part, actual_part) in parts.iter().zip(actual_parts) {
                    unify_into(part, actual_part, generics, map);
                }
            }
        }
        return;
    }
    let (head, arguments) = split_generic(pattern);
    let (actual_head, actual_arguments) = split_generic(actual);
    if head != actual_head {
        return;
    }
    let (Some(arguments), Some(actual_arguments)) = (arguments, actual_arguments) else {
        return;
    };
    let (Some(parts), Some(actual_parts)) = (
        split_top_level(arguments),
        split_top_level(actual_arguments),
    ) else {
        return;
    };
    for (part, actual_part) in parts.iter().zip(actual_parts) {
        unify_into(part, actual_part, generics, map);
    }
}

/// Removes a trailing turbofish from a call callee and returns its arguments.
fn split_trailing_turbofish(raw: &str) -> (&str, Option<&str>) {
    let raw = raw.trim_end();
    if !raw.ends_with('>') {
        return (raw, None);
    }
    let close = raw.len() - 1;
    let mut depth = 0usize;
    let mut open = None;
    for (index, character) in raw[..close].char_indices().rev() {
        match character {
            '>' => depth += 1,
            '<' => {
                if depth == 0 {
                    open = Some(index);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let Some(open) = open else {
        return (raw, None);
    };
    if open < 2 || &raw[open - 2..open] != "::" {
        return (raw, None);
    }
    (
        raw[..open - 2].trim_end(),
        Some(raw[open + 1..close].trim()),
    )
}

/// Maps a call's generic parameter names to explicit turbofish arguments.
fn method_generic_map(generics: &[String], turbofish: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(inner) = turbofish else {
        return map;
    };
    let Some(arguments) = split_top_level(inner) else {
        return map;
    };
    for (parameter, argument) in generics.iter().zip(arguments) {
        let name = parameter.split(':').next().unwrap_or(parameter).trim();
        let argument = argument.trim();
        if !name.is_empty() && !argument.is_empty() {
            map.insert(name.to_owned(), argument.to_owned());
        }
    }
    map
}

/// Splits `ty` into its head and the text inside its outermost `<...>`.
fn split_generic(ty: &str) -> (&str, Option<&str>) {
    let ty = ty.trim();
    let Some(open) = ty.find('<') else {
        return (ty, None);
    };
    let Some(inner) = ty[open + 1..].strip_suffix('>') else {
        return (ty, None);
    };
    let head = ty[..open].trim();
    let head = head.strip_suffix("::").unwrap_or(head).trim();
    (head, Some(inner))
}

/// Returns the text inside a matching delimiter pair.
fn strip_delimited(ty: &str, open: char, close: char) -> Option<&str> {
    ty.strip_prefix(open)?.strip_suffix(close)
}

/// Strips exactly one reference or raw pointer prefix.
fn strip_pointer(ty: &str) -> Option<&str> {
    for prefix in ["*raw mut ", "*raw ", "*mut ", "*", "&mut ", "&"] {
        if let Some(rest) = ty.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    None
}

/// Returns the payload of a `ControlFlow<Residual, Output>` type.
///
/// The shape is the protocol's, so a `branch` that returns anything else is a
/// method that only shares the name.
fn carried_output(ty: &str) -> Option<&str> {
    let (head, arguments) = split_generic(ty.trim());
    if head != "ControlFlow" {
        return None;
    }
    let arguments = split_top_level(arguments?)?;
    let output = arguments.get(1)?.trim();
    (!output.is_empty()).then_some(output)
}

/// Returns the type of a written literal, when it has a concrete default.
fn literal_type(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw == "true" || raw == "false" {
        return Some("bool".to_owned());
    }
    if raw.starts_with('"')
        && let Some(end) = quoted_end(raw, '"', 1)
        && end == raw.len()
    {
        return Some("*str".to_owned());
    }
    if (raw.starts_with("c\"") || raw.starts_with("cr\""))
        && let Some(end) = quoted_end(raw, '"', 2).or_else(|| quoted_end(raw, '"', 3))
        && end == raw.len()
    {
        return Some("*raw u8".to_owned());
    }
    if raw.starts_with('\'')
        && let Some(end) = quoted_end(raw, '\'', 1)
        && end == raw.len()
    {
        return Some("char".to_owned());
    }
    let raw = raw.strip_prefix('-').unwrap_or(raw).trim();
    if !raw.starts_with(|character: char| character.is_ascii_digit()) {
        return None;
    }
    if raw.chars().any(char::is_whitespace) {
        return None;
    }
    let mut previous = '\0';
    for character in raw.chars() {
        if character == '+' || character == '-' {
            if previous != 'e' && previous != 'E' {
                return None;
            }
        } else if !(character.is_ascii_alphanumeric() || character == '_' || character == '.') {
            return None;
        }
        previous = character;
    }
    const SUFFIXES: [&str; 14] = [
        "isize", "usize", "i128", "u128", "i64", "u64", "i32", "u32", "i16", "u16", "i8", "u8",
        "f32", "f64",
    ];
    for suffix in SUFFIXES {
        if let Some(body) = raw.strip_suffix(suffix) {
            if body.ends_with(|character: char| character.is_ascii_hexdigit() || character == '_') {
                return Some(suffix.to_owned());
            }
        }
    }
    let radix_prefixed = raw.starts_with("0x")
        || raw.starts_with("0o")
        || raw.starts_with("0b")
        || raw.starts_with("0X")
        || raw.starts_with("0O")
        || raw.starts_with("0B");
    if !radix_prefixed && raw.contains(['.', 'e', 'E']) {
        return Some("f64".to_owned());
    }
    Some("i32".to_owned())
}

/// Returns the end of a quoted literal that starts after `prefix` bytes.
fn quoted_end(raw: &str, quote: char, prefix: usize) -> Option<usize> {
    let rest = raw.get(prefix..)?;
    let mut escaped = false;
    for (index, character) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if character == '\\' {
            escaped = true;
            continue;
        }
        if character == quote {
            return Some(prefix + index + character.len_utf8());
        }
    }
    None
}

/// Splits an expression on its top-level commas, ignoring nested and quoted
/// commas. A balanced expression without a top-level comma yields one part.
fn split_top_level(raw: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut characters = raw.char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '"' => skip_quoted(&mut characters, '"'),
            '\'' => skip_quoted(&mut characters, '\''),
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&raw[start..index]);
                start = index + 1;
            }
            _ => {}
        }
        if depth < 0 {
            return None;
        }
    }
    if depth != 0 {
        return None;
    }
    parts.push(&raw[start..]);
    Some(parts)
}

/// Renders tuple element types in source syntax.
fn render_tuple(elements: &[String]) -> String {
    let mut rendered = String::from("(");
    for (index, element) in elements.iter().enumerate() {
        if index > 0 {
            rendered.push_str(", ");
        }
        rendered.push_str(element);
    }
    if elements.len() == 1 {
        rendered.push(',');
    }
    rendered.push(')');
    rendered
}

/// Strips every balanced pair of parentheses around an expression.
fn strip_parens(mut raw: &str) -> &str {
    loop {
        let trimmed = raw.trim();
        if !trimmed.starts_with('(') || !trimmed.ends_with(')') {
            return trimmed;
        }
        if matching_open(trimmed) != Some(0) {
            return trimmed;
        }
        raw = &trimmed[1..trimmed.len() - 1];
    }
}

/// Returns the byte index of the `(` matching the final `)`.
fn matching_open(raw: &str) -> Option<usize> {
    let end = raw.len();
    let mut stack = Vec::new();
    let mut characters = raw.char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '"' => skip_quoted(&mut characters, '"'),
            '\'' => skip_quoted(&mut characters, '\''),
            '(' => stack.push(index),
            ')' => {
                let open = stack.pop()?;
                if index + 1 == end {
                    return Some(open);
                }
            }
            _ => {}
        }
    }
    None
}

/// Skips the rest of a quoted literal, honoring backslash escapes.
fn skip_quoted(characters: &mut std::str::CharIndices<'_>, quote: char) {
    let mut escaped = false;
    for (_, character) in characters.by_ref() {
        if escaped {
            escaped = false;
            continue;
        }
        match character {
            '\\' => escaped = true,
            current if current == quote => return,
            _ => {}
        }
    }
}

/// Strips exactly one reference or raw pointer spelling.
fn strip_one_reference(ty: &str) -> Option<&str> {
    let ty = ty.trim();
    for prefix in ["*raw mut ", "*raw ", "*mut ", "*"] {
        if let Some(rest) = ty.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    if let Some(rest) = ty.strip_prefix("&mut ") {
        return Some(rest.trim());
    }
    if let Some(rest) = ty.strip_prefix('&') {
        return Some(rest.trim());
    }
    None
}

/// Returns whether `name` is a single identifier.
fn is_identifier(name: &str) -> bool {
    let mut characters = name.chars();
    characters.next().is_some_and(seal_unicode::is_ident_start)
        && characters.all(seal_unicode::is_ident_continue)
}
