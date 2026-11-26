//! Attribute validation before item collection.
//!
//! Validation walks the full AST, including declarations that `cfg` will later
//! remove. A malformed, unknown, misplaced, or duplicate attribute must not
//! disappear just because a normal build does not lower the declaration.

use seal_ast::{Ast, FieldDeclId, ItemId, ItemKind, VariantDeclId, VariantFieldList};
use seal_attributes::{
    ArgumentError, AttributeError, AttributeKind, AttributeTarget, LowerContext, ValueKind,
};
use seal_error_codes as codes;

use super::Lowering;

impl Lowering<'_> {
    /// Validates every declaration's attributes and records the typed values.
    pub(super) fn lower_attributes(&mut self) {
        for index in 0..self.files.len() {
            self.enter_file(index);
            let ast = self.files[index].ast;
            for &item_id in ast.program().items() {
                if let Some(target) = top_level_target(ast, item_id) {
                    self.lower_item(ast, index, item_id, target);
                }
            }
        }
    }

    /// Returns whether the item carries a typed `@test` attribute.
    pub(super) fn has_test_attribute(&self, file: usize, item_id: ItemId) -> bool {
        self.item_attributes
            .get(&(file, item_id))
            .is_some_and(|attributes| {
                attributes
                    .iter()
                    .any(|attribute| attribute.kind == AttributeKind::Test)
            })
    }

    /// Attaches validated field attributes to `def`.
    pub(super) fn attach_field_attributes(&mut self, def: seal_def::DefId, id: FieldDeclId) {
        let Some(attributes) = self.field_attributes.get(&(self.current_file, id)).cloned() else {
            return;
        };
        self.hir.insert_attributes(def, attributes);
    }

    /// Attaches validated variant attributes to `def`.
    pub(super) fn attach_variant_attributes(&mut self, def: seal_def::DefId, id: VariantDeclId) {
        let Some(attributes) = self
            .variant_attributes
            .get(&(self.current_file, id))
            .cloned()
        else {
            return;
        };
        self.hir.insert_attributes(def, attributes);
    }

    fn lower_item(&mut self, ast: &Ast, file: usize, item_id: ItemId, target: AttributeTarget) {
        let item = ast.item(item_id);
        let attributes = item.attributes.clone();
        let modifiers = item.modifiers;
        let validation =
            seal_attributes::validate(&attributes, target, &LowerContext::new(self.interner));
        for error in validation.errors {
            self.report_attribute_error(&error);
        }
        let typed = validation.attributes;
        self.check_legacy_test_modifier(modifiers, &typed);
        if !typed.is_empty() {
            self.item_attributes.insert((file, item_id), typed);
        }

        let kind = item.kind.clone();
        match kind {
            ItemKind::Struct(declaration) => {
                for field in declaration.fields {
                    self.lower_field(ast, file, field);
                }
            }
            ItemKind::Union(declaration) => {
                for field in declaration.fields {
                    self.lower_field(ast, file, field);
                }
            }
            ItemKind::Enum(declaration) => {
                for variant in declaration.variants {
                    self.lower_variant(ast, file, variant);
                }
            }
            ItemKind::Impl(declaration) => {
                for function in declaration.functions {
                    self.lower_item(ast, file, function, AttributeTarget::ImplFunction);
                }
            }
            ItemKind::Trait(declaration) => {
                for method in declaration.methods {
                    self.lower_item(ast, file, method, AttributeTarget::TraitMethod);
                }
            }
            ItemKind::ExternBlock(declaration) => {
                for member in declaration.items {
                    let target = match &ast.item(member).kind {
                        ItemKind::ExternFunc(_) => AttributeTarget::ExternFunction,
                        ItemKind::ExternStatic(_) => AttributeTarget::ExternStatic,
                        _ => continue,
                    };
                    self.lower_item(ast, file, member, target);
                }
            }
            ItemKind::Module(_)
            | ItemKind::Use(_)
            | ItemKind::Func(_)
            | ItemKind::Const(_)
            | ItemKind::Static(_)
            | ItemKind::OpaqueType(_)
            | ItemKind::TypeAlias(_)
            | ItemKind::TraitMethod(_)
            | ItemKind::ExternFunc(_)
            | ItemKind::ExternStatic(_)
            | ItemKind::Error => {}
        }
    }

    fn lower_field(&mut self, ast: &Ast, file: usize, field_id: FieldDeclId) {
        let field = ast.field(field_id);
        let validation = seal_attributes::validate(
            &field.attributes,
            AttributeTarget::Field,
            &LowerContext::new(self.interner),
        );
        for error in validation.errors {
            self.report_attribute_error(&error);
        }
        if !validation.attributes.is_empty() {
            self.field_attributes
                .insert((file, field_id), validation.attributes);
        }
    }

    fn lower_variant(&mut self, ast: &Ast, file: usize, variant_id: VariantDeclId) {
        let variant = ast.variant(variant_id);
        let validation = seal_attributes::validate(
            &variant.attributes,
            AttributeTarget::Variant,
            &LowerContext::new(self.interner),
        );
        for error in validation.errors {
            self.report_attribute_error(&error);
        }
        if !validation.attributes.is_empty() {
            self.variant_attributes
                .insert((file, variant_id), validation.attributes);
        }
        if let VariantFieldList::Named(fields) = &variant.fields {
            for &field in fields {
                self.lower_field(ast, file, field);
            }
        }
    }

    /// Rejects the legacy `test`/`bench` modifiers next to a typed `@test`.
    ///
    /// The parser still models these modifiers as bits during this phase, so the
    /// duplicate and conflict diagnostics need to compare both representations.
    fn check_legacy_test_modifier(
        &mut self,
        modifiers: seal_ast::Modifiers,
        attributes: &[seal_attributes::Attribute],
    ) {
        let Some(attribute) = attributes
            .iter()
            .find(|attribute| attribute.kind == AttributeKind::Test)
        else {
            return;
        };
        if modifiers.is_test {
            let modifier_span = modifiers.test_span.unwrap_or(attribute.span);
            let (first, second) = if modifier_span.lo() < attribute.span.lo() {
                (modifier_span, attribute.span)
            } else {
                (attribute.span, modifier_span)
            };
            self.error(
                codes::E2122,
                second,
                "the `test` entry point is declared twice",
            )
            .secondary(first, "the first declaration is here")
            .help("keep one spelling: `@test` is canonical, `test func` is the compatibility alias")
            .emit();
        }
        if modifiers.is_bench {
            self.error(
                codes::E2123,
                attribute.span,
                "`@test` cannot be combined with `bench func`",
            )
            .help("keep the test attribute or the benchmark modifier, not both")
            .emit();
        }
    }

    fn report_attribute_error(&self, error: &AttributeError) {
        match error {
            AttributeError::Unknown { name, span } => {
                let known = seal_attributes::BUILTIN_ATTRIBUTES
                    .iter()
                    .map(|attribute| format!("`@{}`", attribute.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.error(
                    codes::E2119,
                    *span,
                    format!("unknown attribute `@{}`", self.interner.resolve(*name)),
                )
                .help(format!("known attributes are {known}"))
                .emit();
            }
            AttributeError::WrongTarget {
                name,
                target,
                allowed,
                span,
            } => {
                let allowed = allowed
                    .iter()
                    .map(|target| target_name(*target))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.error(
                    codes::E2120,
                    *span,
                    format!(
                        "`@{}` is not allowed on {}",
                        self.interner.resolve(*name),
                        target_name(*target)
                    ),
                )
                .help(format!("apply it to {allowed}"))
                .emit();
            }
            AttributeError::Duplicate {
                name,
                first,
                second,
            } => {
                self.error(
                    codes::E2122,
                    *second,
                    format!(
                        "the attribute `@{}` is written twice",
                        self.interner.resolve(*name)
                    ),
                )
                .secondary(*first, "the first occurrence is here")
                .help("remove the duplicate attribute")
                .emit();
            }
            AttributeError::InvalidArguments { name, span, detail } => {
                self.error(
                    codes::E2121,
                    *span,
                    format!(
                        "invalid arguments for `@{}`: {}",
                        self.interner.resolve(*name),
                        argument_message(detail, self.interner)
                    ),
                )
                .help("fix the attribute arguments")
                .emit();
            }
            AttributeError::Conflict {
                first,
                second,
                span,
            } => {
                self.error(
                    codes::E2123,
                    *span,
                    format!(
                        "`@{}` conflicts with `{}`",
                        self.interner.resolve(*first),
                        self.interner.resolve(*second)
                    ),
                )
                .help("keep only one of the conflicting annotations")
                .emit();
            }
        }
    }
}

fn top_level_target(ast: &Ast, item_id: ItemId) -> Option<AttributeTarget> {
    Some(match &ast.item(item_id).kind {
        ItemKind::Module(_) => AttributeTarget::Module,
        ItemKind::Use(_) => AttributeTarget::Import,
        ItemKind::Func(_) => AttributeTarget::FreeFunction,
        ItemKind::Const(_) => AttributeTarget::Const,
        ItemKind::Static(_) => AttributeTarget::Static,
        ItemKind::Struct(_) => AttributeTarget::Struct,
        ItemKind::Union(_) => AttributeTarget::Union,
        ItemKind::OpaqueType(_) => AttributeTarget::OpaqueType,
        ItemKind::TypeAlias(_) => AttributeTarget::TypeAlias,
        ItemKind::Enum(_) => AttributeTarget::Enum,
        ItemKind::Impl(_) => AttributeTarget::Impl,
        ItemKind::Trait(_) => AttributeTarget::Trait,
        ItemKind::TraitMethod(_) => AttributeTarget::TraitMethod,
        ItemKind::ExternBlock(_) => AttributeTarget::ExternBlock,
        ItemKind::ExternFunc(_) => AttributeTarget::ExternFunction,
        ItemKind::ExternStatic(_) => AttributeTarget::ExternStatic,
        ItemKind::Error => return None,
    })
}

fn target_name(target: AttributeTarget) -> &'static str {
    match target {
        AttributeTarget::Module => "a module declaration",
        AttributeTarget::Import => "an import",
        AttributeTarget::FreeFunction => "a free function",
        AttributeTarget::ImplFunction => "an impl function",
        AttributeTarget::TraitMethod => "a trait method",
        AttributeTarget::Struct => "a struct",
        AttributeTarget::Union => "a union",
        AttributeTarget::Enum => "an enum",
        AttributeTarget::Variant => "an enum variant",
        AttributeTarget::Field => "a field",
        AttributeTarget::Trait => "a trait",
        AttributeTarget::Impl => "an impl block",
        AttributeTarget::Const => "a constant",
        AttributeTarget::Static => "a static",
        AttributeTarget::TypeAlias => "a type alias",
        AttributeTarget::OpaqueType => "an opaque type",
        AttributeTarget::ExternBlock => "an extern block",
        AttributeTarget::ExternFunction => "an extern function",
        AttributeTarget::ExternStatic => "an extern static",
    }
}

fn argument_message(error: &ArgumentError, interner: &seal_symbol::Interner) -> String {
    match error {
        ArgumentError::UnexpectedArguments { expected, found } => {
            format!("expected {expected} argument(s), found {found}")
        }
        ArgumentError::UnexpectedNamedArgument { name } => {
            format!(
                "the named argument `{}` is not allowed",
                interner.resolve(*name)
            )
        }
        ArgumentError::UnexpectedPositionalArgument => {
            "a positional argument is not allowed here".to_owned()
        }
        ArgumentError::UnknownNamedArgument { name } => {
            format!(
                "the named argument `{}` is not recognized",
                interner.resolve(*name)
            )
        }
        ArgumentError::DuplicateNamedArgument { name } => {
            format!(
                "the named argument `{}` is written twice",
                interner.resolve(*name)
            )
        }
        ArgumentError::MissingNamedArgument { name } => {
            format!("the named argument `{name}` is required")
        }
        ArgumentError::WrongValueKind { expected, found } => {
            format!("expected {}, found {found}", value_kind_name(*expected))
        }
    }
}

fn value_kind_name(kind: ValueKind) -> &'static str {
    match kind {
        ValueKind::String => "a string",
        ValueKind::Integer => "an integer",
        ValueKind::Boolean => "a boolean",
        ValueKind::Path => "a path",
    }
}
