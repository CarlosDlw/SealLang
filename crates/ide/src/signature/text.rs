//! Text normalization shared by the two label renderers.
//!
//! A label is one line and its parameter ranges are byte ranges inside it, so
//! the same normalization runs before any offset is computed, whether the
//! label came from checked facts or from a declaration's source spelling.

/// Replaces line breaks and control characters with spaces and trims the ends.
///
/// Runs of whitespace collapse to one space, so a multi-line declaration keeps
/// its shape on one line.
pub(crate) fn single_line(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_control() || ch == '\u{2028}' || ch == '\u{2029}' {
            pending_space = !line.is_empty();
            continue;
        }
        if ch == ' ' {
            pending_space = !line.is_empty();
            continue;
        }
        if pending_space && !line.is_empty() {
            line.push(' ');
        }
        pending_space = false;
        line.push(ch);
    }
    line
}

/// Returns the last char boundary at or before `index`.
pub(crate) fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}
