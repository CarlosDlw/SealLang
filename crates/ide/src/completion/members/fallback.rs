//! Receiver resolution from source for incomplete code.
//!
//! A completion request is made while the buffer is invalid. When the syntax
//! error is the member access itself, type checking can leave the receiver's
//! subtree unchecked and the semantic snapshot holds no type for it. This
//! module resolves the receiver's written form instead: literals, locals,
//! fields, method calls, associated calls, and free-function calls, including
//! chains built from any of them.

use std::collections::HashMap;

use seal_ide_db::{DeclKey, DefKind, ItemFacts, MemberKind, Namespace, RootDatabase};
use seal_vfs::{FileId, TextRange};

use super::details::{
    intrinsic_return, method_owner, substitute_text, substitution_map, tuple_elements,
};
use super::resolve::{
    TypeInfo, item_facts, resolve_named_item_at, resolve_type_key_at, resolved_item_facts,
    visible_bindings,
};
use super::types::simple_type_name;

/// The largest receiver chain resolved before giving up.
const MAX_DEPTH: usize = 32;

/// Resolves a receiver range from its source text.
pub(super) fn resolve(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    range: TextRange,
) -> Option<TypeInfo> {
    let raw = text.get(range.start as usize..range.end as usize)?.trim();
    resolve_text(db, file, text, range.start, raw, 0)
}

/// Resolves one written receiver expression at `anchor`.
fn resolve_text(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    anchor: u32,
    raw: &str,
    depth: usize,
) -> Option<TypeInfo> {
    if depth > MAX_DEPTH {
        return None;
    }
    if let Some(elements) = tuple_literal(db, file, text, anchor, raw, depth) {
        let mut displays = Vec::with_capacity(elements.len());
        for element in elements {
            displays.push(element?);
        }
        return TypeInfo::new_at(db, file, &render_tuple(&displays), Some(anchor));
    }
    let raw = strip_parens(raw);
    if raw.is_empty() {
        return None;
    }
    if let Some(carried) = raw.strip_suffix('?') {
        let carrier = resolve_text(db, file, text, anchor, carried, depth + 1)?;
        return residual_output(db, file, &carrier, anchor);
    }
    if let Some(ty) = literal_type(raw) {
        return TypeInfo::new_at(db, file, &ty, Some(anchor));
    }
    if let Some(inner) = raw.strip_prefix('*') {
        let info = resolve_text(db, file, text, anchor, inner, depth + 1)?;
        let display = strip_one_reference(&info.display)?;
        return Some(TypeInfo {
            key: resolve_type_key_at(db, file, display, Some(anchor)),
            display: display.to_owned(),
        });
    }
    if raw.ends_with(')') {
        return call_type(db, file, text, anchor, raw, depth);
    }
    if let Some((owner, field)) = raw.rsplit_once('.') {
        let field = field.trim();
        if !owner.trim().is_empty() && !field.is_empty() {
            let info = resolve_text(db, file, text, anchor, owner, depth + 1)?;
            return field_type(db, file, &info, field, anchor);
        }
    }
    if raw.chars().all(seal_unicode::is_ident_continue) {
        if let Some(info) = local_type(db, file, text, anchor, raw, depth) {
            return Some(info);
        }
    }
    TypeInfo::new_at(db, file, raw, Some(anchor))
}

/// Resolves the value `?` yields from `carrier`.
///
/// Propagation is the `Try<T, Residual>` protocol, whose `branch` returns
/// `ControlFlow<Residual, T>`: the payload is the second argument of that
/// `ControlFlow`, written by the implementation in terms of the carrier's own
/// generics. Reading the `branch` fact therefore unwraps `Option` and `Result`
/// and any carrier a package writes for the same protocol, with no special case
/// for either standard type. The carrier's name is the fallback, because the
/// two standard carriers keep their payload as the first argument even when the
/// package facts hold no implementation to read.
fn residual_output(
    db: &RootDatabase,
    file: FileId,
    carrier: &TypeInfo,
    anchor: u32,
) -> Option<TypeInfo> {
    let display = carrier.display.trim();
    if let Some(key) = carrier.key
        && let Some(item) = resolved_item_facts(db, key)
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
                return TypeInfo::new_at(db, file, output, Some(anchor));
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
    TypeInfo::new_at(db, file, payload, Some(anchor))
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

/// Resolves a call expression's result type.
fn call_type(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    anchor: u32,
    raw: &str,
    depth: usize,
) -> Option<TypeInfo> {
    let open = matching_open(raw)?;
    let callee = raw[..open].trim();
    let arguments = raw[open + 1..raw.len() - 1].trim();
    if let Some((owner, name)) = callee.rsplit_once("::") {
        let owner = owner.trim();
        let name = name.trim();
        if !owner.is_empty() && is_identifier(name) {
            if let Some(info) =
                variant_call(db, file, Some(owner), name, arguments, text, anchor, depth)
            {
                return Some(info);
            }
            if let Some(info) = associated_return(db, file, owner, name, anchor) {
                return Some(info);
            }
        }
    }
    if let Some((owner, name)) = callee.rsplit_once('.') {
        let info = resolve_text(db, file, text, anchor, owner, depth + 1)?;
        return member_return(db, file, &info, name.trim(), anchor);
    }
    let key = resolve_named_item_at(db, file, callee, Namespace::Value, anchor)?;
    let item = item_facts(db, key)?;
    if item.kind == DefKind::Variant {
        return variant_call(db, file, None, callee, arguments, text, anchor, depth);
    }
    TypeInfo::new_at(db, file, item.return_ty.as_deref()?, Some(anchor))
}

/// Resolves a tuple-variant constructor call to its enum type.
///
/// A variant is not a function declaration, so the package facts carry no
/// return type for its constructor. The call's type is the enum that owns the
/// variant, with the arguments inferred from the payload fields matched against
/// the written call arguments. A parameter that cannot be inferred keeps its
/// name in the rendered type instead of receiving a wrong argument.
#[allow(clippy::too_many_arguments)]
fn variant_call(
    db: &RootDatabase,
    file: FileId,
    owner: Option<&str>,
    name: &str,
    arguments: &str,
    text: &str,
    anchor: u32,
    depth: usize,
) -> Option<TypeInfo> {
    let (item, variant) = match owner {
        Some(owner) => {
            let base = simple_type_name(owner);
            let base = base.as_str();
            let key = resolve_named_item_at(db, file, base, Namespace::Type, anchor)
                .or_else(|| resolve_named_item_at(db, file, base, Namespace::Trait, anchor))?;
            let item = resolved_item_facts(db, key)?;
            let variant = item
                .members
                .iter()
                .find(|member| member.kind == MemberKind::Variant && member.name == name)?
                .clone();
            (item, variant)
        }
        None => {
            let key = resolve_named_item_at(db, file, name, Namespace::Value, anchor)?;
            let item = variant_owner(db, key)?;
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
            let Some(pattern) = field.ty.as_deref() else {
                continue;
            };
            let argument = argument.trim();
            if argument.is_empty() {
                continue;
            }
            let Some(info) = resolve_text(db, file, text, anchor, argument, depth + 1) else {
                continue;
            };
            unify_into(pattern, &info.display, &generics, &mut map);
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
    TypeInfo::new_at(db, file, &display, Some(anchor))
}

/// Returns the enum that declares `key` as one of its variants.
fn variant_owner(db: &RootDatabase, key: DeclKey) -> Option<ItemFacts> {
    let package = db.project()?.package_of_file(key.file)?;
    let semantics = db.package_semantics(package)?;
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

/// Splits `ty` into its head and the text inside its outermost `<...>`.
fn split_generic(ty: &str) -> (&str, Option<&str>) {
    let Some(open) = ty.find('<') else {
        return (ty.trim(), None);
    };
    let Some(inner) = ty[open + 1..].strip_suffix('>') else {
        return (ty.trim(), None);
    };
    (ty[..open].trim(), Some(inner))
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

/// Resolves the return type of an associated function call.
fn associated_return(
    db: &RootDatabase,
    file: FileId,
    owner: &str,
    name: &str,
    anchor: u32,
) -> Option<TypeInfo> {
    let base = simple_type_name(owner);
    let key = resolve_named_item_at(db, file, &base, Namespace::Type, anchor)
        .or_else(|| resolve_named_item_at(db, file, &base, Namespace::Trait, anchor))?;
    let item = resolved_item_facts(db, key)?;
    let member = item.members.iter().find(|member| {
        member.name == name
            && !member.has_receiver
            && matches!(
                member.kind,
                MemberKind::ImplMethod | MemberKind::TraitMethod
            )
    })?;
    let map = substitution_map(&item, owner);
    let ret = substitute_text(member.return_ty.as_deref()?, &map, &member.generics);
    TypeInfo::new_at(db, file, &ret, Some(anchor))
}

/// Resolves a method call's return type on a resolved receiver.
fn member_return(
    db: &RootDatabase,
    file: FileId,
    info: &TypeInfo,
    name: &str,
    anchor: u32,
) -> Option<TypeInfo> {
    if let Some(key) = info.key {
        if let Some(item) = resolved_item_facts(db, key) {
            let map = substitution_map(&item, &info.display);
            if let Some(member) = item.members.iter().find(|member| {
                member.name == name
                    && member.has_receiver
                    && matches!(
                        member.kind,
                        MemberKind::ImplMethod | MemberKind::TraitMethod
                    )
            }) {
                let ret = substitute_text(member.return_ty.as_deref()?, &map, &member.generics);
                return TypeInfo::new_at(db, file, &ret, Some(anchor));
            }
        }
    }
    let display = info.display.trim();
    let owner = method_owner(display)?;
    let (_, method) = seal_methods::methods_of(owner).find(|(_, method)| method.name == name)?;
    TypeInfo::new_at(
        db,
        file,
        &intrinsic_return(method.ret, display),
        Some(anchor),
    )
}

/// Resolves a field read's type on a resolved receiver.
fn field_type(
    db: &RootDatabase,
    file: FileId,
    info: &TypeInfo,
    name: &str,
    anchor: u32,
) -> Option<TypeInfo> {
    if let Some(key) = info.key {
        if let Some(item) = resolved_item_facts(db, key) {
            let map = substitution_map(&item, &info.display);
            if let Some(member) = item
                .members
                .iter()
                .find(|member| member.kind == MemberKind::Field && member.name == name)
            {
                let ty = substitute_text(member.ty.as_deref()?, &map, &member.generics);
                return TypeInfo::new_at(db, file, &ty, Some(anchor));
            }
        }
    }
    let index = name.parse::<usize>().ok()?;
    let elements = tuple_elements(&info.display)?;
    TypeInfo::new_at(db, file, elements.get(index)?, Some(anchor))
}

/// Resolves a local binding's type, including an unannotated initializer.
fn local_type(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    anchor: u32,
    name: &str,
    depth: usize,
) -> Option<TypeInfo> {
    let bindings = visible_bindings(db, file, text, anchor)?;
    let binding = bindings.iter().find(|binding| binding.name == name)?;
    if let Some(ty) = binding.declared_type.as_deref() {
        if let Some(info) = TypeInfo::new_at(db, file, ty, Some(anchor)) {
            return Some(info);
        }
    }
    let snapshot = db.semantic_snapshot(file)?;
    let local = snapshot
        .file
        .locals()
        .iter()
        .find(|local| local.range.start == binding.declaration_start)?;
    if let Some(ty) = local.ty.as_deref() {
        let mut info = TypeInfo::new_at(db, file, ty, Some(anchor))?;
        if info.key.is_none() {
            info.key = local.ty_key;
        }
        return Some(info);
    }
    let initializer = local.initializer?;
    let raw = text.get(initializer.start as usize..initializer.end as usize)?;
    resolve_text(db, file, text, initializer.start, raw, depth + 1)
}

/// Returns the type of a written literal, when it has a concrete default.
fn literal_type(raw: &str) -> Option<String> {
    let raw = raw.strip_prefix('-').unwrap_or(raw).trim();
    if raw.starts_with('"') {
        return Some("*str".to_owned());
    }
    if raw.starts_with("c\"") || raw.starts_with("cr\"") {
        return Some("*raw u8".to_owned());
    }
    if raw.starts_with('\'') {
        return Some("char".to_owned());
    }
    match raw {
        "true" | "false" => return Some("bool".to_owned()),
        _ => {}
    }
    if !raw.starts_with(|character: char| character.is_ascii_digit()) {
        return None;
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

/// Resolves a tuple literal into its element types.
///
/// Returns `None` when the expression is not a tuple. A tuple whose element
/// cannot be typed yields elements with `None`, so the caller never mistakes
/// the whole literal for a scalar.
fn tuple_literal(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    anchor: u32,
    raw: &str,
    depth: usize,
) -> Option<Vec<Option<String>>> {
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
            .map(|part| {
                resolve_text(db, file, text, anchor, part, depth + 1).map(|info| info.display)
            })
            .collect(),
    )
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
