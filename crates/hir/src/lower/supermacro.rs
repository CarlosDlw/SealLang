//! The definition contract of `@supermacro`.
//!
//! The registry owns the attribute grammar; this pass owns the declaration.
//! It runs while the attributes are validated, before item collection, and it
//! reads the function syntax directly: the contract is a shape (`E2300`) and a
//! signature (`E2301`), and both are decisions about the written declaration,
//! not about its lowered types.
//!
//! The checks run in the order the design fixes and stop at the first failure,
//! so one wrong declaration produces one diagnostic instead of a cascade.

use seal_ast::{Ast, FnDecl, Item, ItemKind, TypeId, TypeKind};
use seal_attributes::{Attribute, AttributeKind, MacroForm};
use seal_error_codes as codes;
use seal_span::Span;
use seal_symbol::Symbol;

use super::Lowering;

/// The modes a bang macro may return.
const BANG_MODES: &[&str] = &["Expr", "Item", "Items", "Stmt", "Ty", "Pat", "Tokens"];
/// The modes an attribute or derive macro may return.
const ITEM_MODES: &[&str] = &["Items"];

/// The last segment of a written type path, independent of qualification.
struct WrittenPath<'a> {
    /// The segment's declared name.
    name: Symbol,
    /// The segment's name span.
    name_span: Span,
    /// The segment's explicit type arguments, if any.
    args: Option<&'a seal_ast::GenericArgs>,
}

/// Returns the final segment of a path type, for both spellings.
///
/// `Outcome<Expr>` is one `TypeKind::Path`; `std::supermacro::Outcome<Expr>` is
/// a `TypeKind::PathMulti` whose final segment carries the arguments. The
/// contract is about the written shape, so it must not reject the qualified
/// spelling before the normal resolver sees it.
fn written_path<'a>(ast: &'a Ast, ty: TypeId) -> Option<WrittenPath<'a>> {
    match &ast.ty(ty).kind {
        TypeKind::Path(path) => Some(WrittenPath {
            name: path.name,
            name_span: path.name_span,
            args: path.args.as_ref(),
        }),
        TypeKind::PathMulti { args, segments, .. } => {
            let last = segments.last()?;
            Some(WrittenPath {
                name: last.name,
                name_span: last.name_span,
                args: last.args.as_ref().or(args.as_ref()),
            })
        }
        _ => None,
    }
}

impl Lowering<'_> {
    /// Checks the contract of a declaration that carries `@supermacro`.
    ///
    /// Returns whether the declaration is a valid macro. A definition that
    /// fails here still lowers as an ordinary function, so later phases never
    /// see a half-registered macro.
    pub(super) fn check_supermacro_contract(
        &mut self,
        ast: &Ast,
        item: &Item,
        attributes: &[Attribute],
    ) -> bool {
        let Some(form) = attributes
            .iter()
            .find_map(|attribute| match &attribute.kind {
                AttributeKind::Supermacro(spec) => Some(spec.form),
                _ => None,
            })
        else {
            return true;
        };
        let ItemKind::Func(declaration) = &item.kind else {
            // The attribute target check already reported `E2300`.
            return false;
        };
        if !self.check_shape(declaration) {
            return false;
        }
        self.check_signature(ast, declaration, form)
    }

    /// Checks the declaration shape: one parameter and no generics.
    fn check_shape(&mut self, declaration: &FnDecl) -> bool {
        if declaration.params.len() != 1 {
            self.error(
                codes::E2300,
                declaration.name_span,
                format!(
                    "a supermacro takes exactly one parameter, found {}",
                    declaration.params.len()
                ),
            )
            .help(
                "declare one parameter whose type implements `MacroInput`, for example \
                 `input: Invocation`",
            )
            .emit();
            return false;
        }
        if !declaration.generics.params.is_empty() {
            self.error(
                codes::E2300,
                declaration.generics.span,
                "a supermacro cannot declare generic parameters",
            )
            .help(
                "remove the type parameters; a macro is invoked with tokens, not with type \
                 arguments",
            )
            .emit();
            return false;
        }
        true
    }

    /// Checks the parameter type and the return type, in that order.
    fn check_signature(&mut self, ast: &Ast, declaration: &FnDecl, form: MacroForm) -> bool {
        if !self.check_parameter(ast, declaration, form) {
            return false;
        }
        self.check_return(ast, declaration, form)
    }

    /// Checks the single parameter against the declared form.
    fn check_parameter(&mut self, ast: &Ast, declaration: &FnDecl, form: MacroForm) -> bool {
        let parameter = ast.param(declaration.params[0]);
        let ty = ast.ty(parameter.ty);
        let path = written_path(ast, parameter.ty);
        match form {
            MacroForm::Bang => {
                if path.is_none() {
                    self.error(
                        codes::E2301,
                        ty.span,
                        "the parameter type of a supermacro must implement `MacroInput`",
                    )
                    .help(
                        "use a named type, such as `Invocation`, `TokenStream`, or a type that \
                         implements `Parse`",
                    )
                    .emit();
                    return false;
                }
                true
            }
            MacroForm::Attribute | MacroForm::Derive => {
                let expected = self.expected_input(form);
                let matches = path.is_some_and(|path| {
                    self.interner.resolve(path.name) == expected && path.args.is_none()
                });
                if !matches {
                    self.error(
                        codes::E2301,
                        ty.span,
                        format!("a `{}` macro takes `{expected}`", form.name()),
                    )
                    .help(
                        "change the parameter type to the input type of the declared form, or \
                         change `form = ...` to `bang`",
                    )
                    .emit();
                }
                matches
            }
        }
    }

    /// Checks that the return type is `Outcome<M>` for a mode the form produces.
    fn check_return(&mut self, ast: &Ast, declaration: &FnDecl, form: MacroForm) -> bool {
        let Some(ret) = declaration.ret else {
            self.error(
                codes::E2301,
                declaration.name_span,
                "a supermacro must return `Outcome<M>`; this declaration returns `()`",
            )
            .help("write the result type, for example `-> Outcome<Expr>`")
            .emit();
            return false;
        };
        let Some((mode, span)) = self.outcome_mode(ast, ret) else {
            self.error(
                codes::E2301,
                ast.ty(ret).span,
                "a supermacro must return `Outcome<M>` for a known mode",
            )
            .help(
                "write `Outcome<Expr>`, `Outcome<Item>`, `Outcome<Items>`, `Outcome<Stmt>`, \
                 `Outcome<Ty>`, `Outcome<Pat>`, or `Outcome<Tokens>`; the attribute and \
                 derive forms return `Outcome<Items>`",
            )
            .emit();
            return false;
        };
        let allowed = match form {
            MacroForm::Bang => BANG_MODES,
            MacroForm::Attribute | MacroForm::Derive => ITEM_MODES,
        };
        let mode_text = self.interner.resolve(mode);
        if !allowed.contains(&mode_text) {
            self.error(
                codes::E2301,
                span,
                format!("a `{}` macro cannot produce `{mode_text}`", form.name()),
            )
            .help(format!(
                "return one of {}",
                allowed
                    .iter()
                    .map(|mode| format!("`{mode}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
            .emit();
            return false;
        }
        true
    }

    /// Returns the announced input type of an attribute or derive form.
    fn expected_input(&self, form: MacroForm) -> &'static str {
        match form {
            MacroForm::Attribute => "AttributeInput",
            MacroForm::Derive => "DeriveInput",
            MacroForm::Bang => "MacroInput",
        }
    }

    /// Returns the mode name and span of an `Outcome<M>` type.
    ///
    /// The check is syntactic on purpose: the bound that proves `M` is a mode
    /// and that the parameter implements `MacroInput` is a type-checking
    /// question, so it stays in the type checker and this pass only rejects a
    /// declaration that cannot even name an `Outcome`.
    pub(super) fn outcome_mode(&self, ast: &Ast, ty: TypeId) -> Option<(Symbol, Span)> {
        let outcome = written_path(ast, ty)?;
        if self.interner.resolve(outcome.name) != "Outcome" {
            return None;
        }
        let args = outcome.args?;
        if !args.bindings.is_empty() {
            return None;
        }
        let [seal_ast::GenericArg::Type(mode)] = args.args.as_slice() else {
            return None;
        };
        let mode = written_path(ast, *mode)?;
        if mode.args.is_some() {
            return None;
        }
        Some((mode.name, mode.name_span))
    }
}
