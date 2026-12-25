//! Per-owner body analysis and per-file body-phase validation.
//!
//! A body query depends on the owner's normalized body tree, the package header
//! state, and the declarations table. Editing one owner changes only that
//! owner's body tree; another owner in the same file or package backdates. The
//! query returns positioned facts as anchors and relative ranges so a later
//! body edit that shifts lines resolves to exact current positions.

// `salsa::tracked` expands a helper that clippy attributes to a newer MSRV.
#![allow(clippy::incompatible_msrv)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use seal_ast::ItemKind;
use seal_diagnostics::DiagCtxt;
use seal_index::Idx;
use seal_macro_host::DefinitionHost;
use seal_session::Session;
use seal_span::SourceMap;
use seal_typeck::TypeckResults;
use seal_vfs::{FileId, TextRange};

use super::anchors::{
    AnchorTable, AnchoredDiagnostic, SpanAnchor, anchor_diagnostic, anchor_range,
};
use super::diagnostics::{self, LocatedDiagnostic};
use super::expansions::{
    AnchorContexts, AnchorScope, AnchoredExpansions, ExpansionAnchorContext, collect_anchored,
};
use super::header_tree::{HeaderLexeme, lexemes_in_range};
use super::package::{
    PackageHeaderLowering, body_scope, package_header_lowering_query, register_session_texts,
    reserve_session_files,
};
use super::snapshot::{CallExpansionFacts, FileSemantics, SupermacroCallFacts};
use crate::compiler::Recording;
use crate::db::{Db, parse_workspace_file, span_file};
use crate::workspace::{WorkspaceInput, file_data_query};

/// Pointer width used by the IDE type checker.
pub(crate) const POINTER_WIDTH: u8 = 64;

/// The normalized body tokens of one owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct BodyTreeKey {
    lexemes: Vec<HeaderLexeme>,
}

impl BodyTreeKey {
    fn fingerprint(&self) -> u128 {
        let mut hasher = seal_hash::StableHasher::new();
        hasher.write_usize(self.lexemes.len());
        for lexeme in &self.lexemes {
            hasher.write_u8(lexeme.kind as u8);
            hasher.write_u8(u8::from(lexeme.preceded_by_newline));
            hasher.write_str(&lexeme.text);
        }
        hasher.finish().as_u128()
    }
}

/// The current parse of one owner item and its normalized body tree.
#[derive(Clone)]
pub(crate) struct BodyParse {
    /// Current AST of the owner's file.
    pub(crate) ast: Arc<seal_ast::Ast>,
    /// Raw item index.
    pub(crate) item: u32,
    /// Current full item range.
    pub(crate) item_span: TextRange,
    /// Current body range.
    pub(crate) body_span: TextRange,
    /// Position-free body tokens.
    pub(crate) key: BodyTreeKey,
    /// Current range of each body lexeme, aligned with `key.lexemes`.
    pub(crate) lexeme_ranges: Vec<TextRange>,
    /// Current length of the file in bytes.
    pub(crate) text_len: u32,
}

impl BodyParse {
    /// Returns a stable fingerprint of the body's structure and layout.
    ///
    /// A body result stores facts and diagnostics relative to the item start,
    /// so a whitespace edit inside the body changes its anchored result even
    /// when the tokens are equal. The fingerprint measures every span from the
    /// item start, so a shift caused by an edit outside the item keeps the
    /// result equal and lets Salsa backdate it.
    fn fingerprint(&self) -> u128 {
        let base = self.item_span.start;
        let mut hasher = seal_hash::StableHasher::new();
        hasher.write_u128(self.key.fingerprint());
        hasher.write_u32(self.item);
        hasher.write_u32(self.item_span.end.saturating_sub(base));
        hasher.write_u32(self.body_span.start.saturating_sub(base));
        hasher.write_u32(self.body_span.end.saturating_sub(base));
        hasher.write_usize(self.lexeme_ranges.len());
        for range in &self.lexeme_ranges {
            hasher.write_u32(range.start.saturating_sub(base));
            hasher.write_u32(range.end.saturating_sub(base));
        }
        hasher.finish().as_u128()
    }
}

impl PartialEq for BodyParse {
    fn eq(&self, other: &Self) -> bool {
        self.item == other.item
            && self.item_span == other.item_span
            && self.body_span == other.body_span
            && self.key == other.key
            && self.lexeme_ranges == other.lexeme_ranges
            && self.text_len == other.text_len
    }
}

impl Eq for BodyParse {}

impl std::fmt::Debug for BodyParse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BodyParse")
            .field("item", &self.item)
            .field("lexemes", &self.key.lexemes.len())
            .finish()
    }
}

/// Returns the source ranges of an item and its body.
pub(crate) fn item_body_span(
    ast: &seal_ast::Ast,
    item: seal_ast::ItemId,
) -> Option<(TextRange, TextRange)> {
    let data = ast.item(item);
    let body = match &data.kind {
        ItemKind::Func(function) => function.body.map(|block| ast.block(block).span),
        ItemKind::Const(constant) => Some(ast.expr(constant.init).span),
        ItemKind::Static(declaration) => Some(ast.expr(declaration.init).span),
        ItemKind::TraitMethod(method) => method.body.map(|block| ast.block(block).span),
        ItemKind::AssocConst(constant) => constant.value.map(|expr| ast.expr(expr).span),
        _ => None,
    }?;
    Some((
        TextRange::new(data.span.lo().to_u32(), data.span.hi().to_u32()),
        TextRange::new(body.lo().to_u32(), body.hi().to_u32()),
    ))
}

/// Parses and normalizes the current body of one owner item.
#[salsa::tracked(returns(clone))]
pub(crate) fn body_parse_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    file: FileId,
    item: u32,
) -> Option<Arc<BodyParse>> {
    salsa::Database::unwind_if_revision_cancelled(db);
    let parse = parse_workspace_file(db, workspace, file)?;
    let data = file_data_query(db, workspace, file)?;
    let item_id = seal_ast::ItemId::from_usize(item as usize);
    let (item_span, body_span) = item_body_span(&parse.ast, item_id)?;
    let (lexemes, lexeme_ranges) = lexemes_in_range(&parse, &data.text, body_span);
    Some(Arc::new(BodyParse {
        ast: Arc::clone(&parse.ast),
        item,
        item_span,
        body_span,
        key: BodyTreeKey { lexemes },
        lexeme_ranges,
        text_len: u32::try_from(data.text.len()).unwrap_or(u32::MAX),
    }))
}

/// The declarations table and declaration-check diagnostics of one package.
pub(crate) struct DeclarationCheck {
    key: u128,
    pub(crate) results: Arc<TypeckResults>,
    pub(crate) diagnostics: Vec<AnchoredDiagnostic>,
}

impl PartialEq for DeclarationCheck {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for DeclarationCheck {}

/// Checks declarations of a package header snapshot.
#[salsa::tracked(returns(clone))]
pub(crate) fn declaration_check_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
) -> Option<Arc<DeclarationCheck>> {
    salsa::Database::unwind_if_revision_cancelled(db);
    let state = package_header_lowering_query(db, workspace, package)?;
    let snapshot = state.snapshot.as_ref()?;
    let recorder = Recording::default();
    let dcx = DiagCtxt::new(Box::new(recorder.clone()), Arc::new(SourceMap::new()));
    let results = {
        let guard = snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        seal_typeck::check_declarations(guard.hir(), &dcx, db.symbols().as_ref(), POINTER_WIDTH)
    };
    let compiler_diagnostics = recorder.take();
    let entries = diagnostics::locate(compiler_diagnostics, &state.span_files, &state.lengths);
    let diagnostics = entries
        .into_iter()
        .map(|entry| {
            anchor_diagnostic(
                entry,
                |file| state.layouts.get(&file).map(|layout| layout.as_ref()),
                None,
            )
        })
        .collect();
    let mut hasher = seal_hash::StableHasher::new();
    hasher.write_u128(state.key());
    hasher.write_u128(results.declarations_fingerprint().as_u128());
    Some(Arc::new(DeclarationCheck {
        key: hasher.finish().as_u128(),
        results: Arc::new(results),
        diagnostics,
    }))
}

/// One owner's body result: facts per touched file, diagnostics and expansions.
pub(crate) struct OwnerBodyResult {
    key: u128,
    pub(crate) touched_files: BTreeSet<FileId>,
    pub(crate) facts: BTreeMap<FileId, FileSemantics>,
    pub(crate) outside: BTreeMap<FileId, OutsideFileFacts>,
    pub(crate) diagnostics: Vec<AnchoredDiagnostic>,
    pub(crate) expansions: AnchoredExpansions,
}

/// One call expansion whose ranges are stored as anchors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredCallExpansion {
    pub(crate) fact: CallExpansionFacts,
    pub(crate) range: SpanAnchor,
    pub(crate) call_range: SpanAnchor,
}

/// One supermacro call whose ranges are stored as anchors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnchoredSupermacroCall {
    pub(crate) fact: SupermacroCallFacts,
    pub(crate) range: SpanAnchor,
    pub(crate) call_range: SpanAnchor,
}

/// Facts of one owner that belong to another item of its real file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutsideFileFacts {
    pub(crate) rest: FileSemantics,
    pub(crate) expansions: Vec<AnchoredCallExpansion>,
    pub(crate) supermacro_calls: Vec<AnchoredSupermacroCall>,
}

impl PartialEq for OwnerBodyResult {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for OwnerBodyResult {}

impl OwnerBodyResult {
    /// Returns the identity key of this owner result.
    #[cfg(test)]
    pub(crate) fn key(&self) -> u128 {
        self.key
    }
}

/// Lowers one owner's body against the package header snapshot, type-checks it,
/// and builds compact facts for every file the body touches.
#[salsa::tracked(returns(clone))]
pub(crate) fn owner_body_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
    file: FileId,
    item: u32,
) -> Option<Arc<OwnerBodyResult>> {
    salsa::Database::unwind_if_revision_cancelled(db);
    let model = workspace.project(db).as_deref()?;
    let package_index = package as usize;
    let state = package_header_lowering_query(db, workspace, package)?;
    let slot = state.owners.get(file, item)?;
    let snapshot = state.snapshot.as_ref()?;
    let body_parse = body_parse_query(db, workspace, file, item)?;
    let declaration = declaration_check_query(db, workspace, package)?;

    let recorder = Recording::default();
    let session = Session::with_emitter(
        seal_session::Options {
            macro_spans: seal_session::MacroSpans::Expansion,
            ..seal_session::Options::default()
        },
        Some(Box::new(recorder.clone())),
    )
    .ok()?
    .share_interner(Arc::clone(db.symbols()));
    let registered_real = register_session_texts(&session, &state.texts);
    reserve_session_files(&session, state.header_extra_files);
    let timings = seal_macro_host::timings::MacroTimings::disabled();
    let mut host = DefinitionHost::new(&session, "ide", &timings);

    let (lowered, checked) = {
        let guard = snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let header_bodies = guard.hir().bodies().len();
        let lowered = guard.lower_body_from_header_with_ast(
            slot.owner,
            Some(Arc::clone(&body_parse.ast)),
            session.diag(),
            &mut host,
        )?;
        // The owner's body may already exist in the header snapshot (for
        // example, a `@supermacro` definition compiled during header lowering),
        // so it is always checked explicitly. Lowering the owner also creates
        // nested bodies: local constant and static initializers, and anonymous
        // const expressions. The whole-package checker visits every
        // non-closure body, so the editor checks each new body here too. A
        // closure is checked from the expression that creates it.
        let mut body_ids = vec![lowered.body];
        for index in header_bodies..lowered.hir.bodies().len() {
            let body_id = seal_hir::BodyId::from_usize(index);
            if body_id == lowered.body
                || lowered.hir.body(body_id).kind == seal_hir::BodyKind::Closure
            {
                continue;
            }
            body_ids.push(body_id);
        }
        let mut results = (*declaration.results).clone();
        for body_id in body_ids {
            let body_results = seal_typeck::check_body_against(
                &guard,
                &lowered.hir,
                session.diag(),
                db.symbols().as_ref(),
                POINTER_WIDTH,
                declaration.results.as_ref(),
                body_id,
            );
            results.merge(body_results);
        }
        (lowered, results)
    };
    drop(host);

    let mut span_files = state.span_files.clone();
    let mut lengths = (*state.lengths).clone();
    lengths.insert(slot.file, body_parse.text_len);
    let owner_context = Some((slot.file, slot.item, body_parse.item_span));
    let call_context = ExpansionAnchorContext {
        layouts: &state.layouts,
        owner: owner_context,
    };
    let template_context = ExpansionAnchorContext {
        layouts: &state.layouts,
        owner: None,
    };
    let anchored_expansions = collect_anchored(
        &lowered.hir,
        session.source_map(),
        registered_real,
        &mut span_files,
        state.header_supermacro_count,
        AnchorScope::Owner(body_scope(package_index, slot.ordinal)),
        AnchorContexts {
            call: &call_context,
            template: &template_context,
        },
    );
    for (document, _) in anchored_expansions.entries() {
        lengths.insert(
            document.file,
            u32::try_from(document.text.len()).unwrap_or(u32::MAX),
        );
    }

    let mut diagnostics = Vec::new();
    let lowering_diagnostics = recorder.take();
    diagnostics.extend(
        diagnostics::locate(lowering_diagnostics, &span_files, &lengths)
            .into_iter()
            .map(|entry| {
                anchor_diagnostic(
                    entry,
                    |file| state.layouts.get(&file).map(|layout| layout.as_ref()),
                    owner_context,
                )
            }),
    );

    let mut results = (*declaration.results).clone();
    results.merge(checked);

    let mut facts = BTreeMap::new();
    let mut outside_facts = BTreeMap::new();
    let mut touched_files = BTreeSet::new();
    touched_files.insert(slot.file);
    for (document, _) in anchored_expansions.entries() {
        touched_files.insert(document.file);
        if let Some(call) = document.call_site
            && call.file.is_synthetic()
        {
            touched_files.insert(call.file);
        }
    }
    for (owner, data) in lowered.hir.definitions().iter_enumerated() {
        if data.file.is_none() {
            continue;
        }
        let Some(body_id) = lowered.hir.body_id_of(owner) else {
            continue;
        };
        let body = lowered.hir.body(body_id);
        for expression in body.exprs() {
            let touched = span_files.get(expression.span.file());
            if touched.is_synthetic() {
                touched_files.insert(touched);
            }
        }
        for statement in body.stmts() {
            let touched = span_files.get(statement.span.file());
            if touched.is_synthetic() {
                touched_files.insert(touched);
            }
        }
    }

    for touched in &touched_files {
        let mut file_facts = super::snapshot::build_file(
            &lowered.hir,
            None,
            &span_files,
            &results,
            *touched,
            &state.keys,
            model,
            db.symbols().as_ref(),
            state.header_expansion_count,
            state.header_supermacro_count,
        );
        if !touched.is_synthetic() && *touched == slot.file {
            let old_item = state
                .layouts
                .get(&slot.file)
                .and_then(|layout| layout.item(slot.item));
            let outside = file_facts.split_outside(body_parse.item_span, old_item);
            if !(outside.rest == FileSemantics::default()
                && outside.expansions.is_empty()
                && outside.supermacro_calls.is_empty())
            {
                let layout = state.layouts.get(&slot.file).map(|layout| layout.as_ref());
                let anchored = OutsideFileFacts {
                    rest: outside.rest,
                    expansions: outside
                        .expansions
                        .into_iter()
                        .map(|fact| AnchoredCallExpansion {
                            range: anchor_range(slot.file, fact.range, layout, None),
                            call_range: anchor_range(slot.file, fact.call_range, layout, None),
                            fact,
                        })
                        .collect(),
                    supermacro_calls: outside
                        .supermacro_calls
                        .into_iter()
                        .map(|fact| AnchoredSupermacroCall {
                            range: anchor_range(slot.file, fact.range, layout, None),
                            call_range: anchor_range(slot.file, fact.call_range, layout, None),
                            fact,
                        })
                        .collect(),
                };
                outside_facts.insert(*touched, anchored);
            }
        }
        normalize_facts(
            &mut file_facts,
            *touched,
            slot.file,
            slot.item,
            &body_parse,
            &state,
        );
        facts.insert(*touched, file_facts);
    }

    let mut hasher = seal_hash::StableHasher::new();
    hasher.write_u128(state.key());
    hasher.write_u128(body_parse.fingerprint());
    hasher.write_usize(package_index);
    hasher.write_u128(file.as_u128());
    hasher.write_u32(item);
    hasher.write_u128(declaration.key);
    Some(Arc::new(OwnerBodyResult {
        key: hasher.finish().as_u128(),
        touched_files,
        facts,
        outside: outside_facts,
        diagnostics,
        expansions: anchored_expansions,
    }))
}

/// Rebases body facts so they can be replayed against a later revision.
fn normalize_facts(
    facts: &mut FileSemantics,
    touched: FileId,
    owner_file: FileId,
    owner_item: u32,
    body_parse: &BodyParse,
    state: &PackageHeaderLowering,
) {
    if touched.is_synthetic() || touched != owner_file {
        facts.sort();
        return;
    }
    let old_item = state
        .layouts
        .get(&owner_file)
        .and_then(|layout| layout.item(owner_item));
    let current_start = body_parse.item_span.start;
    let old_start = old_item.map_or(current_start, |range| range.start);
    let delta = i64::from(current_start) - i64::from(old_start);
    let body_span = body_parse.body_span;
    let normalize_point = |position: u32| -> u32 {
        let inside_body = position >= body_span.start && position <= body_span.end;
        let shifted = if !inside_body {
            position.saturating_add_signed(delta as i32)
        } else {
            position
        };
        shifted.saturating_sub(current_start)
    };
    facts.map_ranges(
        |range| {
            let mut value = *range;
            if !(value.start >= body_span.start && value.end <= body_span.end)
                && old_item.is_some_and(|old| value.start >= old.start && value.end <= old.end)
            {
                value = TextRange::new(
                    value.start.saturating_add_signed(delta as i32),
                    value.end.saturating_add_signed(delta as i32),
                );
            }
            value = TextRange::new(
                value.start.saturating_sub(current_start),
                value.end.saturating_sub(current_start),
            );
            *range = value;
        },
        |point| *point = normalize_point(*point),
    );
    facts.sort();
}

/// Body-phase validation diagnostics of one real file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FileValidationResult {
    pub(crate) diagnostics: Vec<AnchoredDiagnostic>,
}

/// Runs the body-phase passes (`validate_api`, `validate_dyn_types`,
/// `finish_imports`) for one file and keeps only their diagnostics.
#[salsa::tracked(returns(clone))]
pub(crate) fn file_validation_query(
    db: &dyn Db,
    workspace: WorkspaceInput,
    package: u32,
    file: FileId,
) -> Arc<FileValidationResult> {
    salsa::Database::unwind_if_revision_cancelled(db);
    if file.is_synthetic() {
        return Arc::new(FileValidationResult::default());
    }
    let Some(state) = package_header_lowering_query(db, workspace, package) else {
        return Arc::new(FileValidationResult::default());
    };
    let Some(snapshot) = state.snapshot.as_ref() else {
        return Arc::new(FileValidationResult::default());
    };
    let Some(parse) = parse_workspace_file(db, workspace, file) else {
        return Arc::new(FileValidationResult::default());
    };
    let recorder = Recording::default();
    let Ok(session) = Session::with_emitter(
        seal_session::Options {
            macro_spans: seal_session::MacroSpans::Expansion,
            ..seal_session::Options::default()
        },
        Some(Box::new(recorder.clone())),
    ) else {
        return Arc::new(FileValidationResult::default());
    };
    let session = session.share_interner(Arc::clone(db.symbols()));
    register_session_texts(&session, &state.texts);
    reserve_session_files(&session, state.header_extra_files);
    let timings = seal_macro_host::timings::MacroTimings::disabled();
    let mut host = DefinitionHost::new(&session, "ide", &timings);
    {
        let guard = snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = guard.lower_file_bodies_from_header(
            span_file(file),
            Some(Arc::clone(&parse.ast)),
            session.diag(),
            &mut host,
            || {
                let _ = recorder.take();
            },
        );
        if result.is_none() {
            return Arc::new(FileValidationResult::default());
        }
    }
    drop(host);
    let compiler_diagnostics = recorder.take();
    let mut lengths = (*state.lengths).clone();
    lengths.insert(file, parse.text_len);
    let entries = diagnostics::locate(compiler_diagnostics, &state.span_files, &lengths);
    let diagnostics = entries
        .into_iter()
        .map(|entry| {
            anchor_diagnostic(
                entry,
                |candidate| state.layouts.get(&candidate).map(|layout| layout.as_ref()),
                None,
            )
        })
        .collect();
    Arc::new(FileValidationResult { diagnostics })
}

/// Resolves anchored diagnostics with the current layouts.
pub(crate) fn resolve_diagnostics(
    db: &dyn Db,
    workspace: WorkspaceInput,
    diagnostics: &[AnchoredDiagnostic],
    fallback_lengths: &BTreeMap<FileId, u32>,
) -> Vec<LocatedDiagnostic> {
    let table: AnchorTable =
        super::package::anchor_table_for_diagnostics(db, workspace, diagnostics, fallback_lengths);
    let mut entries: Vec<LocatedDiagnostic> = diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic.resolve(&table))
        .collect();
    entries.sort_by(|left, right| {
        left.file
            .cmp(&right.file)
            .then_with(|| {
                left.diagnostic
                    .range
                    .start
                    .cmp(&right.diagnostic.range.start)
            })
            .then_with(|| left.diagnostic.range.end.cmp(&right.diagnostic.range.end))
            .then_with(|| left.diagnostic.cmp(&right.diagnostic))
    });
    entries
}
