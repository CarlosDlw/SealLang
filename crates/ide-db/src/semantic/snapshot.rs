//! Compact semantic facts extracted from a lowered package.
//!
//! The snapshot is the only hover-facing value produced from `Hir` and
//! `TypeckResults`. It replaces compiler identities with stable [`DeclKey`]s,
//! renders types once, and keeps source ranges for the requested file only.
//! No `DefId`, `TyId`, `AdtId`, `Hir`, or `TypeckResults` leaves this module.

#![allow(clippy::incompatible_msrv)]

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use seal_attributes::{SignatureKind, SignatureMarker};
use seal_def::{DefId, DefKind, PackageId};
use seal_hir::{BodyKind, ExprKind, Hir, Produced, Protocol, Res};
use seal_index::Idx;
use seal_layout::LayoutCtxt;
use seal_span::Span;
use seal_symbol::{Interner, Symbol};
use seal_ty::{GenericParamDef, Instance, TraitImplDef, TraitRef, TyCtxt, TyId, TyKind};
use seal_typeck::{MethodKind, ResolvedMethod, TypeckResults};
use seal_vfs::{FileId, TextRange};

use super::declaration::{DeclKey, MemberKind};
use super::expressions::{self, ExpressionFacts};
use super::facts::{SpanFiles, collect_keys};
use super::locals::{self, LocalFacts, PatternHintFacts};
use crate::Visibility;

pub(super) const POINTER_WIDTH: u8 = 64;

/// The compact facts of every declaration in one package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageSemantics {
    items: BTreeMap<DeclKey, ItemFacts>,
    builtin_traits: BTreeMap<String, ItemFacts>,
    builtin_types: BTreeMap<String, ItemFacts>,
    primitive_impls: BTreeMap<String, Vec<MemberFacts>>,
    complete: bool,
}

impl PackageSemantics {
    /// Returns whether every file of the package was lowered.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Marks the members whose declarations have a body in the package.
    pub(crate) fn mark_bodies(&mut self, keys: &std::collections::HashSet<DeclKey>) {
        for item in self
            .items
            .values_mut()
            .chain(self.builtin_traits.values_mut())
            .chain(self.builtin_types.values_mut())
        {
            for member in &mut item.members {
                if keys.contains(&member.key) {
                    member.has_body = true;
                }
            }
        }
        for members in self.primitive_impls.values_mut() {
            for member in members {
                if keys.contains(&member.key) {
                    member.has_body = true;
                }
            }
        }
    }

    /// Returns the facts of one declaration.
    pub fn item(&self, key: &DeclKey) -> Option<&ItemFacts> {
        self.items.get(key).or_else(|| {
            self.builtin_traits
                .values()
                .chain(self.builtin_types.values())
                .find(|item| item.key == *key)
        })
    }

    /// Returns every declaration in stable key order.
    pub fn items(&self) -> impl Iterator<Item = (&DeclKey, &ItemFacts)> {
        self.items.iter()
    }

    /// Returns the compiler-provided trait named `name`, when one exists.
    pub fn builtin_trait(&self, name: &str) -> Option<&ItemFacts> {
        self.builtin_traits.get(name)
    }

    /// Returns every compiler-provided trait, in name order.
    pub fn builtin_traits(&self) -> impl Iterator<Item = (&String, &ItemFacts)> {
        self.builtin_traits.iter()
    }

    /// Returns the compiler-provided type named `name`, when one exists.
    pub fn builtin_type(&self, name: &str) -> Option<&ItemFacts> {
        self.builtin_types.get(name)
    }

    /// Returns every compiler-provided type, in name order.
    pub fn builtin_types(&self) -> impl Iterator<Item = (&String, &ItemFacts)> {
        self.builtin_types.iter()
    }

    /// Returns the methods implemented directly on a primitive type.
    ///
    /// `str` has no declaration to own members, so its inherent impl methods
    /// are stored under the rendered self type instead. Trait impls whose self
    /// type is primitive are stored the same way, matching the members an
    /// aggregate receives.
    pub fn primitive_impls(&self, ty: &str) -> &[MemberFacts] {
        self.primitive_impls.get(ty).map_or(&[], Vec::as_slice)
    }

    /// Returns every impl block whose self type has no declaration.
    ///
    /// The entries are keyed by the rendered self type, with each generic
    /// parameter of the impl marked as `$T`. A caller matches a key against a
    /// receiver type instead of looking it up verbatim, so `impl<T> Hash for
    /// *[T]` answers for `*[i32]`.
    pub fn primitive_impl_entries(&self) -> impl Iterator<Item = (&str, &[MemberFacts])> {
        self.primitive_impls
            .iter()
            .map(|(key, members)| (key.as_str(), members.as_slice()))
    }

    /// Returns the facts of one member, when a declaration owns it.
    pub fn member(&self, key: &DeclKey) -> Option<&MemberFacts> {
        self.items
            .values()
            .chain(self.builtin_traits.values())
            .chain(self.builtin_types.values())
            .flat_map(|item| item.members.iter())
            .find(|member| member.key == *key)
    }
}

/// One declaration's semantic facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemFacts {
    /// The stable identity of the declaration.
    pub key: DeclKey,
    /// The declaration's source name.
    pub name: String,
    /// What the declaration introduces.
    pub kind: DefKind,
    /// A semantic signature rendered in source syntax.
    pub signature: Option<String>,
    /// The structured signature of a callable declaration.
    pub callable: Option<SignatureFacts>,
    /// The rendered return type of a function, when it has one.
    pub return_ty: Option<String>,
    /// A semantic type, for fields, variants, and value declarations.
    pub ty: Option<String>,
    /// Declared generic parameters with their bounds.
    pub generics: Vec<String>,
    /// The declared visibility.
    pub visibility: Visibility,
    /// The source deprecation metadata, when present.
    pub deprecation: Option<DeprecationFacts>,
    /// The source `cfg(...)` condition, when present.
    pub cfg: Option<String>,
    /// The layout of a non-generic aggregate.
    pub layout: Option<LayoutFacts>,
    /// Fields, variants, methods, and associated types in declaration order.
    pub members: Vec<MemberFacts>,
    /// Traits implemented by this aggregate.
    pub traits: Vec<String>,
    /// Supertraits declared by this trait.
    pub supertraits: Vec<String>,
    /// The nominal target of a type alias, when its target is a declaration.
    pub type_target: Option<DeclKey>,
    /// The rendered `Deref::Target` of a nominal type, when it implements the
    /// compiler's `Deref` protocol.
    pub deref_target: Option<String>,
    /// The nominal declaration the rendered `deref_target` names, when known.
    pub deref_target_key: Option<DeclKey>,
    /// The expansion that generated this declaration, when it is generated.
    pub expanded_from: Option<ExpansionFacts>,
    /// The authoring contract of a `@supermacro` declaration.
    pub macro_facts: Option<MacroFacts>,
}

/// The stable authoring contract of one `@supermacro` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroFacts {
    /// The invocation form, as written in `form = ...`.
    pub form: String,
    /// The grammar the body produces, from `Outcome<M>`.
    pub mode: Option<String>,
    /// Every capability effective for the definition, sorted by name.
    pub grants: Vec<String>,
    /// The API version written on the attribute, or `None` for the default.
    pub api: Option<u32>,
    /// The effective step limit.
    pub step_limit: u64,
    /// The effective heap limit, in bytes.
    pub heap_bytes: u64,
    /// The helper attributes the declaration owns, sorted by name.
    pub helpers: Vec<String>,
    /// The helpers written as `helper(@name)` for the annotated item, sorted by name.
    pub item_helpers: Vec<String>,
    /// The helpers written as `helper(name)` for a member, sorted by name.
    pub member_helpers: Vec<String>,
    /// The call-site shape the declaration states, when it states one.
    pub signature: Option<MacroSignatureFacts>,
}

/// The declared call-site shape of one macro.
///
/// A macro without a signature has no shape to render: it takes raw tokens,
/// which is what a consumer says instead of inventing a parameter list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroSignatureFacts {
    /// The parameters as one line, such as `message: format, args: expr*`.
    pub text: String,
    /// One entry per parameter, in the order a caller writes them.
    pub parameters: Vec<MacroParameterFacts>,
}

/// One declared call-site parameter.
///
/// The kind and the marker travel as the compiler's own values, not as their
/// spelling: a consumer that matches a call against the shape reads them
/// directly, and one that renders it asks for the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacroParameterFacts {
    /// The name a consumer shows for this position.
    pub name: Symbol,
    /// The kind of value a caller writes.
    pub kind: SignatureKind,
    /// How many times a caller may write the parameter.
    pub marker: SignatureMarker,
}

/// The type an invocation produced.
///
/// The values come from the compiler's own checking of the node the expansion
/// became, not from a declared promise, so they follow the macro's body: an
/// inferred type (`vec![]` under an annotation) is answered exactly as the
/// surrounding code decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProducedFacts {
    /// The checked type, rendered.
    pub ty: Option<String>,
    /// The nominal declaration the type names, when it names one.
    pub ty_key: Option<DeclKey>,
    /// The compact layout of the type, when the type context knows it.
    pub layout: Option<LayoutFacts>,
}

/// Where a generated declaration came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionFacts {
    /// The macro that produced the declaration.
    pub macro_name: String,
    /// The file containing the call site.
    pub call_file: FileId,
    /// The range of the whole call at the call site.
    pub call_range: TextRange,
    /// The macros whose expansions contain the call, outermost first.
    pub chain: Vec<String>,
}

/// A member of a declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberFacts {
    /// The stable identity of the member.
    pub key: DeclKey,
    /// The declared name.
    pub name: String,
    /// What the member introduces.
    pub kind: MemberKind,
    /// The declared visibility.
    pub visibility: Visibility,
    /// The source deprecation metadata, when present.
    pub deprecation: Option<DeprecationFacts>,
    /// The source `cfg(...)` condition, when present.
    pub cfg: Option<String>,
    /// A semantic type, when the member is a field or variant payload.
    pub ty: Option<String>,
    /// A semantic signature, when the member is a function.
    pub signature: Option<String>,
    /// The structured signature, when the member is a callable.
    pub callable: Option<SignatureFacts>,
    /// The parameter names and types after an explicit receiver.
    pub params: Vec<MemberParamFacts>,
    /// The rendered return type, when the member is a function.
    pub return_ty: Option<String>,
    /// The nominal declaration the return type names, when it has one.
    pub return_ty_key: Option<DeclKey>,
    /// The member's own generic parameter names, without bounds.
    pub generics: Vec<String>,
    /// The fields of a variant, in declaration order.
    pub fields: Vec<MemberFacts>,
    /// The visibility a caller may use to reach the member.
    pub effective_visibility: Visibility,
    /// Whether the member takes an explicit receiver.
    pub has_receiver: bool,
    /// Whether the member declares a body.
    ///
    /// A trait method without a body is required; one with a body is a
    /// default implementation.
    pub has_body: bool,
}

/// One parameter of a method or associated function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberParamFacts {
    /// The parameter name, or `arg` when the declaration has no body.
    pub name: String,
    /// The rendered parameter type.
    pub ty: String,
}

/// The brackets a callable's parameter list is written with.
///
/// A function, a method, and a function pointer write `( ... )`; a closure
/// writes `| ... |`. Keeping the form with the facts lets a label mirror the
/// source spelling of the value instead of claiming a closure is a function
/// pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParameterBrackets {
    /// `func name(a: i32)` and `func(a: i32)`.
    #[default]
    Parentheses,
    /// `|a: i32|`.
    Pipes,
}

impl ParameterBrackets {
    /// Returns the opening and closing characters.
    const fn delimiters(self) -> (char, char) {
        match self {
            Self::Parentheses => ('(', ')'),
            Self::Pipes => ('|', '|'),
        }
    }
}

/// The structured signature of one callable declaration or value.
///
/// The parts are kept apart so a consumer can render the declaration form
/// (receiver included) and the call-site form (receiver omitted, written names
/// substituted) from one value, without parsing a rendered string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureFacts {
    /// Everything before the parameter list: visibility, modifiers, `func`,
    /// the name, and the generic parameters with their bounds. A closure has
    /// no header: its parameter list starts the signature.
    pub header: String,
    /// The brackets around the parameter list.
    pub brackets: ParameterBrackets,
    /// Parameters in declaration order, the receiver first.
    pub parameters: Vec<SignatureParameterFacts>,
    /// The rendered return type, or `None` when it is unit.
    pub return_ty: Option<String>,
}

impl SignatureFacts {
    /// Renders the declaration form: every parameter, receiver included.
    pub fn declaration(&self) -> RenderedSignature {
        self.render(false, None)
    }

    /// Returns whether every rendered part names a real type.
    ///
    /// The compiler renders an unresolved type as `<error>`, which no editor
    /// should show: a consumer falls back to the declaration's source spelling
    /// instead.
    pub fn is_renderable(&self) -> bool {
        !self.header.contains("<error>")
            && !self
                .parameters
                .iter()
                .any(|parameter| parameter.ty.contains("<error>"))
            && self
                .return_ty
                .as_ref()
                .is_none_or(|return_ty| !return_ty.contains("<error>"))
    }

    /// Renders the call-site form: the receiver is omitted.
    ///
    /// `names` is aligned with [`Self::parameters`]; a written name replaces
    /// the declaration's own name for that position. A parameter whose name is
    /// unknown keeps the declaration's stand-in so the two forms agree.
    pub fn call_site(&self, names: &[Option<String>]) -> RenderedSignature {
        self.render(true, Some(names))
    }

    fn render(&self, omit_receiver: bool, names: Option<&[Option<String>]>) -> RenderedSignature {
        let (open, close) = self.brackets.delimiters();
        let mut text = String::with_capacity(self.header.len() + 2);
        text.push_str(&self.header);
        text.push(open);
        let mut parameters = Vec::with_capacity(self.parameters.len());
        let mut first = true;
        for (index, parameter) in self.parameters.iter().enumerate() {
            if omit_receiver && parameter.receiver {
                continue;
            }
            if !first {
                text.push_str(", ");
            }
            first = false;
            let start = text.len();
            let name = names
                .and_then(|names| names.get(index))
                .and_then(|name| name.as_deref())
                .or(parameter.name.as_deref());
            if parameter.receiver {
                text.push_str("self: ");
            } else if let Some(name) = name {
                text.push_str(name);
                text.push_str(": ");
            } else if !omit_receiver {
                // The stand-in keeps the stored signature byte-identical for a
                // declaration whose body does not carry the names. The
                // call-site form has no name to stand in for and renders the
                // type alone, which is how an intrinsic, a builtin, and a
                // function pointer are written.
                text.push_str("self: ");
            }
            text.push_str(&parameter.ty);
            parameters.push(TextRange::new(
                u32::try_from(start).unwrap_or(u32::MAX),
                u32::try_from(text.len()).unwrap_or(u32::MAX),
            ));
        }
        text.push(close);
        if let Some(return_ty) = &self.return_ty {
            text.push_str(" -> ");
            text.push_str(return_ty);
        }
        RenderedSignature { text, parameters }
    }
}

/// One parameter of a [`SignatureFacts`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureParameterFacts {
    /// The written name, when the declaration's body carries one.
    pub name: Option<String>,
    /// The rendered parameter type.
    pub ty: String,
    /// Whether this parameter is the explicit receiver.
    pub receiver: bool,
}

/// A rendered signature label and the byte range of each parameter inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedSignature {
    /// The label text.
    pub text: String,
    /// The byte range of each rendered parameter inside `text`, in order.
    pub parameters: Vec<TextRange>,
}

/// Compact byte layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutFacts {
    /// The size in bytes.
    pub size: u64,
    /// The alignment in bytes.
    pub align: u64,
}

/// Facts from one owner that belong to another source item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutsideFacts {
    pub(crate) rest: FileSemantics,
    pub(crate) expansions: Vec<CallExpansionFacts>,
    pub(crate) supermacro_calls: Vec<SupermacroCallFacts>,
}

/// The compact facts of one file's bodies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileSemantics {
    methods: Vec<MethodFacts>,
    fields: Vec<FieldFacts>,
    variants: Vec<VariantFacts>,
    calls: Vec<CallFacts>,
    constants: Vec<ConstUseFacts>,
    locals: Vec<LocalFacts>,
    pattern_hints: Vec<PatternHintFacts>,
    expressions: Vec<ExpressionFacts>,
    returns: Vec<ReturnFacts>,
    expansions: Vec<CallExpansionFacts>,
    supermacro_calls: Vec<SupermacroCallFacts>,
}

impl FileSemantics {
    /// Adds the facts of one owner into this file value.
    ///
    /// Two owners of the same file can report the same source construct: the
    /// header snapshot keeps a supermacro body, and every body result rebuilds
    /// the facts of the whole file around its own checked body. Merging appends
    /// in linear time; [`Self::sort`] collapses the duplicates field by field,
    /// so a later, less complete copy never hides the checked facts of the owner
    /// that produced the body.
    pub(crate) fn merge(&mut self, other: FileSemantics) {
        self.methods.extend(other.methods);
        self.fields.extend(other.fields);
        self.variants.extend(other.variants);
        self.calls.extend(other.calls);
        self.constants.extend(other.constants);
        self.locals.extend(other.locals);
        self.pattern_hints.extend(other.pattern_hints);
        self.expressions.extend(other.expressions);
        self.returns.extend(other.returns);
        self.expansions.extend(other.expansions);
        self.supermacro_calls.extend(other.supermacro_calls);
    }

    /// Maps every source range in the value.
    pub(crate) fn map_ranges(
        &mut self,
        mut range: impl FnMut(&mut TextRange),
        mut point: impl FnMut(&mut u32),
    ) {
        for method in &mut self.methods {
            range(&mut method.range);
            for argument in &mut method.argument_ranges {
                range(argument);
            }
        }
        for field in &mut self.fields {
            range(&mut field.range);
        }
        for variant in &mut self.variants {
            range(&mut variant.range);
        }
        for call in &mut self.calls {
            range(&mut call.range);
            for argument in &mut call.argument_ranges {
                range(argument);
            }
        }
        for constant in &mut self.constants {
            range(&mut constant.range);
        }
        for local in &mut self.locals {
            range(&mut local.range);
            for used in &mut local.uses {
                range(used);
            }
            if let Some(initializer) = &mut local.initializer {
                range(initializer);
            }
        }
        for hint in &mut self.pattern_hints {
            range(&mut hint.range);
        }
        for expression in &mut self.expressions {
            range(&mut expression.range);
        }
        for returned in &mut self.returns {
            range(&mut returned.range);
            point(&mut returned.position);
        }
        for expansion in &mut self.expansions {
            range(&mut expansion.range);
            range(&mut expansion.call_range);
        }
        for call in &mut self.supermacro_calls {
            range(&mut call.range);
            range(&mut call.call_range);
        }
    }

    /// Moves every fact that lies outside the owner's item ranges into a
    /// separate value, keeping its absolute source range.
    ///
    /// Most body facts belong to the owner item and are stored relative to its
    /// start so a line-shifting edit inside that owner resolves exactly. A
    /// macro expansion record can point at the template definition of another
    /// item; that range is not owner-relative and is anchored to the header
    /// lexeme it came from instead.
    pub(crate) fn split_outside(
        &mut self,
        item: TextRange,
        old_item: Option<TextRange>,
    ) -> OutsideFacts {
        let inside = |range: TextRange| {
            (range.start >= item.start && range.end <= item.end)
                || old_item.is_some_and(|old| range.start >= old.start && range.end <= old.end)
        };
        let mut outside = OutsideFacts::default();
        let partition = |source: &mut Vec<MethodFacts>, target: &mut Vec<MethodFacts>| {
            let mut kept = Vec::new();
            for fact in std::mem::take(source) {
                if inside(fact.range) && fact.argument_ranges.iter().all(|range| inside(*range)) {
                    kept.push(fact);
                } else {
                    target.push(fact);
                }
            }
            *source = kept;
        };
        partition(&mut self.methods, &mut outside.rest.methods);
        let mut fields = Vec::new();
        for fact in std::mem::take(&mut self.fields) {
            if inside(fact.range) {
                fields.push(fact);
            } else {
                outside.rest.fields.push(fact);
            }
        }
        self.fields = fields;
        let mut variants = Vec::new();
        for fact in std::mem::take(&mut self.variants) {
            if inside(fact.range) {
                variants.push(fact);
            } else {
                outside.rest.variants.push(fact);
            }
        }
        self.variants = variants;
        let mut calls = Vec::new();
        for fact in std::mem::take(&mut self.calls) {
            if inside(fact.range) && fact.argument_ranges.iter().all(|range| inside(*range)) {
                calls.push(fact);
            } else {
                outside.rest.calls.push(fact);
            }
        }
        self.calls = calls;
        let mut constants = Vec::new();
        for fact in std::mem::take(&mut self.constants) {
            if inside(fact.range) {
                constants.push(fact);
            } else {
                outside.rest.constants.push(fact);
            }
        }
        self.constants = constants;
        let mut locals = Vec::new();
        for fact in std::mem::take(&mut self.locals) {
            let contained = inside(fact.range)
                && fact.uses.iter().all(|range| inside(*range))
                && fact.initializer.is_none_or(&inside);
            if contained {
                locals.push(fact);
            } else {
                outside.rest.locals.push(fact);
            }
        }
        self.locals = locals;
        let mut pattern_hints = Vec::new();
        for fact in std::mem::take(&mut self.pattern_hints) {
            if inside(fact.range) {
                pattern_hints.push(fact);
            } else {
                outside.rest.pattern_hints.push(fact);
            }
        }
        self.pattern_hints = pattern_hints;
        let mut expressions = Vec::new();
        for fact in std::mem::take(&mut self.expressions) {
            if inside(fact.range) {
                expressions.push(fact);
            } else {
                outside.rest.expressions.push(fact);
            }
        }
        self.expressions = expressions;
        let mut returns = Vec::new();
        for fact in std::mem::take(&mut self.returns) {
            if inside(fact.range) && inside(TextRange::new(fact.position, fact.position)) {
                returns.push(fact);
            } else {
                outside.rest.returns.push(fact);
            }
        }
        self.returns = returns;
        let mut expansions = Vec::new();
        for fact in std::mem::take(&mut self.expansions) {
            if inside(fact.range) && inside(fact.call_range) {
                expansions.push(fact);
            } else {
                outside.expansions.push(fact);
            }
        }
        self.expansions = expansions;
        let mut supermacro_calls = Vec::new();
        for fact in std::mem::take(&mut self.supermacro_calls) {
            if inside(fact.range) && inside(fact.call_range) {
                supermacro_calls.push(fact);
            } else {
                outside.supermacro_calls.push(fact);
            }
        }
        self.supermacro_calls = supermacro_calls;
        outside
    }

    /// Adds one call expansion fact.
    pub(crate) fn push_expansion(&mut self, fact: CallExpansionFacts) {
        self.expansions.push(fact);
    }

    /// Adds one supermacro call fact.
    pub(crate) fn push_supermacro_call(&mut self, fact: SupermacroCallFacts) {
        self.supermacro_calls.push(fact);
    }

    /// Sorts the fact lists into source order and collapses duplicate facts.
    pub(crate) fn sort(&mut self) {
        collapse_facts(
            &mut self.methods,
            |fact| (fact.range.start, fact.range.end, fact.name.clone()),
            absorb_method,
        );
        collapse_facts(
            &mut self.fields,
            |fact| (fact.range.start, fact.range.end, fact.name.clone()),
            absorb_field,
        );
        collapse_facts(
            &mut self.variants,
            |fact| (fact.range.start, fact.range.end, fact.name.clone()),
            |existing, other| {
                if existing.name.is_empty() {
                    existing.name = other.name;
                }
            },
        );
        collapse_facts(
            &mut self.calls,
            |fact| (fact.range.start, fact.range.end, fact.name.clone()),
            absorb_call,
        );
        collapse_facts(
            &mut self.constants,
            |fact| (fact.range.start, fact.range.end),
            |existing, other| {
                if existing.ty.is_none() {
                    existing.ty = other.ty;
                }
            },
        );
        collapse_facts(
            &mut self.locals,
            |local| {
                (
                    local.range.start,
                    local.range.end,
                    local.name.clone(),
                    local.kind as u8,
                )
            },
            absorb_local,
        );
        collapse_facts(
            &mut self.pattern_hints,
            |hint| (hint.range.start, hint.range.end, hint.ty.clone()),
            |existing, other| {
                if existing.ty.len() < other.ty.len() {
                    *existing = other;
                }
            },
        );
        collapse_facts(
            &mut self.expressions,
            |expression| {
                (
                    expression.range.start,
                    expression.range.end,
                    expression.category as u8,
                )
            },
            absorb_expression,
        );
        collapse_facts(
            &mut self.returns,
            |returned| {
                (
                    returned.position,
                    returned.range.start,
                    returned.range.end,
                    returned.kind as u8,
                )
            },
            |existing, other| {
                if existing.ty.is_none() {
                    existing.ty = other.ty;
                }
                if existing.ty_key.is_none() {
                    existing.ty_key = other.ty_key;
                }
                existing.declared |= other.declared;
                existing.generated |= other.generated;
            },
        );
        collapse_facts(
            &mut self.expansions,
            |expansion| {
                (
                    expansion.range.start,
                    expansion.range.end,
                    expansion.call_range.start,
                    expansion.call_range.end,
                    expansion.macro_name.clone(),
                )
            },
            |existing, other| {
                if existing.produced.is_none() {
                    existing.produced = other.produced;
                }
                if existing.chain.len() < other.chain.len() {
                    existing.chain = other.chain;
                }
            },
        );
        collapse_facts(
            &mut self.supermacro_calls,
            |call| {
                (
                    call.range.start,
                    call.range.end,
                    call.call_range.start,
                    call.call_range.end,
                    call.macro_name.clone(),
                )
            },
            |existing, other| {
                if existing.produced.is_none() && other.produced.is_some() {
                    *existing = other;
                }
            },
        );
    }

    /// Returns the method call whose name covers `offset`.
    pub fn method_at(&self, offset: u32) -> Option<&MethodFacts> {
        self.methods.iter().find(|fact| fact.range.contains(offset))
    }

    /// Returns the field access whose name covers `offset`.
    pub fn field_at(&self, offset: u32) -> Option<&FieldFacts> {
        self.fields.iter().find(|fact| fact.range.contains(offset))
    }

    /// Returns the variant path whose range covers `offset`.
    pub fn variant_at(&self, offset: u32) -> Option<&VariantFacts> {
        self.variants
            .iter()
            .find(|fact| fact.range.contains(offset))
    }

    /// Returns the direct call whose callee covers `offset`.
    pub fn call_at(&self, offset: u32) -> Option<&CallFacts> {
        self.calls.iter().find(|fact| fact.range.contains(offset))
    }

    /// Returns the associated-constant read whose name covers `offset`.
    pub fn const_at(&self, offset: u32) -> Option<&ConstUseFacts> {
        self.constants
            .iter()
            .find(|fact| fact.range.contains(offset))
    }

    /// Returns every recorded method call.
    pub fn methods(&self) -> &[MethodFacts] {
        &self.methods
    }

    /// Returns every recorded field access.
    pub fn fields(&self) -> &[FieldFacts] {
        &self.fields
    }

    /// Returns every recorded variant path.
    pub fn variants(&self) -> &[VariantFacts] {
        &self.variants
    }

    /// Returns every recorded direct call.
    pub fn calls(&self) -> &[CallFacts] {
        &self.calls
    }

    /// Returns every recorded associated-constant read.
    pub fn constants(&self) -> &[ConstUseFacts] {
        &self.constants
    }

    /// Returns the local declaration or use whose range covers `offset`.
    pub fn local_at(&self, offset: u32) -> Option<(&LocalFacts, TextRange)> {
        self.locals
            .iter()
            .find_map(|local| local.range_at(offset).map(|range| (local, range)))
    }

    /// Returns every local declaration in source order.
    pub fn locals(&self) -> &[LocalFacts] {
        &self.locals
    }

    /// Returns every closure parameter pattern type hint in source order.
    pub fn pattern_hints(&self) -> &[PatternHintFacts] {
        &self.pattern_hints
    }

    /// Returns the smallest expression whose range covers `offset`.
    ///
    /// An expression end is exclusive, so an offset at the end of an expression
    /// selects the enclosing expression instead of the one that just ended.
    pub fn expression_at(&self, offset: u32) -> Option<&ExpressionFacts> {
        self.expressions
            .iter()
            .filter(|expression| expression.range.contains(offset))
            .min_by_key(|expression| (expression.range.len(), Reverse(expression.range.start)))
    }

    /// Returns every expression fact in source order.
    pub fn expressions(&self) -> &[ExpressionFacts] {
        &self.expressions
    }

    /// Returns every function, method, and closure return fact in source order.
    pub fn returns(&self) -> &[ReturnFacts] {
        &self.returns
    }

    /// Returns the macro call whose path covers `offset`.
    pub fn expansion_at(&self, offset: u32) -> Option<&CallExpansionFacts> {
        self.expansions
            .iter()
            .find(|expansion| expansion.range.contains(offset))
    }

    /// Returns every recorded macro call in source order.
    pub fn expansions(&self) -> &[CallExpansionFacts] {
        &self.expansions
    }

    /// Returns the supermacro invocation whose path covers `offset`.
    pub fn supermacro_call_at(&self, offset: u32) -> Option<&SupermacroCallFacts> {
        self.supermacro_calls
            .iter()
            .find(|call| call.range.contains(offset))
    }

    /// Returns every recorded supermacro invocation in source order.
    pub fn supermacro_calls(&self) -> &[SupermacroCallFacts] {
        &self.supermacro_calls
    }
}

/// Sorts one fact list and combines entries that describe the same construct.
fn collapse_facts<T, K: Ord>(
    items: &mut Vec<T>,
    key: impl Fn(&T) -> K,
    mut absorb: impl FnMut(&mut T, T),
) {
    if items.len() < 2 {
        return;
    }
    let mut combined = std::mem::take(items);
    combined.sort_by_key(&key);
    let mut merged: Vec<T> = Vec::with_capacity(combined.len());
    for fact in combined {
        if let Some(existing) = merged.last_mut()
            && key(existing) == key(&fact)
        {
            absorb(existing, fact);
            continue;
        }
        merged.push(fact);
    }
    *items = merged;
}

fn absorb_local(existing: &mut LocalFacts, other: LocalFacts) {
    existing.uses.extend(other.uses);
    existing.uses.sort_by_key(|range| (range.start, range.end));
    existing.uses.dedup();
    let richer_type = existing.ty_key.is_none() && other.ty_key.is_some();
    if existing.ty_key.is_none() {
        existing.ty_key = other.ty_key;
    }
    if existing.ty.is_none() || richer_type {
        existing.ty = other.ty;
    }
    if existing.callable.is_none() || richer_type {
        existing.callable = other.callable;
    }
    if existing.layout.is_none() || richer_type {
        existing.layout = other.layout;
    }
    if existing.declared_ty.is_none() {
        existing.declared_ty = other.declared_ty;
    }
    if existing.initializer.is_none() {
        existing.initializer = other.initializer;
    }
    if existing.binding_mode.is_none() {
        existing.binding_mode = other.binding_mode;
    }
    if existing.capture_storage.is_none() {
        existing.capture_storage = other.capture_storage;
    }
    if existing.scope.is_empty() {
        existing.scope = other.scope;
    }
    existing.mutable |= other.mutable;
    existing.generated |= other.generated;
}

fn absorb_expression(existing: &mut ExpressionFacts, other: ExpressionFacts) {
    let richer_type = existing.ty_key.is_none() && other.ty_key.is_some();
    if existing.ty_key.is_none() {
        existing.ty_key = other.ty_key;
    }
    if existing.ty.is_none() || richer_type {
        existing.ty = other.ty;
    }
    if existing.callable.is_none() || richer_type {
        existing.callable = other.callable;
    }
    if existing.layout.is_none() || richer_type {
        existing.layout = other.layout;
    }
    if existing.cast_from.is_none() {
        existing.cast_from = other.cast_from;
    }
    if existing.literal.is_none() {
        existing.literal = other.literal;
    }
    if existing.operation.is_none() {
        existing.operation = other.operation;
    }
}

fn absorb_method(existing: &mut MethodFacts, other: MethodFacts) {
    let richer_target = existing.target.is_none() && other.target.is_some();
    if existing.target.is_none() {
        existing.target = other.target;
    }
    if existing.receiver.is_none() || richer_target {
        existing.receiver = other.receiver;
    }
    if existing.receiver_key.is_none() || richer_target {
        existing.receiver_key = other.receiver_key;
    }
    if existing.return_ty.is_none() || richer_target {
        existing.return_ty = other.return_ty;
    }
    if richer_target {
        existing.origin = other.origin;
        existing.dispatch = other.dispatch;
        existing.intrinsic = other.intrinsic;
    }
    if existing.arguments.is_empty() || richer_target {
        existing.arguments = other.arguments;
    }
    if existing.substitutions.is_empty() || richer_target {
        existing.substitutions = other.substitutions;
    }
    if existing.parameter_names.is_empty() || richer_target {
        existing.parameter_names = other.parameter_names;
    }
    if existing.argument_ranges.is_empty() || richer_target {
        existing.argument_ranges = other.argument_ranges;
    }
    if existing.generic_arguments.is_empty() || richer_target {
        existing.generic_arguments = other.generic_arguments;
    }
    existing.explicit_generics |= other.explicit_generics;
    existing.generated |= other.generated;
}

fn absorb_field(existing: &mut FieldFacts, other: FieldFacts) {
    if existing.owner.is_empty() {
        existing.owner = other.owner;
    }
    if existing.ty.is_empty() {
        existing.ty = other.ty;
    }
    if existing.owner_key.is_none() {
        existing.owner_key = other.owner_key;
    }
    if existing.owner_layout.is_none() {
        existing.owner_layout = other.owner_layout;
    }
}

fn absorb_call(existing: &mut CallFacts, other: CallFacts) {
    if existing.return_ty.is_none() {
        existing.return_ty = other.return_ty;
    }
    if existing.return_key.is_none() {
        existing.return_key = other.return_key;
    }
    if existing.arguments.is_empty() {
        existing.arguments = other.arguments;
    }
    if existing.substitutions.is_empty() {
        existing.substitutions = other.substitutions;
    }
    if existing.parameter_names.is_empty() {
        existing.parameter_names = other.parameter_names;
    }
    if existing.argument_ranges.is_empty() {
        existing.argument_ranges = other.argument_ranges;
    }
    if existing.generic_arguments.is_empty() {
        existing.generic_arguments = other.generic_arguments;
    }
    existing.explicit_generics |= other.explicit_generics;
    existing.generated |= other.generated;
}

/// One supermacro invocation that ran for the requested file.
///
/// The record is the compiler's expansion record translated to stable values:
/// no `DefId`, `ModuleId`, context handle, or fingerprint crosses the boundary.
/// A failed invocation is recorded as well, so the editor can explain a
/// refusal at the call site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupermacroCallFacts {
    /// The range of the macro path, which is the hover subject.
    pub range: TextRange,
    /// The range of the whole call, arguments included.
    pub call_range: TextRange,
    /// The macro declaration the call resolved to.
    pub target: DeclKey,
    /// The macro name.
    pub macro_name: String,
    /// The invocation form.
    pub form: String,
    /// The grammar the definition promised.
    pub mode: String,
    /// The position the call occupied.
    pub position: String,
    /// The capabilities the declaration grants, sorted by name.
    pub grants: Vec<String>,
    /// The supermacro API version the definition was written against.
    pub api: u32,
    /// The effective step limit of the invocation.
    pub step_limit: u64,
    /// The effective heap limit of the invocation, in bytes.
    pub heap_limit: u64,
    /// Interpreter steps executed.
    pub steps: u64,
    /// Tokens the invocation emitted.
    pub tokens: u64,
    /// Host operations dispatched.
    pub host_calls: u64,
    /// Invocations entered, including this one and its callees.
    pub expansions: u64,
    /// How many diagnostics the run reported.
    pub diagnostics: u32,
    /// Whether the invocation refused the call.
    pub failed: bool,
    /// What the invocation produced, when a runtime ran it.
    ///
    /// The editor's own lowering does not run a macro program, so a supermacro
    /// call answered from a header-only snapshot has no production to report;
    /// a declarative call does, because its engine needs no compiled body.
    pub produced: Option<ProducedFacts>,
}

/// One macro call that expanded in the requested file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallExpansionFacts {
    /// The range of the macro path, which is the hover subject.
    pub range: TextRange,
    /// The range of the whole call, arguments included.
    pub call_range: TextRange,
    /// The macro declaration the call resolved to.
    pub target: DeclKey,
    /// The macro name.
    pub macro_name: String,
    /// The position the macro produces.
    pub output: String,
    /// The zero-based index of the rule that matched.
    pub rule_index: usize,
    /// The matched rule, rendered as `matcher => template`.
    pub rule: String,
    /// The macros whose expansions contain this call, outermost first.
    pub chain: Vec<String>,
    /// What the call produced, when its body was lowered here.
    pub produced: Option<ProducedFacts>,
}

/// One resolved method call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeprecationFacts {
    /// The release that deprecated the declaration.
    pub since: String,
    /// Optional migration guidance.
    pub note: Option<String>,
    /// Optional replacement name.
    pub replacement: Option<String>,
}

/// One resolved method call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodFacts {
    /// The range of the method name in the requested file.
    pub range: TextRange,
    /// The selected declaration, unless the method is an intrinsic.
    pub target: Option<DeclKey>,
    /// The method name.
    pub name: String,
    /// The concrete receiver type.
    pub receiver: Option<String>,
    /// The nominal receiver identity after references and raw pointers.
    pub receiver_key: Option<DeclKey>,
    /// Argument types after the receiver.
    pub arguments: Vec<String>,
    /// The result type.
    pub return_ty: Option<String>,
    /// Concrete substitutions recorded for the call.
    pub substitutions: Vec<String>,
    /// Parameter names after the receiver, in source order.
    pub parameter_names: Vec<String>,
    /// Argument ranges after the receiver, in source order.
    pub argument_ranges: Vec<TextRange>,
    /// Inferred arguments for the method's own generic parameters.
    pub generic_arguments: Vec<GenericArgumentFacts>,
    /// Whether the call wrote explicit method type arguments.
    pub explicit_generics: bool,
    /// Whether the call site was generated by a macro expansion.
    pub generated: bool,
    /// The package origin of the selected declaration.
    pub origin: Origin,
    /// Whether the call selects a compiler intrinsic.
    pub intrinsic: bool,
    /// How the selected method is dispatched.
    pub dispatch: Dispatch,
}

/// One inferred argument for a function's or method's own generic parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenericArgumentFacts {
    /// The declared generic parameter name.
    pub parameter: String,
    /// The concrete inferred type, rendered in source syntax.
    pub ty: String,
}

/// How a method call reaches its implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    /// A method declared by an inherent implementation.
    Inherent,
    /// A method declared by a trait implementation.
    TraitImpl,
    /// The trait's default body, with no implementation override.
    DefaultTrait,
    /// A method reached through a type-parameter bound.
    TraitBound,
    /// A method called through a trait-object vtable.
    Dynamic,
    /// A method from the compiler-owned intrinsic catalog.
    Intrinsic,
}

impl Dispatch {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Inherent => "inherent",
            Self::TraitImpl => "trait implementation",
            Self::DefaultTrait => "default trait method",
            Self::TraitBound => "trait bound",
            Self::Dynamic => "dynamic dispatch",
            Self::Intrinsic => "intrinsic",
        }
    }
}

/// One resolved field access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantFacts {
    /// The range of the variant path in the requested file.
    pub range: TextRange,
    /// The variant declaration.
    pub target: DeclKey,
    /// The variant name.
    pub name: String,
}

/// One resolved read of an associated constant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstUseFacts {
    /// The range of the constant name in the requested file.
    pub range: TextRange,
    /// The declaration that answers the read.
    ///
    /// The implementation's definition when it supplies the value, so hover can
    /// show what the compiler evaluates; the trait's declaration otherwise,
    /// which is what a required constant and an open parameter resolve to.
    pub target: DeclKey,
    /// The rendered type of the read.
    pub ty: Option<String>,
}

/// One resolved field access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldFacts {
    /// The range of the field name in the requested file.
    pub range: TextRange,
    /// The field declaration.
    pub target: DeclKey,
    /// The field name.
    pub name: String,
    /// The field's owner type.
    pub owner: String,
    /// The field's declared type.
    pub ty: String,
    /// The nominal owner identity after references and raw pointers.
    pub owner_key: Option<DeclKey>,
    /// The layout of the concrete owner type.
    pub owner_layout: Option<LayoutFacts>,
}

/// One resolved direct call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallFacts {
    /// The range of the callee in the requested file.
    pub range: TextRange,
    /// The selected declaration.
    pub target: DeclKey,
    /// The callee name.
    pub name: String,
    /// Argument types at the call.
    pub arguments: Vec<String>,
    /// The result type.
    pub return_ty: Option<String>,
    /// The nominal identity of the result type after references.
    pub return_key: Option<DeclKey>,
    /// Concrete substitutions recorded for the call.
    pub substitutions: Vec<String>,
    /// Parameter names after an explicit receiver, in source order.
    pub parameter_names: Vec<String>,
    /// Argument ranges after an explicit receiver, in source order.
    pub argument_ranges: Vec<TextRange>,
    /// Inferred arguments for the function's own generic parameters.
    pub generic_arguments: Vec<GenericArgumentFacts>,
    /// Whether the call wrote explicit function type arguments.
    pub explicit_generics: bool,
    /// Whether the call site was generated by a macro expansion.
    pub generated: bool,
    /// The package origin of the selected declaration.
    pub origin: Origin,
}

/// What kind of callable a return fact describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReturnKind {
    /// A free function.
    Function,
    /// An inherent or trait method.
    Method,
    /// A closure expression.
    Closure,
}

/// The checked return type and insertion position of one callable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnFacts {
    /// The declaration name range, or the whole closure expression.
    pub range: TextRange,
    /// The first byte of the root body block.
    pub position: u32,
    /// The checked return type, when it is concrete.
    pub ty: Option<String>,
    /// The nominal identity of the return type after references.
    pub ty_key: Option<DeclKey>,
    /// Whether the source wrote a return type.
    pub declared: bool,
    /// What kind of callable this is.
    pub kind: ReturnKind,
    /// Whether the callable was generated by a macro expansion.
    pub generated: bool,
}

/// The package origin of a semantic target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A package of the current workspace.
    Workspace,
    /// A dependency package.
    Dependency,
    /// The standard library.
    Stdlib,
    /// A compiler intrinsic.
    Intrinsic,
}

impl Origin {
    /// Returns the display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Dependency => "dependency",
            Self::Stdlib => "stdlib",
            Self::Intrinsic => "intrinsic",
        }
    }
}

/// One revision-bound semantic snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticSnapshot {
    /// The requested package's facts.
    pub package: Arc<PackageSemantics>,
    /// The requested file's body facts.
    pub file: Arc<FileSemantics>,
}

impl FileSemantics {
    /// Builds a snapshot with only return facts, for cache accounting tests.
    #[cfg(test)]
    pub(crate) fn test_with_returns(returns: Vec<ReturnFacts>) -> Self {
        Self {
            returns,
            ..Self::default()
        }
    }
}

impl SemanticSnapshot {
    /// Returns an empty snapshot for a file outside a complete package.
    pub(crate) fn empty() -> Self {
        Self {
            package: Arc::new(PackageSemantics::default()),
            file: Arc::new(FileSemantics::default()),
        }
    }
}

/// The stable key of every declaration and member.
pub(crate) type DeclarationKeys = HashMap<DefId, DeclKey>;

pub(super) fn declarations_keys(hir: &Hir, files: &SpanFiles) -> DeclarationKeys {
    let mut item_keys = collect_keys(hir, files);
    let mut impl_methods = std::collections::HashSet::new();
    for implementation in hir.inherent_impls() {
        impl_methods.extend(implementation.methods.iter().map(|(_, def)| *def));
    }
    for implementation in hir.ty_ctxt().trait_impls() {
        impl_methods.extend(implementation.methods.iter().map(|(_, def)| *def));
    }
    let mut keys = HashMap::new();
    let mut member_ordinals: HashMap<(FileId, MemberKind, Symbol), u32> = HashMap::new();
    let mut external_ordinals: HashMap<(FileId, DefKind, Symbol), u32> = HashMap::new();
    for (def, data) in hir.definitions().iter_enumerated() {
        let builtin = data.file.is_none();
        let file = if builtin {
            builtin_owner_file(hir, files, data.package)
        } else {
            files.get(data.span.file())
        };
        if let Some(key) = item_keys.remove(&def) {
            keys.insert(def, DeclKey::from_item(key));
            continue;
        }
        if builtin {
            match data.kind {
                DefKind::Trait | DefKind::Enum | DefKind::OpaqueType => {
                    let ordinal = external_ordinals
                        .entry((file, data.kind, data.name))
                        .or_insert(0);
                    keys.insert(
                        def,
                        DeclKey::from_item(super::declaration::ItemKey {
                            file,
                            kind: data.kind,
                            name: data.name,
                            ordinal: *ordinal,
                        }),
                    );
                    *ordinal += 1;
                }
                _ => {
                    if let Some(member) = member_kind(hir, &impl_methods, def) {
                        let ordinal = member_ordinals
                            .entry((file, member, data.name))
                            .or_insert(0);
                        keys.insert(def, DeclKey::member(file, member, data.name, *ordinal));
                        *ordinal += 1;
                    }
                }
            }
            continue;
        }
        if let Some(member) = member_kind(hir, &impl_methods, def) {
            let ordinal = member_ordinals
                .entry((file, member, data.name))
                .or_insert(0);
            keys.insert(def, DeclKey::member(file, member, data.name, *ordinal));
            *ordinal += 1;
            continue;
        }
        if matches!(data.kind, DefKind::ExternFunction | DefKind::ExternStatic) {
            let ordinal = external_ordinals
                .entry((file, data.kind, data.name))
                .or_insert(0);
            keys.insert(
                def,
                DeclKey::from_item(super::declaration::ItemKey {
                    file,
                    kind: data.kind,
                    name: data.name,
                    ordinal: *ordinal,
                }),
            );
            *ordinal += 1;
        }
    }
    keys
}

/// Returns a source file that belongs to `package` for compiler-provided keys.
///
/// Built-in declarations have no source file. Their keys still need a file
/// whose package is the package that owns them, so `package_of` and the
/// semantic lookups find the synthetic facts in the same package.
fn builtin_owner_file(hir: &Hir, files: &SpanFiles, package: PackageId) -> FileId {
    hir.source_files()
        .into_iter()
        .find_map(|source| {
            let module = hir.module_of_file(source)?;
            (hir.module(module).package == package).then(|| files.get(source))
        })
        .unwrap_or_else(|| files.primary())
}

fn member_kind(
    hir: &Hir,
    impl_methods: &std::collections::HashSet<DefId>,
    def: DefId,
) -> Option<MemberKind> {
    let data = hir.definitions().get(def);
    match data.kind {
        DefKind::Field => Some(MemberKind::Field),
        DefKind::Variant => Some(MemberKind::Variant),
        DefKind::TraitMethod => Some(MemberKind::TraitMethod),
        DefKind::AssocType => Some(MemberKind::AssocType),
        DefKind::AssocConst => Some(MemberKind::AssocConst),
        DefKind::Function if impl_methods.contains(&def) => Some(MemberKind::ImplMethod),
        _ => None,
    }
}

pub(super) fn build_package(
    hir: &Hir,
    results: &TypeckResults,
    package_index: usize,
    keys: &DeclarationKeys,
    files: &SpanFiles,
    interner: &Interner,
) -> PackageSemantics {
    let package = PackageId::from_usize(package_index);
    let mut items = BTreeMap::new();
    let mut builtin_traits = BTreeMap::new();
    let mut builtin_types = BTreeMap::new();
    for (def, data) in hir.definitions().iter_enumerated() {
        if data.package != package || data.kind.is_local() || data.kind == DefKind::GenericParam {
            continue;
        }
        let Some(&key) = keys.get(&def) else {
            continue;
        };
        if data.file.is_none() {
            let is_builtin_item = matches!(
                data.kind,
                DefKind::Trait | DefKind::Enum | DefKind::OpaqueType
            );
            if !is_builtin_item {
                continue;
            }
            let facts = build_item(hir, results, def, key, keys, files, interner);
            let name = facts.name.clone();
            if data.kind == DefKind::Trait {
                builtin_traits.insert(name, facts);
            } else {
                builtin_types.insert(name, facts);
            }
            continue;
        }
        let facts = build_item(hir, results, def, key, keys, files, interner);
        items.insert(key, facts);
    }
    let primitive_impls = build_primitive_impls(hir, results, package, keys, interner);
    PackageSemantics {
        items,
        builtin_traits,
        builtin_types,
        primitive_impls,
        complete: true,
    }
}

/// Collects the members of impl blocks whose self type has no declaration.
///
/// An inherent `impl str` and a trait impl on a primitive attach their methods
/// to a builtin type, which has no `ItemFacts` to own them. The methods are
/// keyed by the rendered self type so member lookup can find them.
fn build_primitive_impls(
    hir: &Hir,
    results: &TypeckResults,
    package: PackageId,
    keys: &DeclarationKeys,
    interner: &Interner,
) -> BTreeMap<String, Vec<MemberFacts>> {
    let ctxt = hir.ty_ctxt();
    let mut impls: BTreeMap<String, Vec<MemberFacts>> = BTreeMap::new();
    for implementation in hir.inherent_impls() {
        if hir.definitions().get(implementation.def).package != package {
            continue;
        }
        let params = generic_param_names(interner, &implementation.generics.params);
        let Some(ty) = primitive_self_ty(interner, ctxt, implementation.self_ty, &params) else {
            continue;
        };
        let members = impls.entry(ty).or_default();
        for (_, method) in &implementation.methods {
            if let Some(facts) = member_facts(hir, results, *method, keys, None, interner) {
                members.push(facts);
            }
        }
        for (_, constant) in &implementation.constants {
            if let Some(facts) = member_facts(hir, results, *constant, keys, None, interner) {
                members.push(facts);
            }
        }
    }
    for implementation in ctxt.trait_impls() {
        if hir.definitions().get(implementation.def).package != package {
            continue;
        }
        let params = generic_param_names(interner, &implementation.generics.params);
        let Some(ty) = primitive_self_ty(interner, ctxt, implementation.trait_ref.self_ty, &params)
        else {
            continue;
        };
        let trait_visibility = hir
            .definitions()
            .get(implementation.trait_ref.trait_def)
            .visibility;
        let members = impls.entry(ty).or_default();
        let mut overridden: Vec<Symbol> = implementation
            .methods
            .iter()
            .map(|(name, _)| *name)
            .collect();
        for (_, method) in &implementation.methods {
            if let Some(mut facts) = member_facts(hir, results, *method, keys, None, interner) {
                facts.effective_visibility =
                    stronger_visibility(facts.effective_visibility, trait_visibility);
                members.push(facts);
            }
        }
        for &(_, constant) in &implementation.assoc_consts {
            if let Some(mut facts) = member_facts(hir, results, constant, keys, None, interner) {
                facts.effective_visibility =
                    stronger_visibility(facts.effective_visibility, trait_visibility);
                members.push(facts);
            }
        }
        if let Some(trait_data) = ctxt.trait_def(implementation.trait_ref.trait_def) {
            overridden.sort_unstable();
            for method in &trait_data.methods {
                if overridden.contains(&method.name) {
                    continue;
                }
                if let Some(mut facts) =
                    member_facts(hir, results, method.def, keys, None, interner)
                {
                    facts.effective_visibility =
                        stronger_visibility(facts.effective_visibility, trait_visibility);
                    members.push(facts);
                }
            }
        }
    }
    impls
}

/// Returns the source names of an impl block's generic parameters.
fn generic_param_names(interner: &Interner, params: &[GenericParamDef]) -> Vec<String> {
    params
        .iter()
        .map(|parameter| hir_display_name(interner, parameter.name))
        .collect()
}

/// Returns the rendered name of a self type that has no declaration.
///
/// An aggregate owns its members through its own declaration, so only a type
/// without one is keyed here: a builtin, a structural type, a parameter, or any
/// reference. A reference is included because a trait impl on `*mut W` belongs
/// to the pointer, not to the aggregate it points to.
///
/// Every generic parameter of the impl is marked as `$T`, so a concrete
/// receiver such as `*[i32]` matches `impl<T> Hash for *[T]` without matching
/// an impl for a different slice.
fn primitive_self_ty(
    interner: &Interner,
    ctxt: &TyCtxt,
    ty: TyId,
    params: &[String],
) -> Option<String> {
    let rendered = match ctxt.kind(ty) {
        TyKind::Bool
        | TyKind::Char
        | TyKind::Str
        | TyKind::Int(_)
        | TyKind::Uint(_)
        | TyKind::Float(_)
        | TyKind::Slice { .. }
        | TyKind::Array { .. }
        | TyKind::Tuple(_)
        | TyKind::Unit
        | TyKind::Param(_)
        | TyKind::Ref { .. }
        | TyKind::RawPtr { .. } => display(interner, ctxt, ty),
        _ => return None,
    };
    Some(mark_params(&rendered, params))
}

/// Marks each identifier that names an impl parameter as `$name`.
fn mark_params(rendered: &str, params: &[String]) -> String {
    if params.is_empty() {
        return rendered.to_owned();
    }
    let mut output = String::with_capacity(rendered.len());
    let mut token = String::new();
    for character in rendered.chars() {
        if character == '_' || character.is_alphanumeric() {
            token.push(character);
            continue;
        }
        flush_param(&mut token, &mut output, params);
        output.push(character);
    }
    flush_param(&mut token, &mut output, params);
    output
}

fn flush_param(token: &mut String, output: &mut String, params: &[String]) {
    if token.is_empty() {
        return;
    }
    if params.iter().any(|parameter| parameter == token) {
        output.push('$');
    }
    output.push_str(token);
    token.clear();
}

fn build_item(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    key: DeclKey,
    keys: &DeclarationKeys,
    files: &SpanFiles,
    interner: &Interner,
) -> ItemFacts {
    let data = hir.definitions().get(def);
    let ctxt = hir.ty_ctxt();
    let name = hir_display_name(interner, data.name);
    let generics = render_generics(ctxt, hir, def, interner);
    let callable = item_callable_facts(hir, results, def, &name, data.kind, interner);
    let signature = callable
        .as_ref()
        .map(|facts| facts.declaration().text.clone())
        .or_else(|| semantic_signature(hir, results, def, &name, data.kind, interner));
    let return_ty = results
        .signature(def)
        .and_then(|signature| display_ty(interner, ctxt, signature.ret));
    let ty = item_type(hir, def, interner, ctxt);
    let layout = item_layout(hir, def, ctxt);
    let (mut members, traits, supertraits) = item_members(hir, results, def, keys, interner);
    // A variant is reachable exactly where its enum is. A field is reachable
    // only where both its owner and its own visibility allow, so the smaller
    // of the two is the effective one. The definition table records the
    // default `private` for a variant, which is why the owner replaces it.
    for member in &mut members {
        match member.kind {
            MemberKind::Variant => member.effective_visibility = data.visibility,
            MemberKind::Field => {
                member.effective_visibility =
                    weaker_visibility(member.effective_visibility, data.visibility);
            }
            _ => {}
        }
        for field in &mut member.fields {
            field.effective_visibility =
                weaker_visibility(field.effective_visibility, data.visibility);
        }
    }
    let type_target = if data.kind == DefKind::TypeAlias {
        hir.type_alias_target(def)
            .and_then(|target| nominal_ty_key(hir, keys, target))
    } else {
        None
    };
    let (deref_target, deref_target_key) = item_deref_target(hir, def, keys, interner);
    ItemFacts {
        key,
        name,
        kind: data.kind,
        signature,
        callable,
        return_ty,
        ty,
        generics,
        visibility: data.visibility,
        deprecation: deprecation_facts(data.deprecated, interner),
        cfg: data.cfg.map(|cfg| hir_display_name(interner, cfg)),
        layout,
        members,
        traits,
        supertraits,
        type_target,
        deref_target,
        deref_target_key,
        expanded_from: data
            .expansion
            .and_then(|trace| expansion_facts(hir, files, trace, interner)),
        macro_facts: macro_facts(hir, def, interner),
    }
}

/// Returns the authoring contract of a `@supermacro` declaration.
///
/// The values come from the attribute the compiler validated, so the editor
/// reports the same form, mode, grants, and budget a call runs with. A
/// declaration whose contract was rejected still has a form and optional API,
/// which is what lets the editor explain the rejection at the name.
pub(super) fn macro_facts(hir: &Hir, def: DefId, interner: &Interner) -> Option<MacroFacts> {
    let spec = hir.supermacro_spec(def)?;
    let mut grants: Vec<String> = seal_attributes::Capability::ALL
        .iter()
        .filter(|capability| spec.grants(**capability))
        .map(|capability| capability.name().to_owned())
        .collect();
    grants.sort();
    let mut helpers: Vec<String> = spec
        .helpers
        .declarations
        .iter()
        .map(|declaration| hir_display_name(interner, declaration.name))
        .collect();
    helpers.sort();
    helpers.dedup();
    let mut item_helpers: Vec<String> = spec
        .helpers
        .declarations
        .iter()
        .filter(|declaration| declaration.item_level)
        .map(|declaration| hir_display_name(interner, declaration.name))
        .collect();
    item_helpers.sort();
    item_helpers.dedup();
    let mut member_helpers: Vec<String> = spec
        .helpers
        .declarations
        .iter()
        .filter(|declaration| !declaration.item_level)
        .map(|declaration| hir_display_name(interner, declaration.name))
        .collect();
    member_helpers.sort();
    member_helpers.dedup();
    Some(MacroFacts {
        form: spec.form.name().to_owned(),
        mode: hir
            .supermacro_mode(def)
            .map(|mode| hir_display_name(interner, mode)),
        grants,
        api: spec.api,
        step_limit: spec.budget.steps(),
        heap_bytes: spec.budget.heap_bytes(),
        helpers,
        item_helpers,
        member_helpers,
        signature: spec
            .signature
            .as_ref()
            .map(|signature| MacroSignatureFacts {
                text: signature.render(interner),
                parameters: signature
                    .parameters
                    .iter()
                    .map(|parameter| MacroParameterFacts {
                        name: parameter.name,
                        kind: parameter.kind,
                        marker: parameter.marker,
                    })
                    .collect(),
            }),
    })
}

/// Returns the facts of what one invocation produced, as the editor reports it.
///
/// The type is the one type checking gave the node the expansion became, so it
/// includes what the surrounding code inferred. A pattern and a statement list
/// have no single type of their own, and the record still says the call
/// produced them.
fn produced_facts(
    hir: &Hir,
    results: &TypeckResults,
    body: &seal_hir::Body,
    keys: &DeclarationKeys,
    interner: &Interner,
    produced: Produced,
) -> ProducedFacts {
    let ty = match produced {
        // A produced node carries the template's span, so its type is the one
        // checking recorded for it rather than a coercion result: read the
        // produced table first and fall back to the coercion table.
        Produced::Expr(expr) => results
            .produced_ty(body, expr)
            .or_else(|| results.expr_ty(body, expr)),
        Produced::Ty(ty) => Some(ty),
        Produced::Pattern(_) | Produced::Statements { .. } => None,
    };
    ProducedFacts {
        ty: ty.map(|ty| display(interner, hir.ty_ctxt(), ty)),
        ty_key: ty.and_then(|ty| nominal_ty_key(hir, keys, ty)),
        layout: ty.and_then(|ty| layout_of_ty(hir.ty_ctxt(), ty)),
    }
}

/// Returns the nominal declaration a type names after references and raw
/// pointers.
///
/// A pointer, a reference, and an array are transparent here because member
/// lookup follows the pointee before applying its own array or slice rules.
pub(super) fn nominal_ty_key(hir: &Hir, keys: &DeclarationKeys, ty: TyId) -> Option<DeclKey> {
    let ctxt = hir.ty_ctxt();
    match ctxt.kind(ty) {
        TyKind::Adt { adt, .. } => keys.get(&ctxt.adt(adt).def).copied(),
        TyKind::Opaque { def, .. } => keys.get(&def).copied(),
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
            nominal_ty_key(hir, keys, pointee)
        }
        _ => None,
    }
}

/// Returns the rendered target and nominal identity of a `Deref` impl.
fn item_deref_target(
    hir: &Hir,
    def: DefId,
    keys: &DeclarationKeys,
    interner: &Interner,
) -> (Option<String>, Option<DeclKey>) {
    let ctxt = hir.ty_ctxt();
    let deref = hir.protocol_trait(Protocol::Deref);
    let target_assoc = hir.protocol_defs().target();
    for implementation in ctxt.trait_impls() {
        if implementation.trait_ref.trait_def != deref {
            continue;
        }
        if adt_def_of(ctxt, implementation.trait_ref.self_ty) != Some(def) {
            continue;
        }
        let Some(target) = implementation.assoc_ty(target_assoc) else {
            continue;
        };
        return (
            display_ty(interner, ctxt, target),
            nominal_ty_key(hir, keys, target),
        );
    }
    (None, None)
}

/// Returns the compact expansion origin of a generated declaration.
fn expansion_facts(
    hir: &Hir,
    files: &SpanFiles,
    trace: u32,
    interner: &Interner,
) -> Option<ExpansionFacts> {
    let record = hir.expansion(trace)?;
    let data = hir.definitions().get(record.definition);
    Some(ExpansionFacts {
        macro_name: hir_display_name(interner, data.name),
        call_file: files.get(record.call_span.file()),
        call_range: span_range(record.call_span),
        chain: expansion_chain(hir, trace, interner),
    })
}

/// Returns the macro names of an expansion and its ancestors, outermost first.
fn expansion_chain(hir: &Hir, trace: u32, interner: &Interner) -> Vec<String> {
    let mut chain = Vec::new();
    let mut current = Some(trace);
    while let Some(trace) = current {
        let Some(record) = hir.expansion(trace) else {
            break;
        };
        let data = hir.definitions().get(record.definition);
        chain.push(hir_display_name(interner, data.name));
        current = record.parent;
    }
    chain.reverse();
    chain
}

fn item_members(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    keys: &DeclarationKeys,
    interner: &Interner,
) -> (Vec<MemberFacts>, Vec<String>, Vec<String>) {
    let mut members = Vec::new();
    let mut traits = Vec::new();
    let mut supertraits = Vec::new();
    let ctxt = hir.ty_ctxt();
    if let Some(adt) = hir.adt(def) {
        let data = ctxt.adt(adt);
        for field in &data.fields {
            if let Some(facts) =
                member_facts(hir, results, field.def, keys, Some(field.ty), interner)
            {
                members.push(facts);
            }
        }
        for variant in &data.variants {
            if let Some(mut facts) = member_facts(hir, results, variant.def, keys, None, interner) {
                facts.fields = variant
                    .fields
                    .iter()
                    .filter_map(|field| {
                        member_facts(hir, results, field.def, keys, Some(field.ty), interner)
                    })
                    .collect();
                members.push(facts);
            }
        }
        for implementation in hir.inherent_impls() {
            if adt_def_of(ctxt, implementation.self_ty) != Some(def) {
                continue;
            }
            for (_, method) in &implementation.methods {
                if let Some(facts) = member_facts(hir, results, *method, keys, None, interner) {
                    members.push(facts);
                }
            }
        }
        for constant in inherent_constants(hir, def) {
            if let Some(facts) = member_facts(hir, results, constant, keys, None, interner) {
                members.push(facts);
            }
        }
        for implementation in ctxt.trait_impls() {
            if adt_def_of(ctxt, implementation.trait_ref.self_ty) != Some(def) {
                continue;
            }
            if let Some(trait_facts) = trait_name(hir, &implementation, interner) {
                traits.push(trait_facts);
            }
            let trait_visibility = hir
                .definitions()
                .get(implementation.trait_ref.trait_def)
                .visibility;
            for (_, method) in &implementation.methods {
                if let Some(mut facts) = member_facts(hir, results, *method, keys, None, interner) {
                    facts.effective_visibility =
                        stronger_visibility(facts.effective_visibility, trait_visibility);
                    members.push(facts);
                }
            }
            let mut overridden: Vec<Symbol> = implementation
                .methods
                .iter()
                .map(|(name, _)| *name)
                .collect();
            for (assoc, ty) in &implementation.assoc_types {
                if let Some(mut facts) =
                    member_facts(hir, results, *assoc, keys, Some(*ty), interner)
                {
                    facts.effective_visibility =
                        stronger_visibility(facts.effective_visibility, trait_visibility);
                    members.push(facts);
                }
            }
            for (_, constant) in &implementation.assoc_consts {
                if let Some(mut facts) = member_facts(hir, results, *constant, keys, None, interner)
                {
                    facts.effective_visibility =
                        stronger_visibility(facts.effective_visibility, trait_visibility);
                    members.push(facts);
                }
            }
            if let Some(trait_data) = ctxt.trait_def(implementation.trait_ref.trait_def) {
                overridden.sort_unstable();
                for method in &trait_data.methods {
                    if overridden.contains(&method.name) {
                        continue;
                    }
                    if let Some(mut facts) =
                        member_facts(hir, results, method.def, keys, None, interner)
                    {
                        facts.effective_visibility =
                            stronger_visibility(facts.effective_visibility, trait_visibility);
                        members.push(facts);
                    }
                }
                // A constant the implementation omits is inherited from the
                // trait's default, exactly like a default method.
                for constant in &trait_data.assoc_consts {
                    if implementation.assoc_const(constant.def).is_some() {
                        continue;
                    }
                    if let Some(mut facts) =
                        member_facts(hir, results, constant.def, keys, None, interner)
                    {
                        facts.effective_visibility =
                            stronger_visibility(facts.effective_visibility, trait_visibility);
                        members.push(facts);
                    }
                }
            }
        }
    }
    if let Some(trait_data) = hir.trait_definition(def) {
        let trait_visibility = hir.definitions().get(def).visibility;
        for reference in &trait_data.supertraits {
            if let Some(text) = render_trait_ref(hir, reference, interner) {
                supertraits.push(text);
            }
        }
        for method in &trait_data.methods {
            if let Some(mut facts) = member_facts(hir, results, method.def, keys, None, interner) {
                facts.effective_visibility =
                    stronger_visibility(facts.effective_visibility, trait_visibility);
                members.push(facts);
            }
        }
        for assoc in &trait_data.assoc_types {
            if let Some(facts) = member_facts(hir, results, assoc.def, keys, None, interner) {
                members.push(facts);
            }
        }
        for constant in &trait_data.assoc_consts {
            if let Some(facts) = member_facts(hir, results, constant.def, keys, None, interner) {
                members.push(facts);
            }
        }
    }
    (members, traits, supertraits)
}

/// Returns the constants a type declares in its inherent impl blocks, in source
/// order.
///
/// An inherent constant is registered with the type, so its parent is the type
/// and not the block that holds it; a trait constant keeps the trait as its
/// parent and is reached through the implementation instead.
fn inherent_constants(hir: &Hir, type_def: DefId) -> Vec<DefId> {
    hir.definitions()
        .iter_enumerated()
        .filter(|(_, data)| data.parent == Some(type_def) && data.kind == DefKind::AssocConst)
        .map(|(def, _)| def)
        .collect()
}

fn member_facts(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    keys: &DeclarationKeys,
    ty: Option<TyId>,
    interner: &Interner,
) -> Option<MemberFacts> {
    let key = *keys.get(&def)?;
    let data = hir.definitions().get(def);
    let mut name = hir_display_name(interner, data.name);
    if data.kind == DefKind::Field
        && let Some(positional) = name.strip_prefix('#')
    {
        name = positional.to_owned();
    }
    let kind = match key.kind {
        super::declaration::DeclKind::Member(kind) => kind,
        super::declaration::DeclKind::Item(_) => return None,
    };
    let callable = item_callable_facts(hir, results, def, &name, data.kind, interner);
    let signature = callable
        .as_ref()
        .map(|facts| facts.declaration().text.clone())
        .or_else(|| semantic_signature(hir, results, def, &name, data.kind, interner));
    Some(MemberFacts {
        key,
        name: name.clone(),
        kind,
        visibility: data.visibility,
        effective_visibility: data.visibility,
        deprecation: deprecation_facts(data.deprecated, interner),
        cfg: data.cfg.map(|cfg| hir_display_name(interner, cfg)),
        ty: match ty {
            Some(ty) => Some(display(interner, hir.ty_ctxt(), ty)),
            // A constant carries its declared type, which comes from the body
            // of a definition or from the trait record of a declaration.
            None if data.kind == DefKind::AssocConst => {
                item_type(hir, def, interner, hir.ty_ctxt())
            }
            None => None,
        },
        signature,
        callable,
        params: member_params(hir, results, def, interner),
        return_ty: results
            .signature(def)
            .and_then(|signature| display_ty(interner, hir.ty_ctxt(), signature.ret)),
        return_ty_key: results
            .signature(def)
            .and_then(|signature| nominal_ty_key(hir, keys, signature.ret)),
        generics: member_generics(hir, results, def, interner),
        fields: Vec::new(),
        has_receiver: member_has_receiver(hir, def, interner),
        has_body: hir.body_of(def).is_some(),
    })
}

/// Returns a user-visible parameter name, hiding synthetic parameter slots.
fn parameter_name(hir: &Hir, interner: &Interner, param: &seal_hir::ParamData) -> Option<String> {
    if hir.is_synthetic_param(param.def) {
        return None;
    }
    let name = hir_display_name(interner, hir.definitions().get(param.def).name);
    (!name.is_empty()).then_some(name)
}

/// Returns whether a function takes an explicit receiver.
///
/// Trait declarations keep their receiver in the semantic trait definition,
/// and a default method has a body whose first parameter is `self`. The HIR
/// receiver table covers implementation methods, so both paths are needed.
fn member_has_receiver(hir: &Hir, def: DefId, interner: &Interner) -> bool {
    if hir.receiver(def).is_some() {
        return true;
    }
    if let Some(body) = hir.body_of(def) {
        if let Some(param) = body.params.first() {
            if parameter_name(hir, interner, param).as_deref() == Some("self") {
                return true;
            }
        }
    }
    let data = hir.definitions().get(def);
    let Some(parent) = data.parent else {
        return false;
    };
    hir.trait_definition(parent).is_some_and(|trait_data| {
        trait_data
            .methods
            .iter()
            .any(|method| method.def == def && method.receiver.is_some())
    })
}

/// Returns the visible parameters of a function after its receiver.
fn member_params(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    interner: &Interner,
) -> Vec<MemberParamFacts> {
    let Some(signature) = results.signature(def) else {
        return Vec::new();
    };
    let body = hir.body_of(def);
    let declared = hir.declared_signature(def);
    let skip = usize::from(member_has_receiver(hir, def, interner));
    signature
        .params
        .iter()
        .enumerate()
        .skip(skip)
        .map(|(index, ty)| MemberParamFacts {
            name: body
                .and_then(|body| body.params.get(index))
                .and_then(|param| parameter_name(hir, interner, param))
                .or_else(|| {
                    declared
                        .and_then(|declared| declared.param_names.get(index))
                        .map(|name| hir_display_name(interner, *name))
                        .filter(|name| !name.is_empty())
                })
                .unwrap_or_else(|| "arg".to_owned()),
            ty: display(interner, hir.ty_ctxt(), *ty),
        })
        .collect()
}

/// Returns the member's own generic parameter names, without bounds.
fn member_generics(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    interner: &Interner,
) -> Vec<String> {
    let _ = results;
    let Some(generics) = hir.ty_ctxt().generics(def) else {
        return Vec::new();
    };
    generics
        .params
        .iter()
        .filter(|param| !param.is_self)
        .map(|param| hir_display_name(interner, param.name))
        .filter(|name| !name.is_empty() && name != "Self")
        .collect()
}

/// Returns the weaker of two visibility levels.
fn weaker_visibility(left: Visibility, right: Visibility) -> Visibility {
    match (left, right) {
        (Visibility::Private, _) | (_, Visibility::Private) => Visibility::Private,
        (Visibility::Internal, _) | (_, Visibility::Internal) => Visibility::Internal,
        _ => Visibility::Public,
    }
}

/// Returns the stronger of two visibility levels.
fn stronger_visibility(left: Visibility, right: Visibility) -> Visibility {
    match (left, right) {
        (Visibility::Public, _) | (_, Visibility::Public) => Visibility::Public,
        (Visibility::Internal, _) | (_, Visibility::Internal) => Visibility::Internal,
        _ => Visibility::Private,
    }
}

fn item_type(hir: &Hir, def: DefId, interner: &Interner, ctxt: &TyCtxt) -> Option<String> {
    let data = hir.definitions().get(def);
    if let Some(adt) = hir.adt(def) {
        // `adt_ty` requires exactly the aggregate's declared arguments.
        // A generic declaration has no concrete argument list at the
        // declaration site, so it gets no `Type` fact instead of a panic.
        if ctxt.adt(adt).generic_count != 0 {
            return None;
        }
        return Some(display(interner, ctxt, ctxt.adt_ty(adt)));
    }
    if data.kind == DefKind::TypeAlias {
        return hir
            .type_alias_target(def)
            .map(|ty| display(interner, ctxt, ty));
    }
    if matches!(
        data.kind,
        DefKind::Const | DefKind::Static | DefKind::ExternStatic
    ) {
        return hir.body_ret(def).map(|ty| display(interner, ctxt, ty));
    }
    if data.kind == DefKind::AssocConst {
        // A required declaration has no body, so the declared type lives in the
        // trait record and nowhere else. An implementation always writes the
        // value, and its body already carries the type it was declared with.
        let declared = hir
            .body_ret(def)
            .or_else(|| ctxt.assoc_const_def(def).map(|constant| constant.ty));
        return declared.map(|ty| display(interner, ctxt, ty));
    }
    if data.kind == DefKind::Field {
        let parent = data.parent.and_then(|parent| hir.adt(parent))?;
        let adt = ctxt.adt(parent);
        return adt
            .fields
            .iter()
            .find(|field| field.def == def)
            .map(|field| display(interner, ctxt, field.ty));
    }
    None
}

fn item_layout(hir: &Hir, def: DefId, ctxt: &TyCtxt) -> Option<LayoutFacts> {
    let adt = hir.adt(def)?;
    let data = ctxt.adt(adt);
    if data.generic_count != 0 {
        return None;
    }
    layout_of_ty(ctxt, ctxt.adt_ty(adt))
}

fn deprecation_facts(
    deprecation: Option<seal_def::Deprecation>,
    interner: &Interner,
) -> Option<DeprecationFacts> {
    let deprecation = deprecation?;
    Some(DeprecationFacts {
        since: hir_display_name(interner, deprecation.since),
        note: deprecation
            .note
            .map(|note| hir_display_name(interner, note)),
        replacement: deprecation
            .replacement
            .map(|replacement| hir_display_name(interner, replacement)),
    })
}

fn semantic_signature(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    name: &str,
    kind: DefKind,
    interner: &Interner,
) -> Option<String> {
    let data = hir.definitions().get(def);
    let ctxt = hir.ty_ctxt();
    let prefix = signature_prefix(hir, def, kind);
    let generic_suffix = generic_suffix(hir, def, interner);
    if matches!(
        kind,
        DefKind::Const | DefKind::Static | DefKind::ExternStatic | DefKind::AssocConst
    ) {
        let ty = item_type(hir, def, interner, ctxt).unwrap_or_else(|| "<error>".to_owned());
        let keyword = match kind {
            DefKind::Const | DefKind::AssocConst => "const",
            DefKind::Static if data.mutable => "static mut",
            _ => "static",
        };
        return Some(format!("{prefix}{keyword} {name}{generic_suffix}: {ty}"));
    }
    if let Some(callable) = callable_facts(
        hir,
        results,
        def,
        name,
        kind,
        (&prefix, &generic_suffix),
        interner,
    ) {
        return Some(callable.declaration().text);
    }
    match kind {
        DefKind::Struct | DefKind::Enum | DefKind::Union | DefKind::OpaqueType => Some(format!(
            "{prefix}{} {name}{generic_suffix}",
            kind.description()
        )),
        DefKind::TypeAlias => Some(format!("{prefix}type {name}{generic_suffix}")),
        _ => None,
    }
}

/// Returns the structured signature of a callable declaration.
///
/// Returns `None` when the declaration has no checked signature, which is what
/// makes a non-callable's signature come from the kind-specific branches.
fn callable_facts(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    name: &str,
    kind: DefKind,
    label: (&str, &str),
    interner: &Interner,
) -> Option<SignatureFacts> {
    let (prefix, generic_suffix) = label;
    // A constant and a static also have a checked type signature, but their
    // label is not a call.
    if !matches!(
        kind,
        DefKind::Function | DefKind::ExternFunction | DefKind::TraitMethod | DefKind::Closure
    ) {
        return None;
    }
    let signature = results.signature(def)?;
    let ctxt = hir.ty_ctxt();
    let body = hir.body_of(def);
    let declared = hir.declared_signature(def);
    let has_receiver = member_has_receiver(hir, def, interner);
    let mut parameters = Vec::with_capacity(signature.params.len());
    for (index, ty) in signature.params.iter().enumerate() {
        let name = body
            .and_then(|body| body.params.get(index))
            .and_then(|param| parameter_name(hir, interner, param))
            .or_else(|| {
                declared
                    .and_then(|declared| declared.param_names.get(index))
                    .map(|name| hir_display_name(interner, *name))
                    .filter(|name| !name.is_empty())
            });
        parameters.push(SignatureParameterFacts {
            name,
            ty: display(interner, ctxt, *ty),
            receiver: index == 0 && has_receiver,
        });
    }
    Some(SignatureFacts {
        header: format!("{prefix}func {name}{generic_suffix}"),
        brackets: ParameterBrackets::Parentheses,
        parameters,
        return_ty: return_type(display(interner, ctxt, signature.ret)),
    })
}

/// Returns the structured signature of a callable value of type `ty`.
///
/// A callable value is either a function pointer or a closure. Neither has a
/// declaration to read, so the checked type carries the parameters and the
/// result; a closure additionally keeps its parameter names in its body.
/// Returns `None` for every other type, which is what keeps a value local and
/// an ordinary expression from claiming a signature.
pub(super) fn value_callable(
    hir: &Hir,
    results: &TypeckResults,
    ty: TyId,
    interner: &Interner,
) -> Option<SignatureFacts> {
    let ctxt = hir.ty_ctxt();
    match ctxt.kind(ty) {
        TyKind::FnPtr(_) => fn_pointer_callable(ctxt, interner, ty),
        TyKind::Adt { adt, .. } => {
            let adt = ctxt.adt(adt);
            if !adt.is_closure() {
                return None;
            }
            closure_callable(hir, results, adt.def, interner)
        }
        _ => None,
    }
}

/// Returns the signature a Seal function pointer type spells.
fn fn_pointer_callable(ctxt: &TyCtxt, interner: &Interner, ty: TyId) -> Option<SignatureFacts> {
    let definition = ctxt.fn_ptr_parts(ty)?;
    let parameters = definition
        .params
        .iter()
        .map(|ty| SignatureParameterFacts {
            name: None,
            ty: display(interner, ctxt, *ty),
            receiver: false,
        })
        .collect();
    Some(SignatureFacts {
        // `unsafe` is part of the type, so it stays in the label.
        header: if definition.is_unsafe {
            "unsafe func".to_owned()
        } else {
            "func".to_owned()
        },
        brackets: ParameterBrackets::Parentheses,
        parameters,
        return_ty: return_type(display(interner, ctxt, definition.ret)),
    })
}

/// Returns the signature of a closure, written as the closure itself is.
fn closure_callable(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    interner: &Interner,
) -> Option<SignatureFacts> {
    let signature = results.signature(def)?;
    let ctxt = hir.ty_ctxt();
    let body = hir.body_of(def);
    let declared = hir.declared_signature(def);
    let parameters = signature
        .params
        .iter()
        .enumerate()
        .map(|(index, ty)| SignatureParameterFacts {
            name: body
                .and_then(|body| body.params.get(index))
                .and_then(|param| parameter_name(hir, interner, param))
                .or_else(|| {
                    declared
                        .and_then(|declared| declared.param_names.get(index))
                        .map(|name| hir_display_name(interner, *name))
                        .filter(|name| !name.is_empty())
                }),
            ty: display(interner, ctxt, *ty),
            receiver: false,
        })
        .collect();
    Some(SignatureFacts {
        header: String::new(),
        brackets: ParameterBrackets::Pipes,
        parameters,
        return_ty: return_type(display(interner, ctxt, signature.ret)),
    })
}

/// Returns the rendered return type, or `None` when it is unit.
fn return_type(text: String) -> Option<String> {
    (text != "()").then_some(text)
}

/// Returns the structured signature of `def`, using its own kind for the
/// modifiers that precede `func`.
fn item_callable_facts(
    hir: &Hir,
    results: &TypeckResults,
    def: DefId,
    name: &str,
    kind: DefKind,
    interner: &Interner,
) -> Option<SignatureFacts> {
    let prefix = signature_prefix(hir, def, kind);
    let generic_suffix = generic_suffix(hir, def, interner);
    callable_facts(
        hir,
        results,
        def,
        name,
        kind,
        (&prefix, &generic_suffix),
        interner,
    )
}

/// Returns the visibility and modifiers written before `func`.
fn signature_prefix(hir: &Hir, def: DefId, kind: DefKind) -> String {
    let data = hir.definitions().get(def);
    let mut prefix = String::new();
    if data.visibility != Visibility::Private
        && !matches!(
            kind,
            DefKind::Impl | DefKind::TraitMethod | DefKind::AssocType | DefKind::AssocConst
        )
    {
        prefix.push_str(data.visibility.as_str());
        prefix.push(' ');
    }
    if hir.body_of(def).is_some_and(|body| body.is_const)
        || hir
            .declared_signature(def)
            .is_some_and(|signature| signature.is_const)
    {
        prefix.push_str("const ");
    }
    if hir.is_unsafe_function(def) {
        prefix.push_str("unsafe ");
    }
    if hir.is_extern_function(def) {
        prefix.push_str("extern \"c\" ");
    }
    prefix
}

/// Returns the rendered generic parameter list, brackets included.
fn generic_suffix(hir: &Hir, def: DefId, interner: &Interner) -> String {
    let generics = render_generics(hir.ty_ctxt(), hir, def, interner);
    if generics.is_empty() {
        String::new()
    } else {
        format!("<{}>", generics.join(", "))
    }
}

fn render_generics(ctxt: &TyCtxt, hir: &Hir, def: DefId, interner: &Interner) -> Vec<String> {
    let Some(generics) = ctxt.generics(def) else {
        return Vec::new();
    };
    generics
        .params
        .iter()
        .map(|param| render_generic(ctxt, hir, param, interner))
        .collect()
}

fn render_generic(
    ctxt: &TyCtxt,
    hir: &Hir,
    param: &GenericParamDef,
    interner: &Interner,
) -> String {
    let name = hir_display_name(interner, param.name);
    let default = param
        .default
        .map(|default| format!(" = {}", ctxt.display_generic_arg_with(default, interner)))
        .unwrap_or_default();
    match param.kind {
        seal_ty::GenericParamKind::Const { ty, .. } => {
            format!("const {name}: {}{default}", display(interner, ctxt, ty))
        }
        seal_ty::GenericParamKind::Type(_) => {
            if param.bounds.is_empty() {
                return format!("{name}{default}");
            }
            let bounds: Vec<String> = param
                .bounds
                .iter()
                .map(|bound| match bound {
                    seal_ty::Bound::Copy => "Copy".to_owned(),
                    seal_ty::Bound::Sized { relaxed: true } => "?Sized".to_owned(),
                    seal_ty::Bound::Sized { relaxed: false } => "Sized".to_owned(),
                    seal_ty::Bound::Trait(reference) => {
                        let trait_name = hir.definitions().get(reference.trait_def).name;
                        hir_display_name(interner, trait_name)
                    }
                })
                .collect();
            format!("{name}: {}{default}", bounds.join(" + "))
        }
    }
}

fn trait_name(hir: &Hir, implementation: &TraitImplDef, interner: &Interner) -> Option<String> {
    let data = hir.definitions().get(implementation.trait_ref.trait_def);
    Some(hir_display_name(interner, data.name))
}

/// Renders a trait reference with its arguments and associated bindings.
fn render_trait_ref(hir: &Hir, reference: &TraitRef, interner: &Interner) -> Option<String> {
    let ctxt = hir.ty_ctxt();
    let data = hir.definitions().get(reference.trait_def);
    let name = hir_display_name(interner, data.name);
    let mut arguments: Vec<String> = ctxt
        .substs_args(reference.args)
        .into_iter()
        .map(|argument| ctxt.display_generic_arg_with(argument, interner))
        .collect();
    for (assoc, ty) in ctxt.bindings_entries(reference.bindings) {
        let assoc = hir_display_name(interner, hir.definitions().get(assoc).name);
        arguments.push(format!("{assoc} = {}", display(interner, ctxt, ty)));
    }
    if arguments.is_empty() {
        Some(name)
    } else {
        Some(format!("{name}<{}>", arguments.join(", ")))
    }
}

fn adt_def_of(ctxt: &TyCtxt, ty: TyId) -> Option<DefId> {
    match ctxt.kind(ty) {
        TyKind::Adt { adt, .. } => Some(ctxt.adt(adt).def),
        _ => None,
    }
}

fn display(interner: &Interner, ctxt: &TyCtxt, ty: TyId) -> String {
    ctxt.display_with(ty, interner).to_string()
}

/// Renders a type, or returns `None` for an error or unresolved type.
pub(super) fn display_ty(interner: &Interner, ctxt: &TyCtxt, ty: TyId) -> Option<String> {
    match ctxt.kind(ty) {
        TyKind::Error | TyKind::Infer(_) => None,
        _ => Some(display(interner, ctxt, ty)),
    }
}

pub(super) fn hir_display_name(interner: &Interner, symbol: Symbol) -> String {
    interner.resolve(symbol).to_owned()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_file(
    hir: &Hir,
    ast: Option<&seal_ast::Ast>,
    files: &SpanFiles,
    results: &TypeckResults,
    file: FileId,
    keys: &DeclarationKeys,
    model: &crate::Project,
    interner: &Interner,
    expansion_start: usize,
    supermacro_start: usize,
) -> FileSemantics {
    let mut methods = Vec::new();
    let mut fields = Vec::new();
    let mut variants = Vec::new();
    let mut calls = Vec::new();
    let mut constants = Vec::new();
    let mut supermacro_calls = Vec::new();
    // What each call produced, keyed by the call's span. The lowering recorded
    // the link while it substituted the expansion, which is the only place the
    // produced node and the call were both in hand.
    let mut productions: HashMap<Span, ProducedFacts> = HashMap::new();
    for (owner, data) in hir.definitions().iter_enumerated() {
        seal_cancel::checkpoint();
        if data.file.is_none() {
            continue;
        }
        if files.get(data.span.file()) != file
            && !(file.is_synthetic() && super::body_touches_file(hir, files, owner, file))
        {
            continue;
        }
        let Some(body_id) = hir.body_id_of(owner) else {
            continue;
        };
        let body = hir.body(body_id);
        if body.kind == BodyKind::Closure {
            continue;
        }
        for production in body.macro_productions() {
            productions.insert(
                production.call,
                produced_facts(hir, results, body, keys, interner, production.produced),
            );
        }
        let generated = data.expansion.is_some();
        for (expr_id, expr) in body.exprs().iter_enumerated() {
            if files.get(expr.span.file()) != file {
                continue;
            }
            let generated = generated || generated_span(hir, files, expr.span);
            match &expr.kind {
                ExprKind::MethodCall {
                    name,
                    name_span,
                    receiver,
                    args,
                    ..
                } => {
                    let Some(resolved) = results.method(body, expr_id) else {
                        continue;
                    };
                    let target_def = resolved_method_def(resolved);
                    let target = target_def.and_then(|def| keys.get(&def).copied());
                    let receiver_ty = results.expr_ty(body, *receiver);
                    let receiver_key = nominal_ty_key(hir, keys, resolved.receiver_ty);
                    let argument_ranges = args
                        .iter()
                        .map(|arg| span_range(body.expr(*arg).span))
                        .collect();
                    let explicit_generics = body.expr_function_args(expr_id).is_some()
                        || body.method_generic_args(expr_id).is_some();
                    let Some(target) = target else {
                        if matches!(resolved.kind, MethodKind::Intrinsic(_)) {
                            methods.push(MethodFacts {
                                range: span_range(*name_span),
                                target: None,
                                name: hir_display_name(interner, *name),
                                receiver: receiver_ty
                                    .map(|ty| display(interner, hir.ty_ctxt(), ty)),
                                receiver_key,
                                arguments: resolved
                                    .arg_tys
                                    .iter()
                                    .map(|ty| display(interner, hir.ty_ctxt(), *ty))
                                    .collect(),
                                return_ty: Some(display(interner, hir.ty_ctxt(), resolved.ret_ty)),
                                substitutions: instance_arguments(
                                    hir,
                                    interner,
                                    results.instantiation(body, expr_id),
                                ),
                                parameter_names: Vec::new(),
                                argument_ranges,
                                generic_arguments: Vec::new(),
                                explicit_generics,
                                generated,
                                origin: Origin::Intrinsic,
                                intrinsic: true,
                                dispatch: Dispatch::Intrinsic,
                            });
                        }
                        continue;
                    };
                    methods.push(MethodFacts {
                        range: span_range(*name_span),
                        target: Some(target),
                        name: hir_display_name(interner, *name),
                        receiver: receiver_ty.map(|ty| display(interner, hir.ty_ctxt(), ty)),
                        receiver_key,
                        arguments: resolved
                            .arg_tys
                            .iter()
                            .map(|ty| display(interner, hir.ty_ctxt(), *ty))
                            .collect(),
                        return_ty: Some(display(interner, hir.ty_ctxt(), resolved.ret_ty)),
                        substitutions: instance_arguments(
                            hir,
                            interner,
                            results.instantiation(body, expr_id),
                        ),
                        parameter_names: target_def
                            .map(|def| parameter_names(hir, interner, def))
                            .unwrap_or_default(),
                        argument_ranges,
                        generic_arguments: target_def
                            .map(|def| {
                                generic_arguments(
                                    hir,
                                    interner,
                                    def,
                                    results.instantiation(body, expr_id),
                                )
                            })
                            .unwrap_or_default(),
                        explicit_generics,
                        generated,
                        origin: origin_of(hir, model, target),
                        intrinsic: false,
                        dispatch: dispatch_of(hir, resolved, receiver_ty),
                    });
                }
                ExprKind::Field {
                    name,
                    name_span,
                    base,
                } => {
                    let Some(base_ty) = results.expr_ty(body, *base) else {
                        continue;
                    };
                    let Some((def, ty, owner_name, owner_ty)) =
                        field_target(hir, interner, base_ty, *name)
                    else {
                        continue;
                    };
                    let Some(&target) = keys.get(&def) else {
                        continue;
                    };
                    let owner_layout = layout_of_ty(hir.ty_ctxt(), owner_ty);
                    fields.push(FieldFacts {
                        range: span_range(*name_span),
                        target,
                        name: hir_display_name(interner, *name),
                        owner: owner_name,
                        ty: display(interner, hir.ty_ctxt(), ty),
                        owner_key: nominal_ty_key(hir, keys, owner_ty),
                        owner_layout,
                    });
                }
                ExprKind::Path {
                    res: Res::Variant { def, .. },
                    ..
                } => {
                    let Some(&target) = keys.get(def) else {
                        continue;
                    };
                    let name = hir_display_name(interner, hir.definitions().get(*def).name);
                    variants.push(VariantFacts {
                        range: name_range(expr.span, &name),
                        target,
                        name,
                    });
                }
                ExprKind::Variant { adt, variant, .. } => {
                    let Some(adt) = hir.adt(*adt) else {
                        continue;
                    };
                    let definition = hir.ty_ctxt().adt(adt);
                    let Some(variant) = definition.variant(*variant) else {
                        continue;
                    };
                    let Some(&target) = keys.get(&variant.def) else {
                        continue;
                    };
                    let name = hir_display_name(interner, variant.name);
                    variants.push(VariantFacts {
                        range: name_range(expr.span, &name),
                        target,
                        name,
                    });
                }
                ExprKind::Path {
                    res: Res::AssocConst { .. },
                    ..
                } => {
                    // The read resolves to the implementation that answers it,
                    // or to the trait's declaration when the implementation
                    // inherits the default. Hover then shows the value the
                    // compiler would produce, and the declaration when the
                    // self type is not concrete yet.
                    let Some(reference) = results.assoc_const(body, expr_id) else {
                        continue;
                    };
                    let definition = match reference {
                        seal_ty::ConstRef::Def { def, .. } => def,
                        seal_ty::ConstRef::Projection { constant, .. } => hir
                            .const_instance(reference)
                            .map_or(constant, |instance| instance.def),
                    };
                    let Some(&target) = keys.get(&definition) else {
                        continue;
                    };
                    let name = hir_display_name(interner, hir.definitions().get(definition).name);
                    constants.push(ConstUseFacts {
                        range: name_range(expr.span, &name),
                        target,
                        ty: results
                            .expr_ty(body, expr_id)
                            .and_then(|ty| display_ty(interner, hir.ty_ctxt(), ty)),
                    });
                }
                ExprKind::Call { callee, args } => {
                    let callee_expr = body.expr(*callee);
                    let ExprKind::Path {
                        res:
                            Res::Function(def)
                            | Res::AssociatedFunction { function: def, .. }
                            | Res::TraitFunction { function: def, .. }
                            | Res::InferredTraitFunction { function: def, .. },
                        args: path_args,
                        function_args,
                    } = &callee_expr.kind
                    else {
                        continue;
                    };
                    let Some(&target) = keys.get(def) else {
                        continue;
                    };
                    let instance = results.instantiation(body, expr_id);
                    let name = hir.definitions().get(*def).name;
                    let mut argument_ranges: Vec<TextRange> = args
                        .iter()
                        .map(|arg| span_range(body.expr(*arg).span))
                        .collect();
                    if hir.receiver(*def).is_some() && !argument_ranges.is_empty() {
                        argument_ranges.remove(0);
                    }
                    // A free function writes its own turbofish in `args`; an
                    // associated function writes its own list in
                    // `function_args`, while `args` belongs to the aggregate.
                    let explicit_generics = function_args.is_some()
                        || (path_args.is_some() && hir.definitions().get(*def).parent.is_none());
                    calls.push(CallFacts {
                        range: span_range(callee_expr.span),
                        target,
                        name: hir_display_name(interner, name),
                        arguments: instance
                            .map(|instance| {
                                hir.ty_ctxt()
                                    .substs_args(instance.args)
                                    .into_iter()
                                    .map(|argument| {
                                        hir.ty_ctxt().display_generic_arg_with(argument, interner)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                        return_ty: results
                            .expr_ty(body, expr_id)
                            .map(|ty| display(interner, hir.ty_ctxt(), ty)),
                        return_key: results
                            .expr_ty(body, expr_id)
                            .and_then(|ty| nominal_ty_key(hir, keys, ty)),
                        substitutions: instance_arguments(hir, interner, instance),
                        parameter_names: parameter_names(hir, interner, *def),
                        argument_ranges,
                        generic_arguments: generic_arguments(hir, interner, *def, instance),
                        explicit_generics,
                        generated,
                        origin: origin_of(hir, model, target),
                    });
                }
                _ => {}
            }
        }
    }
    constants.sort_by_key(|fact| (fact.range.start, fact.range.end));
    let mut expansions = Vec::new();
    for record in hir.expansions().iter().skip(expansion_start) {
        if files.get(record.call_path.file()) != file {
            continue;
        }
        let Some(&target) = keys.get(&record.definition) else {
            continue;
        };
        let Some(macro_def) = hir.macro_def(record.definition) else {
            continue;
        };
        let Some(rule) = macro_def.rules.get(record.rule_index) else {
            continue;
        };
        let data = hir.definitions().get(record.definition);
        expansions.push(CallExpansionFacts {
            range: span_range(record.call_path),
            call_range: span_range(record.call_span),
            target,
            macro_name: hir_display_name(interner, data.name),
            output: record.kind.as_str().to_owned(),
            rule_index: record.rule_index,
            rule: format!(
                "{} => {}",
                one_line(&rule.matcher),
                one_line(&rule.template)
            ),
            chain: expansion_chain(hir, record.trace.as_u32(), interner),
            produced: productions.get(&record.call_span).cloned(),
        });
    }
    for record in hir.supermacro_expansions().iter().skip(supermacro_start) {
        if files.get(record.call_path.file()) != file {
            continue;
        }
        let Some(&target) = keys.get(&record.definition) else {
            continue;
        };
        let data = hir.definitions().get(record.definition);
        supermacro_calls.push(SupermacroCallFacts {
            range: span_range(record.call_path),
            call_range: span_range(record.call_span),
            target,
            macro_name: hir_display_name(interner, data.name),
            form: record.form.name().to_owned(),
            mode: record.mode.name().to_owned(),
            position: record.position.name().to_owned(),
            grants: record
                .grants
                .iter()
                .map(|grant| (*grant).to_owned())
                .collect(),
            api: record.api,
            step_limit: record.step_limit,
            heap_limit: record.heap_limit,
            steps: record.cost.steps,
            tokens: record.cost.tokens,
            host_calls: record.cost.host_calls,
            expansions: record.cost.expansions,
            diagnostics: record.diagnostics,
            failed: record.failed,
            produced: productions.get(&record.call_span).cloned(),
        });
    }
    if supermacro_calls.is_empty()
        && let Some(ast) = ast
    {
        supermacro_calls = collect_supermacro_calls(hir, ast, file, files, keys, interner);
    }
    methods.sort_by_key(|fact| (fact.range.start, fact.range.end));
    fields.sort_by_key(|fact| (fact.range.start, fact.range.end));
    calls.sort_by_key(|fact| (fact.range.start, fact.range.end));
    expansions.sort_by_key(|fact| (fact.range.start, fact.range.end));
    supermacro_calls.sort_by_key(|fact| (fact.range.start, fact.range.end));
    let (locals, pattern_hints) = locals::collect(hir, files, results, file, keys, interner);
    let expressions = expressions::collect(hir, files, results, file, keys, interner);
    let returns = collect_returns(hir, files, results, file, keys, interner);
    FileSemantics {
        methods,
        fields,
        variants,
        calls,
        constants,
        locals,
        pattern_hints,
        expressions,
        returns,
        expansions,
        supermacro_calls,
    }
}

/// Collects the supermacro invocations written in one file.
///
/// The header phase does not run a macro program, so the compiler's expansion
/// records do not exist for an editor snapshot. The call sites still do: the
/// parsed tree names the path and the argument group, and the module scope
/// resolves the name to a `@supermacro` declaration. The facts carry no run
/// cost because nothing ran; they do carry the declared form, mode, grants, and
/// budget, which is what the editor describes.
fn collect_supermacro_calls(
    hir: &Hir,
    ast: &seal_ast::Ast,
    file: FileId,
    files: &SpanFiles,
    keys: &DeclarationKeys,
    interner: &Interner,
) -> Vec<SupermacroCallFacts> {
    let mut calls = Vec::new();
    let mut record = |call: &seal_ast::MacroCall| {
        if files.get(call.span.file()) != file {
            return;
        }
        let Some(def) = resolve_macro_path(hir, call, call.path.span.file()) else {
            return;
        };
        let Some(spec) = hir.supermacro_spec(def) else {
            return;
        };
        if !hir.is_supermacro(def) {
            return;
        }
        let Some(&target) = keys.get(&def) else {
            return;
        };
        let data = hir.definitions().get(def);
        let mut grants: Vec<String> = seal_attributes::Capability::ALL
            .iter()
            .filter(|capability| spec.grants(**capability))
            .map(|capability| capability.name().to_owned())
            .collect();
        grants.sort();
        calls.push(SupermacroCallFacts {
            range: span_range(call.path.span),
            call_range: span_range(call.span),
            target,
            macro_name: hir_display_name(interner, data.name),
            form: spec.form.name().to_owned(),
            mode: hir
                .supermacro_mode(def)
                .map(|mode| hir_display_name(interner, mode))
                .unwrap_or_else(|| "Expr".to_owned()),
            position: "expr".to_owned(),
            grants,
            api: spec.api.unwrap_or_default(),
            step_limit: spec.budget.steps(),
            heap_limit: spec.budget.heap_bytes(),
            steps: 0,
            tokens: 0,
            host_calls: 0,
            expansions: 0,
            diagnostics: 0,
            failed: false,
            // Nothing ran: the header phase compiles no macro program, so there
            // is no produced node to report.
            produced: None,
        });
    };
    for expression in ast.expr_arena().iter() {
        if let seal_ast::ExprKind::MacroCall(call) = &expression.kind {
            record(call);
        }
    }
    for item in ast.item_arena().iter() {
        if let seal_ast::ItemKind::MacroCall(call) = &item.kind {
            record(call);
        }
    }
    for ty in ast.type_arena().iter() {
        if let seal_ast::TypeKind::MacroCall(call) = &ty.kind {
            record(call);
        }
    }
    for pattern in ast.pattern_arena().iter() {
        if let seal_ast::PatternKind::MacroCall(call) = &pattern.kind {
            record(call);
        }
    }
    calls
}

/// Resolves the path of one macro call to the definition it names.
///
/// The path is absolute from a top-level module or a dependency alias, exactly
/// as the compiler reads it. A bare name starts in the module that contains the
/// call.
fn resolve_macro_path(
    hir: &Hir,
    call: &seal_ast::MacroCall,
    file: seal_span::FileId,
) -> Option<DefId> {
    let module = hir.module_of_file(file)?;
    if call.path.is_single() {
        let name = call.path.root.name;
        if let Some(definition) = hir
            .module_scope(module)
            .and_then(|scope| scope.get(seal_hir::Namespace::Macro, name))
        {
            return Some(definition);
        }
        // A name the module does not declare may still come from the package
        // prelude, which is where the standard library publishes its macros.
        return prelude_macro(hir, module, name);
    }
    let package = hir
        .packages()
        .iter()
        .find(|package| package.modules.contains(&module))?;
    let first = call.path.root.name;
    let mut current = if let Some(dependency) = package
        .dependencies
        .iter()
        .find(|dependency| dependency.alias == first)
    {
        hir.package(dependency.package).root
    } else {
        hir.child_module(package.root, first)?
    };
    for segment in &call.path.segments[..call.path.segments.len().saturating_sub(1)] {
        current = hir.child_module(current, segment.name)?;
    }
    let name = call.path.segments.last().unwrap_or(&call.path.root).name;
    hir.module_scope(current)
        .and_then(|scope| scope.get(seal_hir::Namespace::Macro, name))
}

/// Resolves a single-segment macro name through the package prelude.
///
/// The lookup mirrors name resolution: a macro binding wins, and a value
/// binding whose declaration is published as a macro (`@supermacro` functions
/// stay function items) resolves through the macro namespace of its own module.
fn prelude_macro(hir: &Hir, module: seal_def::ModuleId, name: Symbol) -> Option<DefId> {
    let package = hir
        .packages()
        .iter()
        .find(|package| package.modules.contains(&module))?;
    let table = hir.prelude(package.id)?;
    let binding = table
        .binding(name, seal_hir::Namespace::Macro)
        .or_else(|| {
            table
                .binding(name, seal_hir::Namespace::Value)
                .filter(|binding| binding.variant.is_none())
        })?;
    hir.module_scope(binding.module)
        .and_then(|scope| scope.get(seal_hir::Namespace::Macro, binding.name))
}

/// Returns whether a macro definition contains `span`, which means the tokens
/// at that position were produced by an expansion rather than written in
/// source. Caller tokens passed as macro arguments remain source tokens.
fn generated_span(hir: &Hir, files: &SpanFiles, span: seal_span::Span) -> bool {
    hir.expansions().iter().any(|record| {
        let definition = hir.definitions().get(record.definition);
        files.get(definition.span.file()) == files.get(span.file())
            && definition.span.contains_span(span)
    })
}

/// Collects the return fact of every function, method, and closure body.
fn collect_returns(
    hir: &Hir,
    files: &SpanFiles,
    results: &TypeckResults,
    file: FileId,
    keys: &DeclarationKeys,
    interner: &Interner,
) -> Vec<ReturnFacts> {
    let mut returns = Vec::new();
    for (owner, data) in hir.definitions().iter_enumerated() {
        seal_cancel::checkpoint();
        if data.file.is_none() {
            continue;
        }
        if files.get(data.span.file()) != file {
            continue;
        }
        let Some(body_id) = hir.body_id_of(owner) else {
            continue;
        };
        let body = hir.body(body_id);
        if !matches!(body.kind, BodyKind::Function | BodyKind::Closure) {
            continue;
        }
        let kind = match body.kind {
            BodyKind::Closure => ReturnKind::Closure,
            _ if data.kind == DefKind::TraitMethod
                || data
                    .parent
                    .is_some_and(|parent| hir.definitions().get(parent).kind == DefKind::Impl) =>
            {
                ReturnKind::Method
            }
            _ => ReturnKind::Function,
        };
        returns.push(ReturnFacts {
            range: if kind == ReturnKind::Closure {
                span_range(data.span)
            } else {
                span_range(data.name_span)
            },
            position: body.block(body.root).span.lo().to_u32(),
            ty: results
                .signature(owner)
                .and_then(|signature| display_ty(interner, hir.ty_ctxt(), signature.ret)),
            ty_key: results
                .signature(owner)
                .and_then(|signature| nominal_ty_key(hir, keys, signature.ret)),
            declared: body.ret.is_some(),
            kind,
            generated: data.expansion.is_some(),
        });
    }
    returns.sort_by_key(|fact| (fact.position, fact.range.start, fact.range.end));
    returns
}

fn dispatch_of(hir: &Hir, method: &ResolvedMethod, receiver: Option<TyId>) -> Dispatch {
    let def = match method.kind {
        MethodKind::Intrinsic(_) => return Dispatch::Intrinsic,
        MethodKind::User { .. } => return Dispatch::Inherent,
        MethodKind::Trait { function, .. } => function,
        MethodKind::TraitBound { .. } => {
            return if receiver.is_some_and(|receiver| is_concrete(hir, receiver)) {
                Dispatch::DefaultTrait
            } else {
                Dispatch::TraitBound
            };
        }
        MethodKind::Dynamic { .. } => return Dispatch::Dynamic,
    };
    if hir.definitions().get(def).kind == DefKind::TraitMethod {
        Dispatch::DefaultTrait
    } else {
        Dispatch::TraitImpl
    }
}

/// Returns whether one generic argument contains no parameter or inference
/// variable.
fn is_concrete_generic(hir: &Hir, argument: seal_ty::GenericArg) -> bool {
    match argument {
        seal_ty::GenericArg::Type(ty) => is_concrete(hir, ty),
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Value { .. }) => true,
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(_))
        | seal_ty::GenericArg::Const(seal_ty::ConstArg::Infer(_))
        | seal_ty::GenericArg::Const(seal_ty::ConstArg::Hole { .. })
        | seal_ty::GenericArg::Const(seal_ty::ConstArg::Unevaluated { .. }) => false,
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Error) => true,
    }
}

/// Returns whether a receiver type contains no type parameter or inference
/// variable, so a missing impl function can only be the trait's default body.
fn is_concrete(hir: &Hir, ty: TyId) -> bool {
    let ctxt = hir.ty_ctxt();
    match ctxt.kind(ty) {
        TyKind::Param(_) | TyKind::Infer(_) => false,
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => is_concrete(hir, pointee),
        TyKind::Array { element, length } => {
            is_concrete(hir, element)
                && !matches!(
                    length,
                    seal_ty::ConstArg::Param(_)
                        | seal_ty::ConstArg::Infer(_)
                        | seal_ty::ConstArg::Hole { .. }
                        | seal_ty::ConstArg::Unevaluated { .. }
                )
        }
        TyKind::Adt { args, .. } => ctxt
            .substs_args(args)
            .into_iter()
            .all(|argument| is_concrete_generic(hir, argument)),
        _ => true,
    }
}

/// Returns the compact layout of a concrete type.
pub(super) fn layout_of_ty(ctxt: &TyCtxt, ty: TyId) -> Option<LayoutFacts> {
    let layout = LayoutCtxt::new(ctxt, POINTER_WIDTH).layout_of(ty).ok()?;
    Some(LayoutFacts {
        size: layout.size(),
        align: layout.align(),
    })
}

fn resolved_method_def(method: &ResolvedMethod) -> Option<DefId> {
    Some(match method.kind {
        MethodKind::Intrinsic(_) => return None,
        MethodKind::User { function, .. } | MethodKind::Trait { function, .. } => function,
        MethodKind::TraitBound { method, .. } | MethodKind::Dynamic { method, .. } => method,
    })
}

/// Returns the target's parameter names, excluding an explicit receiver.
fn parameter_names(hir: &Hir, interner: &Interner, def: DefId) -> Vec<String> {
    let skip = usize::from(hir.receiver(def).is_some());
    if let Some(body) = hir.body_of(def) {
        return body
            .params
            .iter()
            .skip(skip)
            .map(|param| parameter_name(hir, interner, param).unwrap_or_default())
            .collect();
    }
    let Some(signature) = hir.declared_signature(def) else {
        return Vec::new();
    };
    signature
        .param_names
        .iter()
        .skip(skip)
        .map(|name| hir_display_name(interner, *name))
        .collect()
}

/// Returns the concrete arguments for `def`'s own generic parameters.
///
/// The instance's arguments are flattened outermost first. The tail after the
/// parent owner's parameters belongs to this function; a trait's implicit
/// `Self` parameter is skipped because it is not a user-written type argument.
fn generic_arguments(
    hir: &Hir,
    interner: &Interner,
    def: DefId,
    instance: Option<Instance>,
) -> Vec<GenericArgumentFacts> {
    let Some(instance) = instance else {
        return Vec::new();
    };
    let ctxt = hir.ty_ctxt();
    let Some(generics) = ctxt.generics(def) else {
        return Vec::new();
    };
    let arguments = ctxt.substs_args(instance.args);
    if arguments.len() < generics.params.len() {
        return Vec::new();
    }
    let start = arguments.len() - generics.params.len();
    let mut facts = Vec::new();
    for (parameter, argument) in generics.params.iter().zip(&arguments[start..]) {
        if parameter.is_self {
            continue;
        }
        facts.push(GenericArgumentFacts {
            parameter: hir_display_name(interner, parameter.name),
            ty: ctxt.display_generic_arg_with(*argument, interner),
        });
    }
    facts
}

fn instance_arguments(hir: &Hir, interner: &Interner, instance: Option<Instance>) -> Vec<String> {
    instance
        .map(|instance| {
            hir.ty_ctxt()
                .substs_args(instance.args)
                .into_iter()
                .map(|argument| hir.ty_ctxt().display_generic_arg_with(argument, interner))
                .collect()
        })
        .unwrap_or_default()
}

fn field_target(
    hir: &Hir,
    interner: &Interner,
    mut ty: TyId,
    name: Symbol,
) -> Option<(DefId, TyId, String, TyId)> {
    let ctxt = hir.ty_ctxt();
    loop {
        match ctxt.kind(ty) {
            TyKind::Adt { adt, args, .. } => {
                let definition = ctxt.adt(adt);
                if let Some(field) = definition.field_by_name(name) {
                    let field_ty = ctxt.substitute(field.ty, args);
                    return Some((field.def, field_ty, display(interner, ctxt, ty), ty));
                }
                for variant in &definition.variants {
                    if let Some(field) = variant.field_by_name(name) {
                        let field_ty = ctxt.substitute(field.ty, args);
                        return Some((
                            field.def,
                            field_ty,
                            format!(
                                "{}::{}",
                                display(interner, ctxt, ty),
                                hir_display_name(interner, variant.name)
                            ),
                            ty,
                        ));
                    }
                }
                return None;
            }
            TyKind::Ref { pointee, .. } => ty = pointee,
            TyKind::RawPtr { pointee, .. } => ty = pointee,
            _ => return None,
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("$ ", "$")
}

fn origin_of(_hir: &Hir, model: &crate::Project, key: DeclKey) -> Origin {
    let Some(package) = model.package_of_file(key.file) else {
        return Origin::Dependency;
    };
    let Some(data) = model.packages.get(package) else {
        return Origin::Dependency;
    };
    if data.stdlib {
        Origin::Stdlib
    } else if package == model.primary {
        Origin::Workspace
    } else {
        Origin::Dependency
    }
}

fn name_range(span: seal_span::Span, name: &str) -> TextRange {
    let range = span_range(span);
    let length = u32::try_from(name.len()).unwrap_or(0);
    TextRange::new(range.end.saturating_sub(length), range.end)
}

pub(super) fn span_range(span: seal_span::Span) -> TextRange {
    TextRange::new(span.lo().to_u32(), span.hi().to_u32())
}

#[cfg(test)]
mod tests {
    use super::{
        FileSemantics, LocalFacts, ParameterBrackets, SignatureFacts, SignatureParameterFacts,
    };
    use crate::LocalKind;
    use seal_vfs::TextRange;

    fn parameter(name: Option<&str>, ty: &str) -> SignatureParameterFacts {
        SignatureParameterFacts {
            name: name.map(str::to_owned),
            ty: ty.to_owned(),
            receiver: false,
        }
    }

    fn receiver(ty: &str) -> SignatureParameterFacts {
        SignatureParameterFacts {
            name: Some("self".to_owned()),
            ty: ty.to_owned(),
            receiver: true,
        }
    }

    fn labels(facts: &SignatureFacts) -> Vec<String> {
        let rendered = facts.declaration();
        rendered
            .parameters
            .iter()
            .map(|range| rendered.text[range.start as usize..range.end as usize].to_owned())
            .collect()
    }

    #[test]
    fn a_callable_signature_text_is_its_declaration_text() {
        let facts = SignatureFacts {
            header: "public func join".to_owned(),
            brackets: ParameterBrackets::Parentheses,
            parameters: vec![
                parameter(Some("left"), "i32"),
                parameter(Some("right"), "i32"),
            ],
            return_ty: Some("i32".to_owned()),
        };
        let rendered = facts.declaration();
        assert_eq!(
            rendered.text,
            "public func join(left: i32, right: i32) -> i32"
        );
        assert_eq!(
            labels(&facts),
            vec!["left: i32".to_owned(), "right: i32".to_owned()]
        );
    }

    #[test]
    fn a_member_callable_keeps_the_receiver_parameter() {
        let facts = SignatureFacts {
            header: "func move_to".to_owned(),
            brackets: ParameterBrackets::Parentheses,
            parameters: vec![receiver("*Point"), parameter(Some("x"), "i32")],
            return_ty: None,
        };
        assert_eq!(
            facts.declaration().text,
            "func move_to(self: *Point, x: i32)"
        );
        assert_eq!(
            labels(&facts),
            vec!["self: *Point".to_owned(), "x: i32".to_owned()]
        );
    }

    #[test]
    fn call_site_omits_the_receiver_and_shifts_parameter_ranges() {
        let facts = SignatureFacts {
            header: "func move_to".to_owned(),
            brackets: ParameterBrackets::Parentheses,
            parameters: vec![receiver("*Point"), parameter(Some("x"), "i32")],
            return_ty: None,
        };
        let rendered = facts.call_site(&[None, None]);
        assert_eq!(rendered.text, "func move_to(x: i32)");
        assert_eq!(rendered.parameters.len(), 1);
        let range = rendered.parameters[0];
        assert_eq!(
            &rendered.text[range.start as usize..range.end as usize],
            "x: i32"
        );
    }

    #[test]
    fn a_written_name_replaces_the_declaration_name() {
        let facts = SignatureFacts {
            header: "func scale".to_owned(),
            brackets: ParameterBrackets::Parentheses,
            parameters: vec![parameter(None, "i32")],
            return_ty: None,
        };
        assert_eq!(facts.declaration().text, "func scale(self: i32)");
        let names = vec![Some("factor".to_owned())];
        assert_eq!(facts.call_site(&names).text, "func scale(factor: i32)");
    }

    #[test]
    fn a_unit_return_type_is_omitted() {
        let facts = SignatureFacts {
            header: "func run".to_owned(),
            brackets: ParameterBrackets::Parentheses,
            parameters: Vec::new(),
            return_ty: None,
        };
        assert_eq!(facts.declaration().text, "func run()");
    }

    #[test]
    fn a_generic_header_is_part_of_the_label() {
        let facts = SignatureFacts {
            header: "public func map<T: Draw>".to_owned(),
            brackets: ParameterBrackets::Parentheses,
            parameters: vec![parameter(Some("value"), "T")],
            return_ty: Some("T".to_owned()),
        };
        assert_eq!(
            facts.declaration().text,
            "public func map<T: Draw>(value: T) -> T"
        );
    }

    #[test]
    fn a_call_site_without_a_name_renders_the_type_alone() {
        let facts = SignatureFacts {
            header: "func scale".to_owned(),
            brackets: ParameterBrackets::Parentheses,
            parameters: vec![parameter(None, "i32")],
            return_ty: Some("i32".to_owned()),
        };
        assert_eq!(facts.declaration().text, "func scale(self: i32) -> i32");
        let rendered = facts.call_site(&[]);
        assert_eq!(rendered.text, "func scale(i32) -> i32");
        let range = rendered.parameters[0];
        assert_eq!(
            &rendered.text[range.start as usize..range.end as usize],
            "i32"
        );
    }

    #[test]
    fn a_closure_signature_uses_pipes() {
        let facts = SignatureFacts {
            header: String::new(),
            brackets: ParameterBrackets::Pipes,
            parameters: vec![parameter(Some("value"), "i32")],
            return_ty: Some("i32".to_owned()),
        };
        let rendered = facts.call_site(&[]);
        assert_eq!(rendered.text, "|value: i32| -> i32");
        let range = rendered.parameters[0];
        assert_eq!(
            &rendered.text[range.start as usize..range.end as usize],
            "value: i32"
        );
    }

    #[test]
    fn a_function_pointer_parameter_range_covers_its_type() {
        let facts = SignatureFacts {
            header: "unsafe func".to_owned(),
            brackets: ParameterBrackets::Parentheses,
            parameters: vec![parameter(None, "i32"), parameter(None, "func(i32) -> i32")],
            return_ty: None,
        };
        let rendered = facts.call_site(&[]);
        assert_eq!(rendered.text, "unsafe func(i32, func(i32) -> i32)");
        let labels: Vec<&str> = rendered
            .parameters
            .iter()
            .map(|range| &rendered.text[range.start as usize..range.end as usize])
            .collect();
        assert_eq!(labels, vec!["i32", "func(i32) -> i32"]);
    }

    #[test]
    fn sorting_merged_facts_keeps_the_local_checked_type_and_all_uses() {
        let local = |ty: Option<&str>, uses: &[TextRange]| LocalFacts {
            range: TextRange::new(10, 15),
            uses: uses.to_vec(),
            name: "input".to_owned(),
            kind: LocalKind::Parameter,
            ty: ty.map(str::to_owned),
            ty_key: None,
            callable: None,
            declared_ty: None,
            mutable: false,
            initializer: None,
            scope: "answer".to_owned(),
            binding_mode: None,
            capture_storage: None,
            layout: None,
            parameter_pattern: false,
            generated: false,
        };
        let rich = FileSemantics {
            locals: vec![local(Some("Invocation"), &[TextRange::new(40, 45)])],
            ..FileSemantics::default()
        };
        let sparse = FileSemantics {
            locals: vec![local(None, &[TextRange::new(70, 75)])],
            ..FileSemantics::default()
        };
        let mut merged = FileSemantics::default();
        merged.merge(rich);
        merged.merge(sparse);
        merged.sort();
        assert_eq!(merged.locals().len(), 1);
        let merged = &merged.locals()[0];
        assert_eq!(merged.ty.as_deref(), Some("Invocation"));
        assert_eq!(
            merged.uses,
            vec![TextRange::new(40, 45), TextRange::new(70, 75)]
        );
    }
}
