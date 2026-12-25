//! The declaration half of the host boundary.
//!
//! A host operation is declared by the standard library, never by a package:
//!
//! ```seal
//! @host("token.len")
//! public func token_len(stream: usize) -> usize;
//! ```
//!
//! The declaration is the contract the compiler's handler table is checked
//! against, so the checks here are about the shape of the declaration (a body,
//! generic parameters, a repeated operation name) and about where it may appear
//! (the standard library's supermacro package and nowhere else). The signature
//! is lowered into [`crate::HostFunction`] so a call can be turned into a host
//! operation without re-reading the source.

use seal_ast::{ItemKind, ParamId};
use seal_attributes::AttributeKind;
use seal_def::DefId;
use seal_error_codes as codes;
use seal_span::Span;
use seal_symbol::Symbol;

use super::Lowering;

impl Lowering<'_> {
    /// Lowers every `@host` declaration collected by the item pass.
    ///
    /// The pass reports and skips an invalid declaration instead of registering
    /// it: an operation the compiler cannot dispatch is worse than no operation,
    /// because a call would reach the kernel and fail there, far from the line
    /// that caused it.
    pub(super) fn lower_host_declarations(&mut self) {
        let items = self.host_items.clone();
        let mut declared: Vec<(Symbol, Span)> = Vec::with_capacity(items.len());
        for (item, definition) in items {
            self.enter_unit(item.unit);
            let item_id = item.id;
            if self.hir.declared_signature(definition).is_some() {
                continue;
            }
            let host_op = self
                .item_attribute(self.current_unit, item_id, |kind| {
                    matches!(kind, AttributeKind::Host(_))
                })
                .map(|attribute| match attribute.kind {
                    AttributeKind::Host(op) => (op, attribute.span),
                    _ => unreachable!("the predicate selected a host attribute"),
                });
            let Some((op, op_span)) = host_op else {
                continue;
            };
            let item = self.ast.item(item_id).clone();
            let ItemKind::Func(declaration) = &item.kind else {
                continue;
            };
            let span = item.span;

            // The compiler supplies the implementation, so a written body would
            // never run. Reporting the body is the only honest answer.
            if let Some(body) = declaration.body {
                self.error(
                    codes::E2300,
                    self.ast.block(body).span,
                    "a host operation is declared without a body",
                )
                .help("end the declaration with `;` and let the compiler supply the implementation")
                .emit();
                continue;
            }
            if !declaration.generics.params.is_empty() {
                self.error(
                    codes::E2300,
                    declaration.generics.span,
                    "a host operation cannot declare generic parameters",
                )
                .help("write the concrete signature of the operation")
                .emit();
                continue;
            }
            // The operation set belongs to the compiler, so a package cannot add
            // to it. The check is by package, not by name or path.
            if !self.hir.package(self.current_package).stdlib {
                self.error(
                    codes::E2308,
                    op_span,
                    "`@host` is only accepted in the standard library",
                )
                .help(
                    "call the standard library's supermacro helpers; a package cannot declare a \
                     host operation",
                )
                .emit();
                continue;
            }
            if let Some((_, first)) = declared.iter().find(|(name, _)| *name == op) {
                self.error(
                    codes::E2001,
                    op_span,
                    format!(
                        "the host operation `{}` is declared twice",
                        self.interner.resolve(op)
                    ),
                )
                .secondary(*first, "the first declaration is here")
                .help("keep one declaration per operation; the handler table has one entry each")
                .emit();
                continue;
            }

            let params: Vec<ParamId> = declaration.params.clone();
            let ret = declaration.ret;
            let levels = self.push_generic_scope(definition);
            let params: Vec<seal_ty::TyId> = params
                .into_iter()
                .map(|param| self.lower_host_param(param, definition).ty)
                .collect();
            let ret = ret.map(|ty| self.lower_type(ty));
            self.pop_generic_scope(levels);

            declared.push((op, op_span));
            self.hir_mut().insert_host_function(
                definition,
                crate::HostFunction {
                    op,
                    op_span,
                    params,
                    ret,
                    span,
                },
            );
        }
    }

    /// Lowers one parameter of a host declaration into a typed parameter.
    ///
    /// Host operations are free functions, so there is no receiver to lower; the
    /// parameter definition exists so the IDE and the definition table describe
    /// the declaration exactly as they describe any other function.
    fn lower_host_param(&mut self, param: ParamId, function: DefId) -> crate::ParamData {
        let (name, name_span, ty, span) = {
            let param = self.ast.param(param);
            let binding = self.ast.simple_binding(param.pattern);
            (
                binding.map_or(seal_symbol::Symbol::EMPTY, |binding| binding.name),
                binding.map_or(param.span, |binding| binding.name_span),
                param.ty,
                param.span,
            )
        };
        let ty = self.lower_type(ty);
        let definition = self.define(seal_def::DefData::new(
            seal_def::DefKind::Param,
            name,
            name_span,
            span,
            Some(function),
            false,
        ));
        crate::ParamData {
            def: definition,
            ty,
            pattern: None,
        }
    }
}
