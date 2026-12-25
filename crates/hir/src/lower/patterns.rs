//! Pattern lowering.
//!
//! A pattern is first read from the AST into a private tree that keeps binding
//! names. Lowering then computes one binding set for the whole arm: every
//! alternative of an or-pattern must bind the same names, and a name may appear
//! once per path. Only after that set is known are definitions created and the
//! public, fully resolved pattern tree built.

use seal_ast::{
    BindingRef, NamedPatternField, PathSegment, PatternId as AstPatternId,
    PatternKind as AstPatternKind, PatternLiteral, VariantPatternFields,
};
use seal_def::{DefData, DefId, DefKind, ModuleId};
use seal_error_codes as codes;
use seal_hash::{FxHashMap, FxHashSet};
use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::{TyId, VariantIdx};

use super::{Lowering, ValueRes};
use crate::body::ParamData;
use crate::id::HirPatternId;
use crate::pattern::{Pattern, PatternKind};

/// A pattern whose binding names are not resolved yet.
pub(super) struct RawPattern {
    pub(super) kind: RawPatternKind,
    pub(super) span: Span,
}

/// The unresolved shape of a pattern.
pub(super) enum RawPatternKind {
    Wildcard,
    Binding {
        name: Symbol,
        ctx: seal_symbol::SyntaxContextId,
        span: Span,
        mutable: bool,
        by_ref: Option<BindingRef>,
        pattern: Option<Box<RawPattern>>,
    },
    Reference {
        mutable: bool,
        pattern: Box<RawPattern>,
    },
    Literal(PatternLiteral),
    Range {
        start: PatternLiteral,
        end: PatternLiteral,
        inclusive: bool,
    },
    Variant {
        adt: DefId,
        variant: VariantIdx,
        fields: Vec<(DefId, RawPattern)>,
    },
    Struct {
        adt: DefId,
        fields: Vec<(DefId, RawPattern)>,
    },
    Tuple(Vec<RawPattern>),
    Array {
        prefix: Vec<RawPattern>,
        has_rest: bool,
        suffix: Vec<RawPattern>,
    },
    Or(Vec<RawPattern>),
    /// A pattern a macro call produced, kept with the call until the tree is
    /// instantiated.
    ///
    /// A raw pattern has no ids: the arm's bindings must be known before any
    /// node exists. The marker keeps the call's span in the tree, so the point
    /// that creates the node is also the point that records what the call
    /// produced.
    Produced {
        /// The span of the call.
        call: Span,
        /// The pattern the expansion stands for.
        pattern: Box<RawPattern>,
    },
    Error,
}

/// One binding collected from a raw pattern.
#[derive(Clone, Copy)]
struct BindingInfo {
    name: Symbol,
    span: Span,
    ctx: seal_symbol::SyntaxContextId,
    mutable: bool,
}

/// Source spans of a variant pattern's two name parts.
#[derive(Clone, Copy)]
struct VariantSpans {
    /// The span of the enum name, or of the bare variant name.
    type_span: Span,
    /// The span of the variant name.
    name_span: Span,
}

/// Definitions available while one arm is lowered.
#[derive(Default)]
struct ArmBindings {
    /// Names that the arm body may use, one definition per name.
    visible: FxHashMap<Symbol, DefId>,
    /// Names that only a later alternative binds. They are errors, but the tree
    /// still needs a definition for the binding node.
    hidden: FxHashMap<Symbol, DefId>,
}

impl Lowering<'_> {
    /// Lowers one match arm pattern and installs its bindings in the current
    /// scope.
    pub(super) fn lower_arm_pattern(&mut self, pattern: AstPatternId) -> HirPatternId {
        seal_cancel::checkpoint();
        let raw = self.build_raw_pattern(pattern);

        let mut bindings = Vec::new();
        let mut seen = FxHashSet::default();
        self.collect_pattern_bindings(&raw, &mut bindings, &mut seen);

        let mut context = ArmBindings::default();
        for binding in bindings {
            let definition = self.define(DefData::new(
                DefKind::Binding,
                binding.name,
                binding.span,
                raw.span,
                self.function,
                binding.mutable,
            ));
            context.visible.insert(binding.name, definition);
            self.scopes.insert_in(binding.name, binding.ctx, definition);
        }

        self.instantiate_pattern(&raw, &mut context)
    }

    /// Lowers a binding-position pattern whose bindings become visible in the
    /// current scope.
    ///
    /// Used by `let` statements (where shadowing an outer name is allowed) and
    /// by structural parameter patterns (where a name already declared by an
    /// earlier parameter is rejected with `E2001`).
    pub(super) fn lower_scoped_pattern(
        &mut self,
        pattern: AstPatternId,
        reject_duplicate_in_scope: bool,
    ) -> HirPatternId {
        seal_cancel::checkpoint();
        let raw = match self.raw_bare_binding(pattern) {
            Some(raw) => raw,
            None => self.build_raw_pattern(pattern),
        };
        self.lower_scoped_raw_pattern(raw, reject_duplicate_in_scope)
    }

    fn lower_scoped_raw_pattern(
        &mut self,
        raw: RawPattern,
        reject_duplicate_in_scope: bool,
    ) -> HirPatternId {
        let mut bindings = Vec::new();
        let mut seen = FxHashSet::default();
        self.collect_pattern_bindings(&raw, &mut bindings, &mut seen);

        let mut context = ArmBindings::default();
        for binding in bindings {
            let definition = self.define(DefData::new(
                DefKind::Binding,
                binding.name,
                binding.span,
                raw.span,
                self.function,
                binding.mutable,
            ));
            if reject_duplicate_in_scope
                && let Some(first) = self.scopes.current_in(binding.name, binding.ctx)
            {
                let first_span = self.hir.definitions().get(first).name_span;
                self.error(
                    codes::E2001,
                    binding.span,
                    format!(
                        "the parameter `{}` is declared twice",
                        self.interner.resolve(binding.name)
                    ),
                )
                .secondary(first_span, "first declared here")
                .help("rename one of the parameters")
                .emit();
            } else {
                self.scopes.insert_in(binding.name, binding.ctx, definition);
            }
            context.visible.insert(binding.name, definition);
        }

        self.instantiate_pattern(&raw, &mut context)
    }

    /// Lowers one parameter pattern.
    ///
    /// A plain top-level binding keeps the parameter definition and stores no
    /// pattern. Every other pattern gets a hidden synthetic parameter for the
    /// ABI slot and ordinary binding definitions in the current scope.
    pub(super) fn lower_parameter_pattern(
        &mut self,
        pattern: AstPatternId,
        owner: DefId,
        ty: TyId,
        span: Span,
    ) -> ParamData {
        // A bare parameter name is always a binding declaration. Parameters
        // accepted names such as `None` before pattern syntax existed, and a
        // single-variant pattern in parameter position is written qualified
        // (`Unit::Only`) or with fields (`Some(value)`).
        let raw = {
            let source = self.ast.pattern(pattern);
            let source_span = source.span;
            match &source.kind {
                AstPatternKind::Path {
                    name,
                    name_span,
                    ctx,
                    fields: VariantPatternFields::Unit,
                } => RawPattern {
                    kind: RawPatternKind::Binding {
                        name: *name,
                        ctx: *ctx,
                        span: *name_span,
                        mutable: false,
                        by_ref: None,
                        pattern: None,
                    },
                    span: source_span,
                },
                _ => self.build_raw_pattern(pattern),
            }
        };
        if let RawPatternKind::Binding {
            name,
            ctx,
            span: name_span,
            mutable,
            by_ref: None,
            pattern: None,
        } = &raw.kind
        {
            return self.define_param(super::params::PlainParam {
                owner,
                name: *name,
                name_span: *name_span,
                ctx: *ctx,
                span,
                ty,
                mutable: *mutable,
            });
        }
        let pattern_span = raw.span;
        let underscore = self.interner.intern("_");
        let synthetic = self.define(DefData::new(
            DefKind::Param,
            underscore,
            pattern_span,
            span,
            Some(owner),
            false,
        ));
        self.hir_mut().mark_synthetic_param(synthetic);
        let hir_pattern = self.lower_scoped_raw_pattern(raw, true);
        ParamData {
            def: synthetic,
            ty,
            pattern: Some(hir_pattern),
        }
    }

    /// Reads a bare top-level name in a binding position as a binding.
    ///
    /// A binding position may introduce a name that an imported value variant
    /// also uses; a fielded variant cannot be matched without its fields, so a
    /// bare name there is the new binding. A fieldless variant keeps its
    /// variant meaning so `let None = value else { ... };` still tests it.
    fn raw_bare_binding(&mut self, pattern: AstPatternId) -> Option<RawPattern> {
        let (span, kind) = {
            let pattern = self.ast.pattern(pattern);
            (pattern.span, pattern.kind.clone())
        };
        let AstPatternKind::Path {
            name,
            name_span,
            ctx,
            fields: VariantPatternFields::Unit,
        } = kind
        else {
            return None;
        };
        let binding = || RawPatternKind::Binding {
            name,
            ctx,
            span: name_span,
            mutable: false,
            by_ref: None,
            pattern: None,
        };
        if self.local_defined(name, ctx) {
            return Some(RawPattern {
                kind: binding(),
                span,
            });
        }
        match self.variant_res(name, name_span, ctx) {
            Some(ValueRes::Variant { adt, variant, .. }) => {
                let fielded = self
                    .variant_definition_at(adt, variant)
                    .is_some_and(|variant| !variant.fields.is_empty());
                fielded.then(|| RawPattern {
                    kind: binding(),
                    span,
                })
            }
            _ => Some(RawPattern {
                kind: binding(),
                span,
            }),
        }
    }

    pub(super) fn build_raw_pattern(&mut self, pattern: AstPatternId) -> RawPattern {
        let (span, kind) = {
            let pattern = self.ast.pattern(pattern);
            (pattern.span, pattern.kind.clone())
        };
        let kind = match kind {
            AstPatternKind::Wildcard => RawPatternKind::Wildcard,
            AstPatternKind::Binding {
                name,
                name_span,
                ctx,
                mutable,
                by_ref,
                pattern,
            } => RawPatternKind::Binding {
                name,
                ctx,
                span: name_span,
                mutable,
                by_ref,
                pattern: pattern.map(|pattern| Box::new(self.build_raw_pattern(pattern))),
            },
            AstPatternKind::Reference { mutable, pattern } => RawPatternKind::Reference {
                mutable,
                pattern: Box::new(self.build_raw_pattern(pattern)),
            },
            AstPatternKind::Path {
                name,
                name_span,
                ctx,
                fields,
            } => self.build_raw_path(name, name_span, ctx, fields),
            AstPatternKind::Literal(literal) => RawPatternKind::Literal(literal),
            AstPatternKind::Range {
                start,
                end,
                inclusive,
            } => RawPatternKind::Range {
                start,
                end,
                inclusive,
            },
            AstPatternKind::Variant {
                path,
                type_name,
                type_span,
                type_ctx,
                name,
                name_ctx,
                name_span,
                fields,
            } => self.build_raw_variant(
                path, type_name, type_span, type_ctx, name, name_span, name_ctx, fields,
            ),
            AstPatternKind::Struct {
                name,
                name_span,
                ctx,
                fields,
                has_rest,
            } => self.build_raw_struct(name, name_span, ctx, &fields, has_rest),
            AstPatternKind::Tuple(elements) => RawPatternKind::Tuple(
                elements
                    .into_iter()
                    .map(|element| self.build_raw_pattern(element))
                    .collect(),
            ),
            AstPatternKind::Array {
                prefix,
                has_rest,
                suffix,
            } => RawPatternKind::Array {
                prefix: prefix
                    .into_iter()
                    .map(|element| self.build_raw_pattern(element))
                    .collect(),
                has_rest,
                suffix: suffix
                    .into_iter()
                    .map(|element| self.build_raw_pattern(element))
                    .collect(),
            },
            AstPatternKind::Or(alternatives) => RawPatternKind::Or(
                alternatives
                    .into_iter()
                    .map(|alternative| self.build_raw_pattern(alternative))
                    .collect(),
            ),
            AstPatternKind::MacroCall(call) => {
                let call_span = call.span;
                return match self.lower_macro_pattern(&call) {
                    Some(produced) => RawPattern {
                        span: produced.span,
                        kind: RawPatternKind::Produced {
                            call: call_span,
                            pattern: Box::new(produced),
                        },
                    },
                    None => RawPattern {
                        kind: RawPatternKind::Error,
                        span: call_span,
                    },
                };
            }
            AstPatternKind::Error => RawPatternKind::Error,
        };
        RawPattern { kind, span }
    }

    /// Lowers a bare path pattern, which may name a variant or bind a value.
    fn build_raw_path(
        &mut self,
        name: Symbol,
        name_span: Span,
        ctx: seal_symbol::SyntaxContextId,
        fields: VariantPatternFields,
    ) -> RawPatternKind {
        let unit = matches!(&fields, VariantPatternFields::Unit);
        if unit && self.local_defined(name, ctx) {
            return RawPatternKind::Binding {
                name,
                ctx,
                span: name_span,
                mutable: false,
                by_ref: None,
                pattern: None,
            };
        }

        if let Some(ValueRes::Variant { adt, variant, .. }) = self.variant_res(name, name_span, ctx)
        {
            let variant_def = self
                .variant_definition_at(adt, variant)
                .expect("a resolved variant belongs to its enum");
            let type_name = self.hir.definitions().get(adt).name;
            return self.build_raw_variant_resolved(
                adt,
                type_name,
                variant,
                &variant_def,
                VariantSpans {
                    type_span: name_span,
                    name_span,
                },
                fields,
            );
        }

        if unit {
            return RawPatternKind::Binding {
                name,
                ctx,
                span: name_span,
                mutable: false,
                by_ref: None,
                pattern: None,
            };
        }

        self.error(
            codes::E2032,
            name_span,
            format!(
                "cannot find variant `{}` in this scope",
                self.interner.resolve(name)
            ),
        )
        .help("import the variant, or qualify it as `Enum::Variant`")
        .emit();
        self.discard_variant_fields(fields);
        RawPatternKind::Error
    }

    #[allow(clippy::too_many_arguments)]
    fn build_raw_variant(
        &mut self,
        path: Vec<PathSegment>,
        type_name: Symbol,
        type_span: Span,
        type_ctx: seal_symbol::SyntaxContextId,
        name: Symbol,
        name_span: Span,
        name_ctx: seal_symbol::SyntaxContextId,
        fields: VariantPatternFields,
    ) -> RawPatternKind {
        if !path.is_empty() {
            return self.build_raw_variant_path(
                &path, type_name, type_span, type_ctx, name, name_span, name_ctx, fields,
            );
        }
        let definition = if type_name == self.self_symbol {
            let Some(nominal) = self.concrete_self_nominal(type_span) else {
                self.discard_variant_fields(fields);
                return RawPatternKind::Error;
            };
            nominal.definition
        } else {
            let Some(definition) = self.type_def(type_name, type_span, type_ctx) else {
                if let Some(module) = self.module_named(type_name, type_span, type_ctx) {
                    return self.build_raw_module_variant(
                        module, type_name, type_span, name, name_span, fields,
                    );
                }
                self.report_missing_pattern_type(type_name, type_span, type_ctx);
                self.discard_variant_fields(fields);
                return RawPatternKind::Error;
            };
            definition
        };
        self.build_raw_variant_definition(definition, type_name, type_span, name, name_span, fields)
    }

    /// Resolves a multi-segment variant path such as
    /// `core::option::Option::Some` or `module::Variant`.
    #[allow(clippy::too_many_arguments)]
    fn build_raw_variant_path(
        &mut self,
        path: &[PathSegment],
        type_name: Symbol,
        type_span: Span,
        type_ctx: seal_symbol::SyntaxContextId,
        name: Symbol,
        name_span: Span,
        name_ctx: seal_symbol::SyntaxContextId,
        fields: VariantPatternFields,
    ) -> RawPatternKind {
        let root = &path[0];
        let root_name = root.name;
        let root_span = root.name_span;
        let mut segments: Vec<PathSegment> = path[1..].to_vec();
        segments.push(PathSegment {
            name: type_name,
            name_span: type_span,
            ctx: type_ctx,
            args: None,
        });
        segments.push(PathSegment {
            name,
            name_span,
            ctx: name_ctx,
            args: None,
        });
        let site = self.resolve_site(name_ctx);
        let member = self.with_resolve_site(site, |this| {
            this.resolve_multi_type_member(root_name, root_span, &segments, name_ctx)
        });
        if let Some(member) = member {
            return self.build_raw_variant_definition(
                member.definition,
                member.type_name,
                member.type_span,
                member.member_name,
                member.member_span,
                fields,
            );
        }
        let resolved = self.with_resolve_site(site, |this| {
            this.resolve_module_path(root_name, root_span, &segments, name_ctx)
        });
        if let Some((module, Some(last))) = resolved {
            return self.build_raw_module_variant(
                module,
                root_name,
                root_span,
                last.name,
                last.name_span,
                fields,
            );
        }
        self.discard_variant_fields(fields);
        RawPatternKind::Error
    }

    /// Resolves a variant re-exported by `module` as `module::Variant`.
    fn build_raw_module_variant(
        &mut self,
        module: ModuleId,
        module_name: Symbol,
        module_span: Span,
        name: Symbol,
        name_span: Span,
        fields: VariantPatternFields,
    ) -> RawPatternKind {
        let Some((definition, variant, variant_def)) = self.module_variant(module, name, name_span)
        else {
            self.error(
                codes::E2032,
                name_span,
                format!(
                    "cannot find variant `{}` in module `{}`",
                    self.interner.resolve(name),
                    self.interner.resolve(module_name)
                ),
            )
            .help("import the variant, or write its enum path")
            .emit();
            self.discard_variant_fields(fields);
            return RawPatternKind::Error;
        };
        let type_name = self.hir.definitions().get(definition).name;
        self.build_raw_variant_resolved(
            definition,
            type_name,
            variant,
            &variant_def,
            VariantSpans {
                type_span: module_span,
                name_span,
            },
            fields,
        )
    }

    /// Resolves a variant on an enum definition, expanding a type alias first.
    #[allow(clippy::too_many_arguments)]
    fn build_raw_variant_definition(
        &mut self,
        definition: DefId,
        type_name: Symbol,
        type_span: Span,
        name: Symbol,
        name_span: Span,
        fields: VariantPatternFields,
    ) -> RawPatternKind {
        let Some(nominal) = self.nominal_type_for_path(definition, None, type_span, type_span)
        else {
            self.discard_variant_fields(fields);
            return RawPatternKind::Error;
        };
        let definition = nominal.definition;
        let adt = self
            .hir
            .adt(definition)
            .expect("a nominal pattern resolves to an aggregate");
        let adt_def = self.hir.ty_ctxt().adt(adt).clone();
        if !adt_def.is_enum() {
            if adt_def.is_union() {
                self.error(
                    codes::E2115,
                    type_span,
                    format!(
                        "the union `{}` has no positional fields",
                        self.interner.resolve(type_name)
                    ),
                )
                .help("write the field in braces, as in `Name { field: pattern }`")
                .emit();
            } else {
                self.error(
                    codes::E2042,
                    type_span,
                    format!(
                        "`{}` is a struct, not an enum",
                        self.interner.resolve(type_name)
                    ),
                )
                .help("a struct is matched with `Name { field }`")
                .emit();
            }
            self.discard_variant_fields(fields);
            return RawPatternKind::Error;
        }

        let Some(variant) = self.hir.variant(definition, name) else {
            let type_name = self.interner.resolve(type_name).to_owned();
            let variant_name = self.interner.resolve(name).to_owned();
            let declared: Vec<String> = adt_def
                .variants
                .iter()
                .map(|variant| format!("`{}`", self.interner.resolve(variant.name)))
                .collect();
            let help = if declared.is_empty() {
                "this enum declares no variants".to_owned()
            } else {
                format!("the enum declares {}", declared.join(", "))
            };
            self.error(
                codes::E2032,
                name_span,
                format!("the enum `{type_name}` has no variant `{variant_name}`"),
            )
            .help(help)
            .emit();
            self.discard_variant_fields(fields);
            return RawPatternKind::Error;
        };
        let variant_def = adt_def
            .variant(variant)
            .expect("a registered variant belongs to its enum");
        self.build_raw_variant_resolved(
            definition,
            type_name,
            variant,
            variant_def,
            VariantSpans {
                type_span,
                name_span,
            },
            fields,
        )
    }

    /// Resolves the field patterns of an already identified variant.
    fn build_raw_variant_resolved(
        &mut self,
        definition: DefId,
        type_name: Symbol,
        variant: VariantIdx,
        variant_def: &seal_ty::VariantDef,
        spans: VariantSpans,
        fields: VariantPatternFields,
    ) -> RawPatternKind {
        let name = variant_def.name;
        let name_span = spans.name_span;
        self.warn_deprecated(definition, spans.type_span);
        self.warn_deprecated(variant_def.def, name_span);

        match fields {
            VariantPatternFields::Unit => {
                if variant_def.fields.is_empty() {
                    RawPatternKind::Variant {
                        adt: definition,
                        variant,
                        fields: Vec::new(),
                    }
                } else {
                    self.error(
                        codes::E2043,
                        name_span,
                        format!(
                            "the variant `{}::{}` has {} field(s), but the pattern has none",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name),
                            variant_def.fields.len()
                        ),
                    )
                    .help(if variant_def.is_tuple() {
                        format!(
                            "write the fields in parentheses, as in `{}::{}(...)`",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name)
                        )
                    } else {
                        format!(
                            "write the fields in braces, as in `{}::{} {{ ... }}`",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name)
                        )
                    })
                    .emit();
                    RawPatternKind::Error
                }
            }
            VariantPatternFields::Positional(patterns) => {
                if !variant_def.is_tuple() {
                    self.error(
                        codes::E2042,
                        name_span,
                        format!(
                            "the variant `{}::{}` does not have positional fields",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name)
                        ),
                    )
                    .help(if variant_def.is_unit() {
                        format!(
                            "write `{}::{}` without field patterns",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name)
                        )
                    } else {
                        format!(
                            "write the fields in braces, as in `{}::{} {{ ... }}`",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name)
                        )
                    })
                    .emit();
                    for pattern in patterns {
                        self.build_raw_pattern(pattern);
                    }
                    return RawPatternKind::Error;
                }
                if patterns.len() != variant_def.fields.len() {
                    self.error(
                        codes::E2043,
                        name_span,
                        format!(
                            "the variant `{}::{}` takes {} field pattern(s), but {} were supplied",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name),
                            variant_def.fields.len(),
                            patterns.len()
                        ),
                    )
                    .help("write one pattern per field, using `_` for ignored fields")
                    .emit();
                }
                let fields = variant_def
                    .fields
                    .iter()
                    .zip(patterns)
                    .map(|(field, pattern)| (field.def, self.build_raw_pattern(pattern)))
                    .collect();
                RawPatternKind::Variant {
                    adt: definition,
                    variant,
                    fields,
                }
            }
            VariantPatternFields::Named {
                fields: named,
                has_rest,
            } => {
                if variant_def.is_tuple() {
                    self.error(
                        codes::E2042,
                        name_span,
                        format!(
                            "the variant `{}::{}` has positional fields",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name)
                        ),
                    )
                    .help(format!(
                        "write the fields in parentheses, as in `{}::{}(...)`",
                        self.interner.resolve(type_name),
                        self.interner.resolve(name)
                    ))
                    .emit();
                    for field in named {
                        self.build_raw_pattern(field.pattern);
                    }
                    return RawPatternKind::Error;
                }
                if variant_def.is_unit() {
                    self.error(
                        codes::E2042,
                        name_span,
                        format!(
                            "the unit variant `{}::{}` has no fields",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name)
                        ),
                    )
                    .help(format!(
                        "write `{}::{}` without field patterns",
                        self.interner.resolve(type_name),
                        self.interner.resolve(name)
                    ))
                    .emit();
                    for field in named {
                        self.build_raw_pattern(field.pattern);
                    }
                    return RawPatternKind::Error;
                }

                let mut matched: FxHashMap<DefId, RawPattern> = FxHashMap::default();
                for field in named {
                    let pattern = self.build_raw_pattern(field.pattern);
                    match variant_def
                        .fields
                        .iter()
                        .find(|declared| declared.name == Some(field.name))
                    {
                        Some(declared) => {
                            if matched.insert(declared.def, pattern).is_none() {
                                self.warn_deprecated(declared.def, field.name_span);
                            } else {
                                self.error(
                                    codes::E2044,
                                    field.name_span,
                                    format!(
                                        "the field `{}` is matched twice",
                                        self.interner.resolve(field.name)
                                    ),
                                )
                                .help("write each field exactly once")
                                .emit();
                            }
                        }
                        None => {
                            self.error(
                                codes::E2044,
                                field.name_span,
                                format!(
                                    "the variant `{}::{}` has no field `{}`",
                                    self.interner.resolve(type_name),
                                    self.interner.resolve(name),
                                    self.interner.resolve(field.name)
                                ),
                            )
                            .help("check the field name against the declaration")
                            .emit();
                        }
                    }
                }
                let missing: Vec<String> = variant_def
                    .fields
                    .iter()
                    .filter(|field| !matched.contains_key(&field.def))
                    .filter_map(|field| {
                        field
                            .name
                            .map(|name| format!("`{}`", self.interner.resolve(name)))
                    })
                    .collect();
                if !has_rest && !missing.is_empty() {
                    self.error(
                        codes::E2043,
                        name_span,
                        format!(
                            "the pattern for `{}::{}` is missing {}",
                            self.interner.resolve(type_name),
                            self.interner.resolve(name),
                            missing.join(", ")
                        ),
                    )
                    .help(
                        "write every field, use `_` for the ones the arm ignores, or end with `..`",
                    )
                    .emit();
                }
                let fields = variant_def
                    .fields
                    .iter()
                    .filter_map(|field| {
                        matched
                            .remove(&field.def)
                            .map(|pattern| (field.def, pattern))
                    })
                    .collect();
                RawPatternKind::Variant {
                    adt: definition,
                    variant,
                    fields,
                }
            }
        }
    }

    /// Resolves a struct pattern's fields against the declaration.
    fn build_raw_struct(
        &mut self,
        name: Symbol,
        name_span: Span,
        ctx: seal_symbol::SyntaxContextId,
        fields: &[NamedPatternField],
        has_rest: bool,
    ) -> RawPatternKind {
        let definition = if name == self.self_symbol {
            let Some(nominal) = self.concrete_self_nominal(name_span) else {
                for field in fields {
                    self.build_raw_pattern(field.pattern);
                }
                return RawPatternKind::Error;
            };
            nominal.definition
        } else {
            let Some(definition) = self.type_def(name, name_span, ctx) else {
                self.report_missing_pattern_type(name, name_span, ctx);
                for field in fields {
                    self.build_raw_pattern(field.pattern);
                }
                return RawPatternKind::Error;
            };
            definition
        };

        let Some(nominal) = self.nominal_type_for_path(definition, None, name_span, name_span)
        else {
            for field in fields {
                self.build_raw_pattern(field.pattern);
            }
            return RawPatternKind::Error;
        };
        let definition = nominal.definition;
        let adt = self
            .hir
            .adt(definition)
            .expect("a nominal pattern resolves to an aggregate");
        let adt_def = self.hir.ty_ctxt().adt(adt).clone();
        if adt_def.is_enum() {
            self.error(
                codes::E2042,
                name_span,
                format!("`{}` is an enum, not a struct", self.interner.resolve(name)),
            )
            .help("match a variant with `Enum::Variant { ... }`")
            .emit();
            for field in fields {
                self.build_raw_pattern(field.pattern);
            }
            return RawPatternKind::Error;
        }

        if adt_def.is_union() {
            return self
                .build_union_pattern(definition, name, name_span, fields, has_rest, &adt_def);
        }

        self.warn_deprecated(definition, name_span);
        let mut matched: FxHashMap<DefId, RawPattern> = FxHashMap::default();
        for field in fields {
            let pattern = self.build_raw_pattern(field.pattern);
            match adt_def
                .fields
                .iter()
                .find(|declared| declared.name == Some(field.name))
            {
                Some(declared) => {
                    if matched.insert(declared.def, pattern).is_none() {
                        self.warn_deprecated(declared.def, field.name_span);
                    } else {
                        self.error(
                            codes::E2047,
                            field.name_span,
                            format!(
                                "the field `{}` is matched twice",
                                self.interner.resolve(field.name)
                            ),
                        )
                        .help("write each field exactly once")
                        .emit();
                    }
                }
                None => {
                    self.error(
                        codes::E2046,
                        field.name_span,
                        format!(
                            "the struct `{}` has no field `{}`",
                            self.interner.resolve(name),
                            self.interner.resolve(field.name)
                        ),
                    )
                    .help("check the field name against the declaration")
                    .emit();
                }
            }
        }

        let missing: Vec<String> = adt_def
            .fields
            .iter()
            .filter(|field| !matched.contains_key(&field.def))
            .filter_map(|field| {
                field
                    .name
                    .map(|name| format!("`{}`", self.interner.resolve(name)))
            })
            .collect();
        if !has_rest && !missing.is_empty() {
            self.error(
                codes::E2048,
                name_span,
                format!(
                    "the pattern for `{}` is missing {}",
                    self.interner.resolve(name),
                    missing.join(", ")
                ),
            )
            .help("write every field, use `_` for the ones the arm ignores, or end with `..`")
            .emit();
        }

        let fields = adt_def
            .fields
            .iter()
            .filter_map(|field| {
                matched
                    .remove(&field.def)
                    .map(|pattern| (field.def, pattern))
            })
            .collect();
        RawPatternKind::Struct {
            adt: definition,
            fields,
        }
    }

    /// Resolves a union pattern, which names exactly one field.
    ///
    /// A union has no tag, so the pattern selects the one field it reads. The
    /// `..` rest form and the positional form are rejected because there is no
    /// field order and no remaining field to ignore.
    fn build_union_pattern(
        &mut self,
        definition: DefId,
        name: Symbol,
        name_span: Span,
        fields: &[NamedPatternField],
        has_rest: bool,
        adt_def: &seal_ty::AdtDef,
    ) -> RawPatternKind {
        self.warn_deprecated(definition, name_span);
        let mut matched: FxHashMap<DefId, RawPattern> = FxHashMap::default();
        for field in fields {
            let pattern = self.build_raw_pattern(field.pattern);
            match adt_def
                .fields
                .iter()
                .find(|declared| declared.name == Some(field.name))
            {
                Some(declared) => {
                    if matched.insert(declared.def, pattern).is_none() {
                        self.warn_deprecated(declared.def, field.name_span);
                    } else {
                        self.error(
                            codes::E2047,
                            field.name_span,
                            format!(
                                "the field `{}` is matched twice",
                                self.interner.resolve(field.name)
                            ),
                        )
                        .help("write each field exactly once")
                        .emit();
                    }
                }
                None => {
                    self.error(
                        codes::E2046,
                        field.name_span,
                        format!(
                            "the union `{}` has no field `{}`",
                            self.interner.resolve(name),
                            self.interner.resolve(field.name)
                        ),
                    )
                    .help("check the field name against the declaration")
                    .emit();
                }
            }
        }

        if has_rest {
            self.error(codes::E2115, name_span, "a union pattern cannot use `..`")
                .help("name the one field the pattern reads")
                .emit();
        } else if matched.len() != 1 {
            self.error(
                codes::E2115,
                name_span,
                format!(
                    "this pattern for the union `{}` names {} field(s), but a union pattern names exactly one",
                    self.interner.resolve(name),
                    matched.len()
                ),
            )
            .help("name exactly one field, as in `Name { field: pattern }`")
            .emit();
        }

        let fields = adt_def
            .fields
            .iter()
            .filter_map(|field| {
                matched
                    .remove(&field.def)
                    .map(|pattern| (field.def, pattern))
            })
            .collect();
        RawPatternKind::Struct {
            adt: definition,
            fields,
        }
    }

    fn report_missing_pattern_type(
        &mut self,
        type_name: Symbol,
        type_span: Span,
        ctx: seal_symbol::SyntaxContextId,
    ) {
        if self.import_failed(type_name, ctx) {
            return;
        }
        let missing = self.interner.resolve(type_name);
        if self.trait_exists(type_name) {
            self.error(
                codes::E2027,
                type_span,
                format!("`{missing}` is a trait, not a type"),
            )
            .help("match a value of an enum or struct type")
            .emit();
        } else if self.value_exists(type_name) {
            self.error(
                codes::E2015,
                type_span,
                format!("`{missing}` is a value, not a type"),
            )
            .help("a pattern starts with an enum or struct name")
            .emit();
        } else {
            self.error(
                codes::E2002,
                type_span,
                format!("cannot find type `{missing}` in this scope"),
            )
            .help("declare it with `enum` or `struct`, or check the spelling")
            .emit();
        }
    }

    /// Lowers child patterns of a variant that could not be resolved, so their
    /// own diagnostics still appear, and discards the result.
    fn discard_variant_fields(&mut self, fields: VariantPatternFields) {
        match fields {
            VariantPatternFields::Unit => {}
            VariantPatternFields::Positional(patterns) => {
                for pattern in patterns {
                    self.build_raw_pattern(pattern);
                }
            }
            VariantPatternFields::Named { fields, .. } => {
                for field in fields {
                    self.build_raw_pattern(field.pattern);
                }
            }
        }
    }

    /// Collects one arm's bindings, checking duplicates and or-pattern
    /// consistency.
    fn collect_pattern_bindings(
        &mut self,
        pattern: &RawPattern,
        out: &mut Vec<BindingInfo>,
        seen: &mut FxHashSet<Symbol>,
    ) {
        match &pattern.kind {
            RawPatternKind::Wildcard | RawPatternKind::Literal(_) | RawPatternKind::Error => {}
            RawPatternKind::Range { .. } => {}
            RawPatternKind::Binding {
                name,
                ctx,
                span,
                mutable,
                by_ref: _,
                pattern,
            } => {
                if seen.insert(*name) {
                    out.push(BindingInfo {
                        name: *name,
                        span: *span,
                        ctx: *ctx,
                        mutable: *mutable,
                    });
                } else {
                    self.error(
                        codes::E2040,
                        *span,
                        format!(
                            "the name `{}` is bound twice in one pattern",
                            self.interner.resolve(*name)
                        ),
                    )
                    .help("rename one binding, or replace it with `_`")
                    .emit();
                }
                if let Some(pattern) = pattern {
                    self.collect_pattern_bindings(pattern, out, seen);
                }
            }
            RawPatternKind::Reference { pattern, .. } => {
                self.collect_pattern_bindings(pattern, out, seen);
            }
            RawPatternKind::Variant { fields, .. } | RawPatternKind::Struct { fields, .. } => {
                for (_, field) in fields {
                    self.collect_pattern_bindings(field, out, seen);
                }
            }
            RawPatternKind::Tuple(elements) => {
                for element in elements {
                    self.collect_pattern_bindings(element, out, seen);
                }
            }
            RawPatternKind::Array { prefix, suffix, .. } => {
                for element in prefix.iter().chain(suffix) {
                    self.collect_pattern_bindings(element, out, seen);
                }
            }
            RawPatternKind::Produced { pattern, .. } => {
                self.collect_pattern_bindings(pattern, out, seen);
            }
            RawPatternKind::Or(alternatives) => {
                let mut collected = Vec::with_capacity(alternatives.len());
                for alternative in alternatives {
                    let mut names = Vec::new();
                    let mut alternative_seen = FxHashSet::default();
                    self.collect_pattern_bindings(alternative, &mut names, &mut alternative_seen);
                    collected.push(names);
                }

                let Some(first) = collected.first().cloned() else {
                    return;
                };
                let first_by_name: FxHashMap<Symbol, BindingInfo> = first
                    .iter()
                    .map(|binding| (binding.name, *binding))
                    .collect();
                let mut consistent = true;
                let mut modifier_mismatch: Option<Symbol> = None;
                for names in collected.iter().skip(1) {
                    let names_by_name: FxHashMap<Symbol, BindingInfo> = names
                        .iter()
                        .map(|binding| (binding.name, *binding))
                        .collect();
                    if names_by_name.len() != first_by_name.len()
                        || names_by_name
                            .keys()
                            .any(|name| !first_by_name.contains_key(name))
                    {
                        consistent = false;
                        continue;
                    }
                    for (name, first_binding) in &first_by_name {
                        let Some(other) = names_by_name.get(name) else {
                            consistent = false;
                            continue;
                        };
                        if other.mutable != first_binding.mutable {
                            consistent = false;
                            if modifier_mismatch.is_none() {
                                modifier_mismatch = Some(*name);
                            }
                        }
                    }
                }
                if !consistent {
                    let message = match modifier_mismatch {
                        Some(name) => format!(
                            "the alternatives of this pattern bind `{}` with different modifiers",
                            self.interner.resolve(name)
                        ),
                        None => "the alternatives of this pattern bind different names".to_owned(),
                    };
                    self.error(codes::E2041, pattern.span, message)
                    .help(
                        "bind the same names with the same modifiers in every alternative, and use `_` for ignored values",
                    )
                    .emit();
                }

                for binding in first {
                    if seen.insert(binding.name) {
                        out.push(binding);
                    } else {
                        self.error(
                            codes::E2040,
                            binding.span,
                            format!(
                                "the name `{name}` is bound twice in one pattern",
                                name = self.interner.resolve(binding.name)
                            ),
                        )
                        .help("rename one binding, or replace it with `_`")
                        .emit();
                    }
                }
            }
        }
    }

    fn instantiate_pattern(
        &mut self,
        pattern: &RawPattern,
        bindings: &mut ArmBindings,
    ) -> HirPatternId {
        let kind = match &pattern.kind {
            RawPatternKind::Wildcard => PatternKind::Wildcard,
            RawPatternKind::Binding {
                name,
                ctx: _,
                span,
                mutable: _,
                by_ref,
                pattern: subpattern,
            } => PatternKind::Binding {
                name: *name,
                def: self.binding_def(*name, *span, bindings),
                by_ref: *by_ref,
                pattern: subpattern
                    .as_deref()
                    .map(|pattern| self.instantiate_pattern(pattern, bindings)),
            },
            RawPatternKind::Reference { mutable, pattern } => PatternKind::Reference {
                mutable: *mutable,
                pattern: self.instantiate_pattern(pattern, bindings),
            },
            RawPatternKind::Literal(literal) => PatternKind::Literal(*literal),
            RawPatternKind::Range {
                start,
                end,
                inclusive,
            } => PatternKind::Range {
                start: *start,
                end: *end,
                inclusive: *inclusive,
            },
            RawPatternKind::Variant {
                adt,
                variant,
                fields,
            } => PatternKind::Variant {
                adt: *adt,
                variant: *variant,
                fields: fields
                    .iter()
                    .map(|(field, pattern)| (*field, self.instantiate_pattern(pattern, bindings)))
                    .collect(),
            },
            RawPatternKind::Struct { adt, fields } => PatternKind::Struct {
                adt: *adt,
                fields: fields
                    .iter()
                    .map(|(field, pattern)| (*field, self.instantiate_pattern(pattern, bindings)))
                    .collect(),
            },
            RawPatternKind::Tuple(elements) => PatternKind::Tuple(
                elements
                    .iter()
                    .map(|element| self.instantiate_pattern(element, bindings))
                    .collect(),
            ),
            RawPatternKind::Array {
                prefix,
                has_rest,
                suffix,
            } => PatternKind::Array {
                prefix: prefix
                    .iter()
                    .map(|element| self.instantiate_pattern(element, bindings))
                    .collect(),
                has_rest: *has_rest,
                suffix: suffix
                    .iter()
                    .map(|element| self.instantiate_pattern(element, bindings))
                    .collect(),
            },
            RawPatternKind::Or(alternatives) => PatternKind::Or(
                alternatives
                    .iter()
                    .map(|alternative| self.instantiate_pattern(alternative, bindings))
                    .collect(),
            ),
            // The marker is transparent: the call stands for the pattern it
            // produced, and the produced node is the one the body records.
            RawPatternKind::Produced {
                call,
                pattern: produced,
            } => {
                let id = self.instantiate_pattern(produced, bindings);
                self.record_production(*call, crate::Produced::Pattern(id));
                return id;
            }
            RawPatternKind::Error => PatternKind::Error,
        };
        self.push_pattern(Pattern {
            kind,
            span: pattern.span,
        })
    }

    fn binding_def(&mut self, name: Symbol, span: Span, bindings: &mut ArmBindings) -> DefId {
        if let Some(definition) = bindings.visible.get(&name) {
            return *definition;
        }
        if let Some(definition) = bindings.hidden.get(&name) {
            return *definition;
        }
        let definition = self.define(DefData::new(
            DefKind::Binding,
            name,
            span,
            span,
            self.function,
            false,
        ));
        bindings.hidden.insert(name, definition);
        definition
    }
}
