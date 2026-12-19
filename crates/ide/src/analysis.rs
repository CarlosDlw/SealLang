use std::panic::AssertUnwindSafe;
use std::sync::Arc;

#[cfg(test)]
use std::cell::RefCell;

use seal_ide_db::{Diagnostic, Parse, RootDatabase, SemanticCacheStats};
use seal_vfs::{FileId, TextRange, Vfs, VfsPath};
use seal_workspace::Workspace;

use crate::completion::{self, CompletionOptions, CompletionResult, CompletionTarget};
use crate::expansions::{self, ExpansionPath, ExpansionTarget};
use crate::folding::{self, FoldingRange};
use crate::hover::{self, GeneratedIn, Hover};
use crate::inlay_hints::{self, InlayHints};
use crate::navigation::{self, NavigationTarget};
use crate::scopes::module_scope;
use crate::selection;
use crate::signature::{self, SignatureHelp};
use crate::symbols::document_symbols;
use crate::tokens::{self, SemanticToken};
use crate::{
    AnalysisStamp, Cancellable, CancellationToken, Cancelled, DocumentSymbol, ModuleScope,
};

/// An immutable view of the world at one revision.
///
/// A snapshot is cheap to create and safe to move to a worker. It never blocks
/// the main loop on IO or on the client: it only reads its own database and VFS.
pub struct Analysis {
    db: RootDatabase,
    vfs: Arc<Vfs>,
    workspace: Arc<Workspace>,
    cache: Arc<crate::cache::AnalysisCache>,
    stamp: AnalysisStamp,
}

impl Analysis {
    pub(crate) fn new(
        db: RootDatabase,
        vfs: Arc<Vfs>,
        workspace: Arc<Workspace>,
        cache: Arc<crate::cache::AnalysisCache>,
        stamp: AnalysisStamp,
    ) -> Self {
        Self {
            db,
            vfs,
            workspace,
            cache,
            stamp,
        }
    }

    /// Returns the revision this snapshot observes.
    pub fn revision(&self) -> u64 {
        self.stamp.revision
    }

    /// Returns the stamp that identifies the state this snapshot observes.
    pub fn stamp(&self) -> AnalysisStamp {
        self.stamp
    }

    /// Returns the VFS snapshot.
    pub fn vfs(&self) -> &Arc<Vfs> {
        &self.vfs
    }

    /// Returns the workspace model.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Returns the database this snapshot observes.
    #[cfg(test)]
    pub(crate) fn database(&self) -> &RootDatabase {
        &self.db
    }

    /// Returns the size and hit count of this revision's semantic cache.
    pub fn semantic_cache_stats(&self) -> SemanticCacheStats {
        self.db.semantic_cache_stats()
    }

    /// Returns the generated documents of this revision.
    ///
    /// The macro host printed each expansion into a document of its own; every
    /// entry names the file, its text, and where each token came from. `None`
    /// when the view has no project.
    pub fn expansions(&self) -> Option<Arc<seal_ide_db::ExpansionFiles>> {
        self.db.expansions()
    }

    /// Returns the effective text of a file, including a generated document.
    ///
    /// A generated document has no VFS file: its text lives in the database
    /// input the revision installed.
    pub fn file_text(&self, file: FileId) -> Option<Arc<str>> {
        self.db.text(file).or_else(|| self.vfs.text(file).cloned())
    }

    /// Returns the outline of a file.
    ///
    /// The result is ordered as the declarations appear in the file. A file
    /// with syntax errors still yields the declarations the parser recovered.
    pub fn document_symbols(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<DocumentSymbol>> {
        cancel.check()?;
        self.run(cancel, || {
            let Some(parse) = self.parse(file) else {
                return Ok(Vec::new());
            };
            let Some(text) = self.vfs.text(file) else {
                return Ok(Vec::new());
            };
            let mut symbols = Vec::new();
            for symbol in document_symbols(&parse, text.as_ref()) {
                self.check(cancel)?;
                symbols.push(symbol);
            }
            Ok(symbols)
        })
    }

    /// Returns the semantic tokens of a file.
    ///
    /// Every keyword, literal, comment, operator, declaration, and resolvable
    /// name of the header phase receives a type. A name the header phase cannot
    /// bind stays unclassified, so the editor's grammar keeps its color instead
    /// of receiving a guess. Returns `None` when the file has no text.
    pub fn semantic_tokens(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<Vec<SemanticToken>>> {
        cancel.check()?;
        self.run(cancel, || {
            let Some(parse) = self.parse(file) else {
                return Ok(None);
            };
            let Some(text) = self.db.text(file) else {
                return Ok(None);
            };
            let text = text.as_ref();
            self.check(cancel)?;
            tokens::semantic_tokens(&self.db, file, text, &parse, cancel)
        })
    }

    /// Returns the folding ranges of a file.
    ///
    /// Items, blocks, consecutive comments, consecutive imports, and multi-line
    /// literals fold. Only ranges that cross a line are returned; identical
    /// ranges are collapsed. Returns `None` when the file has no text.
    pub fn folding_ranges(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<Vec<FoldingRange>>> {
        cancel.check()?;
        self.run(cancel, || {
            let Some(parse) = self.parse(file) else {
                return Ok(None);
            };
            let Some(text) = self.db.text(file) else {
                return Ok(None);
            };
            let text = text.as_ref();
            self.check(cancel)?;
            let Some(lexed) = crate::lex::lex(&self.db, file, text) else {
                return Ok(None);
            };
            Ok(Some(folding::folding_ranges(&parse, text, &lexed, cancel)?))
        })
    }

    /// Returns the selection ranges at `offset`, innermost first.
    ///
    /// The chain contains every syntax node that contains the offset, plus the
    /// token at it, and grows toward the top-level item. Returns `None` when the
    /// file has no text.
    pub fn selection_ranges(
        &self,
        file: FileId,
        offset: u32,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<Vec<TextRange>>> {
        cancel.check()?;
        self.run(cancel, || {
            let Some(parse) = self.parse(file) else {
                return Ok(None);
            };
            let Some(text) = self.db.text(file) else {
                return Ok(None);
            };
            let text = text.as_ref();
            self.check(cancel)?;
            let Some(lexed) = crate::lex::lex(&self.db, file, text) else {
                return Ok(None);
            };
            let offset = offset.min(parse.text_len);
            Ok(Some(selection::selection_ranges(
                &parse,
                parse.text_len,
                &lexed,
                offset,
                cancel,
            )?))
        })
    }

    /// Returns the syntax diagnostics of a file.
    ///
    /// Only lexing and parsing run here. Name resolution and type checking are
    /// later queries and will add their diagnostics to this list without
    /// changing the feature boundary.
    pub fn syntax_diagnostics(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<Diagnostic>> {
        cancel.check()?;
        self.run(cancel, || {
            let Some(parse) = self.parse(file) else {
                return Ok(Vec::new());
            };
            self.check(cancel)?;
            Ok(parse.diagnostics.clone())
        })
    }

    /// Returns the syntax and header diagnostics of `file`.
    ///
    /// The header phase may attribute diagnostics to another file; only the
    /// entries located in `file` are returned. Syntax and header diagnostics
    /// are deduplicated and ordered by range, code, message, and severity, so
    /// the editor receives one deterministic list.
    pub fn syntax_header_diagnostics(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<Diagnostic>> {
        let mut diagnostics = self.syntax_diagnostics(file, cancel)?;
        diagnostics.extend(self.header_diagnostics(file, cancel)?);
        Ok(merge_diagnostics(diagnostics))
    }

    /// Returns the body, HIR, and type-checking diagnostics of `file`.
    ///
    /// Syntax and header diagnostics are not included: those have their own
    /// features. A file outside the project answers an empty list.
    pub fn body_diagnostics(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<Diagnostic>> {
        cancel.check()?;
        self.run(cancel, || {
            let Some(diagnostics) = self.db.file_body_diagnostics(file) else {
                return Ok(Vec::new());
            };
            self.check(cancel)?;
            Ok(diagnostics.for_file(file).cloned().collect())
        })
    }

    /// Returns the header diagnostics located in `file` from the per-file
    /// lowering.
    ///
    /// The entries share the lowering with [`Analysis::body_diagnostics`] and
    /// [`Analysis::file_diagnostics`], so reading the header part of a file does
    /// not lower its package a second time. A file outside the project answers
    /// an empty list.
    pub fn file_header_diagnostics(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<Diagnostic>> {
        cancel.check()?;
        self.run(cancel, || {
            let Some(diagnostics) = self.db.file_header_diagnostics(file) else {
                return Ok(Vec::new());
            };
            self.check(cancel)?;
            Ok(diagnostics.for_file(file).cloned().collect())
        })
    }

    /// Returns every frontend diagnostic of `file`.
    ///
    /// This is the complete set the editor displays: syntax, header, bodies,
    /// and type checking, deduplicated and ordered once. The header and body
    /// parts come from one per-file lowering instead of two package lowerings.
    pub fn file_diagnostics(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<Diagnostic>> {
        let mut diagnostics = self.syntax_diagnostics(file, cancel)?;
        let frontend = self.run(cancel, || {
            let Some(diagnostics) = self.db.file_frontend_diagnostics(file) else {
                return Ok(Vec::new());
            };
            self.check(cancel)?;
            Ok(diagnostics.for_file(file).cloned().collect::<Vec<_>>())
        })?;
        diagnostics.extend(frontend);
        diagnostics.extend(self.generated_diagnostics(file, cancel)?);
        Ok(merge_diagnostics(diagnostics))
    }

    /// Returns the diagnostics of the documents the macros invoked in `file`
    /// produced, moved to the call that produced each one.
    ///
    /// A generated document has no URI, so an editor cannot show a diagnostic
    /// that points into it. The diagnostic keeps its message and code, moves to
    /// the call site, and gains a note that names the document and the line and
    /// column inside it. A document produced by a macro call inside another
    /// document is attributed to the real call at the head of the chain.
    fn generated_diagnostics(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<Diagnostic>> {
        if file.is_synthetic() {
            return Ok(Vec::new());
        }
        cancel.check()?;
        self.run(cancel, || {
            let Some(expansions) = self.db.expansions() else {
                return Ok(Vec::new());
            };
            let mut output = Vec::new();
            for expansion in expansions.files() {
                self.check(cancel)?;
                let Some(call) = expansions.root_call_site(expansion.file) else {
                    continue;
                };
                if call.file != file {
                    continue;
                }
                run_before_expansion_diagnostics_hook();
                let Some(inside) = self.db.expansion_diagnostics(expansion.file) else {
                    continue;
                };
                self.check(cancel)?;
                let index = self.cache.line_index(&expansion.text);
                // The note names the call the reader can open, not the compiler's
                // name for the document: the call is what produced the code and
                // what the author edits.
                let document = expansions::site_text(&self.vfs, call.file, call.range)
                    .unwrap_or_else(|| expansions::name(&self.vfs, expansion));
                for diagnostic in inside.as_ref() {
                    let mut diagnostic = diagnostic.clone();
                    let note = match &index {
                        Some(index) => {
                            let (line, column) = index
                                .position(diagnostic.range.start, seal_vfs::PositionEncoding::Utf8);
                            format!(
                                "in the expansion of `{document}` at line {}, column {}",
                                line + 1,
                                column + 1
                            )
                        }
                        None => format!("in the expansion of `{document}`"),
                    };
                    diagnostic.notes.push(note);
                    diagnostic.range = call.range;
                    output.push(diagnostic);
                }
            }
            Ok(output)
        })
    }

    /// Returns the declarations of the module `file` belongs to.
    ///
    /// Returns `None` when the file is not part of the project or when the file
    /// itself has no module (a file with no items). A file whose package is
    /// missing an input answers `None` too, instead of describing a program the
    /// project did not name.
    pub fn module_scope(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<ModuleScope>> {
        cancel.check()?;
        self.run(cancel, || {
            self.check(cancel)?;
            Ok(module_scope(&self.db, file))
        })
    }

    /// Returns the header diagnostics of `file`.
    ///
    /// Module-graph, duplicate-name, import, and re-export diagnostics are
    /// filtered to the requested file. Syntax diagnostics are not included:
    /// [`Analysis::syntax_diagnostics`] reports those. A file outside the
    /// project, or a package with a missing input, has no header diagnostics.
    pub fn header_diagnostics(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<Diagnostic>> {
        cancel.check()?;
        self.run(cancel, || {
            let Some(package) = self.db.package_of(file) else {
                return Ok(Vec::new());
            };
            let Some(diagnostics) = self.db.header_diagnostics(package) else {
                return Ok(Vec::new());
            };
            self.check(cancel)?;
            Ok(diagnostics.for_file(file).cloned().collect())
        })
    }

    /// Resolves the name at `offset` to its declaration.
    ///
    /// Only names the header phase binds answer: a declaration's own name, an
    /// import's local name, and a module declaration. A use inside a body is
    /// not resolved yet, so `None` there is an honest answer, not a failure.
    pub fn definition(
        &self,
        file: FileId,
        offset: u32,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<NavigationTarget>> {
        self.navigate(cancel, || navigation::definition(&self.db, file, offset))
    }

    /// Resolves the name at `offset` to the item that declares it.
    ///
    /// Declaration and definition coincide until traits and implementations
    /// distinguish them; both answer the same target today.
    pub fn declaration(
        &self,
        file: FileId,
        offset: u32,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<NavigationTarget>> {
        self.navigate(cancel, || navigation::declaration(&self.db, file, offset))
    }

    /// Resolves the name at `offset` to the declaration of its type.
    ///
    /// A name that denotes a type answers itself; a value or function name has
    /// no header-level type, so the answer is `None`.
    pub fn type_definition(
        &self,
        file: FileId,
        offset: u32,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<NavigationTarget>> {
        self.navigate(cancel, || {
            navigation::type_definition(&self.db, file, offset)
        })
    }

    /// Returns the inlay hints of a file at this revision.
    ///
    /// `None` means the file has no text. A file outside the project answers a
    /// complete empty list because no package can prove inferred facts for it;
    /// a project file whose package is incomplete answers `complete: false` so
    /// the caller can retry instead of clearing the editor.
    pub fn inlay_hints(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<InlayHints>> {
        cancel.check()?;
        self.run(cancel, || {
            self.check(cancel)?;
            let Some(text) = self.file_text(file) else {
                return Ok(None);
            };
            if text.is_empty() {
                return Ok(None);
            }
            let in_project = self.db.project().is_some() && self.db.package_of(file).is_some();
            if !in_project {
                return Ok(Some(InlayHints::new(Vec::new(), true)));
            }
            let Some(snapshot) = self.db.semantic_snapshot(file) else {
                return Ok(Some(InlayHints::new(Vec::new(), false)));
            };
            self.check(cancel)?;
            inlay_hints::build(&snapshot, &text, cancel).map(Some)
        })
    }

    /// Returns the completion items at `offset`.
    ///
    /// A suppressed context answers a complete empty list; a file outside the
    /// project still gets syntactic names and static catalogs. The result is
    /// `None` only when the file has no text.
    pub fn completion(
        &self,
        file: FileId,
        offset: u32,
        options: CompletionOptions,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<CompletionResult>> {
        // Completion turns its deadline into a partial answer, so only an
        // explicit client cancellation stops it before it starts.
        cancel.check_requested()?;
        let result = cancel.guard_partial(|| {
            salsa::Cancelled::catch(AssertUnwindSafe(|| {
                self.db.unwind_if_cancelled();
                completion::completion(
                    &self.db,
                    &self.vfs,
                    &self.cache,
                    file,
                    offset,
                    options,
                    cancel,
                )
            }))
            .unwrap_or(Err(Cancelled::Stale))
        });
        result.and_then(|value| value)
    }

    /// Resolves the documentation of a completion item's declaration.
    ///
    /// The target names the declaration by VFS path and name range, so the
    /// answer never depends on a stale cursor offset. An unknown path or range
    /// answers `None` instead of an error.
    pub fn resolve_completion(
        &self,
        target: &CompletionTarget,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<String>> {
        cancel.check()?;
        self.run(cancel, || {
            self.check(cancel)?;
            let Ok(path) = VfsPath::parse(&target.path) else {
                return Ok(None);
            };
            let Some(file) = self.vfs.file_id(&path) else {
                return Ok(None);
            };
            Ok(completion::resolve(&self.db, file, target.range))
        })
    }

    /// Returns the signature help of the call at `offset`.
    ///
    /// `None` means the caret is not inside a call's argument list, the callee
    /// resolves to no callable, or the file has no text. The result is never an
    /// empty help object, because the protocol has no such value. `previous`
    /// names the label the client had selected, which a retrigger keeps.
    pub fn signature_help(
        &self,
        file: FileId,
        offset: u32,
        previous: Option<&str>,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<SignatureHelp>> {
        // A client cancellation stops the request before it starts; a soft
        // deadline only degrades refinement, so it is not checked here.
        cancel.check_requested()?;
        let result = cancel.guard(|| {
            salsa::Cancelled::catch(AssertUnwindSafe(|| {
                self.db.unwind_if_cancelled();
                let Some(text) = self.file_text(file) else {
                    return Ok(None);
                };
                if text.is_empty() {
                    return Ok(None);
                }
                signature::signature_help(&self.db, file, &text, offset, previous, cancel)
            }))
            .unwrap_or(Err(Cancelled::Stale))
        });
        result.and_then(|value| value)
    }

    /// Returns the expansion document `file` is, with the call and template
    /// positions it came from.
    ///
    /// The answer names the provenance of a generated document: a real file
    /// has none. It is the query a feature uses to add the expansion note and
    /// to open the document behind a call.
    pub fn generated_in(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<GeneratedIn>> {
        cancel.check()?;
        self.run(cancel, || {
            Ok(hover::generated_in(&self.db, &self.vfs, file))
        })
    }

    /// Returns the expansions the calls in `file` produced, in production
    /// order.
    ///
    /// Every target names the generated document, its text, and the range of
    /// the call that produced it, so a surface can offer the document at the
    /// place the author can act on. A call written inside a generated document
    /// is not offered here: only the calls of `file` itself answer.
    pub fn expansion_targets(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Vec<ExpansionTarget>> {
        cancel.check()?;
        let Some(expansions) = self.run(cancel, || Ok(self.db.expansions()))? else {
            return Ok(Vec::new());
        };
        Ok(expansions::targets(&expansions, &self.vfs, file))
    }

    /// Returns the expansion at `offset` in `file`, when it is the `index`th
    /// expansion of that call.
    ///
    /// The offset may sit anywhere in the call, both ends included, so a caret
    /// at the end of the invocation still names the document it opened.
    pub fn expansion_target(
        &self,
        file: FileId,
        offset: u32,
        index: usize,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<ExpansionTarget>> {
        cancel.check()?;
        let Some(expansions) = self.run(cancel, || Ok(self.db.expansions()))? else {
            return Ok(None);
        };
        Ok(expansions::at(&expansions, &self.vfs, file, offset, index))
    }

    /// Returns the calls that produced the generated document `file`,
    /// outermost first.
    ///
    /// A real file has no path and answers `None`. The path is the address a
    /// client can resolve: the real file and the offsets of the calls, which
    /// stay meaningful across a revision that moves the document.
    pub fn expansion_path(
        &self,
        file: FileId,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<ExpansionPath>> {
        cancel.check()?;
        let Some(expansions) = self.run(cancel, || Ok(self.db.expansions()))? else {
            return Ok(None);
        };
        Ok(expansions::path_of(&expansions, file))
    }

    /// Returns the hover information of the name at `offset`.
    pub fn hover(
        &self,
        file: FileId,
        offset: u32,
        cancel: &CancellationToken,
    ) -> Cancellable<Option<Hover>> {
        self.navigate(cancel, || {
            hover::hover(&self.db, &self.workspace, &self.vfs, file, offset)
        })
    }

    fn navigate<T>(
        &self,
        cancel: &CancellationToken,
        feature: impl FnOnce() -> Option<T>,
    ) -> Cancellable<Option<T>> {
        cancel.check()?;
        self.run(cancel, || {
            self.check(cancel)?;
            Ok(feature())
        })
    }

    fn parse(&self, file: FileId) -> Option<Arc<Parse>> {
        self.db.parse(file)
    }

    fn check(&self, cancel: &CancellationToken) -> Cancellable<()> {
        self.db.unwind_if_cancelled();
        cancel.check()
    }

    /// Runs a feature in an ambient cancellation scope.
    ///
    /// A compiler checkpoint or a Salsa revision cancellation unwinds through
    /// the boundary and becomes the token's cancellation reason without leaving
    /// a memoized query behind. Non-cancellation panics propagate unchanged.
    fn run<T>(
        &self,
        cancel: &CancellationToken,
        body: impl FnOnce() -> Cancellable<T>,
    ) -> Cancellable<T> {
        let result = cancel.guard(|| {
            salsa::Cancelled::catch(AssertUnwindSafe(|| {
                self.check(cancel)?;
                body()
            }))
            .unwrap_or(Err(Cancelled::Stale))
        });
        result.and_then(|value| value)
    }
}

#[cfg(test)]
thread_local! {
    static BEFORE_EXPANSION_DIAGNOSTICS: RefCell<Option<Box<dyn FnOnce()>>> =
        const { RefCell::new(None) };
}

/// Installs a one-shot hook that runs before the next generated diagnostic
/// query on this thread.
///
/// The test uses it to inject a Salsa cancellation after the expansion query
/// has run, proving the feature boundary converts the unwind into
/// [`Cancelled::Stale`] instead of letting it escape to the dispatcher.
#[cfg(test)]
pub(crate) fn set_before_expansion_diagnostics_hook(hook: impl FnOnce() + 'static) {
    BEFORE_EXPANSION_DIAGNOSTICS.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
fn run_before_expansion_diagnostics_hook() {
    let hook = BEFORE_EXPANSION_DIAGNOSTICS.with(|slot| slot.borrow_mut().take());
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(not(test))]
fn run_before_expansion_diagnostics_hook() {}

/// Sorts and deduplicates a merged diagnostic list.
///
/// The order is total and independent of the order the phases emitted their
/// values: range, code, message, then severity. Two diagnostics that agree on
/// those fields are the same editor-visible diagnostic and are collapsed.
fn merge_diagnostics(mut diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    diagnostics.sort_by(|left, right| {
        left.range
            .start
            .cmp(&right.range.start)
            .then_with(|| left.range.end.cmp(&right.range.end))
            .then_with(|| left.cmp(right))
    });
    diagnostics.dedup();
    diagnostics
}

#[cfg(test)]
mod tests {
    use seal_ide_db::Severity;
    use seal_vfs::TextRange;

    use super::{Diagnostic, merge_diagnostics};

    fn diagnostic(start: u32, end: u32, code: Option<&str>, message: &str) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            code: code.map(str::to_owned),
            message: message.to_owned(),
            range: TextRange::new(start, end),
            ..Diagnostic::default()
        }
    }

    #[test]
    fn merged_diagnostics_are_ordered_and_deduplicated() {
        let first = diagnostic(0, 2, Some("E1"), "first");
        let later = diagnostic(5, 6, Some("E2"), "later");
        let merged = merge_diagnostics(vec![later.clone(), first.clone(), first.clone()]);
        assert_eq!(merged, vec![first, later]);
    }

    #[test]
    fn different_messages_at_the_same_range_are_kept() {
        let merged = merge_diagnostics(vec![
            diagnostic(1, 2, Some("E1"), "one"),
            diagnostic(1, 2, Some("E1"), "two"),
        ]);
        assert_eq!(merged.len(), 2);
    }
}
