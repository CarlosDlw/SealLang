//! The `@supermacro` contract and the argument grammar of the macro attributes.
//!
//! `@supermacro(...)` is the first attribute whose arguments describe authority
//! rather than presentation: an API version, a capability set, a budget, an
//! invocation form, and the helper attributes the macro owns. That surface does
//! not fit a positional or named argument shape, so the registry delegates the
//! grammar here (see [`crate::ArgumentSpec::Structured`]).
//!
//! Parsing never produces a partially valid payload. Every offending argument
//! is reported at its own span, in source order, and the typed value exists
//! only when the whole list is valid.

use seal_ast::{
    Attribute, AttributeArg, AttributeCall, AttributePath, AttributeSignature, AttributeValueKind,
    Literal,
};
use seal_span::Span;
use seal_symbol::Symbol;

use crate::LowerContext;
use crate::error::{ArgumentError, StructuredProblem};
use crate::kind::AttributeKind;
use crate::signature::{Signature, SignatureKind, SignatureParameter};
use crate::spec::StructuredOutcome;

/// One named argument of `@supermacro(...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SupermacroArgument {
    /// The requested API version.
    Api,
    /// The declared capabilities.
    Capabilities,
    /// The declared resource budget.
    Budget,
    /// The invocation form.
    Form,
    /// The call-site signature.
    Signature,
    /// The helper attributes the macro owns.
    Helper,
}

impl SupermacroArgument {
    /// Every argument, in the order the documentation lists them.
    pub const ALL: &'static [SupermacroArgument] = &[
        SupermacroArgument::Api,
        SupermacroArgument::Capabilities,
        SupermacroArgument::Budget,
        SupermacroArgument::Form,
        SupermacroArgument::Signature,
        SupermacroArgument::Helper,
    ];

    /// Returns the name written in the attribute.
    pub fn name(self) -> &'static str {
        match self {
            SupermacroArgument::Api => "api",
            SupermacroArgument::Capabilities => "capabilities",
            SupermacroArgument::Budget => "budget",
            SupermacroArgument::Form => "form",
            SupermacroArgument::Signature => "signature",
            SupermacroArgument::Helper => "helper",
        }
    }

    /// Looks up an argument by the name written in the source.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|argument| argument.name() == name)
    }
}

/// One named argument of `budget(...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BudgetArgument {
    /// The step limit.
    Steps,
    /// The heap limit in bytes.
    HeapBytes,
}

impl BudgetArgument {
    /// Every budget argument, in the order the documentation lists them.
    pub const ALL: &'static [BudgetArgument] = &[BudgetArgument::Steps, BudgetArgument::HeapBytes];

    /// Returns the name written in the budget call.
    pub fn name(self) -> &'static str {
        match self {
            BudgetArgument::Steps => "steps",
            BudgetArgument::HeapBytes => "heap_bytes",
        }
    }

    /// Looks up a budget argument by its source name.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|argument| argument.name() == name)
    }
}

/// The default step budget of one expansion.
pub const DEFAULT_STEPS: u64 = 10_000_000;
/// The largest step budget a declaration may ask for.
pub const MAX_STEPS: u64 = 100_000_000;
/// The default heap budget of one expansion, in bytes.
pub const DEFAULT_HEAP_BYTES: u64 = 256 * 1024 * 1024;
/// The largest heap budget a declaration may ask for, in bytes.
pub const MAX_HEAP_BYTES: u64 = 1024 * 1024 * 1024;

/// One capability a macro can declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Capability {
    /// Create tokens, expansions, and declarations.
    Emit,
    /// Read signatures, types, implementations, and layouts.
    Query,
    /// Read source text beyond the invocation's own tokens.
    Source,
    /// Read `[package.metadata.<macro>]`.
    Config,
    /// Read declared `[package.env]` values.
    Env,
    /// Invoke another macro programmatically.
    Expand,
    /// Report diagnostics.
    Diag,
    /// Emit trace events.
    Trace,
    /// Read target facts.
    Target,
    /// Read the remaining budget.
    Budget,
}

impl Capability {
    /// Every capability, in the order the documentation lists them.
    pub const ALL: &'static [Capability] = &[
        Capability::Emit,
        Capability::Query,
        Capability::Source,
        Capability::Config,
        Capability::Env,
        Capability::Expand,
        Capability::Diag,
        Capability::Trace,
        Capability::Target,
        Capability::Budget,
    ];

    /// Returns the source name of the capability.
    pub fn name(self) -> &'static str {
        match self {
            Capability::Emit => "emit",
            Capability::Query => "query",
            Capability::Source => "source",
            Capability::Config => "config",
            Capability::Env => "env",
            Capability::Expand => "expand",
            Capability::Diag => "diag",
            Capability::Trace => "trace",
            Capability::Target => "target",
            Capability::Budget => "budget",
        }
    }

    /// Looks up a capability by its source name.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|capability| capability.name() == name)
    }

    /// Returns whether the capability is granted without being declared.
    pub fn is_always_granted(self) -> bool {
        !matches!(
            self,
            Capability::Source | Capability::Config | Capability::Env
        )
    }
}

/// The declared resource budget of one expansion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    /// The step limit, or `None` for the default.
    pub steps: Option<u64>,
    /// The heap limit in bytes, or `None` for the default.
    pub heap_bytes: Option<u64>,
}

impl Budget {
    /// Returns the effective step limit.
    pub fn steps(self) -> u64 {
        self.steps.unwrap_or(DEFAULT_STEPS)
    }

    /// Returns the effective heap limit in bytes.
    pub fn heap_bytes(self) -> u64 {
        self.heap_bytes.unwrap_or(DEFAULT_HEAP_BYTES)
    }
}

/// The invocation form declared by `@supermacro(form = ...)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MacroForm {
    /// `name!(...)` in expression, statement, type, or pattern position.
    #[default]
    Bang,
    /// `@name(...)` on a declaration.
    Attribute,
    /// `@derive(Name)` on a struct, union, or enum.
    Derive,
}

impl MacroForm {
    /// Every invocation form, in the order the documentation lists them.
    pub const ALL: &'static [MacroForm] =
        &[MacroForm::Bang, MacroForm::Attribute, MacroForm::Derive];

    /// Returns the name written in `form = ...`.
    pub fn name(self) -> &'static str {
        match self {
            MacroForm::Bang => "bang",
            MacroForm::Attribute => "attribute",
            MacroForm::Derive => "derive",
        }
    }

    /// Looks up a form by the name written in the source.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "bang" => Some(MacroForm::Bang),
            "attribute" => Some(MacroForm::Attribute),
            "derive" => Some(MacroForm::Derive),
            _ => None,
        }
    }
}

/// The helper attributes a macro declares.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Helpers {
    /// Helpers written as `@name`, which decorate a whole generated item.
    pub item: Vec<Symbol>,
    /// Helpers written as a plain name, which decorate a member.
    pub member: Vec<Symbol>,
    /// Every declaration, with the span it was written at.
    ///
    /// The name lists answer what the macro claims; this list answers where it
    /// said so, which is what a collision or an unused-helper warning points at.
    pub declarations: Vec<HelperDeclaration>,
}

/// One helper attribute a macro declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelperDeclaration {
    /// The helper's name.
    pub name: Symbol,
    /// Whether it decorates the annotated item (`@name`) instead of a member.
    pub item_level: bool,
    /// The span of the name in the declaration.
    pub span: Span,
}

impl Helpers {
    /// Returns whether no helper was declared.
    pub fn is_empty(&self) -> bool {
        self.item.is_empty() && self.member.is_empty()
    }
}

/// The validated contract of one `@supermacro` declaration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SupermacroSpec {
    /// The requested API version, or `None` for the standard library's default.
    pub api: Option<u32>,
    /// The declared capabilities, in source order and without repetitions.
    pub capabilities: Vec<Capability>,
    /// The declared budget, with `None` entries at their defaults.
    pub budget: Budget,
    /// The invocation form.
    pub form: MacroForm,
    /// The declared call-site signature, when the declaration writes one.
    ///
    /// `None` means the macro takes raw tokens: the compiler validates no
    /// shape, exactly as it did before signatures existed. `Some` with no
    /// parameter means a call writes nothing at all.
    pub signature: Option<Signature>,
    /// The helper attributes the macro owns.
    pub helpers: Helpers,
}

impl SupermacroSpec {
    /// Returns whether the capability is granted to this macro.
    ///
    /// Always-on capabilities are granted without a declaration; the rest must
    /// be written in `capabilities(...)`.
    pub fn grants(&self, capability: Capability) -> bool {
        capability.is_always_granted() || self.capabilities.contains(&capability)
    }
}

/// Parses `@supermacro(...)` into its typed contract.
pub(crate) fn parse_supermacro(
    context: &LowerContext<'_>,
    attribute: &Attribute,
) -> StructuredOutcome {
    let Some(args) = attribute.args.as_ref() else {
        return StructuredOutcome {
            attribute: Some(AttributeKind::Supermacro(SupermacroSpec::default())),
            errors: Vec::new(),
        };
    };
    let mut parser = Args {
        context,
        errors: Vec::new(),
        keys: Vec::new(),
        api: None,
        capabilities: Vec::new(),
        budget: Budget::default(),
        form: None,
        signature: None,
        signature_span: None,
        helpers: Helpers::default(),
        pending_helpers: Vec::new(),
    };
    for arg in &args.args {
        match arg {
            AttributeArg::Named {
                name,
                name_span,
                value,
            } => parser.named(*name, *name_span, value),
            AttributeArg::Positional(value) => parser.positional(value),
        }
    }
    let form = parser.form.unwrap_or_default();
    parser.finish_signature(form);
    parser.finish_helpers(form);
    let spec = SupermacroSpec {
        api: parser.api,
        capabilities: std::mem::take(&mut parser.capabilities),
        budget: parser.budget,
        form,
        signature: parser.signature.take(),
        helpers: std::mem::take(&mut parser.helpers),
    };
    StructuredOutcome {
        attribute: parser
            .errors
            .is_empty()
            .then_some(AttributeKind::Supermacro(spec)),
        errors: parser.errors,
    }
}

/// Parses `@derive(A, B)` into the requested derive list.
pub(crate) fn parse_derive(
    _context: &LowerContext<'_>,
    attribute: &Attribute,
) -> StructuredOutcome {
    let mut errors = Vec::new();
    let mut paths = Vec::new();
    match attribute.args.as_ref() {
        None => errors.push(ArgumentError::Structured {
            detail: StructuredProblem::EmptyDerive,
            span: attribute.span,
        }),
        Some(args) => {
            for arg in &args.args {
                match arg {
                    AttributeArg::Positional(value) => match value.path() {
                        Some(path) if !path.segments.is_empty() => paths.push(path.clone()),
                        _ => errors.push(ArgumentError::Structured {
                            detail: StructuredProblem::DerivePath,
                            span: value.span,
                        }),
                    },
                    AttributeArg::Named { name_span, .. } => {
                        errors.push(ArgumentError::Structured {
                            detail: StructuredProblem::ExpectedNamedArgument,
                            span: *name_span,
                        });
                    }
                }
            }
            if paths.is_empty() && errors.is_empty() {
                errors.push(ArgumentError::Structured {
                    detail: StructuredProblem::EmptyDerive,
                    span: args.span,
                });
            }
        }
    }
    StructuredOutcome {
        attribute: errors.is_empty().then_some(AttributeKind::Derive(paths)),
        errors,
    }
}

/// Validates the string of `@host("namespace.op")`.
pub(crate) fn lower_host(
    context: &LowerContext<'_>,
    attribute: &Attribute,
) -> Result<AttributeKind, ArgumentError> {
    let args = attribute.args.as_ref().ok_or(ArgumentError::Structured {
        detail: StructuredProblem::WrongShape {
            expected: "one dotted string",
        },
        span: attribute.span,
    })?;
    let [AttributeArg::Positional(value)] = args.args.as_slice() else {
        return Err(ArgumentError::Structured {
            detail: StructuredProblem::WrongShape {
                expected: "one dotted string",
            },
            span: args.span,
        });
    };
    let span = value.span;
    let AttributeValueKind::Literal(Literal::Str(symbol)) = value.kind else {
        return Err(ArgumentError::Structured {
            detail: StructuredProblem::WrongShape {
                expected: "one dotted string",
            },
            span,
        });
    };
    if !is_operation_name(context.interner.resolve(symbol)) {
        return Err(ArgumentError::Structured {
            detail: StructuredProblem::HostName { value: symbol },
            span,
        });
    }
    Ok(AttributeKind::Host(symbol))
}

/// Returns whether the text is `namespace.op` with non-empty segments.
fn is_operation_name(text: &str) -> bool {
    let mut parts = text.split('.');
    let mut count = 0;
    for part in parts.by_ref() {
        count += 1;
        if part.is_empty() {
            return false;
        }
        if !part
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return false;
        }
    }
    count >= 2
}

/// The mutable state of one `@supermacro` argument list.
struct Args<'a, 'c> {
    context: &'c LowerContext<'a>,
    errors: Vec<ArgumentError>,
    keys: Vec<Symbol>,
    api: Option<u32>,
    capabilities: Vec<Capability>,
    budget: Budget,
    form: Option<MacroForm>,
    signature: Option<Signature>,
    /// Where `signature(...)` was written, for the form check.
    signature_span: Option<Span>,
    helpers: Helpers,
    pending_helpers: Vec<PendingHelper>,
}

/// One helper entry, before the form decides what it may contain.
struct PendingHelper {
    name: Symbol,
    item: bool,
    span: Span,
}

impl Args<'_, '_> {
    fn error(&mut self, detail: StructuredProblem, span: Span) {
        self.errors.push(ArgumentError::Structured { detail, span });
    }

    /// Reports a named argument once, so a repeated key is one error.
    fn begin_key(&mut self, name: Symbol, span: Span) -> bool {
        if self.keys.contains(&name) {
            self.error(StructuredProblem::DuplicateArgument { name }, span);
            return false;
        }
        self.keys.push(name);
        true
    }

    fn named(&mut self, name: Symbol, name_span: Span, value: &seal_ast::AttributeValue) {
        let key = SupermacroArgument::parse(self.context.interner.resolve(name));
        if !self.begin_key(name, name_span) {
            return;
        }
        match key {
            Some(SupermacroArgument::Api) => self.api(value),
            Some(SupermacroArgument::Capabilities) => self.capabilities_call(value),
            Some(SupermacroArgument::Budget) => self.budget_call(value),
            Some(SupermacroArgument::Form) => self.form_value(value),
            Some(SupermacroArgument::Signature) => self.signature_value(value, name_span),
            Some(SupermacroArgument::Helper) => self.helper_call(value),
            None => self.error(StructuredProblem::UnknownArgument { name }, name_span),
        }
    }

    fn positional(&mut self, value: &seal_ast::AttributeValue) {
        // A signature list is written exactly like a nested call but carries
        // entries, so it is recognized before the call shape is required.
        if let Some(signature) = value.signature() {
            let span = signature.span;
            self.signature_span = Some(span);
            self.signature_entries(signature);
            return;
        }
        let Some(call) = value.call() else {
            self.error(StructuredProblem::ExpectedNamedArgument, value.span);
            return;
        };
        match SupermacroArgument::parse(self.context.interner.resolve(call.name)) {
            Some(SupermacroArgument::Capabilities) => self.capabilities_entries(call),
            Some(SupermacroArgument::Budget) => self.budget_entries(call),
            Some(SupermacroArgument::Helper) => self.helper_entries(call),
            _ => self.error(
                StructuredProblem::UnknownArgument { name: call.name },
                call.name_span,
            ),
        }
    }

    fn api(&mut self, value: &seal_ast::AttributeValue) {
        let AttributeValueKind::Literal(Literal::Int { value: amount, .. }) = value.kind else {
            self.error(StructuredProblem::InvalidApi, value.span);
            return;
        };
        match u32::try_from(amount) {
            Ok(0) | Err(_) => self.error(StructuredProblem::InvalidApi, value.span),
            Ok(api) => self.api = Some(api),
        }
    }

    fn capabilities_call(&mut self, value: &seal_ast::AttributeValue) {
        let Some(call) = value.call() else {
            self.error(
                StructuredProblem::WrongShape {
                    expected: "`capabilities(query, source)`",
                },
                value.span,
            );
            return;
        };
        self.capabilities_entries(call);
    }

    fn capabilities_entries(&mut self, call: &AttributeCall) {
        for arg in &call.args {
            let AttributeArg::Positional(value) = arg else {
                self.error(StructuredProblem::ExpectedNamedArgument, call.span);
                continue;
            };
            let Some(name) = single_name(value.path()) else {
                self.error(
                    StructuredProblem::WrongShape {
                        expected: "a capability name",
                    },
                    value.span,
                );
                continue;
            };
            let Some(capability) = Capability::parse(self.context.interner.resolve(name)) else {
                self.error(StructuredProblem::UnknownCapability { name }, value.span);
                continue;
            };
            if self.capabilities.contains(&capability) {
                self.error(StructuredProblem::DuplicateCapability { name }, value.span);
                continue;
            }
            self.capabilities.push(capability);
        }
    }

    fn budget_call(&mut self, value: &seal_ast::AttributeValue) {
        let Some(call) = value.call() else {
            self.error(
                StructuredProblem::WrongShape {
                    expected: "`budget(steps = 1_000_000)`",
                },
                value.span,
            );
            return;
        };
        self.budget_entries(call);
    }

    fn budget_entries(&mut self, call: &AttributeCall) {
        let mut seen: Vec<Symbol> = Vec::new();
        for arg in &call.args {
            let AttributeArg::Named {
                name,
                name_span,
                value,
            } = arg
            else {
                self.error(StructuredProblem::ExpectedNamedArgument, call.span);
                continue;
            };
            if seen.contains(name) {
                self.error(
                    StructuredProblem::DuplicateArgument { name: *name },
                    *name_span,
                );
                continue;
            }
            seen.push(*name);
            let AttributeValueKind::Literal(Literal::Int { value: amount, .. }) = value.kind else {
                self.error(
                    StructuredProblem::WrongShape {
                        expected: "an integer",
                    },
                    value.span,
                );
                continue;
            };
            let key = BudgetArgument::parse(self.context.interner.resolve(*name));
            let (slot, max, name) = match key {
                Some(BudgetArgument::Steps) => (&mut self.budget.steps, MAX_STEPS, "steps"),
                Some(BudgetArgument::HeapBytes) => {
                    (&mut self.budget.heap_bytes, MAX_HEAP_BYTES, "heap_bytes")
                }
                None => {
                    self.error(
                        StructuredProblem::UnknownBudgetKey { name: *name },
                        *name_span,
                    );
                    continue;
                }
            };
            if amount == 0 {
                self.error(StructuredProblem::ZeroBudget { key: name }, value.span);
                continue;
            }
            if amount > u128::from(max) {
                self.error(
                    StructuredProblem::BudgetAboveCeiling { key: name, max },
                    value.span,
                );
                continue;
            }
            *slot = Some(amount as u64);
        }
    }

    fn form_value(&mut self, value: &seal_ast::AttributeValue) {
        let Some(name) = single_name(value.path()) else {
            self.error(
                StructuredProblem::WrongShape {
                    expected: "`bang`, `attribute`, or `derive`",
                },
                value.span,
            );
            return;
        };
        let Some(form) = MacroForm::parse(self.context.interner.resolve(name)) else {
            self.error(StructuredProblem::UnknownForm { name }, value.span);
            return;
        };
        self.form = Some(form);
    }

    /// Reads the `signature(...)` value written as a named argument.
    fn signature_value(&mut self, value: &seal_ast::AttributeValue, key_span: Span) {
        self.signature_span = Some(key_span);
        let Some(signature) = value.signature() else {
            self.error(StructuredProblem::SignatureShape, value.span);
            return;
        };
        self.signature_entries(signature);
    }

    /// Validates the entries of one `signature(...)` list.
    ///
    /// An unknown kind and a repeated parameter name are reported at the entry
    /// that wrote them; the entries that are valid still describe the macro, so
    /// the author sees every problem in one pass.
    fn signature_entries(&mut self, written: &AttributeSignature) {
        let mut parameters = Vec::new();
        let mut names: Vec<Symbol> = Vec::new();
        for entry in &written.entries {
            let Some(kind) = SignatureKind::parse(self.context.interner.resolve(entry.kind)) else {
                self.error(
                    StructuredProblem::UnknownSignatureKind { name: entry.kind },
                    entry.kind_span,
                );
                continue;
            };
            if names.contains(&entry.name) {
                self.error(
                    StructuredProblem::DuplicateSignatureParameter { name: entry.name },
                    entry.name_span,
                );
                continue;
            }
            names.push(entry.name);
            parameters.push(SignatureParameter {
                name: entry.name,
                name_span: entry.name_span,
                kind,
                kind_span: entry.kind_span,
                marker: entry.marker,
                span: entry.span,
            });
        }
        self.signature = Some(Signature { parameters });
    }

    fn helper_call(&mut self, value: &seal_ast::AttributeValue) {
        let Some(call) = value.call() else {
            self.error(
                StructuredProblem::WrongShape {
                    expected: "`helper(skip, @rename_all)`",
                },
                value.span,
            );
            return;
        };
        self.helper_entries(call);
    }

    fn helper_entries(&mut self, call: &AttributeCall) {
        for arg in &call.args {
            let AttributeArg::Positional(value) = arg else {
                self.error(StructuredProblem::HelperShape, call.span);
                continue;
            };
            if let Some(name) = value.attribute_name() {
                self.pending_helpers.push(PendingHelper {
                    name: name.name,
                    item: true,
                    span: name.span,
                });
                continue;
            }
            let Some(name) = single_name(value.path()) else {
                self.error(StructuredProblem::HelperShape, value.span);
                continue;
            };
            self.pending_helpers.push(PendingHelper {
                name,
                item: false,
                span: value.span,
            });
        }
    }

    /// Rejects a signature a form cannot have, once the form is known.
    ///
    /// A derive macro receives one annotated item and no argument list, so
    /// there is no call site for a signature to describe.
    fn finish_signature(&mut self, form: MacroForm) {
        if form != MacroForm::Derive {
            return;
        }
        if let Some(span) = self.signature_span.take() {
            self.error(StructuredProblem::SignatureOnDerive, span);
        }
        self.signature = None;
    }

    /// Validates the collected helpers once the form is known.
    fn finish_helpers(&mut self, form: MacroForm) {
        for helper in std::mem::take(&mut self.pending_helpers) {
            if form == MacroForm::Bang {
                self.error(StructuredProblem::HelperWithoutForm, helper.span);
                continue;
            }
            let text = self.context.interner.resolve(helper.name);
            if crate::builtin::lookup(text).is_some() {
                self.error(
                    StructuredProblem::BuiltinHelper { name: helper.name },
                    helper.span,
                );
                continue;
            }
            let duplicate = self.helpers.item.contains(&helper.name)
                || self.helpers.member.contains(&helper.name);
            if duplicate {
                self.error(
                    StructuredProblem::DuplicateHelper { name: helper.name },
                    helper.span,
                );
                continue;
            }
            self.helpers.declarations.push(HelperDeclaration {
                name: helper.name,
                item_level: helper.item,
                span: helper.span,
            });
            if helper.item {
                self.helpers.item.push(helper.name);
            } else {
                self.helpers.member.push(helper.name);
            }
        }
    }
}

/// Returns the only segment name of a single-segment path.
fn single_name(path: Option<&AttributePath>) -> Option<Symbol> {
    let path = path?;
    let [segment] = path.segments.as_slice() else {
        return None;
    };
    Some(segment.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supermacro_argument_has_a_unique_name_and_round_trips() {
        let mut names = SupermacroArgument::ALL
            .iter()
            .map(|argument| argument.name())
            .collect::<Vec<_>>();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
        for argument in SupermacroArgument::ALL {
            assert_eq!(SupermacroArgument::parse(argument.name()), Some(*argument));
        }
    }

    #[test]
    fn every_budget_argument_has_a_unique_name_and_round_trips() {
        let mut names = BudgetArgument::ALL
            .iter()
            .map(|argument| argument.name())
            .collect::<Vec<_>>();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
        for argument in BudgetArgument::ALL {
            assert_eq!(BudgetArgument::parse(argument.name()), Some(*argument));
        }
    }

    #[test]
    fn every_macro_form_has_a_unique_name_and_round_trips() {
        let mut names = MacroForm::ALL
            .iter()
            .map(|form| form.name())
            .collect::<Vec<_>>();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
        for form in MacroForm::ALL {
            assert_eq!(MacroForm::parse(form.name()), Some(*form));
        }
    }

    #[test]
    fn every_capability_has_a_unique_name() {
        let mut names = Capability::ALL
            .iter()
            .map(|capability| capability.name())
            .collect::<Vec<_>>();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
    }

    #[test]
    fn only_source_config_and_env_are_declarable() {
        let declarable = Capability::ALL
            .iter()
            .filter(|capability| !capability.is_always_granted())
            .map(|capability| capability.name())
            .collect::<Vec<_>>();
        assert_eq!(declarable, ["source", "config", "env"]);
    }

    #[test]
    fn operation_names_need_two_non_empty_segments() {
        assert!(is_operation_name("token.len"));
        assert!(is_operation_name("std.source.read"));
        assert!(!is_operation_name("len"));
        assert!(!is_operation_name("token."));
        assert!(!is_operation_name(".len"));
        assert!(!is_operation_name("token..len"));
        assert!(!is_operation_name("token.le n"));
        assert!(!is_operation_name(""));
    }

    #[test]
    fn a_default_spec_grants_the_always_on_set_only() {
        let spec = SupermacroSpec::default();
        assert!(spec.grants(Capability::Query));
        assert!(spec.grants(Capability::Emit));
        assert!(!spec.grants(Capability::Source));
        assert_eq!(spec.budget.steps(), DEFAULT_STEPS);
        assert_eq!(spec.budget.heap_bytes(), DEFAULT_HEAP_BYTES);
        assert_eq!(spec.form, MacroForm::Bang);
        assert!(spec.helpers.is_empty());
    }
}
