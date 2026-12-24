//! Static syntax highlighting for code shown in generated documentation.

use crate::util::{escape, escape_into, language_class, token};

/// Renders one code block with a copy button.
pub(crate) fn code_block(language: &str, code: &str, classes: &str) -> String {
    let class = language_class(language);
    let body = highlight(language, code);
    let pre_class = if classes.is_empty() {
        String::new()
    } else {
        format!(" class=\"{}\"", escape(classes))
    };
    format!(
        "<div class=\"code-block\"><pre{pre_class}><code class=\"language-{class}\">{body}</code></pre><button class=\"copy-button\" type=\"button\" data-copy-code aria-label=\"Copy code\">Copy</button></div>"
    )
}

/// Highlights `code` when the language has a dedicated highlighter.
///
/// Unknown languages still render safely as escaped text. Seal is the default
/// for unlabeled blocks because package documentation is written in Seal.
pub(crate) fn highlight(language: &str, code: &str) -> String {
    match language_class(language).as_str() {
        "seal" | "sl" | "text" => {
            if language_class(language) == "text" && !language.trim().is_empty() {
                escape(code)
            } else {
                highlight_seal(code)
            }
        }
        "toml" => highlight_toml(code),
        _ => escape(code),
    }
}

fn highlight_seal(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    let mut output = String::with_capacity(code.len() + code.len() / 4);
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];

        if character == '/' && chars.get(index + 1) == Some(&'/') {
            let start = index;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            token(
                &mut output,
                "tok-comment",
                &chars[start..index].iter().collect::<String>(),
            );
            continue;
        }
        if character == '/' && chars.get(index + 1) == Some(&'*') {
            let start = index;
            index += 2;
            let mut depth = 1;
            while index < chars.len() && depth > 0 {
                if chars[index] == '/' && chars.get(index + 1) == Some(&'*') {
                    depth += 1;
                    index += 2;
                } else if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                    depth -= 1;
                    index += 2;
                } else {
                    index += 1;
                }
            }
            token(
                &mut output,
                "tok-comment",
                &chars[start..index].iter().collect::<String>(),
            );
            continue;
        }
        if character == '"' {
            let end = string_end(&chars, index);
            token(
                &mut output,
                "tok-string",
                &chars[index..end].iter().collect::<String>(),
            );
            index = end;
            continue;
        }
        if (character == 'b' || character == 'c' || character == 'r')
            && matches!(chars.get(index + 1), Some('"') | Some('\''))
        {
            let end = literal_end(&chars, index);
            token(
                &mut output,
                "tok-string",
                &chars[index..end].iter().collect::<String>(),
            );
            index = end;
            continue;
        }
        if character == '\'' {
            if let Some(end) = char_literal_end(&chars, index) {
                token(
                    &mut output,
                    "tok-string",
                    &chars[index..end].iter().collect::<String>(),
                );
                index = end;
            } else {
                push_escaped_char(&mut output, character);
                index += 1;
            }
            continue;
        }
        if character == '@'
            && chars
                .get(index + 1)
                .is_some_and(|next| is_ident_start(*next))
        {
            let start = index;
            index += 2;
            while index < chars.len() && is_ident_continue(chars[index]) {
                index += 1;
            }
            token(
                &mut output,
                "tok-attribute",
                &chars[start..index].iter().collect::<String>(),
            );
            continue;
        }
        if character.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < chars.len() {
                let next = chars[index];
                let previous = chars[index - 1];
                let continues = next.is_ascii_alphanumeric()
                    || next == '_'
                    || (next == '.'
                        && characters_follow_dot(&chars, index)
                        && !previous.is_ascii_alphabetic())
                    || ((next == '+' || next == '-') && matches!(previous, 'e' | 'E' | 'p' | 'P'));
                if !continues {
                    break;
                }
                index += 1;
            }
            token(
                &mut output,
                "tok-number",
                &chars[start..index].iter().collect::<String>(),
            );
            continue;
        }
        if is_ident_start(character) {
            let start = index;
            index += 1;
            while index < chars.len() && is_ident_continue(chars[index]) {
                index += 1;
            }
            let word: String = chars[start..index].iter().collect();
            if is_keyword(&word) {
                token(&mut output, "tok-keyword", &word);
            } else if is_primitive(&word) || word.chars().next().is_some_and(char::is_uppercase) {
                token(&mut output, "tok-type", &word);
            } else if chars.get(index) == Some(&'!') {
                token(&mut output, "tok-macro", &word);
            } else if starts_call(&chars, index) {
                token(&mut output, "tok-function", &word);
            } else {
                escape_into(&mut output, &word);
            }
            continue;
        }

        push_escaped_char(&mut output, character);
        index += 1;
    }
    output
}

fn highlight_toml(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    let mut output = String::with_capacity(code.len() + code.len() / 4);
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character == '#' {
            let start = index;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            token(
                &mut output,
                "tok-comment",
                &chars[start..index].iter().collect::<String>(),
            );
            continue;
        }
        if character == '"' {
            let end = string_end(&chars, index);
            token(
                &mut output,
                "tok-string",
                &chars[index..end].iter().collect::<String>(),
            );
            index = end;
            continue;
        }
        if character.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric()
                    || matches!(chars[index], '_' | '.' | '+' | '-' | ':'))
            {
                index += 1;
            }
            token(
                &mut output,
                "tok-number",
                &chars[start..index].iter().collect::<String>(),
            );
            continue;
        }
        if is_ident_start(character) {
            let start = index;
            index += 1;
            while index < chars.len() && (is_ident_continue(chars[index]) || chars[index] == '-') {
                index += 1;
            }
            let word: String = chars[start..index].iter().collect();
            if matches!(word.as_str(), "true" | "false") {
                token(&mut output, "tok-keyword", &word);
            } else if next_non_space(&chars, index) == Some('=') {
                token(&mut output, "tok-function", &word);
            } else {
                escape_into(&mut output, &word);
            }
            continue;
        }
        push_escaped_char(&mut output, character);
        index += 1;
    }
    output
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

fn string_end(chars: &[char], start: usize) -> usize {
    let mut index = start + 1;
    while index < chars.len() {
        if chars[index] == '\\' {
            index = (index + 2).min(chars.len());
        } else if chars[index] == '"' {
            return index + 1;
        } else {
            index += 1;
        }
    }
    chars.len()
}

fn literal_end(chars: &[char], start: usize) -> usize {
    let open = match start.checked_add(1) {
        Some(open) if open < chars.len() => open,
        _ => return chars.len(),
    };
    if chars[open] == '\'' {
        return char_literal_end(chars, open).unwrap_or(open + 1);
    }
    string_end(chars, open)
}

fn char_literal_end(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 1;
    if index >= chars.len() || chars[index] == '\n' {
        return None;
    }
    if chars[index] == '\\' {
        index = (index + 2).min(chars.len());
    } else {
        index += 1;
    }
    if index < chars.len() && chars[index] == '\'' {
        Some(index + 1)
    } else {
        None
    }
}

fn characters_follow_dot(chars: &[char], index: usize) -> bool {
    index + 1 < chars.len() && chars[index + 1].is_ascii_digit()
}

fn next_non_space(chars: &[char], mut index: usize) -> Option<char> {
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    chars.get(index).copied()
}

/// Returns whether an identifier is followed by `(` or by generic arguments then `(`.
fn starts_call(chars: &[char], index: usize) -> bool {
    let mut next = index;
    while next < chars.len() && chars[next].is_whitespace() {
        next += 1;
    }
    if chars.get(next) == Some(&'(') {
        return true;
    }
    if chars.get(next) != Some(&'<') {
        return false;
    }
    let mut depth = 0usize;
    while next < chars.len() {
        match chars[next] {
            '<' => depth += 1,
            '>' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    next += 1;
                    break;
                }
            }
            '\n' | ';' | '{' | '}' => return false,
            _ => {}
        }
        next += 1;
    }
    if depth != 0 {
        return false;
    }
    while next < chars.len() && chars[next].is_whitespace() {
        next += 1;
    }
    chars.get(next) == Some(&'(')
}

fn is_ident_start(character: char) -> bool {
    character.is_alphabetic() || character == '_'
}

fn is_ident_continue(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "func"
            | "struct"
            | "enum"
            | "union"
            | "impl"
            | "trait"
            | "dyn"
            | "for"
            | "in"
            | "if"
            | "else"
            | "let"
            | "move"
            | "mut"
            | "while"
            | "match"
            | "break"
            | "continue"
            | "return"
            | "true"
            | "false"
            | "where"
            | "as"
            | "const"
            | "static"
            | "unsafe"
            | "module"
            | "use"
            | "public"
            | "internal"
            | "private"
            | "type"
            | "extern"
            | "macro"
            | "test"
            | "bench"
            | "cfg"
            | "deprecated"
            | "self"
    )
}

fn is_primitive(word: &str) -> bool {
    matches!(
        word,
        "bool"
            | "char"
            | "str"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
            | "void"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_tokens_are_highlighted_and_escaped() {
        let html = highlight("seal", "func f<T>(x: Option<T>) -> i32 { // <tag>\n  1\n}");
        assert!(
            html.contains("<span class=\"tok-keyword\">func</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-function\">f</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-type\">Option</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-number\">1</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-comment\">// &lt;tag&gt;</span>"),
            "{html}"
        );
        assert!(!html.contains("<tag>"), "{html}");
    }

    #[test]
    fn strings_and_attributes_are_escaped() {
        let html = highlight("seal", "@test func f() { let s = \"<script>\"; }");
        assert!(
            html.contains("<span class=\"tok-attribute\">@test</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-string\">&quot;&lt;script&gt;&quot;</span>"),
            "{html}"
        );
        assert!(!html.contains("<script>"), "{html}");
    }

    #[test]
    fn unknown_languages_stay_plain_escaped() {
        assert_eq!(highlight("text", "<a>&"), "&lt;a&gt;&amp;");
        assert_eq!(highlight("json", "{\"a\": 1}"), "{&quot;a&quot;: 1}");
    }

    #[test]
    fn toml_highlights_keys_strings_and_comments() {
        let html = highlight("toml", "# note\nname = \"demo\"\nport = 80");
        assert!(
            html.contains("<span class=\"tok-comment\"># note</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-function\">name</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-string\">&quot;demo&quot;</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-number\">80</span>"),
            "{html}"
        );
    }
}
