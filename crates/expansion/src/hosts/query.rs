//! Answering a macro's semantic questions from the driver.
//!
//! The engine runs a macro body over handles, and a handle carries no scope, so
//! the front end answers. This module is the adapter: it keeps the live lowering
//! pass, the tree that pass is building, and the session's interner, and turns
//! each kernel question into the one front-end call that already implements it.
//!
//! There is one implementation of every rule. Name resolution is the pass's,
//! rendering is the type context's, layout is the layout context's, and the
//! trait relation is the type checker's proof engine, so a macro's answer cannot
//! disagree with what the compiler computes for the same type at the same place.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use seal_def::{DefId, DefKind, Visibility};
use seal_diagnostics::{DiagCtxt, SilentEmitter};
use seal_hir::{
    BodyId, BodyKind, ConstValue as HirConstValue, Hir, TypeQueries, TypeQueryError, TypeQueryKind,
};
use seal_interp::ConstValue as InterpConstValue;
use seal_layout::{LayoutCtxt, LayoutError};
use seal_lexer::Token;
use seal_span::{SourceMap, Span};
use seal_supermacro::{ConfigValue, Queries, QueryError, QueryOutcome};
use seal_symbol::Interner;
use seal_ty::{
    AdtKind, ConstArg, FloatTy, GenericArg, GenericParamKind, IntTy, ParamEnv, TyId, TyKind,
};
use seal_typeck::TraitProof;

/// The front end behind one invocation's semantic questions.
pub struct TypeHost<'a> {
    /// The live pass, driving the invocation's expansion.
    ///
    /// The pass is shared rather than borrowed because a programmatic expansion
    /// runs a second invocation inside the first, and the nested body asks the
    /// same pass. Only one question at a time borrows it: a query cannot start
    /// an expansion, so the cell is never held across a nested run.
    pass: Rc<RefCell<&'a mut dyn TypeQueries>>,
    /// The tree the pass is building, shared rather than borrowed.
    hir: Rc<Hir>,
    /// The sources the definitions were written in, for documentation text.
    source_map: &'a SourceMap,
    /// The body whose statements are being lowered, when the call is in one.
    ///
    /// A proof about a type that mentions a parameter needs this owner's bounds.
    /// A call in a signature has none, and the answer says so instead of proving
    /// against an environment that does not describe the type.
    owner: Option<DefId>,
    interner: &'a Interner,
    pointer_width: u8,
    /// The invoking package's authority and declared build-machine inputs.
    policy: &'a crate::policy::MacroPolicy,
}

impl<'a> TypeHost<'a> {
    /// Builds the provider for one invocation.
    pub fn new(
        pass: Rc<RefCell<&'a mut dyn TypeQueries>>,
        hir: Rc<Hir>,
        source_map: &'a SourceMap,
        owner: Option<DefId>,
        interner: &'a Interner,
        pointer_width: u8,
        policy: &'a crate::policy::MacroPolicy,
    ) -> Self {
        Self {
            pass,
            hir,
            source_map,
            owner,
            interner,
            pointer_width,
            policy,
        }
    }

    /// Turns a boundary word back into a type the front end can read.
    ///
    /// The word is the type's index in the invocation's table, which the kernel
    /// produced from a front-end answer; a word outside the index range cannot
    /// name a type and is refused instead of truncated.
    fn type_of(&self, ty: u64) -> Result<TyId, QueryError> {
        let Ok(index) = u32::try_from(ty) else {
            return Err(self.invalid_type());
        };
        TyId::from_u32(index).ok_or_else(|| self.invalid_type())
    }

    /// Refuses a type word the front end did not produce.
    fn invalid_type(&self) -> QueryError {
        QueryError {
            kind: TypeQueryKind::InvalidTarget.tag(),
            message: "the type is not one the front end produced".to_owned(),
            span: Span::default(),
        }
    }

    /// Turns a boundary word back into a definition the front end can read.
    fn def_of(&self, def: u64) -> Result<DefId, QueryError> {
        let Ok(index) = u32::try_from(def) else {
            return Err(self.invalid_def());
        };
        if index as usize >= self.hir.definitions().len() {
            return Err(self.invalid_def());
        }
        DefId::from_u32(index).ok_or_else(|| self.invalid_def())
    }

    /// Refuses a definition word the front end did not produce.
    fn invalid_def(&self) -> QueryError {
        QueryError {
            kind: TypeQueryKind::InvalidTarget.tag(),
            message: "the definition is not one the front end produced".to_owned(),
            span: Span::default(),
        }
    }

    /// Maps a front-end refusal onto the boundary vocabulary.
    fn refusal(error: TypeQueryError) -> QueryError {
        QueryError {
            kind: error.kind.tag(),
            message: error.message,
            span: error.span,
        }
    }

    /// Builds a typed refusal with no location of its own.
    fn failure(kind: TypeQueryKind, message: impl Into<String>) -> QueryOutcome {
        QueryOutcome::Error(QueryError {
            kind: kind.tag(),
            message: message.into(),
            span: Span::default(),
        })
    }

    /// Returns the nominal definition a type names, if any.
    fn nominal_def(&self, ty: TyId) -> Option<DefId> {
        match self.hir.ty_ctxt().kind(ty) {
            TyKind::Adt { adt, .. } => Some(self.hir.ty_ctxt().adt(adt).def),
            _ => None,
        }
    }

    /// Returns the field definition a field word names, in either an aggregate
    /// or an enum variant.
    ///
    /// A field's parent is its owner: the struct or union for a named field, the
    /// variant for an enum field. The chain is exact, so the answer is a lookup
    /// rather than a scan over every aggregate.
    fn field_of(&self, def: DefId) -> Option<seal_ty::FieldDef> {
        let definitions = self.hir.definitions();
        if definitions.kind(def) != DefKind::Field {
            return None;
        }
        let parent = definitions.get(def).parent?;
        if definitions.kind(parent) == DefKind::Variant {
            let enum_def = definitions.get(parent).parent?;
            let adt = self.hir.adt(enum_def)?;
            let variant = self.hir.variant(enum_def, definitions.name(parent))?;
            self.hir
                .ty_ctxt()
                .variant(adt, variant)?
                .field(def)
                .copied()
        } else {
            let adt = self.hir.adt(parent)?;
            self.hir.ty_ctxt().adt(adt).field(def).copied()
        }
    }

    /// Returns the fields of a variant definition.
    fn variant_fields(&self, def: DefId) -> Option<Vec<seal_ty::FieldDef>> {
        let definitions = self.hir.definitions();
        let enum_def = definitions.get(def).parent?;
        let adt = self.hir.adt(enum_def)?;
        let variant = self.hir.variant(enum_def, definitions.name(def))?;
        self.hir
            .ty_ctxt()
            .variant(adt, variant)
            .map(|variant| variant.fields)
    }

    /// Returns the methods a nominal type exposes, in declaration order.
    ///
    /// Inherent declarations come first, then the methods of every matching
    /// trait implementation. A method the implementation omits but the trait
    /// supplies as a default is the trait's function: it is what a call through
    /// the type would reach.
    fn type_methods(&self, def: DefId) -> Vec<u64> {
        let mut methods: Vec<DefId> = Vec::new();
        let mut push = |function: DefId| {
            if !methods.contains(&function) {
                methods.push(function);
            }
        };
        for implementation in self.hir.inherent_impls() {
            if self.nominal_def(implementation.self_ty) != Some(def) {
                continue;
            }
            for (_, function) in &implementation.methods {
                push(*function);
            }
        }
        for implementation in self.hir.trait_impls() {
            if self.nominal_def(implementation.trait_ref.self_ty) != Some(def) {
                continue;
            }
            let Some(trait_def) = self
                .hir
                .trait_definition(implementation.trait_ref.trait_def)
            else {
                continue;
            };
            for method in &trait_def.methods {
                if let Some((_, function)) = implementation
                    .methods
                    .iter()
                    .find(|(name, _)| *name == method.name)
                {
                    push(*function);
                } else if method.has_body {
                    push(method.def);
                }
            }
        }
        methods.iter().map(|def| u64::from(def.index())).collect()
    }
}

impl Queries for TypeHost<'_> {
    fn resolve_type(&mut self, tokens: &[Token], span: Span) -> QueryOutcome {
        match self.pass.borrow_mut().resolve_type(tokens, span) {
            Ok(ty) => QueryOutcome::Type(u64::from(ty.index())),
            Err(error) => QueryOutcome::Error(Self::refusal(error)),
        }
    }

    fn type_name(&mut self, ty: u64) -> String {
        match self.type_of(ty) {
            Ok(ty) => self
                .hir
                .ty_ctxt()
                .display_with(ty, self.interner)
                .to_string(),
            Err(error) => error.message,
        }
    }

    fn type_source(&mut self, ty: u64) -> String {
        self.type_name(ty)
    }

    fn type_layout(&mut self, ty: u64) -> QueryOutcome {
        let ty = match self.type_of(ty) {
            Ok(ty) => ty,
            Err(error) => return QueryOutcome::Error(error),
        };
        let ctxt = LayoutCtxt::new(self.hir.ty_ctxt(), self.pointer_width);
        match ctxt.layout_of(ty) {
            Ok(layout) => QueryOutcome::Layout {
                size: layout.size(),
                align: layout.align(),
            },
            Err(error) => QueryOutcome::Error(QueryError {
                kind: layout_kind(&error),
                message: error.to_string(),
                span: Span::default(),
            }),
        }
    }

    fn type_def(&mut self, ty: u64) -> QueryOutcome {
        let ty = match self.type_of(ty) {
            Ok(ty) => ty,
            Err(error) => return QueryOutcome::Error(error),
        };
        match self.hir.ty_ctxt().kind(ty) {
            TyKind::Adt { adt, .. } => {
                QueryOutcome::Def(u64::from(self.hir.ty_ctxt().adt(adt).def.index()))
            }
            TyKind::Opaque { def, .. } => QueryOutcome::Def(u64::from(def.index())),
            TyKind::Dyn { trait_def, .. } => QueryOutcome::Def(u64::from(trait_def.index())),
            TyKind::Projection { assoc, .. } => QueryOutcome::Def(u64::from(assoc.index())),
            TyKind::Error => Self::failure(TypeQueryKind::NotFound, "the type produced an error"),
            _ => Self::failure(
                TypeQueryKind::NotFound,
                "the type names no nominal definition",
            ),
        }
    }

    fn def_kind(&mut self, def: u64) -> u64 {
        match self.def_of(def) {
            Ok(def) => kind_tag(self.hir.definitions().kind(def)),
            // The kernel only stores words the provider returned, so this arm is
            // unreachable through the boundary; it is the defensive answer that
            // keeps a corrupt word from indexing the definitions table.
            Err(_) => 14,
        }
    }

    fn def_name(&mut self, def: u64) -> String {
        let Ok(def) = self.def_of(def) else {
            return String::new();
        };
        if let Some(field) = self.field_of(def) {
            return field
                .name
                .map_or_else(String::new, |name| self.interner.resolve(name).to_owned());
        }
        self.interner
            .resolve(self.hir.definitions().name(def))
            .to_owned()
    }

    fn def_named(&mut self, def: u64) -> bool {
        match self.def_of(def) {
            Ok(def) => self.field_of(def).is_none_or(|field| field.name.is_some()),
            Err(_) => false,
        }
    }

    fn def_fields(&mut self, def: u64) -> QueryOutcome {
        let def = match self.def_of(def) {
            Ok(def) => def,
            Err(error) => return QueryOutcome::Error(error),
        };
        let kind = self.hir.definitions().kind(def);
        let fields = match kind {
            DefKind::Struct | DefKind::Union => {
                let Some(adt) = self.hir.adt(def) else {
                    return Self::failure(TypeQueryKind::NotFound, "the aggregate is not lowered");
                };
                let adt = self.hir.ty_ctxt().adt(adt);
                if adt.kind == AdtKind::Closure {
                    return Self::failure(
                        TypeQueryKind::Unsupported,
                        "a closure environment has captures, not declared fields",
                    );
                }
                adt.fields
            }
            DefKind::Variant => {
                let Some(fields) = self.variant_fields(def) else {
                    return Self::failure(TypeQueryKind::NotFound, "the variant is not lowered");
                };
                fields
            }
            DefKind::Enum => {
                return Self::failure(
                    TypeQueryKind::Unsupported,
                    "an enum has variants, not fields",
                );
            }
            _ => {
                return Self::failure(
                    TypeQueryKind::Unsupported,
                    "the definition declares no fields",
                );
            }
        };
        QueryOutcome::DefList(
            fields
                .iter()
                .map(|field| u64::from(field.def.index()))
                .collect(),
        )
    }

    fn def_variants(&mut self, def: u64) -> QueryOutcome {
        let def = match self.def_of(def) {
            Ok(def) => def,
            Err(error) => return QueryOutcome::Error(error),
        };
        if self.hir.definitions().kind(def) != DefKind::Enum {
            return Self::failure(TypeQueryKind::Unsupported, "only an enum has variants");
        }
        let Some(adt) = self.hir.adt(def) else {
            return Self::failure(TypeQueryKind::NotFound, "the enum is not lowered");
        };
        let variants = self.hir.ty_ctxt().adt(adt).variants;
        QueryOutcome::DefList(
            variants
                .iter()
                .map(|variant| u64::from(variant.def.index()))
                .collect(),
        )
    }

    fn def_methods(&mut self, def: u64) -> QueryOutcome {
        let def = match self.def_of(def) {
            Ok(def) => def,
            Err(error) => return QueryOutcome::Error(error),
        };
        match self.hir.definitions().kind(def) {
            DefKind::Trait => match self.hir.trait_definition(def) {
                Some(trait_def) => QueryOutcome::DefList(
                    trait_def
                        .methods
                        .iter()
                        .map(|method| u64::from(method.def.index()))
                        .collect(),
                ),
                None => Self::failure(TypeQueryKind::NotFound, "the trait is not lowered"),
            },
            DefKind::Struct | DefKind::Union | DefKind::Enum => {
                QueryOutcome::DefList(self.type_methods(def))
            }
            DefKind::Closure => Self::failure(
                TypeQueryKind::Unsupported,
                "a closure has no declared methods",
            ),
            _ => Self::failure(TypeQueryKind::Unsupported, "the definition has no methods"),
        }
    }

    fn def_type(&mut self, def: u64) -> QueryOutcome {
        let def = match self.def_of(def) {
            Ok(def) => def,
            Err(error) => return QueryOutcome::Error(error),
        };
        let Some(field) = self.field_of(def) else {
            return Self::failure(
                TypeQueryKind::Unsupported,
                "only a field has a declared type",
            );
        };
        QueryOutcome::Type(u64::from(field.ty.index()))
    }

    fn implements(&mut self, ty: u64, tokens: &[Token], span: Span) -> QueryOutcome {
        let ty = match self.type_of(ty) {
            Ok(ty) => ty,
            Err(error) => return QueryOutcome::Error(error),
        };
        if matches!(self.hir.ty_ctxt().kind(ty), TyKind::Error) {
            return Self::failure(TypeQueryKind::NotFound, "the type produced an error");
        }
        let goal = match self.pass.borrow_mut().resolve_trait(ty, tokens, span) {
            Ok(goal) => goal,
            Err(error) => return QueryOutcome::Error(Self::refusal(error)),
        };
        let env = match self.owner {
            Some(owner) => self.hir.param_env(owner),
            None if self.hir.ty_ctxt().contains_param(ty) => {
                return Self::failure(
                    TypeQueryKind::PhaseUnavailable,
                    "the type mentions a parameter whose bounds are not available here",
                );
            }
            None => ParamEnv::new(),
        };
        match seal_typeck::prove_trait(&self.hir, &env, goal) {
            TraitProof::Proven => QueryOutcome::Bool(true),
            TraitProof::Missing => QueryOutcome::Bool(false),
            TraitProof::Ambiguous => Self::failure(
                TypeQueryKind::Ambiguous,
                "more than one implementation matches the trait",
            ),
            TraitProof::Recursive => Self::failure(
                TypeQueryKind::Unsupported,
                "the implementation proof depends on itself",
            ),
        }
    }

    fn impls_of(&mut self, tokens: &[Token], span: Span) -> QueryOutcome {
        let trait_def = match self
            .pass
            .borrow_mut()
            .resolve_trait_definition(tokens, span)
        {
            Ok(trait_def) => trait_def,
            Err(error) => return QueryOutcome::Error(Self::refusal(error)),
        };
        let impls = self
            .hir
            .trait_impls()
            .into_iter()
            .filter(|implementation| implementation.trait_ref.trait_def == trait_def)
            .map(|implementation| u64::from(implementation.def.index()))
            .collect();
        QueryOutcome::DefList(impls)
    }

    fn def_visibility(&mut self, def: u64) -> u64 {
        let Ok(def) = self.def_of(def) else {
            return 0;
        };
        match self.hir.definitions().visibility(def) {
            Visibility::Private => 0,
            Visibility::Internal => 1,
            Visibility::Public => 2,
        }
    }

    fn def_span(&mut self, def: u64) -> QueryOutcome {
        match self.def_of(def) {
            Ok(def) => QueryOutcome::Span(self.hir.definitions().get(def).span),
            Err(error) => QueryOutcome::Error(error),
        }
    }

    fn def_name_span(&mut self, def: u64) -> QueryOutcome {
        match self.def_of(def) {
            Ok(def) => QueryOutcome::Span(self.hir.definitions().get(def).name_span),
            Err(error) => QueryOutcome::Error(error),
        }
    }

    fn def_has_docs(&mut self, def: u64) -> bool {
        self.def_of(def).is_ok_and(|def| {
            crate::doc_text::render(
                self.source_map,
                self.hir.definitions().get(def).doc_span,
                self.interner,
            )
            .is_some()
        })
    }

    fn def_docs(&mut self, def: u64) -> String {
        let Ok(def) = self.def_of(def) else {
            return String::new();
        };
        crate::doc_text::render(
            self.source_map,
            self.hir.definitions().get(def).doc_span,
            self.interner,
        )
        .unwrap_or_default()
    }

    fn def_attribute_count(&mut self, def: u64) -> u64 {
        let Ok(def) = self.def_of(def) else {
            return 0;
        };
        self.hir.attributes(def).len() as u64
    }

    fn resolve_definition(&mut self, tokens: &[Token], span: Span) -> QueryOutcome {
        match self.pass.borrow_mut().resolve_definition(tokens, span) {
            Ok(def) => QueryOutcome::Def(u64::from(def.index())),
            Err(error) => QueryOutcome::Error(Self::refusal(error)),
        }
    }

    fn def_declared_type(&mut self, def: u64) -> QueryOutcome {
        let def = match self.def_of(def) {
            Ok(def) => def,
            Err(error) => return QueryOutcome::Error(error),
        };
        let ctxt = self.hir.ty_ctxt();
        let ty = match self.hir.definitions().kind(def) {
            DefKind::Field => match self.field_of(def) {
                Some(field) => field.ty,
                None => {
                    return Self::failure(TypeQueryKind::NotFound, "the field is not lowered");
                }
            },
            DefKind::Function
            | DefKind::HostFunction
            | DefKind::ExternFunction
            | DefKind::TraitMethod => self
                .hir
                .declared_signature(def)
                .and_then(|signature| signature.ret)
                .unwrap_or_else(|| ctxt.unit_ty()),
            DefKind::Const | DefKind::AssocConst | DefKind::Static | DefKind::ExternStatic => {
                match self.hir.body_of(def).and_then(|body| body.ret) {
                    Some(ty) => ty,
                    None => {
                        return Self::failure(
                            TypeQueryKind::PhaseUnavailable,
                            "the value's initializer is checked after its type is available",
                        );
                    }
                }
            }
            DefKind::Struct | DefKind::Union | DefKind::Enum => {
                let Some(adt) = self.hir.adt(def) else {
                    return Self::failure(TypeQueryKind::NotFound, "the aggregate is not lowered");
                };
                let args: Vec<GenericArg> = self
                    .hir
                    .generics(def)
                    .map(|generics| {
                        generics
                            .params
                            .iter()
                            .map(|param| match param.kind {
                                GenericParamKind::Type(param) => {
                                    GenericArg::Type(ctxt.param_ty(param))
                                }
                                GenericParamKind::Const { param, .. } => {
                                    GenericArg::Const(ConstArg::Param(param))
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ctxt.adt_ty_with(adt, ctxt.generic_substs(&args))
            }
            _ => {
                return Self::failure(
                    TypeQueryKind::Unsupported,
                    "the definition has no single declared type",
                );
            }
        };
        QueryOutcome::Type(u64::from(ty.index()))
    }

    fn type_is_copy(&mut self, ty: u64) -> QueryOutcome {
        let ty = match self.type_of(ty) {
            Ok(ty) => ty,
            Err(error) => return QueryOutcome::Error(error),
        };
        let env = match self.type_env(ty) {
            Ok(env) => env,
            Err(error) => return QueryOutcome::Error(error),
        };
        QueryOutcome::Bool(self.hir.ty_ctxt().is_copy_with(ty, &env))
    }

    fn type_needs_drop(&mut self, ty: u64) -> QueryOutcome {
        let ty = match self.type_of(ty) {
            Ok(ty) => ty,
            Err(error) => return QueryOutcome::Error(error),
        };
        let env = match self.type_env(ty) {
            Ok(env) => env,
            Err(error) => return QueryOutcome::Error(error),
        };
        QueryOutcome::Bool(self.hir.ty_ctxt().needs_drop_with(ty, &env))
    }

    fn type_is_sized(&mut self, ty: u64) -> QueryOutcome {
        let ty = match self.type_of(ty) {
            Ok(ty) => ty,
            Err(error) => return QueryOutcome::Error(error),
        };
        QueryOutcome::Bool(self.hir.ty_ctxt().is_sized(ty))
    }

    fn const_value(&mut self, def: u64) -> QueryOutcome {
        let def = match self.def_of(def) {
            Ok(def) => def,
            Err(error) => return QueryOutcome::Error(error),
        };
        match self.pass.borrow_mut().const_value(def) {
            Ok(HirConstValue::Unit) => QueryOutcome::Const(seal_supermacro::ConstValue::Unit),
            Ok(HirConstValue::Bool(value)) => {
                QueryOutcome::Const(seal_supermacro::ConstValue::Bool(value))
            }
            Ok(HirConstValue::Char(value)) => {
                QueryOutcome::Const(seal_supermacro::ConstValue::Char(value))
            }
            Ok(HirConstValue::Int(value)) => {
                QueryOutcome::Const(seal_supermacro::ConstValue::Int(value))
            }
            Ok(HirConstValue::Uint(value)) => {
                QueryOutcome::Const(seal_supermacro::ConstValue::Uint(value))
            }
            Ok(HirConstValue::Float(value)) => {
                QueryOutcome::Const(seal_supermacro::ConstValue::Float(value))
            }
            Ok(HirConstValue::Str(value)) => {
                QueryOutcome::Const(seal_supermacro::ConstValue::Str(value))
            }
            Err(error) if error.kind == TypeQueryKind::PhaseUnavailable => {
                match self.evaluated_const(def) {
                    Some(value) => QueryOutcome::Const(value),
                    None => QueryOutcome::Error(Self::refusal(error)),
                }
            }
            Err(error) => QueryOutcome::Error(Self::refusal(error)),
        }
    }

    fn expression_type(&mut self, tokens: &[Token], span: Span) -> QueryOutcome {
        match self.pass.borrow_mut().expression_type(tokens, span) {
            Ok(ty) => QueryOutcome::Type(u64::from(ty.index())),
            Err(error) => QueryOutcome::Error(Self::refusal(error)),
        }
    }

    fn config_get(&mut self, key: &str) -> QueryOutcome {
        self.policy.record_read(format!("config:{key}"));
        match self.policy.config(key) {
            Some(value) => QueryOutcome::Config(value),
            None => QueryOutcome::Error(QueryError {
                kind: TypeQueryKind::NotFound.tag(),
                message: format!("the configuration key `{key}` is not declared"),
                span: Span::default(),
            }),
        }
    }

    fn config_keys(&mut self) -> QueryOutcome {
        self.policy.record_read("config:*".to_owned());
        QueryOutcome::Config(ConfigValue::List(
            self.policy
                .config_keys()
                .into_iter()
                .map(ConfigValue::Text)
                .collect(),
        ))
    }

    fn env_get(&mut self, name: &str) -> QueryOutcome {
        self.policy.record_read(format!("env:{name}"));
        match self.policy.env(name) {
            Some(value) => QueryOutcome::Text(value),
            None => QueryOutcome::Error(QueryError {
                kind: TypeQueryKind::NotFound.tag(),
                message: format!("the environment name `{name}` is not declared"),
                span: Span::default(),
            }),
        }
    }

    fn source_read(&mut self, path: &str) -> QueryOutcome {
        self.policy.record_read(format!("source:{path}"));
        let requested = std::path::Path::new(path);
        if requested.is_absolute() {
            return QueryOutcome::Error(QueryError {
                kind: TypeQueryKind::InvalidTarget.tag(),
                message: "a source read names a path relative to the package".to_owned(),
                span: Span::default(),
            });
        }
        let Ok(canonical) = self.policy.root().join(requested).canonicalize() else {
            return QueryOutcome::Error(QueryError {
                kind: TypeQueryKind::NotFound.tag(),
                message: format!("the source file `{path}` does not exist"),
                span: Span::default(),
            });
        };
        if !canonical.starts_with(self.policy.root()) {
            return QueryOutcome::Error(QueryError {
                kind: TypeQueryKind::InvalidTarget.tag(),
                message: "the source path leaves the package".to_owned(),
                span: Span::default(),
            });
        }
        let Some(file) = self.source_map.files().into_iter().find(|(_, file)| {
            file.name()
                .as_real_path()
                .and_then(|path| path.canonicalize().ok())
                .is_some_and(|path| path == canonical)
        }) else {
            return QueryOutcome::Error(QueryError {
                kind: TypeQueryKind::NotFound.tag(),
                message: format!("the source file `{path}` is not in this build"),
                span: Span::default(),
            });
        };
        QueryOutcome::Text(file.1.text().to_owned())
    }

    fn module_items(&mut self, tokens: &[Token], span: Span) -> QueryOutcome {
        match self.pass.borrow_mut().module_items(tokens, span) {
            Ok(items) => QueryOutcome::DefList(
                items
                    .into_iter()
                    .map(|def| u64::from(def.index()))
                    .collect(),
            ),
            Err(error) => QueryOutcome::Error(Self::refusal(error)),
        }
    }
}

impl TypeHost<'_> {
    /// Evaluates a constant whose initializer is not a literal.
    ///
    /// Only the bodies a constant can reach are checked: its own initializer,
    /// other value initializers, and `const func`s. The rest of the program is
    /// deliberately left alone, because asking for a constant's value happens
    /// during expansion too, and the body that asked still carries the
    /// invocation whose tokens do not exist yet; checking it would report that
    /// pending invocation instead of answering the question.
    fn evaluated_const(&self, def: DefId) -> Option<seal_supermacro::ConstValue> {
        let dcx = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::new(SourceMap::new()));
        let mut results =
            seal_typeck::check_declarations(&self.hir, &dcx, self.interner, self.pointer_width);
        if dcx.error_count() > 0 {
            return None;
        }
        let bodies: Vec<BodyId> = self
            .hir
            .bodies()
            .iter_enumerated()
            .filter(|(_, body)| match body.kind {
                // An initializer can read another initializer and a
                // `const func`, and nothing else.
                BodyKind::Const | BodyKind::ConstExpr | BodyKind::Static { .. } => true,
                BodyKind::Function => body.is_const,
                BodyKind::Closure => false,
            })
            .map(|(index, _)| index)
            .collect();
        for body_id in &bodies {
            let checked = seal_typeck::check_body(
                &self.hir,
                &dcx,
                self.interner,
                self.pointer_width,
                &results,
                *body_id,
            );
            results.merge(checked);
        }
        if dcx.error_count() > 0 {
            return None;
        }
        let mut mir = seal_mir::Mir::new();
        for body_id in &bodies {
            let body = self.hir.body(*body_id);
            mir.push_body(seal_mir::lower_body(&self.hir, &results, body));
        }
        let program = seal_const_eval::evaluate_def(
            &self.hir,
            &mir,
            &dcx,
            self.interner,
            self.pointer_width,
            def,
        );
        let value = program.value(def)?;
        self.constant_value(value)
    }

    /// Maps one evaluated interpreter value onto the boundary value.
    ///
    /// A value with an aggregate or a reference has no scalar spelling in the
    /// macro surface, so it is not guessed into one.
    fn constant_value(&self, value: &InterpConstValue) -> Option<seal_supermacro::ConstValue> {
        match value {
            InterpConstValue::Unit => Some(seal_supermacro::ConstValue::Unit),
            InterpConstValue::Bool(value) => Some(seal_supermacro::ConstValue::Bool(*value)),
            InterpConstValue::Char(value) => Some(seal_supermacro::ConstValue::Char(*value)),
            InterpConstValue::Int { bits, ty } => match self.hir.ty_ctxt().kind(*ty) {
                TyKind::Int(int) => Some(seal_supermacro::ConstValue::Int(Self::signed(
                    *bits,
                    int,
                    self.pointer_width,
                ))),
                TyKind::Uint(_) => Some(seal_supermacro::ConstValue::Uint(*bits)),
                _ => None,
            },
            InterpConstValue::Float { bits, ty } => match self.hir.ty_ctxt().kind(*ty) {
                TyKind::Float(FloatTy::F32) => Some(seal_supermacro::ConstValue::Float(f64::from(
                    f32::from_bits(*bits as u32),
                ))),
                TyKind::Float(FloatTy::F64) => {
                    Some(seal_supermacro::ConstValue::Float(f64::from_bits(*bits)))
                }
                _ => None,
            },
            InterpConstValue::Str { value, .. } => Some(seal_supermacro::ConstValue::Str(
                self.interner.resolve(*value).to_owned(),
            )),
            _ => None,
        }
    }

    /// Sign-extends the low bits of a signed integer to `i128`.
    fn signed(bits: u128, int: IntTy, pointer_width: u8) -> i128 {
        let width = match int {
            IntTy::I8 => 8,
            IntTy::I16 => 16,
            IntTy::I32 => 32,
            IntTy::I64 => 64,
            IntTy::I128 => 128,
            IntTy::Isize => u16::from(pointer_width),
        };
        let shift = 128 - width;
        ((bits << shift) as i128) >> shift
    }

    /// Returns the environment a trait question about `ty` uses.
    ///
    /// A type that mentions a parameter needs the enclosing item's bounds. A
    /// query with no enclosing item cannot supply them, and the answer is a
    /// phase refusal instead of an environment that does not describe the type.
    fn type_env(&self, ty: TyId) -> Result<ParamEnv, QueryError> {
        match self.owner {
            Some(owner) => Ok(self.hir.param_env(owner)),
            None if self.hir.ty_ctxt().contains_param(ty) => Err(QueryError {
                kind: TypeQueryKind::PhaseUnavailable.tag(),
                message: "the type mentions a parameter whose bounds are not available here"
                    .to_owned(),
                span: Span::default(),
            }),
            None => Ok(ParamEnv::new()),
        }
    }
}

/// Maps a definition kind onto the stable tag the standard library exposes.
///
/// Most kinds have a tag of their own; the ones that differ only in where they
/// are declared share the tag of the declaration a macro would call them:
/// an associated constant is a constant, and a trait or extern function is a
/// function. A kind with no member question still has an identity, which is what
/// `Other` is for.
fn kind_tag(kind: DefKind) -> u64 {
    match kind {
        DefKind::Struct => 1,
        DefKind::Enum => 2,
        DefKind::Union => 3,
        DefKind::Function
        | DefKind::HostFunction
        | DefKind::ExternFunction
        | DefKind::TraitMethod => 4,
        DefKind::Trait => 5,
        DefKind::Impl => 6,
        DefKind::Const | DefKind::AssocConst | DefKind::ConstExpr => 7,
        DefKind::Static | DefKind::ExternStatic => 8,
        DefKind::TypeAlias | DefKind::AssocType => 9,
        DefKind::Field => 10,
        DefKind::Variant => 11,
        DefKind::OpaqueType => 12,
        DefKind::Closure => 13,
        DefKind::Macro
        | DefKind::GenericParam
        | DefKind::Param
        | DefKind::Binding
        | DefKind::Capture => 14,
    }
}

/// Maps a layout failure onto the stable refusal kinds.
///
/// A type whose size depends on an unresolved parameter or projection is not
/// invalid: the layout exists once the parameter is instantiated, which is a
/// phase this query cannot wait for. Every other failure is a property of the
/// type itself.
fn layout_kind(error: &LayoutError) -> u64 {
    let kind = match error {
        LayoutError::Unknown(_)
        | LayoutError::Parameter(_)
        | LayoutError::Projection(_)
        | LayoutError::Dependent(_)
        | LayoutError::DependentConst(_) => TypeQueryKind::PhaseUnavailable,
        LayoutError::Recursive(_)
        | LayoutError::Unsized(_)
        | LayoutError::TooLarge(_)
        | LayoutError::TooManyVariants(_) => TypeQueryKind::InvalidTarget,
        LayoutError::UnsizedFieldOffset(_, _)
        | LayoutError::UnknownField(_, _)
        | LayoutError::NotAStruct(_)
        | LayoutError::NotAnEnum(_)
        | LayoutError::NotATuple(_)
        | LayoutError::UnknownTupleField(_, _)
        | LayoutError::InvalidOffsetPath(_) => TypeQueryKind::Unsupported,
    };
    kind.tag()
}
