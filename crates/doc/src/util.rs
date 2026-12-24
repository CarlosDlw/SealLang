//! Shared escaping and safe-link helpers for generated documentation.

use std::fmt::Write as _;

/// Escapes text for interpolation into HTML text or a double-quoted attribute.
pub(crate) fn escape(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    escape_into(&mut output, text);
    output
}

/// Appends the HTML-escaped form of `text` to `output`.
pub(crate) fn escape_into(output: &mut String, text: &str) {
    for character in text.chars() {
        push_escaped_char(output, character);
    }
}

fn push_escaped_char(output: &mut String, character: char) {
    match character {
        '&' => output.push_str("&amp;"),
        '<' => output.push_str("&lt;"),
        '>' => output.push_str("&gt;"),
        '"' => output.push_str("&quot;"),
        '\'' => output.push_str("&#39;"),
        other => output.push(other),
    }
}

/// Returns whether a documentation link uses a relative path or a safe scheme.
///
/// A package cannot turn documentation into a script URL.
pub(crate) fn safe_link(target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    let lower = target.to_ascii_lowercase();
    let Some((scheme, _)) = lower.split_once(':') else {
        return true;
    };
    matches!(scheme, "http" | "https" | "mailto")
}

/// Turns a fenced-code language label into a safe CSS class suffix.
pub(crate) fn language_class(language: &str) -> String {
    let mut output = String::new();
    for character in language.trim().chars() {
        if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
            output.push(character.to_ascii_lowercase());
        } else {
            output.push('-');
        }
    }
    if output.is_empty() {
        output.push_str("text");
    }
    output
}

/// Writes an escaped token span.
pub(crate) fn token(output: &mut String, class: &str, text: &str) {
    let _ = write!(output, "<span class=\"{class}\">");
    escape_into(output, text);
    output.push_str("</span>");
}
