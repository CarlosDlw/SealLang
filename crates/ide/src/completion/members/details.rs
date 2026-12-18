use std::collections::HashMap;

use seal_ide_db::ItemFacts;
use seal_methods::{MethodOwner, ParamKind, PrimitiveShape, ReturnKind};

use super::types::{is_integer, strip_references};

/// Returns the substitution map for a declaration instantiation.
pub(crate) fn substitution_map(item: &ItemFacts, display: &str) -> HashMap<String, String> {
    let arguments = generic_arguments(display);
    let mut map = HashMap::new();
    for (parameter, argument) in item.generics.iter().zip(arguments) {
        let name = parameter.split(':').next().unwrap_or(parameter).trim();
        if !name.is_empty() && name != "Self" {
            map.insert(name.to_owned(), argument);
        }
    }
    map
}

/// Extracts top-level arguments from a rendered generic type.
fn generic_arguments(display: &str) -> Vec<String> {
    let Some(open) = display.find('<') else {
        return Vec::new();
    };
    let inner = &display[open + 1..];
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, character) in inner.char_indices() {
        match character {
            '<' | '(' | '[' => depth += 1,
            '>' if depth == 0 => {
                let argument = inner[start..index].trim();
                if !argument.is_empty() {
                    args.push(argument.to_owned());
                }
                return args;
            }
            '>' | ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let argument = inner[start..index].trim();
                if !argument.is_empty() {
                    args.push(argument.to_owned());
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    Vec::new()
}

/// Replaces whole identifier tokens using `map`, skipping a member's own
/// generic parameters.
pub(crate) fn substitute_text(text: &str, map: &HashMap<String, String>, own: &[String]) -> String {
    if map.is_empty() {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    let mut token = String::new();
    let flush = |token: &mut String, output: &mut String| {
        if token.is_empty() {
            return;
        }
        if !own.iter().any(|name| name == token) {
            if let Some(replacement) = map.get(token) {
                output.push_str(replacement);
                token.clear();
                return;
            }
        }
        output.push_str(token);
        token.clear();
    };
    for character in text.chars() {
        if seal_unicode::is_ident_continue(character) {
            token.push(character);
        } else {
            flush(&mut token, &mut output);
            output.push(character);
        }
    }
    flush(&mut token, &mut output);
    output
}

/// Returns the method catalog family of a rendered type, when it has one.
pub(crate) fn method_owner(display: &str) -> Option<MethodOwner> {
    let ty = display.trim();
    if ty.starts_with("*raw") {
        return Some(MethodOwner::RawPtr);
    }
    let ty = strip_references(ty);
    match ty {
        "str" => Some(MethodOwner::Str),
        "bool" => Some(MethodOwner::Bool),
        "char" => Some(MethodOwner::Char),
        _ if ty.starts_with('[') && ty.ends_with(']') => {
            if ty.contains(';') {
                Some(MethodOwner::Array)
            } else {
                Some(MethodOwner::Slice)
            }
        }
        _ if is_integer(ty) => {
            if ty.starts_with('i') || ty == "isize" {
                Some(MethodOwner::Int)
            } else {
                Some(MethodOwner::Uint)
            }
        }
        _ if ty == "f32" || ty == "f64" => Some(MethodOwner::Float),
        _ => None,
    }
}

/// Returns the owner and concrete shape of a rendered receiver, when it has
/// one. Pointer-sized receivers use the default 64-bit width for rendering.
pub(crate) fn method_shape(display: &str) -> Option<(MethodOwner, PrimitiveShape)> {
    let owner = method_owner(display)?;
    let ty = strip_references(display.trim());
    let pointer_sized = matches!(ty, "isize" | "usize");
    let bits = match ty {
        "i8" | "u8" => 8,
        "i16" | "u16" => 16,
        "i32" | "u32" | "f32" => 32,
        "i64" | "u64" | "f64" => 64,
        "i128" | "u128" => 128,
        "isize" | "usize" => 64,
        _ => 0,
    };
    Some((owner, PrimitiveShape::new(owner, bits, pointer_sized)))
}

/// Returns the bit width used to render a receiver's byte array or cast.
fn receiver_bits(receiver: &str) -> u16 {
    let ty = strip_references(receiver.trim());
    match ty {
        "i8" | "u8" => 8,
        "i16" | "u16" => 16,
        "i32" | "u32" => 32,
        "i64" | "u64" => 64,
        "i128" | "u128" => 128,
        "isize" | "usize" => 64,
        _ => 8,
    }
}

fn signed_same_type(receiver: &str) -> String {
    match strip_references(receiver.trim()) {
        "u8" => "i8".to_owned(),
        "u16" => "i16".to_owned(),
        "u32" => "i32".to_owned(),
        "u64" => "i64".to_owned(),
        "u128" => "i128".to_owned(),
        "usize" => "isize".to_owned(),
        other => other.to_owned(),
    }
}

fn unsigned_same_type(receiver: &str) -> String {
    match strip_references(receiver.trim()) {
        "i8" => "u8".to_owned(),
        "i16" => "u16".to_owned(),
        "i32" => "u32".to_owned(),
        "i64" => "u64".to_owned(),
        "i128" => "u128".to_owned(),
        "isize" => "usize".to_owned(),
        other => other.to_owned(),
    }
}

fn widened_type(receiver: &str) -> String {
    match receiver_bits(receiver) {
        8 => "u16".to_owned(),
        16 => "u32".to_owned(),
        32 => "u64".to_owned(),
        _ => "u128".to_owned(),
    }
}

/// Renders one intrinsic signature.
pub(super) fn intrinsic_signature(
    method: &seal_methods::MethodDef,
    receiver: &str,
    owner: MethodOwner,
) -> String {
    let parameters = method
        .params
        .iter()
        .map(|parameter| intrinsic_parameter(*parameter, receiver, owner))
        .collect::<Vec<_>>();
    let ret = intrinsic_return(method.ret, receiver);
    let ret = if ret == "()" {
        String::new()
    } else {
        format!(" -> {ret}")
    };
    format!("func {}({}){ret}", method.name, parameters.join(", "))
}

/// Renders one intrinsic parameter as the catalog declares it.
///
/// An intrinsic method names no parameters: the receiver and the fixed operand
/// types are all the catalog knows, so a label writes the type alone.
pub(crate) fn intrinsic_parameter(
    parameter: ParamKind,
    receiver: &str,
    owner: MethodOwner,
) -> String {
    match parameter {
        ParamKind::SelfValue => receiver.to_owned(),
        ParamKind::Element => match owner {
            MethodOwner::Array | MethodOwner::Slice => element_type(receiver).to_owned(),
            _ => receiver.to_owned(),
        },
        ParamKind::Usize => "usize".to_owned(),
        ParamKind::I32 => "i32".to_owned(),
        ParamKind::U32 => "u32".to_owned(),
        ParamKind::Isize => "isize".to_owned(),
        ParamKind::Pointer => format!("*raw {receiver}"),
        ParamKind::FloatBits => float_bits_type(receiver),
        ParamKind::Bool => "bool".to_owned(),
        ParamKind::SignedSame => signed_same_type(receiver),
        ParamKind::UnsignedSame => unsigned_same_type(receiver),
        ParamKind::ByteArray => format!("[u8; {}]", receiver_bits(receiver) / 8),
    }
}

/// Renders the result of an intrinsic method.
pub(crate) fn intrinsic_return(kind: ReturnKind, receiver: &str) -> String {
    match kind {
        ReturnKind::Same => receiver.to_owned(),
        ReturnKind::Bool => "bool".to_owned(),
        ReturnKind::Usize => "usize".to_owned(),
        ReturnKind::I32 => "i32".to_owned(),
        ReturnKind::U32 => "u32".to_owned(),
        ReturnKind::Isize => "isize".to_owned(),
        ReturnKind::Unit => "()".to_owned(),
        ReturnKind::Pointer => format!("*raw {receiver}"),
        ReturnKind::SlicePointer => format!("*raw {}", element_type(receiver)),
        ReturnKind::StrPointer => "*raw str".to_owned(),
        ReturnKind::StrReference => "*str".to_owned(),
        ReturnKind::SliceReference => format!("*[{}]", element_type(receiver)),
        ReturnKind::Char => "char".to_owned(),
        ReturnKind::FloatBits => float_bits_type(receiver),
        ReturnKind::SignedSame => signed_same_type(receiver),
        ReturnKind::UnsignedSame => unsigned_same_type(receiver),
        ReturnKind::ByteArray => format!("[u8; {}]", receiver_bits(receiver) / 8),
        ReturnKind::WidenedSame => widened_type(receiver),
        ReturnKind::Tuple(elements) => {
            let rendered = elements
                .iter()
                .map(|element| intrinsic_return(*element, receiver))
                .collect::<Vec<_>>();
            if rendered.len() == 1 {
                format!("({},)", rendered[0])
            } else {
                format!("({})", rendered.join(", "))
            }
        }
    }
}

/// Returns the unsigned integer type matching a rendered float receiver.
fn float_bits_type(receiver: &str) -> String {
    match receiver.trim() {
        "f32" => "u32".to_owned(),
        "f64" => "u64".to_owned(),
        _ => "u32".to_owned(),
    }
}

/// Extracts the element type of an array or slice display.
fn element_type(display: &str) -> &str {
    let inner = display
        .trim()
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(display);
    inner
        .split_once(';')
        .map_or(inner, |(element, _)| element)
        .trim()
}

/// Parses a tuple display into its top-level element types.
///
/// Parentheses without a top-level comma are a grouped type, not a one-element
/// tuple; indexing them as position `0` would offer a field the language does
/// not have.
pub(super) fn tuple_elements(display: &str) -> Option<Vec<String>> {
    let inner = display.trim().strip_prefix('(')?.strip_suffix(')')?;
    let mut elements = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut separated = false;
    for (index, character) in inner.char_indices() {
        match character {
            '(' | '[' | '<' => depth += 1,
            ')' | ']' | '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                separated = true;
                let element = inner[start..index].trim();
                if !element.is_empty() {
                    elements.push(element.to_owned());
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    if !separated {
        return None;
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        elements.push(tail.to_owned());
    }
    Some(elements)
}
