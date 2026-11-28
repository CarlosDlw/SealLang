//! Macro resolution and expansion.
//!
//! A macro is an item in its own namespace: `macro name -> kind { rules }`
//! declares it, and `name!(...)` calls it. Resolution follows the ordinary path
//! rules with the macro namespace, and a call expands before lowering sees it:
//! the expansion engine produces tokens, the parser turns them into a fragment,
//! and lowering lowers that fragment in place.
//!
//! This module owns the shared pieces: rendering a call path for diagnostics and
//! the unresolved-call error.

use seal_ast::MacroPath;
use seal_span::Span;

use seal_error_codes::ErrorCode;

use super::Lowering;

/// The code for a macro path that names no macro in scope.
pub(super) const UNKNOWN_MACRO: ErrorCode = seal_error_codes::E2220;

impl Lowering<'_> {
    /// Reports that a macro call names no macro.
    ///
    /// The message spells the path as written, including a leading `::`, so the
    /// call site is identifiable without the source. The helper exists so every
    /// position (expression, type, pattern) reports one wording.
    pub(super) fn report_unresolved_macro(&mut self, span: Span, path: &MacroPath) {
        let spelling = self.render_macro_path(path);
        self.error(UNKNOWN_MACRO, span, format!("unknown macro `{spelling}`"))
            .help("declare it with `macro name -> expr { ... }` or import it with `use`")
            .emit();
    }

    /// Renders a macro path as written.
    pub(super) fn render_macro_path(&self, path: &MacroPath) -> String {
        let mut text = String::new();
        for (index, segment) in path.iter().enumerate() {
            if index > 0 {
                text.push_str("::");
            }
            text.push_str(self.interner.resolve(segment.name));
        }
        text
    }
}
