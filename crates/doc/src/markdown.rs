//! Safe Markdown rendering for documentation comments.
//!
//! Supported blocks: paragraphs, headings, fenced code, blockquotes, ordered
//! and unordered lists, and horizontal rules. Inline syntax: code, bold, and
//! safe links. Everything else is escaped, so a doc comment can never inject
//! HTML.

use crate::highlight::code_block;
use crate::util::{escape, safe_link};

/// Renders a doc comment into safe HTML.
pub(crate) fn render(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let mut output = String::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if line.trim().is_empty() {
            index += 1;
            continue;
        }
        if let Some((fence, info)) = fence_start(line) {
            let language = info.split_whitespace().next().unwrap_or_default();
            let mut code = String::new();
            index += 1;
            while index < lines.len() && !is_fence_end(lines[index], fence) {
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(lines[index]);
                index += 1;
            }
            if index < lines.len() {
                index += 1;
            }
            output.push_str(&code_block(language, &code, "doc-code"));
            continue;
        }
        if let Some((level, heading)) = heading_start(line) {
            let level = (level + 1).min(6);
            output.push_str(&format!("<h{level}>"));
            output.push_str(&inline(heading));
            output.push_str(&format!("</h{level}>"));
            index += 1;
            continue;
        }
        if is_horizontal_rule(line) {
            output.push_str("<hr>");
            index += 1;
            continue;
        }
        if line.trim_start().starts_with('>') {
            let mut inner = String::new();
            while index < lines.len() && lines[index].trim_start().starts_with('>') {
                let stripped = lines[index]
                    .trim_start()
                    .strip_prefix('>')
                    .unwrap_or("")
                    .trim_start();
                if !inner.is_empty() {
                    inner.push('\n');
                }
                inner.push_str(stripped);
                index += 1;
            }
            output.push_str("<blockquote>");
            output.push_str(&render(&inner));
            output.push_str("</blockquote>");
            continue;
        }
        if let Some((ordered, _, _)) = list_marker(line) {
            let list = if ordered { "ol" } else { "ul" };
            output.push_str(&format!("<{list}>"));
            while index < lines.len() {
                let Some((item_ordered, _, first)) = list_marker(lines[index]) else {
                    break;
                };
                if item_ordered != ordered {
                    break;
                }
                let mut item = first.trim().to_owned();
                index += 1;
                while index < lines.len()
                    && !lines[index].trim().is_empty()
                    && !is_block_start(lines[index])
                {
                    item.push(' ');
                    item.push_str(lines[index].trim());
                    index += 1;
                }
                output.push_str("<li>");
                output.push_str(&inline(&item));
                output.push_str("</li>");
            }
            output.push_str(&format!("</{list}>"));
            continue;
        }
        let mut paragraph = line.trim().to_owned();
        index += 1;
        while index < lines.len()
            && !lines[index].trim().is_empty()
            && !is_block_start(lines[index])
        {
            paragraph.push(' ');
            paragraph.push_str(lines[index].trim());
            index += 1;
        }
        output.push_str("<p>");
        output.push_str(&inline(&paragraph));
        output.push_str("</p>");
    }
    output
}

fn fence_start(line: &str) -> Option<(char, &str)> {
    let trimmed = line.trim_start();
    let fence = trimmed.chars().next()?;
    if fence != '`' && fence != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|item| *item == fence).count();
    if count < 3 {
        return None;
    }
    let info = trimmed[count..].trim();
    Some((fence, info))
}

fn is_fence_end(line: &str, fence: char) -> bool {
    let trimmed = line.trim_start();
    let count = trimmed.chars().take_while(|item| *item == fence).count();
    count >= 3 && trimmed[count..].trim().is_empty()
}

fn heading_start(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim_start();
    let level = trimmed.chars().take_while(|item| *item == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = trimmed[level..].strip_prefix(' ')?;
    Some((level, rest.trim()))
}

fn is_horizontal_rule(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return false;
    }
    let mut first = None;
    for character in trimmed.chars() {
        if character == ' ' {
            continue;
        }
        if !matches!(character, '-' | '*' | '_') {
            return false;
        }
        if let Some(expected) = first {
            if character != expected {
                return false;
            }
        } else {
            first = Some(character);
        }
    }
    first.is_some()
}

fn list_marker(line: &str) -> Option<(bool, usize, &str)> {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        return Some((false, indent, rest));
    }
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        let rest = &trimmed[digits..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((true, indent, rest));
        }
    }
    None
}

fn is_block_start(line: &str) -> bool {
    fence_start(line).is_some()
        || heading_start(line).is_some()
        || is_horizontal_rule(line)
        || line.trim_start().starts_with('>')
        || list_marker(line).is_some()
}

/// Renders inline Markdown safely.
fn inline(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut output = String::new();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if character == '`' {
            let mut end = index + 1;
            while end < characters.len() && characters[end] != '`' {
                end += 1;
            }
            if end < characters.len() {
                let code: String = characters[index + 1..end].iter().collect();
                output.push_str("<code>");
                output.push_str(&escape(&code));
                output.push_str("</code>");
                index = end + 1;
                continue;
            }
        } else if character == '*' && characters.get(index + 1) == Some(&'*') {
            let mut end = index + 2;
            while end + 1 < characters.len()
                && !(characters[end] == '*' && characters[end + 1] == '*')
            {
                end += 1;
            }
            if end + 1 < characters.len() {
                let bold: String = characters[index + 2..end].iter().collect();
                output.push_str("<strong>");
                output.push_str(&inline(&bold));
                output.push_str("</strong>");
                index = end + 2;
                continue;
            }
        } else if character == '[' {
            if let Some(end) = characters[index + 1..]
                .iter()
                .position(|item| *item == ']')
                .map(|position| index + 1 + position)
            {
                if characters.get(end + 1) == Some(&'(') {
                    let mut close = end + 2;
                    let mut depth = 1;
                    while close < characters.len() {
                        match characters[close] {
                            '(' => depth += 1,
                            ')' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        close += 1;
                    }
                    if close < characters.len() {
                        let label: String = characters[index + 1..end].iter().collect();
                        let target: String = characters[end + 2..close].iter().collect();
                        if safe_link(target.trim()) {
                            output.push_str("<a href=\"");
                            output.push_str(&escape(target.trim()));
                            output.push_str("\">");
                            output.push_str(&inline(&label));
                            output.push_str("</a>");
                        } else {
                            let raw: String = characters[index..=close].iter().collect();
                            output.push_str(&escape(&raw));
                        }
                        index = close + 1;
                        continue;
                    }
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_escapes_html_and_renders_code() {
        assert_eq!(
            render("A `<Point>` with **care**."),
            "<p>A <code>&lt;Point&gt;</code> with <strong>care</strong>.</p>"
        );
    }

    #[test]
    fn script_links_are_not_rendered_as_anchors() {
        assert_eq!(
            render("[x](javascript:alert(1))"),
            "<p>[x](javascript:alert(1))</p>"
        );
        assert_eq!(
            render("[x](data:text/html,<script>alert(1)</script>)"),
            "<p>[x](data:text/html,&lt;script&gt;alert(1)&lt;/script&gt;)</p>"
        );
        assert!(render("[home](https://example.com)").contains("href=\"https://example.com\""));
    }

    #[test]
    fn fenced_blocks_are_highlighted_and_escaped() {
        let html = render("Example:\n\n```seal\nfunc main() { let x = \"<tag>\"; }\n```\n");
        assert!(html.contains("<div class=\"code-block\">"), "{html}");
        assert!(
            html.contains("<span class=\"tok-keyword\">func</span>"),
            "{html}"
        );
        assert!(
            html.contains("<span class=\"tok-string\">&quot;&lt;tag&gt;&quot;</span>"),
            "{html}"
        );
        assert!(!html.contains("<tag>"), "{html}");
    }

    #[test]
    fn headings_lists_quotes_and_rules_render() {
        let html = render("# Guide\n\n- one\n- two\n\n1. first\n2. second\n\n> quoted\n\n---");
        assert!(html.contains("<h2>Guide</h2>"), "{html}");
        assert!(html.contains("<ul><li>one</li><li>two</li></ul>"), "{html}");
        assert!(
            html.contains("<ol><li>first</li><li>second</li></ol>"),
            "{html}"
        );
        assert!(
            html.contains("<blockquote><p>quoted</p></blockquote>"),
            "{html}"
        );
        assert!(html.contains("<hr>"), "{html}");
    }

    #[test]
    fn unterminated_fence_renders_remaining_lines_safely() {
        let html = render("```seal\nlet x = 1;");
        assert!(
            html.contains("<span class=\"tok-number\">1</span>"),
            "{html}"
        );
    }
}
