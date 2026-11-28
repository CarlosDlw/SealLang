//! Identifier templates.
//!
//! An identifier template builds one name from fixed text and `ident` holes:
//! `` get_$field `` produces `get_width` when `$field` is `width`. The template
//! is validated at definition time, so an expansion never produces a name the
//! parser would reject.
//!
//! Only `ident` captures can fill a hole: a literal or an expression cannot be
//! concatenated into a name. The fixed text must be identifier text, and a
//! template with no holes is rejected when it spells a keyword.

use seal_span::Span;
use seal_symbol::{Interner, Symbol};
use seal_unicode::{is_ident_continue, is_ident_start};

use crate::error::ExpandError;

/// One piece of an identifier template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentPart {
    /// Fixed text, copied verbatim.
    Text(String),
    /// An `ident` capture spliced into the name.
    Hole {
        /// The capture name.
        name: Symbol,
        /// The `$` position, for diagnostics.
        span: Span,
    },
}

/// A parsed identifier template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentTemplate {
    parts: Vec<IdentPart>,
}

impl IdentTemplate {
    /// Returns the template's parts in order.
    pub fn parts(&self) -> &[IdentPart] {
        &self.parts
    }

    /// Returns the capture names the template uses.
    pub fn holes(&self) -> impl Iterator<Item = (Symbol, Span)> + '_ {
        self.parts.iter().filter_map(|part| match part {
            IdentPart::Hole { name, span } => Some((*name, *span)),
            IdentPart::Text(_) => None,
        })
    }

    /// Returns `true` when the template has no holes.
    pub fn is_fixed(&self) -> bool {
        !self.parts.iter().any(IdentPart::is_hole)
    }

    /// Renders the template, calling `resolve` for every hole.
    ///
    /// `resolve` returns the single identifier token the capture matched. A hole
    /// whose value is missing or not an identifier returns `None`; the caller
    /// reports that as an internal invariant failure, because validation and
    /// matching guarantee a value.
    pub fn render(
        &self,
        mut resolve: impl FnMut(Symbol, Span) -> Option<String>,
    ) -> Option<String> {
        let mut text = String::new();
        for part in &self.parts {
            match part {
                IdentPart::Text(fixed) => text.push_str(fixed),
                IdentPart::Hole { name, span } => text.push_str(&resolve(*name, *span)?),
            }
        }
        Some(text)
    }
}

impl IdentPart {
    /// Returns `true` for a hole.
    pub fn is_hole(&self) -> bool {
        matches!(self, Self::Hole { .. })
    }
}

/// Parses the inner text of a backtick token.
pub(crate) fn parse_template(
    text: &str,
    span: Span,
    interner: &Interner,
) -> Result<IdentTemplate, ExpandError> {
    let mut parts: Vec<IdentPart> = Vec::new();
    let mut fixed = String::new();
    let mut characters = text.char_indices().peekable();
    while let Some((index, character)) = characters.next() {
        if character != '$' {
            fixed.push(character);
            continue;
        }
        let start = index;
        let mut name = String::new();
        while let Some((_, next)) = characters.peek() {
            if is_ident_continue(*next) {
                name.push(*next);
                characters.next();
            } else {
                break;
            }
        }
        if name.is_empty() {
            return Err(ExpandError::IdentTemplate {
                span,
                message: "a `$` in an identifier template must be followed by a capture name"
                    .to_owned(),
            });
        }
        if !fixed.is_empty() {
            parts.push(IdentPart::Text(std::mem::take(&mut fixed)));
        }
        // The span of a hole inside the template is approximate: the token's
        // span covers the whole template, which is what a diagnostic needs.
        let _ = start;
        parts.push(IdentPart::Hole {
            name: interner.intern(&name),
            span,
        });
    }
    if !fixed.is_empty() {
        parts.push(IdentPart::Text(fixed));
    }
    let template = IdentTemplate { parts };
    validate_shape(&template, span, interner)?;
    Ok(template)
}

/// Returns the template's spelling with its holes written as `$name`.
///
/// The diagnostic quotes this, so the user sees the name the template is meant to
/// produce instead of only the character that broke it.
fn describe(template: &IdentTemplate, interner: &Interner) -> String {
    let mut text = String::new();
    for part in &template.parts {
        match part {
            IdentPart::Text(fixed) => text.push_str(fixed),
            IdentPart::Hole { name, .. } => {
                text.push('$');
                text.push_str(interner.resolve(*name));
            }
        }
    }
    text
}

/// Validates that the template can produce one identifier.
fn validate_shape(
    template: &IdentTemplate,
    span: Span,
    interner: &Interner,
) -> Result<(), ExpandError> {
    let described = describe(template, interner);
    let first_text = match template.parts.first() {
        Some(IdentPart::Text(text)) => Some(text.as_str()),
        Some(IdentPart::Hole { .. }) => None,
        None => {
            return Err(ExpandError::IdentTemplate {
                span,
                message: "an identifier template cannot be empty".to_owned(),
            });
        }
    };
    if let Some(text) = first_text
        && let Some(first) = text.chars().next()
        && !is_ident_start(first)
    {
        return Err(ExpandError::IdentTemplate {
            span,
            message: format!(
                "`{described}` is not an identifier: a name cannot start with `{}`",
                first.escape_debug()
            ),
        });
    }
    for part in &template.parts {
        if let IdentPart::Text(text) = part {
            for character in text.chars() {
                if !is_ident_continue(character) {
                    return Err(ExpandError::IdentTemplate {
                        span,
                        message: format!(
                            "`{described}` is not an identifier: `{}` cannot appear in an \
                             identifier",
                            character.escape_debug()
                        ),
                    });
                }
            }
        }
    }
    if template.is_fixed() {
        let mut text = String::new();
        for part in &template.parts {
            if let IdentPart::Text(fixed) = part {
                text.push_str(fixed);
            }
        }
        if text.is_empty() {
            return Err(ExpandError::IdentTemplate {
                span,
                message: "an identifier template cannot be empty".to_owned(),
            });
        }
        if seal_lexer::keyword_token(&text).is_some() {
            return Err(ExpandError::IdentTemplate {
                span,
                message: format!("`{text}` is a keyword, not an identifier"),
            });
        }
    }
    Ok(())
}
