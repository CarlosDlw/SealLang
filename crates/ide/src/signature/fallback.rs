//! The source spelling of a declaration the semantic layer cannot render.
//!
//! A declaration whose checked signature is missing — a required trait method,
//! an `extern` function with no body names — or carries `<error>` (an
//! unresolved type) still spells its parameters in source. The label is rebuilt
//! from that spelling, one range per parameter, and a declaration that is still
//! being typed ends with ` ...` so the editor never presents it as complete.
//!
//! The parameter list is found by walking the declaration's own delimiters, so
//! the ranges are computed while the label is built, never by searching the
//! rendered text.

use seal_ast::{Item, ItemKind};
use seal_ide_db::{DeclKey, RootDatabase, Severity};
use seal_vfs::TextRange;

use crate::hover::declaration::{self, Found};

use super::names::params_of;
use super::text::single_line;

/// A call-site label rebuilt from a declaration's source spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SyntacticSignature {
    /// The label, with the receiver omitted.
    pub(crate) text: String,
    /// The byte range of each parameter inside `text`, in order.
    pub(crate) parameters: Vec<TextRange>,
    /// Whether the declaration was still being typed.
    pub(crate) partial: bool,
}

impl SyntacticSignature {
    /// Returns the number of parameters the call site writes.
    pub(crate) fn arity(&self) -> usize {
        self.parameters.len()
    }
}

/// Builds the call-site signature of `key` from its declaration's source.
///
/// Returns `None` when the key names nothing callable: a declaration that is
/// not a function, method, or `extern` function has no signature to recover.
pub(crate) fn signature(db: &RootDatabase, key: &DeclKey) -> Option<SyntacticSignature> {
    let parse = db.parse(key.file)?;
    let text = db.text(key.file)?;
    let text = text.as_ref();
    let Some(Found::Item { item, .. }) =
        declaration::find_decl_by_key(db, &parse.ast, key.file, text, key)
    else {
        return None;
    };
    let params = params_of(item)?;
    let receiver = params.first().is_some_and(|id| {
        parse
            .ast
            .param_binding(*id)
            .is_some_and(|binding| db.symbol_name(binding.name) == "self")
    });
    let header = header_range(item, &parse, text)?;
    let partial = incomplete(&parse, text, header);
    let source = declaration::item_signature(db, &parse, text, item);
    build(&single_line(&source), receiver, partial)
}

/// Returns the source range of a callable declaration's header.
///
/// The header ends where the body begins, or at the declaration's own end when
/// it has no body.
fn header_range(item: &Item, parse: &seal_ide_db::Parse, text: &str) -> Option<TextRange> {
    let start = item.span.lo().to_u32();
    let end = match &item.kind {
        ItemKind::Func(function) => function.body.map_or(item.span.hi().to_u32(), |body| {
            parse.ast.block(body).span.lo().to_u32()
        }),
        ItemKind::TraitMethod(method) => method.body.map_or(item.span.hi().to_u32(), |body| {
            parse.ast.block(body).span.lo().to_u32()
        }),
        ItemKind::ExternFunc(function) => function.span.hi().to_u32(),
        _ => return None,
    };
    let end = end.min(text.len() as u32).max(start);
    Some(TextRange::new(start, end))
}

/// Returns whether a parse error falls inside the declaration's parameters.
///
/// A declaration that is still being typed leaves its parameter list open or
/// carries the parser's error for the missing syntax, which is what makes the
/// label end with ` ...`.
fn incomplete(parse: &seal_ide_db::Parse, text: &str, header: TextRange) -> bool {
    let Some(source) = text.get(header.start as usize..header.end as usize) else {
        return false;
    };
    let Some(open) = parameter_list_open(source) else {
        return false;
    };
    let list_start = header.start + open as u32;
    parse.diagnostics.iter().any(|diagnostic| {
        diagnostic.severity == Severity::Error
            && diagnostic.range.start >= list_start
            && diagnostic.range.start < header.end
    })
}

/// Builds the call-site label from one line of declaration source.
fn build(line: &str, receiver: bool, partial: bool) -> Option<SyntacticSignature> {
    let open = parameter_list_open(line)?;
    let close = matching_close(line, open);
    let inner = match close {
        Some(close) => &line[open + 1..close],
        None => &line[open + 1..],
    };
    let mut segments: Vec<&str> = split_parameters(inner)
        .into_iter()
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect();
    if receiver && !segments.is_empty() {
        segments.remove(0);
    }
    let partial = partial || close.is_none();
    let mut text = String::with_capacity(line.len());
    text.push_str(line[..open].trim_end());
    text.push('(');
    let mut parameters = Vec::with_capacity(segments.len());
    for segment in &segments {
        if !parameters.is_empty() {
            text.push_str(", ");
        }
        let start = text.len();
        text.push_str(segment);
        parameters.push(TextRange::new(
            u32::try_from(start).unwrap_or(u32::MAX),
            u32::try_from(text.len()).unwrap_or(u32::MAX),
        ));
    }
    if partial {
        text.push_str(" ...");
    }
    text.push(')');
    if let Some(close) = close {
        let rest = line[close + 1..].trim();
        if !rest.is_empty() {
            text.push(' ');
            text.push_str(rest);
        }
    }
    Some(SyntacticSignature {
        text,
        parameters,
        partial,
    })
}

/// Returns the byte index of the parenthesis that opens a parameter list.
///
/// A `<` starts a generic argument list, where a `(` belongs to a bound rather
/// than to the declaration's parameters. An `->` never closes one of those
/// lists, so its `>` is not counted.
fn parameter_list_open(line: &str) -> Option<usize> {
    let mut angle = 0usize;
    let mut previous = ' ';
    for (index, ch) in line.char_indices() {
        match ch {
            '<' => angle += 1,
            '>' if previous != '-' => angle = angle.saturating_sub(1),
            '(' if angle == 0 => return Some(index),
            _ => {}
        }
        previous = ch;
    }
    None
}

/// Returns the byte index of the `)` that closes the list opened at `open`.
fn matching_close(line: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, ch) in line[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open + offset);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits a parameter list on its top-level commas.
///
/// Commas inside a generic argument list, a tuple, a function pointer, an array,
/// or a block belong to one parameter and do not split it.
fn split_parameters(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut previous = ' ';
    for (index, ch) in inner.char_indices() {
        match ch {
            '(' | '[' | '{' | '<' => depth += 1,
            '>' if previous == '-' => {}
            ')' | ']' | '}' | '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&inner[start..index]);
                start = index + 1;
            }
            _ => {}
        }
        previous = ch;
    }
    parts.push(&inner[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::{build, parameter_list_open, split_parameters};

    #[test]
    fn a_generic_header_keeps_its_parameter_list() {
        assert_eq!(parameter_list_open("func add<T: Trait>(a: T)"), Some(18));
        assert_eq!(
            parameter_list_open("public unsafe func add(a: *func(i32) -> i32)"),
            Some(22)
        );
    }

    #[test]
    fn the_receiver_is_omitted_from_the_call_site() {
        let signature = build("func area(self: *Self, scale: i32) -> i32", true, false)
            .expect("the declaration has a parameter list");
        assert_eq!(signature.text, "func area(scale: i32) -> i32");
        assert_eq!(signature.parameters.len(), 1);
        let range = signature.parameters[0];
        assert_eq!(
            &signature.text[range.start as usize..range.end as usize],
            "scale: i32"
        );
    }

    #[test]
    fn a_nested_comma_does_not_split_a_parameter() {
        assert_eq!(
            split_parameters("left: Map<i32, i32>, right: *func(i32, i32) -> i32"),
            vec!["left: Map<i32, i32>", " right: *func(i32, i32) -> i32"]
        );
    }

    #[test]
    fn an_unclosed_parameter_list_ends_with_an_ellipsis() {
        let signature = build("func add(left: i32, ", false, false).expect("the list is open");
        assert_eq!(signature.text, "func add(left: i32 ...)");
        assert!(signature.partial);
    }

    #[test]
    fn a_parse_error_inside_the_list_marks_the_signature_partial() {
        let signature = build("func add(left: i32)", false, true).expect("the list is closed");
        assert_eq!(signature.text, "func add(left: i32 ...)");
        assert!(signature.partial);
    }
}
