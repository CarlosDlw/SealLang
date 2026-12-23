//! Query-backed frontend phases.
//!
//! Lexing and parsing are pure functions of the source text and target options.
//! Lowering is pure after parsing and target selection. Routing them through
//! [`seal_query::QueryDb`] gives the session a single place to validate content
//! fingerprints and to record whether a phase ran or was reused.
//!
//! Lowering a body is not part of this module: HIR lowering keeps the complete
//! body arena for its unit. The queries here return a whole HIR value, but its
//! fingerprint covers declarations only. A body edit recomputes the HIR value
//! (and therefore visible spans and IDs) while backdating the query, so body
//! queries that do not read the edited span stay valid.
//!
//! Diagnostics travel with each cached value. A query failure is a compiler
//! bug, not a user diagnostic, and is reported as an ICE.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use seal_ast::Ast;
use seal_hash::{Fingerprint, StableHasher, stable_hash_of};
use seal_hir::{BodyKind, Hir, PackagePlan};
use seal_lexer::Lexed;
use seal_query::{Dependency, InputKind, QueryError, QueryKey, QueryKind, QueryOutput};
use seal_session::Session;
use seal_span::{FileId, SourceFile};

use crate::macro_host::DefinitionHost;
use crate::query_cache::{self, Cached};

/// A lowered HIR value and the dependency stamp that names it.
pub(crate) struct Lowered {
    /// The shared HIR value.
    pub(crate) hir: Arc<Mutex<Hir>>,
    /// The query stamp for use as a dependency of later phases.
    pub(crate) dependency: Dependency,
    /// The macro definitions this package compiled.
    ///
    /// The definitions are not part of the tree: the tree keeps their handles,
    /// and the values live here because they carry MIR, which no front-end
    /// consumer reads.
    pub(crate) macro_defs: Arc<seal_supermacro::MacroTable>,
}

/// A source file's stable key inside one session.
///
/// The file index distinguishes two package instances that load the same path
/// as separate compilation units. It is not a filesystem identity and is never
/// used as an invalidation timestamp.
fn source_key(file_id: FileId, file: &SourceFile) -> String {
    format!("{}#{}", file.name(), file_id.index())
}

pub(crate) fn input_dependency(
    session: &Session,
    file_id: FileId,
    file: &SourceFile,
) -> Result<(String, Dependency), QueryError> {
    let key = source_key(file_id, file);
    let input =
        session
            .queries()
            .set_input(InputKind::Source, key.clone(), file.text().as_bytes())?;
    let dependency = session.queries().input_dependency(input)?;
    Ok((key, dependency))
}

fn tokens_key(source: &str) -> QueryKey {
    QueryKey::new(QueryKind::Tokens, source)
}

fn ast_key(source: &str) -> QueryKey {
    QueryKey::new(QueryKind::Ast, source)
}

/// Returns the dependency stamp of a parsed file.
pub(crate) fn ast_dependency(
    session: &Session,
    file_id: FileId,
    file: &SourceFile,
) -> Result<Dependency, QueryError> {
    let source = source_key(file_id, file);
    session.queries().query_dependency(&ast_key(&source))
}

/// Lexes `file` through the session query database.
pub(crate) fn lex(session: &Session, file_id: FileId, file: &SourceFile) -> Option<Arc<Lexed>> {
    let (source, input) = match input_dependency(session, file_id, file) {
        Ok(value) => value,
        Err(error) => {
            report(session, &error, "lex");
            return None;
        }
    };
    let fingerprint = file.content_hash();
    let output = session.queries().query_with_retained(
        tokens_key(&source),
        [input],
        |cached: &Cached<Arc<Lexed>>| crate::memory::lexed_bytes(cached.value.as_ref()),
        || {
            let (lexed, diagnostics) = query_cache::with_diagnostics(session, |dcx| {
                seal_lexer::lex(file, dcx, session.interner())
            });
            Ok(QueryOutput::new(
                Cached::new(Arc::new(lexed), diagnostics),
                fingerprint,
            ))
        },
    );
    match output {
        Ok(output) => {
            query_cache::replay(session, output.value());
            Some(Arc::clone(&output.value().value))
        }
        Err(error) => {
            report(session, &error, "lex");
            None
        }
    }
}

/// Parses a lexed file through the session query database.
pub(crate) fn parse(
    session: &Session,
    file_id: FileId,
    file: &SourceFile,
    tokens: &Lexed,
) -> Option<Arc<Ast>> {
    let (source, input) = match input_dependency(session, file_id, file) {
        Ok(value) => value,
        Err(error) => {
            report(session, &error, "parse");
            return None;
        }
    };
    let token_query = match session.queries().query_dependency(&tokens_key(&source)) {
        Ok(dependency) => dependency,
        Err(error) => {
            report(session, &error, "parse");
            return None;
        }
    };
    let fingerprint = file.content_hash();
    let source_bytes = file.text().len();
    let output = session.queries().query_with_retained(
        ast_key(&source),
        [input, token_query],
        |_: &Cached<Arc<Ast>>| crate::memory::ast_bytes(source_bytes),
        || {
            let (ast, diagnostics) = query_cache::with_diagnostics(session, |dcx| {
                seal_parser::parse(tokens, dcx, session.interner())
            });
            Ok(QueryOutput::new(
                Cached::new(Arc::new(ast), diagnostics),
                fingerprint,
            ))
        },
    );
    match output {
        Ok(output) => {
            query_cache::replay(session, output.value());
            Some(Arc::clone(&output.value().value))
        }
        Err(error) => {
            report(session, &error, "parse");
            None
        }
    }
}

/// Lowers a complete package through the session query database.
///
/// `timings` is the build's macro measurement sink. A package that the query
/// database answers from its memo never builds a [`DefinitionHost`], so it also
/// compiles no definition: the report of a warm build says zero definition time
/// because there was none, not because the measurement was skipped.
pub(crate) fn lower_package(
    session: &Session,
    unit_key: &str,
    plan: &PackagePlan,
    loaded: &[(FileId, Ast)],
    dependencies: impl IntoIterator<Item = Dependency>,
    timings: &crate::timings::MacroTimings,
) -> Option<Lowered> {
    let name = format!(
        "hir-package:{}:{:032x}:{unit_key}",
        session.target().triple(),
        session.options().target_fingerprint().as_u128()
    );
    let lowered = query_hir(session, &name, dependencies, || {
        let ty_ctxt = session.take_type_arena(unit_key);
        let mut host = DefinitionHost::new(session, unit_key, timings);
        let (hir, diagnostics) = query_cache::with_diagnostics(session, |dcx| {
            let headers = seal_hir::lower_package_headers_in_arena(
                plan,
                loaded,
                dcx,
                session.interner(),
                ty_ctxt,
            );
            headers.finish_with(&mut host)
        });
        (hir, host.into_table(), diagnostics)
    })?;
    // Diagnostics can stop compilation before the phase runner installs its own
    // snapshot. Store the arena produced by lowering so a cached body from this
    // HIR never outlives the IDs it refers to.
    session.store_type_arena(
        unit_key,
        lowered
            .hir
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ty_ctxt(),
    );
    Some(lowered)
}

fn query_hir<F>(
    session: &Session,
    name: &str,
    dependencies: impl IntoIterator<Item = Dependency>,
    compute: F,
) -> Option<Lowered>
where
    F: FnOnce() -> (
        Hir,
        seal_supermacro::MacroTable,
        Vec<seal_diagnostics::Diagnostic>,
    ),
{
    let key = QueryKey::new(QueryKind::ModuleItems, name);
    let output = session.queries().query_with_retained(
        key.clone(),
        dependencies,
        |cached: &Cached<(Arc<Mutex<Hir>>, Arc<seal_supermacro::MacroTable>)>| {
            let hir = cached
                .value
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::memory::hir_bytes(&hir)
        },
        || {
            let (hir, macro_defs, diagnostics) = compute();
            // The package's identity is its declarations plus the macros they compile
            // to: editing a macro body changes what its callers expand to, and a
            // comment inside one changes neither.
            let fingerprint = stable_hash_of(&(
                declaration_source_fingerprint(session, &hir),
                macro_definition_fingerprints(&macro_defs),
                expansion_query_fingerprints(&hir),
                session.target().pointer_width(),
                session.options().target_fingerprint(),
            ));
            Ok(QueryOutput::new(
                Cached::new(
                    (Arc::new(Mutex::new(hir)), Arc::new(macro_defs)),
                    diagnostics,
                ),
                fingerprint,
            ))
        },
    );
    match output {
        Ok(output) => {
            query_cache::replay(session, output.value());
            let dependency = match session.queries().query_dependency(&key) {
                Ok(dependency) => dependency,
                Err(error) => {
                    report(session, &error, "hir");
                    return None;
                }
            };
            let (hir, macro_defs) = &output.value().value;
            Some(Lowered {
                hir: Arc::clone(hir),
                dependency,
                macro_defs: Arc::clone(macro_defs),
            })
        }
        Err(error) => {
            report(session, &error, "hir");
            None
        }
    }
}

/// Returns a stable cache identity for one lowered package plan.
///
/// The frontend query cache is keyed by the target and this identity, so every
/// plan fact that can change the lowered tree, its diagnostics, or its type
/// facts must participate: package names, editions, instances, files, exposed
/// API, dependency edges, prelude source, standard-library flag, harness label,
/// and the full `cfg` environment (including `cfg(test)`, `cfg(bench)`, features, and
/// declared environment values). Two targets of one project can share package
/// names, entry, and source paths while differing only in configuration; they
/// must never share a cached HIR or body.
///
/// File names, not file ids, enter the identity: a persistent session assigns
/// a new id when a file's content changes, and the content itself is already a
/// query dependency, so the key stays stable across edits to the same file.
pub(crate) fn package_plan_key(session: &Session, plan: &PackagePlan) -> Fingerprint {
    let mut hasher = StableHasher::new();
    hasher.write_usize(plan.packages.len());
    hasher.write_u32(plan.primary.index());
    for package in &plan.packages {
        hasher.write_str(session.interner().resolve(package.name));
        hasher.write_u16(package.edition.year());
        hasher.write_u32(package.instance.index());
        match package.harness {
            Some(label) => {
                hasher.write_u8(1);
                hasher.write_str(session.interner().resolve(label));
            }
            None => hasher.write_u8(0),
        }
        hasher.write_usize(package.files.len());
        for file in &package.files {
            let name = session
                .source_map()
                .file(file.file)
                .map(|source| source.name().to_string())
                .unwrap_or_default();
            hasher.write_str(&name);
            hasher.write_u8(u8::from(file.primary));
        }
        hasher.write_usize(package.exposed.len());
        for module in &package.exposed {
            hash_module_path(&mut hasher, session, module);
        }
        hasher.write_usize(package.dependencies.len());
        for dependency in &package.dependencies {
            hasher.write_str(session.interner().resolve(dependency.alias));
            hasher.write_u32(dependency.package.index());
        }
        let cfg = &package.cfg;
        hasher.write_usize(cfg.features.len());
        for feature in &cfg.features {
            hasher.write_str(feature);
        }
        hasher.write_str(&cfg.target_os);
        hasher.write_str(&cfg.target_arch);
        hasher.write_str(&cfg.target_env);
        hasher.write_u8(cfg.pointer_width);
        hasher.write_u8(u8::from(cfg.debug_assertions));
        hasher.write_u8(u8::from(cfg.test));
        hasher.write_u8(u8::from(cfg.bench));
        hasher.write_usize(cfg.env.len());
        for (name, value) in &cfg.env {
            hasher.write_str(name);
            hasher.write_str(value);
        }
        match &package.prelude {
            Some(prelude) => {
                hasher.write_u8(1);
                hasher.write_u32(prelude.package.index());
                hash_module_path(&mut hasher, session, &prelude.module);
            }
            None => hasher.write_u8(0),
        }
        hasher.write_u8(u8::from(package.stdlib));
    }
    hasher.finish()
}

/// Feeds one module path into `hasher` with resolved segment names.
fn hash_module_path(hasher: &mut StableHasher, session: &Session, path: &seal_hir::ModulePath) {
    hasher.write_usize(path.segments().len());
    for segment in path.segments() {
        hasher.write_str(session.interner().resolve(*segment));
    }
}

/// Returns a fingerprint of every compiled macro definition.
///
/// The definitions are ordered by handle, so two runs that compiled the same
/// macros hash the same bytes. A definition that did not compile contributes
/// nothing, which is honest: it has no expansion for a caller to observe.
fn macro_definition_fingerprints(definitions: &seal_supermacro::MacroTable) -> Fingerprint {
    let mut hasher = StableHasher::new();
    hasher.write_usize(definitions.len());
    for (id, definition) in definitions.iter() {
        hasher.write_u32(id.index());
        hasher.write_u128(definition.fingerprint.as_u128());
    }
    hasher.finish()
}

/// Returns a fingerprint of the semantic answers every expansion observed.
///
/// An expansion is a pure function of its input and of what the compiler told
/// it. The output and arguments already enter the record; this value adds the
/// questions, so an answer that changes without changing the emitted tokens — a
/// layout, a trait proof, a field list — still invalidates the package's cached
/// expansion.
fn expansion_query_fingerprints(hir: &Hir) -> Fingerprint {
    let mut hasher = StableHasher::new();
    hasher.write_usize(hir.supermacro_expansions().len());
    for expansion in hir.supermacro_expansions() {
        hasher.write_u128(expansion.query_fingerprint.as_u128());
    }
    hasher.finish()
}

/// Returns a fingerprint of every declaration in `hir`, excluding executable
/// body text.
///
/// Function, closure, and static initializer bodies are removed from each
/// source file before hashing. Constant initializers and anonymous type-level
/// const expressions stay in the text because their values are part of the
/// declarations: a changed array length or const generic argument must
/// invalidate anything that depended on the old declaration value. The
/// remaining text includes signatures, generic bounds, ADT fields, impl and
/// trait headers, module declarations, and constant expressions. A function or
/// static body edit therefore changes the HIR value and its body spans but not
/// this fingerprint.
pub(crate) fn declaration_source_fingerprint(session: &Session, hir: &Hir) -> Fingerprint {
    let mut ranges: Vec<(FileId, Range<u32>)> = Vec::new();
    // Executable bodies are stripped from the text. A macro body is still a
    // declaration for invalidation (finding F3, PD4), but the part of it that
    // matters is the macro it compiles to, which
    // [`macro_definition_fingerprints`] hashes: a comment inside the body
    // changes the text and nothing else, so it must not reach the callers.
    // Const and ConstExpr bodies are deliberately retained: their text is the
    // declaration's evaluated or type-checked value.
    for body in hir.bodies() {
        if matches!(body.kind, BodyKind::Const | BodyKind::ConstExpr) {
            continue;
        }
        let span = body.block(body.root).span;
        let Some(snippet) = session.source_map().snippet(span) else {
            continue;
        };
        if let Some(file) = session.source_map().file_of(span) {
            ranges.push((file, snippet.range()));
        }
    }
    ranges.sort_by_key(|(file, range)| (*file, range.start));

    // A persistent session keeps previous generations of an edited file so old
    // spans stay valid. Only files this HIR actually references are part of its
    // fingerprint; hashing every file in the map would make each edit change
    // the declaration fingerprint through the stale generation alone.
    let mut files = hir.source_files();
    // File identifiers depend on load order, and the standard library is loaded
    // before the user sources on some paths. Sorting by the stable display name
    // keeps the declaration fingerprint identical across equivalent runs.
    files.sort_by_key(|file_id| {
        session
            .source_map()
            .display_name(*file_id)
            .unwrap_or_default()
    });
    let mut hasher = StableHasher::new();
    hasher.write_usize(files.len());
    for file_id in files {
        let Some(file) = session.source_map().file(file_id) else {
            continue;
        };
        let mut body_ranges: Vec<Range<u32>> = ranges
            .iter()
            .filter(|(id, _)| *id == file_id)
            .map(|(_, range)| range.clone())
            .collect();
        body_ranges.sort_by_key(|range| range.start);
        let text = file.text();
        let mut cursor = 0usize;
        for range in body_ranges {
            let start = range.start as usize;
            let end = (range.end as usize).min(text.len());
            if start > cursor {
                hasher.write_bytes(&text.as_bytes()[cursor..start]);
            }
            cursor = cursor.max(end);
        }
        if cursor < text.len() {
            hasher.write_bytes(&text.as_bytes()[cursor..]);
        }
        if let Some(name) = session.source_map().display_name(file_id) {
            hasher.write_str(&name);
        }
    }
    hasher.finish()
}

fn report(session: &Session, error: &QueryError, phase: &str) {
    session
        .diag()
        .bug(format!("the {phase} query failed: {error}"));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use seal_diagnostics::SilentEmitter;
    use seal_hir::PackagePlan;
    use seal_query::QueryKind;
    use seal_session::{Options, Session};
    use seal_span::FileName;

    use super::{
        ast_dependency, declaration_source_fingerprint, lex, lower_package, package_plan_key, parse,
    };
    use crate::macro_host::with_budget_limits;
    use crate::tests::support::{lower_one, lower_source};
    use seal_supermacro::BudgetLimits;

    /// An emitter that keeps the codes it saw, for a test about a refusal.
    #[derive(Clone, Default)]
    struct Codes(Arc<std::sync::Mutex<Vec<String>>>);

    impl seal_diagnostics::Emitter for Codes {
        fn emit(
            &mut self,
            diagnostic: &seal_diagnostics::Diagnostic,
            _: &seal_span::SourceMap,
        ) -> std::io::Result<()> {
            if let Some(code) = diagnostic.code() {
                self.0
                    .lock()
                    .expect("the code list is not poisoned")
                    .push(code.as_str().to_owned());
            }
            Ok(())
        }
    }

    /// The generated record fixture and its hand-written counterpart.
    const RECORD_MACRO: &str = include_str!("../tests/fixtures/record_macro.sl");
    const RECORD_HANDWRITTEN: &str = include_str!("../tests/fixtures/record_handwritten.sl");

    /// Returns the definitions named `name` in the primary package as a stable
    /// shape: kind, parent, visibility, and receiver.
    fn definition_shape(
        hir: &seal_hir::Hir,
        interner: &seal_symbol::Interner,
        name: &str,
    ) -> Vec<String> {
        let mut rows = Vec::new();
        for (def, data) in hir.definitions().iter_enumerated() {
            if data.package != hir.primary_package() || interner.resolve(data.name) != name {
                continue;
            }
            let parent = data.parent.map_or_else(
                || "-".to_owned(),
                |parent| {
                    let parent = hir.definitions().get(parent);
                    format!("{:?}:{}", parent.kind, interner.resolve(parent.name))
                },
            );
            let receiver = hir
                .receiver(def)
                .map_or_else(|| "-".to_owned(), |kind| format!("{kind:?}"));
            rows.push(format!(
                "{:?}|{parent}|{:?}|{receiver}",
                data.kind, data.visibility
            ));
        }
        rows.sort();
        rows
    }

    #[test]
    fn a_generated_item_has_the_same_hir_shape() {
        let generated_session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let (_, generated) = lower_source(
            &generated_session,
            "record-generated.sl",
            "record-generated",
            RECORD_MACRO,
            1,
        )
        .expect("the generated record lowers");

        let hand_written_session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let (_, hand_written) = lower_source(
            &hand_written_session,
            "record-hand-written.sl",
            "record-hand-written",
            RECORD_HANDWRITTEN,
            1,
        )
        .expect("the hand-written record lowers");

        let generated = generated.hir.lock().expect("hir");
        let hand_written = hand_written.hir.lock().expect("hir");
        for name in ["Record", "value", "new", "get", "make_record", "main"] {
            assert_eq!(
                definition_shape(&generated, generated_session.interner(), name),
                definition_shape(&hand_written, hand_written_session.interner(), name),
                "`{name}` has the same definitions, kinds, parents, visibility, and receivers"
            );
        }
    }

    #[test]
    fn emission_over_the_limit_is_e2324() {
        let codes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let session = Session::with_emitter(
            Options::default(),
            Some(Box::new(Codes(Arc::clone(&codes)))),
        )
        .expect("session");
        let source = SUPERMACRO_FIXTURE.replace("count!(1)", "count!(1 + 2)");
        // The fixture emits three tokens; the bound is two, so the test reaches
        // the language's limit without building a million-token source.
        let limits = BudgetLimits {
            emitted_tokens: 2,
            ..BudgetLimits::default()
        };
        let _ = with_budget_limits(limits, || lower_one(&session, &source, 1));
        let codes = codes.lock().expect("the code list is not poisoned");
        assert!(
            codes.iter().any(|code| code == "E2324"),
            "the emitted-token limit is reported: {codes:?}"
        );
    }

    #[test]
    fn a_chain_that_cannot_open_an_expansion_is_e2326() {
        // E2326 is the arm for every refusal the host reports itself (depth,
        // expansions, host calls, heap). The expansions bound is the one an
        // override reaches without nesting two invocations; the depth counter is
        // pinned by the budget's own `depth_is_bounded`.
        let codes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let session = Session::with_emitter(
            Options::default(),
            Some(Box::new(Codes(Arc::clone(&codes)))),
        )
        .expect("session");
        let limits = BudgetLimits {
            expansions: 0,
            ..BudgetLimits::default()
        };
        let _ = with_budget_limits(limits, || lower_one(&session, SUPERMACRO_FIXTURE, 1));
        let codes = codes.lock().expect("the code list is not poisoned");
        assert!(
            codes.iter().any(|code| code == "E2326"),
            "the step limit is reported: {codes:?}"
        );
    }

    /// One emitted diagnostic, as a test observes it.
    #[derive(Clone, Debug)]
    struct Finding {
        code: String,
        message: String,
        notes: Vec<String>,
    }

    /// An emitter that keeps the code, message, and notes of every diagnostic.
    #[derive(Clone, Default)]
    struct Findings(Arc<std::sync::Mutex<Vec<Finding>>>);

    impl seal_diagnostics::Emitter for Findings {
        fn emit(
            &mut self,
            diagnostic: &seal_diagnostics::Diagnostic,
            _: &seal_span::SourceMap,
        ) -> std::io::Result<()> {
            self.0
                .lock()
                .expect("the finding list is not poisoned")
                .push(Finding {
                    code: diagnostic
                        .code()
                        .map_or_else(String::new, |code| code.as_str().to_owned()),
                    message: diagnostic.message().to_owned(),
                    notes: diagnostic.notes().to_vec(),
                });
            Ok(())
        }
    }

    impl Findings {
        fn all(&self) -> Vec<Finding> {
            self.0
                .lock()
                .expect("the finding list is not poisoned")
                .clone()
        }

        fn of(&self, code: &str) -> Vec<Finding> {
            self.all()
                .into_iter()
                .filter(|finding| finding.code == code)
                .collect()
        }
    }

    #[test]
    fn a_physical_cap_below_the_declaration_is_e2335() {
        let findings = Findings::default();
        let session = Session::with_emitter(
            Options {
                macro_memory_bytes: 1024 * 1024,
                ..Options::default()
            },
            Some(Box::new(findings.clone())),
        )
        .expect("session");
        // The declaration asks for the 256 MiB default, which cannot fit under a
        // one-MiB cap: the guard fires before the macro runs.
        let _ = lower_one(&session, SUPERMACRO_FIXTURE, 1);
        let refusals = findings.of("E2335");
        assert_eq!(refusals.len(), 1, "one diagnostic for the one chain");
        assert!(
            refusals[0].message.contains("compiler may use 1048576"),
            "the message names the cap: {}",
            refusals[0].message
        );
        assert!(
            refusals[0]
                .notes
                .iter()
                .any(|note| note.contains("--macro-memory")),
            "the note is the tool guard and names the flag: {:?}",
            refusals[0].notes
        );
    }

    #[test]
    fn a_chain_that_fits_is_not_refused() {
        let findings = Findings::default();
        let session = Session::with_emitter(Options::default(), Some(Box::new(findings.clone())))
            .expect("session");
        let lowered = lower_one(&session, SUPERMACRO_FIXTURE, 1).expect("hir");
        assert!(findings.of("E2335").is_empty());
        assert_eq!(
            lowered
                .hir
                .lock()
                .expect("hir")
                .supermacro_expansions()
                .len(),
            1,
            "the invocation ran"
        );
    }

    #[test]
    fn a_depth_refusal_names_the_limit_and_stops_before_the_work() {
        let findings = Findings::default();
        let session = Session::with_emitter(Options::default(), Some(Box::new(findings.clone())))
            .expect("session");
        let limits = BudgetLimits {
            depth: 0,
            ..BudgetLimits::default()
        };
        let _ = with_budget_limits(limits, || lower_one(&session, SUPERMACRO_FIXTURE, 1));
        let refusals = findings.of("E2326");
        assert_eq!(refusals.len(), 1, "one diagnostic per chain");
        assert!(
            refusals[0].message.contains("expansion depth limit of 0"),
            "the message names the bound and the value: {}",
            refusals[0].message
        );
        assert_eq!(
            session
                .queries()
                .stats()
                .by_kind
                .get(&QueryKind::MacroExpansion)
                .map_or(0, |stats| stats.misses),
            0,
            "a frame that cannot open runs nothing"
        );
    }

    #[test]
    fn an_expansion_refusal_names_the_count_and_stops_before_the_work() {
        let findings = Findings::default();
        let session = Session::with_emitter(Options::default(), Some(Box::new(findings.clone())))
            .expect("session");
        let limits = BudgetLimits {
            expansions: 0,
            ..BudgetLimits::default()
        };
        let _ = with_budget_limits(limits, || lower_one(&session, SUPERMACRO_FIXTURE, 1));
        let refusals = findings.of("E2326");
        assert_eq!(refusals.len(), 1);
        assert!(
            refusals[0].message.contains("expansions limit of 0"),
            "the message names the bound and the value: {}",
            refusals[0].message
        );
        assert_eq!(
            session
                .queries()
                .stats()
                .by_kind
                .get(&QueryKind::MacroExpansion)
                .map_or(0, |stats| stats.misses),
            0,
            "the invocation is refused before its query starts"
        );
    }

    #[test]
    fn two_top_level_calls_open_two_chains() {
        let findings = Findings::default();
        let session = Session::with_emitter(Options::default(), Some(Box::new(findings.clone())))
            .expect("session");
        let source = SUPERMACRO_FIXTURE.replace(
            "func main() -> i32 { count!(1) as i32 }",
            "func main() -> i32 { (count!(1) + count!(2)) as i32 }",
        );
        // One invocation per chain: if the budget belonged to the package, the
        // second call would be refused instead of opening its own chain.
        let limits = BudgetLimits {
            expansions: 1,
            ..BudgetLimits::default()
        };
        let lowered = with_budget_limits(limits, || lower_one(&session, &source, 1)).expect("hir");
        assert!(
            findings.of("E2326").is_empty(),
            "each top-level call has its own allowance: {:?}",
            findings.of("E2326")
        );
        assert_eq!(
            lowered
                .hir
                .lock()
                .expect("hir")
                .supermacro_expansions()
                .len(),
            2,
            "two calls, two records"
        );
    }

    /// Two definitions and one call to each, so an edit can be observed to
    /// reach only the callers of the definition it touched.
    const TWO_DEFINITIONS: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};
\
public func bump(value: usize) -> usize { value + 1 }
\
@supermacro
\
func count(input: Invocation) -> Outcome<Expr> {
  \
let _guard = bump(0);
  \
Outcome::Ok(Expansion::of(input.tokens()))
\
}
\
@supermacro
\
func other(input: Invocation) -> Outcome<Expr> {
  \
Outcome::Ok(Expansion::of(input.tokens()))
\
}
\
func main() -> i32 { (count!(1) + other!(2)) as i32 }
";

    #[test]
    fn a_definition_edit_recompiles_only_its_callers() {
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let first = lower_one(&session, TWO_DEFINITIONS, 1).expect("hir");
        // The standard library's own macros are definitions too, so the count
        // comes from the program that lowered rather than from the fixture.
        let definitions_in_program = first
            .hir
            .lock()
            .expect("the HIR is not poisoned")
            .supermacro_defs()
            .count();
        session.queries().reset_stats();
        // The guard changes the body, not its length: the calls keep their spans
        // and `other` stays structurally identical.
        let edited = TWO_DEFINITIONS.replace("let _guard = bump(0);", "let _guard = bump(1);");
        let _ = lower_one(&session, &edited, 2);
        let stats = session.queries().stats();
        let definitions = &stats.by_kind[&QueryKind::MacroDef];
        assert_eq!(definitions.misses, 1, "only `count` recompiles: {stats:?}");
        assert_eq!(
            definitions.hits,
            (definitions_in_program - 1) as u64,
            "every other definition is reused: {stats:?}"
        );
        let expansions = &stats.by_kind[&QueryKind::MacroExpansion];
        assert_eq!(
            expansions.misses, 1,
            "only `count`'s caller re-expands: {stats:?}"
        );
        assert_eq!(
            expansions.hits, 1,
            "`other`'s caller reuses its expansion: {stats:?}"
        );
    }

    #[test]
    fn a_macro_body_edit_changes_the_caller_expansion() {
        let first =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let first = lower_one(&first, TWO_DEFINITIONS, 1).expect("hir");
        let second =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let edited =
            TWO_DEFINITIONS.replace("let _guard = bump(0);", "let _guard = bump(bump(0));");
        let second = lower_one(&second, &edited, 1).expect("hir");
        let first = first
            .hir
            .lock()
            .expect("hir")
            .supermacro_expansions()
            .first()
            .cloned()
            .expect("record");
        let second = second
            .hir
            .lock()
            .expect("hir")
            .supermacro_expansions()
            .first()
            .cloned()
            .expect("record");
        assert!(
            second.cost.steps > first.cost.steps,
            "the edited body costs more: {} vs {}",
            first.cost.steps,
            second.cost.steps
        );
        assert_eq!(
            first.output, second.output,
            "the produced tokens are the same; only the body changed"
        );
    }

    #[test]
    fn package_plan_key_tracks_every_plan_fact_and_ignores_the_content_id() {
        use seal_def::{PackageId, PackageInstanceId};
        use seal_hir::{ModulePath, PackagePlanDependency, PreludeSource};
        use seal_version::Edition;

        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let file_id = session
            .add_file(
                FileName::virtual_name("main.sl"),
                "func main() -> i32 { 0 }".to_owned(),
            )
            .expect("source");
        let plan = PackagePlan::single(session.interner().intern("main"), file_id);
        let base = package_plan_key(&session, &plan);
        assert_eq!(base, package_plan_key(&session, &plan));

        let mut cfg_test = plan.clone();
        cfg_test.packages[0].cfg.test = true;
        assert_ne!(base, package_plan_key(&session, &cfg_test));

        let mut feature = plan.clone();
        feature.packages[0].cfg.features.insert("extra".to_owned());
        assert_ne!(base, package_plan_key(&session, &feature));

        let mut name = plan.clone();
        name.packages[0].name = session.interner().intern("renamed");
        assert_ne!(base, package_plan_key(&session, &name));

        let mut edition = plan.clone();
        edition.packages[0].edition = Edition::new(2027);
        assert_ne!(base, package_plan_key(&session, &edition));

        let mut instance = plan.clone();
        instance.packages[0].instance = PackageInstanceId::from_u32(1).expect("instance index");
        assert_ne!(base, package_plan_key(&session, &instance));

        let mut primary_flag = plan.clone();
        primary_flag.packages[0].files[0].primary = false;
        assert_ne!(base, package_plan_key(&session, &primary_flag));

        let mut exposed = plan.clone();
        exposed.packages[0]
            .exposed
            .push(ModulePath::new(vec![session.interner().intern("api")]));
        assert_ne!(base, package_plan_key(&session, &exposed));

        let mut dependency = plan.clone();
        dependency.packages[0]
            .dependencies
            .push(PackagePlanDependency {
                alias: session.interner().intern("dep"),
                package: PackageId::from_u32(0).expect("package index"),
            });
        assert_ne!(base, package_plan_key(&session, &dependency));

        let mut prelude = plan.clone();
        prelude.packages[0].prelude = Some(PreludeSource {
            package: PackageId::from_u32(0).expect("package index"),
            module: ModulePath::new(vec![session.interner().intern("prelude")]),
        });
        assert_ne!(base, package_plan_key(&session, &prelude));

        let mut stdlib = plan.clone();
        stdlib.packages[0].stdlib = true;
        assert_ne!(base, package_plan_key(&session, &stdlib));

        // Editing the same named file in a persistent session assigns a new
        // file id; the plan identity must stay stable so body caches can hit.
        let edited_id = session
            .add_file_distinct(
                FileName::virtual_name("main.sl"),
                "func main() -> i32 { 1 }".to_owned(),
            )
            .expect("edited source");
        assert_ne!(file_id, edited_id);
        let edited = PackagePlan::single(session.interner().intern("main"), edited_id);
        assert_eq!(base, package_plan_key(&session, &edited));
    }

    #[test]
    fn repeated_frontend_requests_hit_the_queries() {
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let file_id = session
            .add_file(
                FileName::virtual_name("memo.sl"),
                "func main() -> i32 { 0 }".to_owned(),
            )
            .expect("source");
        let file = session.source_map().file(file_id).expect("source file");

        let first_tokens = lex(&session, file_id, &file).expect("first lex");
        let second_tokens = lex(&session, file_id, &file).expect("second lex");
        assert!(Arc::ptr_eq(&first_tokens, &second_tokens));

        let first_ast = parse(&session, file_id, &file, &first_tokens).expect("first parse");
        let second_ast = parse(&session, file_id, &file, &second_tokens).expect("second parse");
        assert!(Arc::ptr_eq(&first_ast, &second_ast));

        let plan = PackagePlan::single(session.interner().intern("main"), file_id);
        let dependency =
            ast_dependency(&session, file_id, &file).expect("the parse dependency exists");
        let loaded = |ast: Arc<seal_ast::Ast>| vec![(file_id, Arc::unwrap_or_clone(ast))];
        let timings = crate::timings::MacroTimings::disabled();
        let first_hir = lower_package(
            &session,
            "memo",
            &plan,
            &loaded(first_ast),
            [dependency.clone()],
            &timings,
        )
        .expect("first hir");
        let second_hir = lower_package(
            &session,
            "memo",
            &plan,
            &loaded(second_ast),
            [dependency],
            &timings,
        )
        .expect("second hir");
        assert!(Arc::ptr_eq(&first_hir.hir, &second_hir.hir));

        let stats = session.queries().stats();
        assert_eq!(stats.by_kind[&QueryKind::Tokens].misses, 1);
        assert_eq!(stats.by_kind[&QueryKind::Tokens].hits, 1);
        assert_eq!(stats.by_kind[&QueryKind::Ast].misses, 1);
        assert_eq!(stats.by_kind[&QueryKind::Ast].hits, 1);
        assert_eq!(stats.by_kind[&QueryKind::ModuleItems].misses, 1);
        assert_eq!(stats.by_kind[&QueryKind::ModuleItems].hits, 1);
    }

    /// Lowers one macro source in a fresh session and returns its declaration
    /// fingerprint.
    fn macro_fingerprint(name: &str, source: &str) -> seal_hash::Fingerprint {
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let file_id = session
            .add_file(FileName::virtual_name(name), source.to_owned())
            .expect("source");
        let file = session.source_map().file(file_id).expect("source file");
        let tokens = lex(&session, file_id, &file).expect("lex");
        let ast = parse(&session, file_id, &file, &tokens).expect("parse");
        let plan = PackagePlan::single(session.interner().intern("main"), file_id);
        let dependency = ast_dependency(&session, file_id, &file).expect("parse dependency");
        let lowered = lower_package(
            &session,
            "generated-body",
            &plan,
            &[(file_id, Arc::unwrap_or_clone(ast))],
            [dependency],
            &crate::timings::MacroTimings::disabled(),
        )
        .expect("hir");
        let hir = lowered
            .hir
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        declaration_source_fingerprint(&session, &hir)
    }

    #[test]
    fn a_generated_body_is_not_in_the_declaration_fingerprint() {
        let before = "macro twice -> expr { ($value:expr) => $value + $value }\n\
                      func main() -> i32 { twice!(1) }\n";
        let after = before.replace("twice!(1)", "twice!(2)");
        let first = macro_fingerprint("generated-body.sl", before);
        let second = macro_fingerprint("generated-body.sl", &after);
        assert_eq!(
            first, second,
            "the tokens a call generates are not declarations"
        );
    }

    /// Lowers one macro source and returns the package fingerprint and the
    /// compiled definitions.
    fn macro_package(name: &str, source: &str) -> seal_hash::Fingerprint {
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let file_id = session
            .add_file(FileName::virtual_name(name), source.to_owned())
            .expect("source");
        let file = session.source_map().file(file_id).expect("source file");
        let tokens = lex(&session, file_id, &file).expect("lex");
        let ast = parse(&session, file_id, &file, &tokens).expect("parse");
        let plan = PackagePlan::single(session.interner().intern("main"), file_id);
        let dependency = ast_dependency(&session, file_id, &file).expect("parse dependency");
        let lowered = lower_package(
            &session,
            "macro-defs",
            &plan,
            &[(file_id, Arc::unwrap_or_clone(ast))],
            [dependency],
            &crate::timings::MacroTimings::disabled(),
        )
        .expect("hir");
        lowered.dependency.fingerprint()
    }

    /// The types a definition contract names, so a fixture reports nothing else.
    const MACRO_TYPES: &str = "public struct Outcome<T> { value: T }\n\
                               public struct Expr { a: u64 }\n\
                               public struct Invocation { a: u64 }\n";

    /// A definition whose body type-checks, so the tests observe a compiled
    /// macro: a body that does not check is not compiled, and then the package
    /// has no expansion for a caller to see.
    /// The definition and a call to it: a definition compiles when something
    /// invokes it, so a fixture without a caller proves nothing about it.
    const MACRO_DEFINITION: &str = "@supermacro\n\
                                    func count(input: Invocation) -> Outcome<Expr> {\n  \
                                    let _ = input;\n  \
                                    Outcome { value: Expr { a: 1 } }\n\
                                    }\n\
                                    func main() -> i32 { count!(1) as i32 }\n";

    #[test]
    fn const_initializers_and_type_level_expressions_change_the_declaration_fingerprint() {
        let cases = [
            (
                "const-initializer",
                "const LEN: usize = 2;\nfunc value() -> [u8; LEN] { [0; LEN] }\nfunc main() -> i32 { value() as i32 }\n",
                "const LEN: usize = 3;\nfunc value() -> [u8; LEN] { [0; LEN] }\nfunc main() -> i32 { value() as i32 }\n",
            ),
            (
                "anonymous-const-expression",
                "func value() -> [u8; { 1 + 1 }] { [0; { 1 + 1 }] }\nfunc main() -> i32 { value() as i32 }\n",
                "func value() -> [u8; { 2 + 1 }] { [0; { 2 + 1 }] }\nfunc main() -> i32 { value() as i32 }\n",
            ),
        ];
        for (name, before, after) in cases {
            let file = format!("{name}.sl");
            let first = macro_package(&file, before);
            let second = macro_package(&file, after);
            assert_ne!(
                first, second,
                "a changed const declaration must invalidate its declarations: {name}"
            );
        }

        let file = "function-body.sl";
        let before = "func value() -> [u8; 2] { [0; 2] }\nfunc main() -> i32 { value() as i32 }\n";
        let after = "func value() -> [u8; 2] { [1; 2] }\nfunc main() -> i32 { value() as i32 }\n";
        assert_eq!(
            macro_package(file, before),
            macro_package(file, after),
            "an executable body edit keeps the declaration fingerprint"
        );
    }

    #[test]
    fn a_macro_body_edit_changes_the_package_fingerprint() {
        let before = format!("{MACRO_TYPES}{MACRO_DEFINITION}");
        let after = before.replace("a: 1", "a: 2");
        let first = macro_package("macro-body.sl", &before);
        let second = macro_package("macro-body.sl", &after);
        assert_ne!(
            first, second,
            "a macro body edit must reach the callers of the macro"
        );
    }

    #[test]
    fn a_comment_edit_in_a_macro_body_is_ignored() {
        let before = format!("{MACRO_TYPES}{MACRO_DEFINITION}");
        let after = before.replace("  let _ = input;", "  // a note\n  let _ = input;");
        let first = macro_package("macro-comment.sl", &before);
        let second = macro_package("macro-comment.sl", &after);
        assert_eq!(
            first, second,
            "a comment inside a macro body compiles to the same macro"
        );
    }

    /// A definition that calls a package helper, so the helper's body belongs
    /// to the compiled unit.
    const HELPER_DEFINITION: &str = "@supermacro\n\
                                    func count(input: Invocation) -> Outcome<Expr> {\n  \
                                    let _ = input;\n  \
                                    Outcome { value: Expr { a: value() } }\n\
                                    }\n\
                                    func main() -> i32 { count!(1) as i32 }\n";

    #[test]
    fn a_helper_body_changes_the_package_fingerprint() {
        let before =
            format!("{MACRO_TYPES}public func value() -> u64 {{ 1 }}\n{HELPER_DEFINITION}");
        let after = before.replace("() -> u64 { 1 }", "() -> u64 { 2 }");
        let first = macro_package("macro-helper.sl", &before);
        let second = macro_package("macro-helper.sl", &after);
        assert_ne!(
            first, second,
            "the helper's body is part of the compiled macro"
        );

        let commented = before.replace(
            "public func value() -> u64 { 1 }",
            "public func value() -> u64 {\n  // a note\n  1\n}",
        );
        let third = macro_package("macro-helper.sl", &commented);
        assert_eq!(first, third, "a comment compiles to the same helper");
    }

    /// The contract types and a passthrough definition, so a fixture has one
    /// invocation the query can reuse.
    const SUPERMACRO_FIXTURE: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};
\
@supermacro
\
func count(input: Invocation) -> Outcome<Expr> {
  \
Outcome::Ok(Expansion::of(input.tokens()))
\
}
\
func main() -> i32 { count!(1) as i32 }
";

    #[test]
    fn an_unchanged_supermacro_call_is_not_executed_twice() {
        let source = SUPERMACRO_FIXTURE.to_owned();
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let lower = |text: &str, generation: u32| {
            lower_source(
                &session,
                "macro-expansion.sl",
                "macro-expansion",
                text,
                generation,
            )
            .map(|(_, lowered)| lowered)
            .expect("hir")
        };
        lower(&source, 1);
        session.queries().reset_stats();
        // A comment after the call forces the HIR to be recomputed while the
        // invocation's inputs stay identical, which is what the query answers.
        let edited = format!("{source}// a note\n");
        let second = lower(&edited, 2);
        let stats = session.queries().stats();
        let expansions = &stats.by_kind[&QueryKind::MacroExpansion];
        assert_eq!(
            expansions.misses, 0,
            "the second lowering reuses the expansion: {stats:?}"
        );
        assert_eq!(
            expansions.hits, 1,
            "an unchanged call is one expansion value: {stats:?}"
        );
        drop(second);
    }

    #[test]
    fn a_passthrough_records_where_its_token_came_from() {
        let source = SUPERMACRO_FIXTURE.to_owned();
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let (file_id, lowered) = lower_source(
            &session,
            "macro-provenance.sl",
            "macro-provenance",
            &source,
            1,
        )
        .expect("hir");
        let file = session.source_map().file(file_id).expect("source file");
        let record = lowered
            .hir
            .lock()
            .expect("hir")
            .supermacro_expansions()
            .first()
            .cloned()
            .expect("one record");
        assert_eq!(record.provenance.len(), 1, "one token, one origin");
        let seal_hir::ExpansionOrigin::Source(span) = record.provenance[0].origin else {
            panic!("a passthrough token keeps its caller span");
        };
        let text = file.text();
        assert_eq!(
            &text[span.lo().to_usize()..span.hi().to_usize()],
            "1",
            "the recorded span is the argument the caller wrote"
        );
    }

    #[test]
    fn an_unchanged_definition_is_reused_across_checks() {
        let source = format!("{MACRO_TYPES}{MACRO_DEFINITION}");
        let session =
            Session::with_emitter(Options::default(), Some(Box::new(SilentEmitter::default())))
                .expect("session");
        let lower = |text: &str, generation: u32| {
            let name = FileName::virtual_name("macro-reuse.sl");
            let file_id = if generation == 1 {
                session.add_file(name, text.to_owned())
            } else {
                session.add_file_distinct(name, text.to_owned())
            }
            .expect("source");
            let file = session.source_map().file(file_id).expect("source file");
            let tokens = lex(&session, file_id, &file).expect("lex");
            let ast = parse(&session, file_id, &file, &tokens).expect("parse");
            let plan = PackagePlan::single(session.interner().intern("main"), file_id);
            let dependency = ast_dependency(&session, file_id, &file).expect("parse dependency");
            lower_package(
                &session,
                "macro-reuse",
                &plan,
                &[(file_id, Arc::unwrap_or_clone(ast))],
                [dependency],
                &crate::timings::MacroTimings::disabled(),
            )
            .expect("hir")
        };
        lower(&source, 1);
        session.queries().reset_stats();
        let edited = source.replace("a: 1", "a: 2");
        lower(&edited, 2);
        let stats = session.queries().stats();
        let definitions = &stats.by_kind[&QueryKind::MacroDef];
        assert_eq!(
            definitions.misses, 1,
            "the edited definition is recompiled: {stats:?}"
        );

        let second = lower(&edited, 3);
        let stats = session.queries().stats();
        let definitions = &stats.by_kind[&QueryKind::MacroDef];
        assert_eq!(
            definitions.hits, 1,
            "an unchanged definition keeps its compiled value: {stats:?}"
        );
        drop(second);
    }

    #[test]
    fn a_definition_edit_changes_the_declaration_fingerprint() {
        let before = "macro twice -> expr { ($value:expr) => $value + $value }\n\
                      func main() -> i32 { twice!(1) }\n";
        let after = before.replace("$value + $value", "$value * 3");
        let first = macro_fingerprint("definition.sl", before);
        let second = macro_fingerprint("definition.sl", &after);
        assert_ne!(first, second, "a definition edit must reach the callers");
    }
}
