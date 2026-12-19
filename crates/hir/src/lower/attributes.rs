//! Attribute validation before item collection.
//!
//! Validation walks the full AST, including declarations that `cfg` will later
//! remove. A malformed, unknown, misplaced, or duplicate attribute must not
//! disappear just because a normal build does not lower the declaration.

use seal_ast::{Ast, FieldDeclId, ItemId, ItemKind, VariantDeclId, VariantFieldList};
use seal_attributes::{
    ArgumentError, Attribute, AttributeError, AttributeKind, AttributeTarget, LowerContext,
    ValueKind, ValueProblem,
};
use seal_error_codes as codes;

use super::Lowering;

impl Lowering<'_> {
    /// Validates every declaration's attributes and records the typed values.
    pub(super) fn lower_attributes(&mut self) {
        for unit in 0..self.files.len() {
            self.lower_unit_attributes(unit);
        }
    }

    /// Validates the attributes of one unit's declarations.
    ///
    /// Item expansion calls this for the unit it appended, before filtering the
    /// unit's items by `cfg`, so a generated `@test` or `@cfg` is honored
    /// exactly like a source one.
    pub(super) fn lower_unit_attributes(&mut self, unit: usize) {
        self.enter_unit(unit);
        let ast = self.files[unit].ast.clone();
        for &item_id in ast.program().items() {
            if let Some(target) = top_level_target(&ast, item_id) {
                self.lower_item(&ast, unit, item_id, target);
            }
        }
    }

    /// Returns whether the item carries a typed `@test` attribute.
    pub(super) fn has_test_attribute(&self, file: usize, item_id: ItemId) -> bool {
        self.has_item_attribute(file, item_id, |kind| matches!(kind, AttributeKind::Test))
    }

    /// Returns whether the item carries a typed `@bench` attribute.
    pub(super) fn has_bench_attribute(&self, file: usize, item_id: ItemId) -> bool {
        self.has_item_attribute(file, item_id, |kind| matches!(kind, AttributeKind::Bench))
    }

    /// Returns the typed configuration condition on an item.
    pub(super) fn typed_cfg(&self, unit: usize, item_id: ItemId) -> Option<seal_ast::CfgExprId> {
        self.item_attributes
            .get(&(unit, item_id))?
            .iter()
            .find_map(|attribute| match attribute.kind {
                AttributeKind::Cfg(condition) => Some(condition),
                _ => None,
            })
    }

    /// Returns the declared deprecation for a field, including `@deprecated`.
    pub(super) fn field_deprecation(&self, field: FieldDeclId) -> Option<seal_def::Deprecation> {
        self.field_attributes
            .get(&(self.current_unit, field))
            .and_then(|attributes| {
                attributes
                    .iter()
                    .find_map(|attribute| match attribute.kind {
                        AttributeKind::Deprecated(deprecation) => Some(deprecation),
                        _ => None,
                    })
            })
            .or(self.ast.field(field).deprecated)
    }

    /// Returns the declared deprecation for a variant, including `@deprecated`.
    pub(super) fn variant_deprecation(
        &self,
        variant: VariantDeclId,
    ) -> Option<seal_def::Deprecation> {
        self.variant_attributes
            .get(&(self.current_unit, variant))
            .and_then(|attributes| {
                attributes
                    .iter()
                    .find_map(|attribute| match attribute.kind {
                        AttributeKind::Deprecated(deprecation) => Some(deprecation),
                        _ => None,
                    })
            })
            .or(self.ast.variant(variant).deprecated)
    }

    /// Returns the first typed attribute of `item_id` matching `predicate`.
    pub(super) fn item_attribute(
        &self,
        unit: usize,
        item_id: ItemId,
        predicate: impl Fn(&AttributeKind) -> bool,
    ) -> Option<&Attribute> {
        self.item_attributes
            .get(&(unit, item_id))?
            .iter()
            .find(|attribute| predicate(&attribute.kind))
    }

    /// Returns the span of the first typed attribute matching `predicate`.
    pub(super) fn item_attribute_span(
        &self,
        unit: usize,
        item_id: ItemId,
        predicate: impl Fn(&AttributeKind) -> bool,
    ) -> Option<seal_span::Span> {
        self.item_attributes
            .get(&(unit, item_id))?
            .iter()
            .find(|attribute| predicate(&attribute.kind))
            .map(|attribute| attribute.span)
    }

    fn has_item_attribute(
        &self,
        unit: usize,
        item_id: ItemId,
        predicate: impl Fn(&AttributeKind) -> bool,
    ) -> bool {
        self.item_attributes
            .get(&(unit, item_id))
            .is_some_and(|attributes| {
                attributes
                    .iter()
                    .any(|attribute| predicate(&attribute.kind))
            })
    }

    /// Attaches validated field attributes to `def`.
    pub(super) fn attach_field_attributes(&mut self, def: seal_def::DefId, id: FieldDeclId) {
        let Some(attributes) = self.field_attributes.get(&(self.current_unit, id)).cloned() else {
            return;
        };
        self.hir_mut().insert_attributes(def, attributes);
    }

    /// Attaches validated variant attributes to `def`.
    pub(super) fn attach_variant_attributes(&mut self, def: seal_def::DefId, id: VariantDeclId) {
        let Some(attributes) = self
            .variant_attributes
            .get(&(self.current_unit, id))
            .cloned()
        else {
            return;
        };
        self.hir_mut().insert_attributes(def, attributes);
    }

    fn lower_item(&mut self, ast: &Ast, unit: usize, item_id: ItemId, target: AttributeTarget) {
        let item = ast.item(item_id);
        let attributes = item.attributes.clone();
        let modifiers = item.modifiers;
        let validation =
            seal_attributes::validate(&attributes, target, &LowerContext::new(&self.interner));
        for error in validation.errors {
            self.record_attribute_error(error, target, Some(item_id));
        }
        let typed = validation.attributes;
        // A derive group is work for the item pass even when no attribute is
        // unknown: the group runs after the custom attribute, on the item it
        // leaves behind.
        if typed
            .iter()
            .any(|attribute| matches!(attribute.kind, AttributeKind::Derive(_)))
        {
            self.has_attribute_candidates = true;
        }
        let legacy_deprecated = match &item.kind {
            ItemKind::TraitMethod(declaration) => declaration.deprecated,
            _ => modifiers.deprecated,
        };
        let unsafe_function = match &item.kind {
            ItemKind::Func(declaration) => declaration.is_unsafe,
            _ => false,
        };
        self.check_attribute_conflicts(modifiers, legacy_deprecated, unsafe_function, &typed);
        // A rejected contract leaves an ordinary function behind, so the item is
        // recorded here: item collection reads the record when it decides
        // whether the declaration is a macro definition.
        if !self.check_supermacro_contract(ast, item, &typed) {
            self.invalid_supermacro_items.insert((unit, item_id));
        }
        if !typed.is_empty() {
            self.item_attributes.insert((unit, item_id), typed);
        }

        let kind = item.kind.clone();
        match kind {
            ItemKind::Struct(declaration) => {
                for field in declaration.fields {
                    self.lower_field(ast, unit, field);
                }
            }
            ItemKind::Union(declaration) => {
                for field in declaration.fields {
                    self.lower_field(ast, unit, field);
                }
            }
            ItemKind::Enum(declaration) => {
                for variant in declaration.variants {
                    self.lower_variant(ast, unit, variant);
                }
            }
            ItemKind::Impl(declaration) => {
                for function in declaration.functions {
                    self.lower_item(ast, unit, function, AttributeTarget::ImplFunction);
                }
                for assoc in declaration.assoc_types {
                    self.lower_item(ast, unit, assoc, AttributeTarget::AssociatedType);
                }
                for assoc in declaration.assoc_consts {
                    self.lower_item(ast, unit, assoc, AttributeTarget::AssociatedConst);
                }
            }
            ItemKind::Trait(declaration) => {
                for method in declaration.methods {
                    self.lower_item(ast, unit, method, AttributeTarget::TraitMethod);
                }
                for assoc in declaration.assoc_types {
                    self.lower_item(ast, unit, assoc, AttributeTarget::AssociatedType);
                }
                for assoc in declaration.assoc_consts {
                    self.lower_item(ast, unit, assoc, AttributeTarget::AssociatedConst);
                }
            }
            ItemKind::Macro(_) | ItemKind::MacroCall(_) => {}
            ItemKind::ExternBlock(declaration) => {
                for member in declaration.items {
                    let target = match &ast.item(member).kind {
                        ItemKind::ExternFunc(_) | ItemKind::ExternStatic(_) => {
                            AttributeTarget::ExternBlockMember
                        }
                        _ => continue,
                    };
                    self.lower_item(ast, unit, member, target);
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
            | ItemKind::AssocTypeDecl(_)
            | ItemKind::AssocConst(_)
            | ItemKind::ExternFunc(_)
            | ItemKind::ExternStatic(_)
            | ItemKind::Error => {}
        }
    }

    /// Defers an unknown attribute to the attribute pass and reports the rest.
    ///
    /// Only an unknown name can become a macro: a built-in with the wrong
    /// target or arguments is already a final diagnostic. The pending record is
    /// reported as `E2119` when no macro claims it.
    fn record_attribute_error(
        &mut self,
        error: AttributeError,
        target: AttributeTarget,
        item: Option<ItemId>,
    ) {
        match error {
            AttributeError::Unknown { name, span } => {
                self.pending_attributes.push(super::PendingAttribute {
                    unit: self.current_unit,
                    item,
                    name,
                    span,
                    target,
                });
                self.has_attribute_candidates = true;
            }
            error => self.report_attribute_error(&error),
        }
    }

    fn lower_field(&mut self, ast: &Ast, unit: usize, field_id: FieldDeclId) {
        let field = ast.field(field_id);
        let validation = seal_attributes::validate(
            &field.attributes,
            AttributeTarget::Field,
            &LowerContext::new(&self.interner),
        );
        for error in validation.errors {
            self.record_attribute_error(error, AttributeTarget::Field, None);
        }
        self.check_legacy_deprecation_conflict(field.deprecated, &validation.attributes);
        if !validation.attributes.is_empty() {
            self.field_attributes
                .insert((unit, field_id), validation.attributes);
        }
    }

    fn lower_variant(&mut self, ast: &Ast, unit: usize, variant_id: VariantDeclId) {
        let variant = ast.variant(variant_id);
        let validation = seal_attributes::validate(
            &variant.attributes,
            AttributeTarget::Variant,
            &LowerContext::new(&self.interner),
        );
        for error in validation.errors {
            self.record_attribute_error(error, AttributeTarget::Variant, None);
        }
        self.check_legacy_deprecation_conflict(variant.deprecated, &validation.attributes);
        if !validation.attributes.is_empty() {
            self.variant_attributes
                .insert((unit, variant_id), validation.attributes);
        }
        if let VariantFieldList::Named(fields) = &variant.fields {
            for &field in fields {
                self.lower_field(ast, unit, field);
            }
        }
    }

    /// Rejects attribute/modifier and attribute/attribute conflicts.
    ///
    /// Attribute validation owns duplicate names. This pass owns the
    /// cross-representation rules because the legacy `bench`, `cfg`, and
    /// `deprecated` modifiers are not attributes in the AST.
    fn check_attribute_conflicts(
        &mut self,
        modifiers: seal_ast::Modifiers,
        legacy_deprecated: Option<seal_def::Deprecation>,
        unsafe_function: bool,
        attributes: &[seal_attributes::Attribute],
    ) {
        let test = attributes
            .iter()
            .find(|attribute| attribute.kind == AttributeKind::Test);
        let bench = attributes
            .iter()
            .find(|attribute| attribute.kind == AttributeKind::Bench);
        let cfg = attributes
            .iter()
            .find(|attribute| matches!(attribute.kind, AttributeKind::Cfg(_)));
        let deprecated = attributes
            .iter()
            .find(|attribute| matches!(attribute.kind, AttributeKind::Deprecated(_)));
        let track_caller = attributes
            .iter()
            .find(|attribute| attribute.kind == AttributeKind::TrackCaller);

        if let Some(definition) = attributes
            .iter()
            .find(|attribute| matches!(attribute.kind, AttributeKind::Supermacro(_)))
        {
            for (other, name) in [
                (test, "@test"),
                (bench, "@bench"),
                (track_caller, "@track_caller"),
            ] {
                if let Some(other) = other {
                    self.error(
                        codes::E2120,
                        other.span,
                        format!("`{name}` cannot be combined with `@supermacro`"),
                    )
                    .help("a macro has no run-time behavior for the attribute to describe")
                    .emit();
                }
            }
            if unsafe_function {
                self.error(
                    codes::E2120,
                    definition.span,
                    "a macro definition cannot be `unsafe`",
                )
                .help(
                    "remove `unsafe`; a macro runs in the compiler's sandbox, not in your process",
                )
                .emit();
            }
        }

        if let Some(attribute) = track_caller {
            if test.is_some() {
                self.error(
                    codes::E2123,
                    attribute.span,
                    "`@track_caller` cannot be combined with `@test`",
                )
                .help("a test entry point has no caller location; keep one of the two attributes")
                .emit();
            }
            if bench.is_some() || modifiers.is_bench {
                self.error(
                    codes::E2123,
                    attribute.span,
                    "`@track_caller` cannot be combined with a benchmark entry point",
                )
                .help("a benchmark entry point has no caller location; keep one of the two")
                .emit();
            }
        }

        if modifiers.is_bench {
            if let Some(attribute) = test {
                self.error(
                    codes::E2123,
                    attribute.span,
                    "`@test` cannot be combined with `bench func`",
                )
                .help("keep the test attribute or the benchmark modifier, not both")
                .emit();
            }
            if let Some(attribute) = bench {
                self.error(
                    codes::E2122,
                    attribute.span,
                    "`@bench` and `bench func` are the same attribute written twice",
                )
                .help("keep one benchmark spelling")
                .emit();
            }
        }
        if test.is_some() {
            if let Some(attribute) = bench {
                self.error(
                    codes::E2123,
                    attribute.span,
                    "`@bench` cannot be combined with `@test`",
                )
                .help("keep the test attribute or the benchmark attribute, not both")
                .emit();
            }
        }
        if modifiers.cfg.is_some() {
            if let Some(attribute) = cfg {
                self.error(
                    codes::E2122,
                    attribute.span,
                    "`@cfg` and `cfg(...)` are the same attribute written twice",
                )
                .help("keep one configuration condition")
                .emit();
            }
        }
        if legacy_deprecated.is_some() {
            if let Some(attribute) = deprecated {
                self.error(
                    codes::E2122,
                    attribute.span,
                    "`@deprecated` and `deprecated(...)` are the same attribute written twice",
                )
                .help("keep one deprecation declaration")
                .emit();
            }
        }
    }

    /// Rejects `@deprecated` next to the legacy modifier on a field or variant.
    fn check_legacy_deprecation_conflict(
        &mut self,
        legacy: Option<seal_def::Deprecation>,
        attributes: &[seal_attributes::Attribute],
    ) {
        if legacy.is_none() {
            return;
        }
        if let Some(attribute) = attributes
            .iter()
            .find(|attribute| matches!(attribute.kind, AttributeKind::Deprecated(_)))
        {
            self.error(
                codes::E2122,
                attribute.span,
                "`@deprecated` and `deprecated(...)` are the same attribute written twice",
            )
            .help("keep one deprecation declaration")
            .emit();
        }
    }

    /// Reports an unknown attribute that no macro claimed.
    pub(super) fn report_unknown_attribute(
        &self,
        name: seal_symbol::Symbol,
        span: seal_span::Span,
    ) {
        let known = seal_attributes::BUILTIN_ATTRIBUTES
            .iter()
            .map(|attribute| format!("`@{}`", attribute.name))
            .collect::<Vec<_>>()
            .join(", ");
        self.error(
            codes::E2119,
            span,
            format!("unknown attribute `@{}`", self.interner.resolve(name)),
        )
        .help(format!("known attributes are {known}"))
        .emit();
    }

    fn report_attribute_error(&self, error: &AttributeError) {
        match error {
            AttributeError::Unknown { name, span } => {
                self.report_unknown_attribute(*name, *span);
            }
            AttributeError::WrongTarget {
                name,
                target,
                allowed,
                span,
            } => match self.interner.resolve(*name) {
                "supermacro" | "host" => {
                    self.error(
                        codes::E2300,
                        *span,
                        format!(
                            "`@{}` must be declared on a free function, not on {}",
                            self.interner.resolve(*name),
                            target_name(*target)
                        ),
                    )
                    .help("move the attribute to a `func` declaration at file scope")
                    .emit();
                }
                "derive" => {
                    self.error(
                        codes::E2317,
                        *span,
                        format!(
                            "`@derive` applies to a struct, union, or enum, not to {}",
                            target_name(*target)
                        ),
                    )
                    .help(
                        "write `@derive(...)` on the declaration whose generated code you \
                             want",
                    )
                    .emit();
                }
                _ => {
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
            },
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
                let written = self.interner.resolve(*name);
                let message = argument_message(detail, &self.interner);
                if matches!(written, "supermacro" | "host" | "derive") {
                    // A structured attribute points at the argument that is
                    // wrong, so the diagnostic carries its span, not the
                    // whole attribute's.
                    self.error(
                        codes::E2302,
                        detail.span().unwrap_or(*span),
                        format!("invalid `@{written}` argument: {message}"),
                    )
                    .help(argument_help(detail))
                    .emit();
                } else {
                    self.error(
                        codes::E2121,
                        *span,
                        format!("invalid arguments for `@{written}`: {message}"),
                    )
                    .help("fix the attribute arguments")
                    .emit();
                }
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
        ItemKind::AssocTypeDecl(_) => AttributeTarget::AssociatedType,
        ItemKind::AssocConst(_) => AttributeTarget::AssociatedConst,
        ItemKind::ExternBlock(_) => AttributeTarget::ExternBlock,
        ItemKind::ExternFunc(_) => AttributeTarget::ExternFunction,
        ItemKind::ExternStatic(_) => AttributeTarget::ExternStatic,
        ItemKind::Macro(_) => AttributeTarget::Macro,
        // An item call keeps only `@cfg`; the parser rejects every other
        // attribute before the AST reaches lowering.
        ItemKind::MacroCall(_) => AttributeTarget::MacroCall,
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
        AttributeTarget::AssociatedType => "an associated type",
        AttributeTarget::AssociatedConst => "an associated constant",
        AttributeTarget::Impl => "an impl block",
        AttributeTarget::Const => "a constant",
        AttributeTarget::Static => "a static",
        AttributeTarget::TypeAlias => "a type alias",
        AttributeTarget::OpaqueType => "an opaque type",
        AttributeTarget::ExternBlock => "an extern block",
        AttributeTarget::ExternFunction => "an extern function",
        AttributeTarget::ExternStatic => "an extern static",
        AttributeTarget::ExternBlockMember => "an extern block member",
        AttributeTarget::Macro => "a macro definition",
        AttributeTarget::MacroCall => "a macro call",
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
        ArgumentError::InvalidValue { detail } => value_problem_message(detail, interner),
        ArgumentError::Structured { detail, .. } => structured_message(detail, interner),
    }
}

fn structured_message(
    error: &seal_attributes::StructuredProblem,
    interner: &seal_symbol::Interner,
) -> String {
    use seal_attributes::StructuredProblem as Problem;
    match error {
        Problem::WrongShape { expected } => format!("expected {expected}"),
        Problem::ExpectedNamedArgument => "a positional argument is not allowed here".to_owned(),
        Problem::UnknownArgument { name } => {
            format!(
                "the argument `{}` is not recognized",
                interner.resolve(*name)
            )
        }
        Problem::DuplicateArgument { name } => {
            format!(
                "the argument `{}` is written twice",
                interner.resolve(*name)
            )
        }
        Problem::UnknownCapability { name } => {
            format!("`{}` is not a capability", interner.resolve(*name))
        }
        Problem::DuplicateCapability { name } => {
            format!(
                "the capability `{}` is declared twice",
                interner.resolve(*name)
            )
        }
        Problem::ZeroBudget { key } => format!("`{key}` cannot be zero"),
        Problem::BudgetAboveCeiling { key, max } => {
            format!("`{key}` cannot exceed {max}")
        }
        Problem::UnknownBudgetKey { name } => {
            format!("`{}` is not a budget entry", interner.resolve(*name))
        }
        Problem::UnknownForm { name } => format!(
            "`{}` is not a form; write `bang`, `attribute`, or `derive`",
            interner.resolve(*name)
        ),
        Problem::HelperWithoutForm => {
            "`helper(...)` needs `form = attribute` or `form = derive`".to_owned()
        }
        Problem::DuplicateHelper { name } => {
            format!("the helper `{}` is declared twice", interner.resolve(*name))
        }
        Problem::BuiltinHelper { name } => format!(
            "`{}` is a built-in attribute and cannot be a helper",
            interner.resolve(*name)
        ),
        Problem::HelperShape => "a helper is a name such as `skip` or `@rename_all`".to_owned(),
        Problem::InvalidApi => "`api` must be a positive integer".to_owned(),
        Problem::ApiOutOfRange { value } => format!("`api = {value}` is out of range"),
        Problem::HostName { value } => format!(
            "`{}` is not a `namespace.op` name",
            interner.resolve(*value)
        ),
        Problem::EmptyDerive => "`@derive` needs at least one path".to_owned(),
        Problem::DerivePath => "a derive argument is a path such as `Clone`".to_owned(),
        Problem::UnknownSignatureKind { name } => {
            format!("`{}` is not a signature kind", interner.resolve(*name))
        }
        Problem::DuplicateSignatureParameter { name } => format!(
            "the signature parameter `{}` is declared twice",
            interner.resolve(*name)
        ),
        Problem::SignatureShape => {
            "`signature(...)` takes entries such as `message: str`".to_owned()
        }
        Problem::SignatureOnDerive => "a derive macro has no call site for a signature".to_owned(),
    }
}

fn argument_help(error: &ArgumentError) -> String {
    use seal_attributes::StructuredProblem as Problem;
    let ArgumentError::Structured { detail, .. } = error else {
        return "fix the attribute arguments".to_owned();
    };
    match detail {
        Problem::UnknownCapability { .. } | Problem::DuplicateCapability { .. } => format!(
            "known capabilities are {}",
            seal_attributes::Capability::ALL
                .iter()
                .map(|capability| format!("`{}`", capability.name()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Problem::ZeroBudget { .. }
        | Problem::BudgetAboveCeiling { .. }
        | Problem::UnknownBudgetKey { .. } => format!(
            "the budget accepts `steps` (at most {}) and `heap_bytes` (at most {})",
            seal_attributes::MAX_STEPS,
            seal_attributes::MAX_HEAP_BYTES
        ),
        Problem::HelperWithoutForm
        | Problem::DuplicateHelper { .. }
        | Problem::BuiltinHelper { .. }
        | Problem::HelperShape => {
            "declare `form = attribute` or `form = derive`, and use a name that is not a \
             built-in attribute"
                .to_owned()
        }
        Problem::EmptyDerive | Problem::DerivePath => {
            "write one or more derive names, as in `@derive(Clone, Debug)`".to_owned()
        }
        Problem::UnknownSignatureKind { .. } => format!(
            "the signature kinds are {}",
            seal_attributes::SignatureKind::ALL
                .iter()
                .map(|kind| format!("`{}`", kind.name()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Problem::DuplicateSignatureParameter { .. } | Problem::SignatureShape => {
            "write one entry per parameter, as in `signature(message: str, args: expr*)`".to_owned()
        }
        Problem::SignatureOnDerive => {
            "remove the signature, or use `form = bang` or `form = attribute`".to_owned()
        }
        Problem::HostName { .. } => {
            "write a namespaced operation name, as in `@host(\"token.len\")`".to_owned()
        }
        _ => "fix the attribute argument shown".to_owned(),
    }
}

fn value_problem_message(error: &ValueProblem, interner: &seal_symbol::Interner) -> String {
    match error {
        ValueProblem::Empty { name } => format!("the `{name}` value cannot be empty"),
        ValueProblem::TooLong { name, max } => {
            format!("the `{name}` value must be at most {max} bytes")
        }
        ValueProblem::ControlCharacter { name } => {
            format!("the `{name}` value cannot contain control characters")
        }
        ValueProblem::InvalidVersion { name, value } => format!(
            "the `{name}` value `{}` is not a semantic version",
            interner.resolve(*value)
        ),
    }
}

fn value_kind_name(kind: ValueKind) -> &'static str {
    match kind {
        ValueKind::String => "a string",
        ValueKind::Integer => "an integer",
        ValueKind::Boolean => "a boolean",
        ValueKind::Path => "a path",
        ValueKind::Cfg => "a configuration expression",
        ValueKind::Call => "a call",
        ValueKind::AttributeName => "an `@name` value",
    }
}
