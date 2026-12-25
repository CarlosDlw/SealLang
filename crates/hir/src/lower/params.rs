//! Parameter definitions shared by functions, trait methods, and closures.

use seal_def::{DefData, DefId, DefKind};
use seal_error_codes as codes;
use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};
use seal_ty::TyId;

use super::Lowering;
use crate::body::ParamData;

/// One plain parameter declaration to define and install in scope.
pub(super) struct PlainParam {
    pub(super) owner: DefId,
    pub(super) name: Symbol,
    pub(super) name_span: Span,
    pub(super) ctx: SyntaxContextId,
    pub(super) span: Span,
    pub(super) ty: TyId,
    pub(super) mutable: bool,
}

impl Lowering<'_> {
    /// Defines one plain parameter and installs it in the current scope.
    ///
    /// The type is already lowered: functions lower it from the declaration,
    /// and a closure without an annotation passes the error placeholder that
    /// type checking replaces with the expected signature. A plain `mut name`
    /// parameter keeps the `DefKind::Param` representation and carries its
    /// mutability on the definition.
    pub(super) fn define_param(&mut self, param: PlainParam) -> ParamData {
        let definition = self.define(DefData::new(
            DefKind::Param,
            param.name,
            param.name_span,
            param.span,
            Some(param.owner),
            param.mutable,
        ));

        if let Some(first) = self.scopes.current_in(param.name, param.ctx) {
            let first_span = self.hir.definitions().get(first).name_span;
            self.error(
                codes::E2001,
                param.name_span,
                format!(
                    "the parameter `{}` is declared twice",
                    self.interner.resolve(param.name)
                ),
            )
            .secondary(first_span, "first declared here")
            .help("rename one of the parameters")
            .emit();
        } else {
            self.scopes.insert_in(param.name, param.ctx, definition);
        }

        ParamData {
            def: definition,
            ty: param.ty,
            pattern: None,
        }
    }
}
