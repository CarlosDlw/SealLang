//! Rendering attached documentation comments.
//!
//! The parser records the source range of the doc comments attached to a
//! declaration, field, variant, or module. This module turns that range into
//! plain text. It is shared by the compiler driver and the editor so both show
//! exactly the same documentation.
//!
//! Line comments become individual lines. Block comments keep their content and
//! lose the conventional leading `*` margin. The result has no leading or
//! trailing blank lines and preserves internal paragraph breaks.

use seal_span::Span;

/// Returns the documentation text attached to `span`, when the span is valid.
///
/// `span` is a byte range into `text`. An out-of-bounds, reversed, or non-UTF-8
/// boundary returns `None` instead of panicking; an empty span has no docs.
pub fn render(text: &str, span: Span) -> Option<String> {
    let raw = text.get(span.lo().to_usize()..span.hi().to_usize())?;
    if !is_documentation(raw) {
        return None;
    }
    let mut lines = strip_comments(raw);
    while lines.first().is_some_and(|line| line.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

fn is_documentation(text: &str) -> bool {
    let Some(first) = text.lines().find(|line| !line.trim().is_empty()) else {
        return false;
    };
    let first = first.trim_start();
    first.starts_with("///")
        || first.starts_with("//!")
        || first.starts_with("/**")
        || first.starts_with("/*!")
}

fn strip_comments(text: &str) -> Vec<String> {
    let mut output = Vec::new();
    let mut block: Option<&str> = None;
    for raw in text.lines() {
        let line = raw.trim_start();
        if let Some(closing) = block {
            let (content, ended) = match line.find(closing) {
                Some(index) => (&line[..index], true),
                None => (line, false),
            };
            output.push(block_line(content));
            if ended {
                block = None;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("///") {
            output.push(strip_one_leading_space(rest).to_owned());
        } else if let Some(rest) = line.strip_prefix("//!") {
            output.push(strip_one_leading_space(rest).to_owned());
        } else if let Some(rest) = line.strip_prefix("/**") {
            if let Some(index) = rest.find("*/") {
                output.push(block_line(&rest[..index]));
            } else {
                output.push(block_line(rest));
                block = Some("*/");
            }
        } else if let Some(rest) = line.strip_prefix("/*!") {
            if let Some(index) = rest.find("*/") {
                output.push(block_line(&rest[..index]));
            } else {
                output.push(block_line(rest));
                block = Some("*/");
            }
        } else {
            output.push(raw.to_owned());
        }
    }
    output
}

fn block_line(line: &str) -> String {
    let line = line.trim_start();
    let line = line.strip_prefix('*').unwrap_or(line);
    strip_one_leading_space(line).trim_end().to_owned()
}

fn strip_one_leading_space(text: &str) -> &str {
    text.strip_prefix(' ').unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use seal_span::{FileName, SourceMap, Span};

    use super::*;

    fn source(text: &str) -> (SourceMap, seal_span::FileId) {
        let map = SourceMap::new();
        let id = map
            .add_file(FileName::virtual_name("docs"), text.to_owned())
            .expect("the test file registers");
        (map, id)
    }

    fn full(map: &SourceMap, id: seal_span::FileId) -> Span {
        map.file(id).expect("the test file exists").full_span()
    }

    #[test]
    fn line_comments_become_plain_text() {
        let text = "/// A point.\n///\n/// It has two fields.";
        let (map, id) = source(text);
        assert_eq!(
            render(text, full(&map, id)),
            Some("A point.\n\nIt has two fields.".to_owned())
        );
    }

    #[test]
    fn block_comments_lose_the_margin() {
        let text = "/**\n * A point.\n *\n * It has two fields.\n */";
        let (map, id) = source(text);
        assert_eq!(
            render(text, full(&map, id)),
            Some("A point.\n\nIt has two fields.".to_owned())
        );
    }

    #[test]
    fn inner_docs_and_code_fences_are_preserved() {
        let text = "//! Module docs.\n//!\n//! ```seal\n//! func main() {}\n//! ```";
        let (map, id) = source(text);
        assert_eq!(
            render(text, full(&map, id)),
            Some("Module docs.\n\n```seal\nfunc main() {}\n```".to_owned())
        );
    }

    #[test]
    fn a_plain_comment_is_not_documentation() {
        let text = "// not docs\n";
        let (map, id) = source(text);
        assert_eq!(render(text, full(&map, id)), None);
    }

    #[test]
    fn inner_block_docs_and_lists_keep_their_indentation() {
        let text = "/*!\n * Heading\n *\n * - first\n *   - nested\n */";
        let (map, id) = source(text);
        assert_eq!(
            render(text, full(&map, id)),
            Some("Heading\n\n- first\n  - nested".to_owned())
        );
    }

    #[test]
    fn empty_and_empty_spans_return_none() {
        let text = "/// docs";
        let (map, id) = source(text);
        let file = map.file(id).expect("the test file exists");
        assert_eq!(render(text, file.empty_span()), None);
        assert_eq!(render("", file.full_span()), None);
    }

    #[test]
    fn crlf_is_normalized() {
        let text = "/// first\r\n/// second\r\n";
        let (map, id) = source(text);
        assert_eq!(
            render(text, full(&map, id)),
            Some("first\nsecond".to_owned())
        );
    }
}
