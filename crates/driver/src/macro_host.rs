//! Compiling macro definitions for the front end.
//!
//! [`MacroHost`] is implemented here because this is the lowest layer that owns
//! the type checker and MIR lowering. The front end hands over one lowered body
//! at a time; this module type-checks it against the package's declarations,
//! lowers it to MIR, and stores the result as a [`MacroDef`].
//!
//! Each definition is its own query. The key is stable (unit and definition
//! handle), and the input is the package's declaration fingerprint mixed with the
//! body's HIR structure, so a definition is recompiled exactly when the source
//! that produced it changed: an unchanged definition keeps its compiled value
//! across checks, and a change elsewhere does not recompile it.
//!
//! The declarations table is built once per package, before the first definition,
//! because every definition is checked against the same package.

use std::sync::Arc;

use seal_attributes::{MacroForm, SupermacroSpec};
use seal_def::DefId;
use seal_diagnostics::DiagCtxt;
use seal_hash::{Fingerprint, StableHasher, stable_hash_of};
use seal_hir::{BodyId, ExpansionRequest, Hir, MacroDefinition, MacroHost};
use seal_query::{InputKind, QueryKey, QueryKind, QueryOutput};
use seal_session::Session;
use seal_supermacro::{
    BudgetLimits, Capability, ChainBudget, Form, MacroDef, MacroDefId, MacroTable, Mode,
};
use seal_typeck::TypeckResults;

use crate::body_cache;
use crate::query_cache::{self, Cached};

/// The host that compiles one package's macro definitions.
pub(crate) struct DefinitionHost<'a> {
    session: &'a Session,
    unit_key: &'a str,
    /// The package's checked declarations, built on the first definition.
    declarations: Option<Arc<TypeckResults>>,
    /// The declaration fingerprint, the identity of `declarations`.
    declarations_fingerprint: Fingerprint,
    /// Every definition that compiled.
    table: MacroTable,
    /// The bodies of those definitions, keyed by owner, built on the first
    /// invocation.
    ///
    /// A run looks its body up by owner, so the definitions are compiled into one
    /// table rather than one per call.
    bodies: Option<seal_mir::Mir>,
    /// The chain's allowance, shared by every invocation this package expands.
    ///
    /// One budget per chain is what makes nesting cost what it should: a macro
    /// that calls another spends from the same allowance, and the depth the chain
    /// reaches is the depth of the whole expansion.
    budget: ChainBudget,
}

impl<'a> DefinitionHost<'a> {
    /// Creates the host for one package lowering.
    pub(crate) fn new(session: &'a Session, unit_key: &'a str) -> Self {
        Self {
            session,
            unit_key,
            declarations: None,
            declarations_fingerprint: Fingerprint::default(),
            table: MacroTable::new(),
            bodies: None,
            budget: ChainBudget::new(BudgetLimits::default()),
        }
    }

    /// Returns the definitions that compiled.
    pub(crate) fn into_table(self) -> MacroTable {
        self.table
    }

    /// Type-checks the package's declarations once.
    fn declarations(&mut self, hir: &Hir, dcx: &DiagCtxt) -> Arc<TypeckResults> {
        if let Some(declarations) = &self.declarations {
            return Arc::clone(declarations);
        }
        let results = seal_typeck::check_declarations(
            hir,
            dcx,
            self.session.interner(),
            self.session.target().pointer_width(),
        );
        self.declarations_fingerprint = seal_typeck::declarations_fingerprint(&results);
        let results = Arc::new(results);
        self.declarations = Some(Arc::clone(&results));
        results
    }
}

impl MacroHost for DefinitionHost<'_> {
    fn compile_definition(&mut self, request: MacroDefinition<'_>) -> bool {
        let session = self.session;
        let structure = body_cache::body_structure(request.hir, request.body);
        let (declarations, diagnostics) =
            query_cache::with_diagnostics(session, |dcx| self.declarations(request.hir, dcx));
        session.diag().replay(&diagnostics);

        let fingerprint_input = stable_hash_of(&(
            structure,
            self.declarations_fingerprint,
            request.spec.form.name(),
            request.spec.api,
        ));
        let Ok(input) = session.queries().set_input(
            InputKind::Source,
            format!("macro-def:{}:{}", self.unit_key, request.id.index()),
            fingerprint_input.as_u128().to_be_bytes(),
        ) else {
            return false;
        };
        let Ok(input_dependency) = session.queries().input_dependency(input) else {
            return false;
        };
        let key = QueryKey::new(
            QueryKind::MacroDef,
            format!("macro-def:{}:{}", self.unit_key, request.id.index()),
        );
        let hir = request.hir;
        let body = request.body;
        let owner = request.owner;
        let spec = request.spec.clone();
        let output = session.queries().query(key, [input_dependency], || {
            let (definition, diagnostics) = query_cache::with_diagnostics(session, |dcx| {
                compile_definition(session, dcx, hir, &declarations, owner, body, &spec)
            });
            Ok(QueryOutput::new(
                Cached::new(definition, diagnostics),
                fingerprint_input,
            ))
        });
        let Ok(output) = output else {
            return false;
        };
        query_cache::replay(session, output.value());
        let Some(definition) = output.value().value.clone() else {
            return false;
        };
        self.table
            .insert(MacroDefId::new(request.id.index()), definition);
        true
    }

    fn expand(&mut self, request: ExpansionRequest<'_>) -> Option<Vec<seal_lexer::Token>> {
        let id = MacroDefId::new(request.id.index());
        let session = self.session;
        let DefinitionHost {
            table,
            bodies,
            budget,
            ..
        } = self;
        let definition = table.get(id)?;
        let mir = bodies.get_or_insert_with(|| {
            let mut mir = seal_mir::Mir::new();
            for (_, definition) in table.iter() {
                mir.push_body(definition.body.clone());
            }
            mir
        });
        crate::expansion::run(session, request.hir, mir, definition, &request, budget)
    }
}

/// Type-checks and lowers one definition, then describes it.
///
/// The steps are the compiler's own: the body is checked against the package's
/// declarations, lowered to MIR against the checked body, and described by what
/// its declaration promised. Nothing here is specific to an invocation, so a
/// definition is compiled by exactly the code path a user body takes.
fn compile_definition(
    session: &Session,
    dcx: &DiagCtxt,
    hir: &Hir,
    declarations: &TypeckResults,
    owner: DefId,
    body: BodyId,
    spec: &SupermacroSpec,
) -> Option<MacroDef> {
    let errors_before = dcx.error_count();
    let typeck = seal_typeck::check_body(
        hir,
        dcx,
        session.interner(),
        session.target().pointer_width(),
        declarations,
        body,
    );
    // A body that did not check has no complete instantiation record, and its
    // MIR is only ever executed: there is nothing to compile, and the emitted
    // diagnostic is the report.
    if dcx.error_count() > errors_before {
        return None;
    }
    let mir =
        seal_mir::lower_body_with_declarations(hir, &typeck, declarations, &hir.bodies()[body]);
    // The contract pass validated the return type, so a definition with no mode
    // is one it already rejected; there is nothing to compile and the definition's
    // diagnostic is the report.
    let mode = hir
        .supermacro_mode(owner)
        .map(|mode| session.interner().resolve(mode).to_owned())
        .and_then(|mode| Mode::from_name(&mode))?;
    let name = session
        .interner()
        .resolve(hir.definitions().name(owner))
        .to_owned();
    let form = match spec.form {
        MacroForm::Bang => Form::Bang,
        MacroForm::Attribute => Form::Attribute,
        MacroForm::Derive => Form::Derive,
    };
    let mut capabilities: Vec<Capability> = Vec::with_capacity(spec.capabilities.len());
    for capability in &spec.capabilities {
        let Some(capability) = Capability::from_name(capability.name()) else {
            continue;
        };
        if !capabilities.contains(&capability) {
            capabilities.push(capability);
        }
    }
    let api = spec.api.unwrap_or(1);
    let fingerprint = definition_fingerprint(&name, form, mode, &capabilities, api, &mir);
    Some(MacroDef {
        name,
        form,
        mode,
        capabilities,
        api,
        fingerprint,
        body: mir,
    })
}

/// Hashes everything that makes two compilations of a definition the same macro.
///
/// The body is hashed through its lowered form, so a comment, or an edit that
/// leaves the MIR unchanged, keeps the fingerprint: the definition still expands
/// to the same tokens.
fn definition_fingerprint(
    name: &str,
    form: Form,
    mode: Mode,
    capabilities: &[Capability],
    api: u32,
    body: &seal_mir::Body,
) -> Fingerprint {
    let mut hasher = StableHasher::new();
    hasher.write_str(name);
    hasher.write_str(form.name());
    hasher.write_str(mode.name());
    for capability in capabilities {
        hasher.write_str(capability.name());
    }
    hasher.write_u32(api);
    hasher.write_str(&without_spans(&format!("{body:?}")));
    hasher.finish()
}

/// Renders `debug` without the source ranges it carries.
///
/// A definition's identity is the macro it produces, not where it was written:
/// adding a comment inside the body moves every span after it, and the macro is
/// the same macro. Spans render as `lo..hi`, so blanking those ranges is the
/// whole normalization; every other field of the rendering still distinguishes
/// two definitions that differ in behaviour.
fn without_spans(debug: &str) -> String {
    let bytes = debug.as_bytes();
    let mut text = String::with_capacity(debug.len());
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            text.push(bytes[index] as char);
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        let digits_end = index;
        if bytes.get(index) == Some(&b'.')
            && bytes.get(index + 1) == Some(&b'.')
            && bytes.get(index + 2).is_some_and(u8::is_ascii_digit)
        {
            index += 2;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            text.push_str("..");
            continue;
        }
        text.push_str(&debug[start..digits_end]);
    }
    text
}
