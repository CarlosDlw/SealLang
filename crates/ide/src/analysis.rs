use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use seal_ide_db::{Diagnostic, Parse, RootDatabase};
use seal_vfs::{FileId, Vfs};
use seal_workspace::Workspace;

use crate::scopes::module_scope;
use crate::symbols::document_symbols;
use crate::{Cancellable, CancellationToken, Cancelled, DocumentSymbol, ModuleScope};

/// An immutable view of the world at one revision.
///
/// A snapshot is cheap to create and safe to move to a worker. It never blocks
/// the main loop on IO or on the client: it only reads its own database and VFS.
pub struct Analysis {
    db: RootDatabase,
    vfs: Arc<Vfs>,
    workspace: Arc<Workspace>,
    revision: u64,
}

impl Analysis {
    pub(crate) fn new(
        db: RootDatabase,
        vfs: Arc<Vfs>,
        workspace: Arc<Workspace>,
        revision: u64,
    ) -> Self {
        Self {
            db,
            vfs,
            workspace,
            revision,
        }
    }

    /// Returns the revision this snapshot observes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Returns the VFS snapshot.
    pub fn vfs(&self) -> &Arc<Vfs> {
        &self.vfs
    }

    /// Returns the workspace model.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Returns the effective text of a file.
    pub fn file_text(&self, file: FileId) -> Option<Arc<str>> {
        self.vfs.text(file).cloned()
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
            let mut symbols = Vec::new();
            for symbol in document_symbols(&parse) {
                self.check(cancel)?;
                symbols.push(symbol);
            }
            Ok(symbols)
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
            let Some(project) = self.db.project() else {
                return Ok(Vec::new());
            };
            let Some(package) = project.package_of_file(file) else {
                return Ok(Vec::new());
            };
            let Some(diagnostics) = self.db.header_diagnostics(package) else {
                return Ok(Vec::new());
            };
            self.check(cancel)?;
            Ok(diagnostics.for_file(file).cloned().collect())
        })
    }

    fn parse(&self, file: FileId) -> Option<Arc<Parse>> {
        self.db.parse(file)
    }

    fn check(&self, cancel: &CancellationToken) -> Cancellable<()> {
        self.db.unwind_if_cancelled();
        cancel.check()
    }

    /// Runs a feature, mapping a salsa unwind to [`Cancelled::Stale`].
    ///
    /// The unwind is caught exactly once, at the feature boundary, so no
    /// cancellation payload escapes into the dispatcher.
    fn run<T>(
        &self,
        cancel: &CancellationToken,
        body: impl FnOnce() -> Cancellable<T>,
    ) -> Cancellable<T> {
        salsa::Cancelled::catch(AssertUnwindSafe(|| {
            self.check(cancel)?;
            body()
        }))
        .map_err(|_| Cancelled::Stale)?
    }
}
