//! Receiver resolution from source for incomplete code.
//!
//! A completion request is made while the buffer is invalid. When the syntax
//! error is the member access itself, type checking can leave the receiver's
//! subtree unchecked and the semantic snapshot holds no type for it. This
//! module resolves the receiver's written form instead: literals, locals,
//! fields, method calls, associated calls, and free-function calls, including
//! chains built from any of them.

use seal_ide_db::{MemberKind, Namespace, RootDatabase};
use seal_vfs::{FileId, TextRange};

use super::details::{
    method_owner, return_name, substitute_text, substitution_map, tuple_elements,
};
use super::resolve::{
    TypeInfo, item_facts, resolve_named_item, resolve_type_key, resolved_item_facts,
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
        return TypeInfo::new(db, file, &render_tuple(&displays));
    }
    let raw = strip_parens(raw);
    if raw.is_empty() {
        return None;
    }
    if let Some(ty) = literal_type(raw) {
        return TypeInfo::new(db, file, &ty);
    }
    if let Some(inner) = raw.strip_prefix('*') {
        let info = resolve_text(db, file, text, anchor, inner, depth + 1)?;
        let display = strip_one_reference(&info.display)?;
        return Some(TypeInfo {
            key: resolve_type_key(db, file, display),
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
            return field_type(db, file, &info, field);
        }
    }
    if raw.chars().all(seal_unicode::is_ident_continue) {
        if let Some(info) = local_type(db, file, text, anchor, raw, depth) {
            return Some(info);
        }
    }
    TypeInfo::new(db, file, raw)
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
    if let Some((owner, name)) = callee.rsplit_once("::") {
        let owner = owner.trim();
        let name = name.trim();
        if !owner.is_empty() && is_identifier(name) {
            if let Some(info) = associated_return(db, file, owner, name) {
                return Some(info);
            }
        }
    }
    if let Some((owner, name)) = callee.rsplit_once('.') {
        let info = resolve_text(db, file, text, anchor, owner, depth + 1)?;
        return member_return(db, file, &info, name.trim());
    }
    let key = resolve_named_item(db, file, callee, Namespace::Value)?;
    let item = item_facts(db, key)?;
    TypeInfo::new(db, file, item.return_ty.as_deref()?)
}

/// Resolves the return type of an associated function call.
fn associated_return(db: &RootDatabase, file: FileId, owner: &str, name: &str) -> Option<TypeInfo> {
    let base = owner.split('<').next().unwrap_or(owner).trim();
    let key = resolve_named_item(db, file, base, Namespace::Type)
        .or_else(|| resolve_named_item(db, file, base, Namespace::Trait))?;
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
    TypeInfo::new(db, file, &ret)
}

/// Resolves a method call's return type on a resolved receiver.
fn member_return(db: &RootDatabase, file: FileId, info: &TypeInfo, name: &str) -> Option<TypeInfo> {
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
                return TypeInfo::new(db, file, &ret);
            }
        }
    }
    let display = info.display.trim();
    let owner = method_owner(display)?;
    let (_, method) = seal_methods::methods_of(owner).find(|(_, method)| method.name == name)?;
    TypeInfo::new(db, file, &return_name(method.ret, display))
}

/// Resolves a field read's type on a resolved receiver.
fn field_type(db: &RootDatabase, file: FileId, info: &TypeInfo, name: &str) -> Option<TypeInfo> {
    if let Some(key) = info.key {
        if let Some(item) = resolved_item_facts(db, key) {
            let map = substitution_map(&item, &info.display);
            if let Some(member) = item
                .members
                .iter()
                .find(|member| member.kind == MemberKind::Field && member.name == name)
            {
                let ty = substitute_text(member.ty.as_deref()?, &map, &member.generics);
                return TypeInfo::new(db, file, &ty);
            }
        }
    }
    let index = name.parse::<usize>().ok()?;
    let elements = tuple_elements(&info.display)?;
    TypeInfo::new(db, file, elements.get(index)?)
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
        if let Some(info) = TypeInfo::new(db, file, ty) {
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
        let mut info = TypeInfo::new(db, file, ty)?;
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
