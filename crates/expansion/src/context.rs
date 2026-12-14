//! What a run needs from whoever drives it.
//!
//! The engine used to take a `&Session`, which is the driver's whole build
//! state: the pipeline, the caches, the plan, the emitter. A run needs five
//! things from it — the string table, the source map, the diagnostic context,
//! the target and the options — and none of the rest. Naming those five is what
//! lets a second front end drive the engine without owning a build.

use std::sync::Arc;

use seal_diagnostics::DiagCtxt;
use seal_session::{Options, Session};
use seal_span::SourceMap;
use seal_symbol::Interner;
use seal_target::TargetSpec;

/// The build facts one invocation reads.
///
/// Every field is a borrow: the context is built at the call site and dropped
/// when the run returns, so it can never outlive the build that owns the tables.
pub struct EngineContext<'a> {
    interner: &'a Arc<Interner>,
    source_map: &'a Arc<SourceMap>,
    diag: &'a DiagCtxt,
    target: &'a TargetSpec,
    options: &'a Options,
}

impl<'a> EngineContext<'a> {
    /// Builds a context from the five facts a run reads.
    pub fn new(
        interner: &'a Arc<Interner>,
        source_map: &'a Arc<SourceMap>,
        diag: &'a DiagCtxt,
        target: &'a TargetSpec,
        options: &'a Options,
    ) -> Self {
        Self {
            interner,
            source_map,
            diag,
            target,
            options,
        }
    }

    /// Builds a context over a build session.
    ///
    /// The driver's session is one possible owner of the five facts, not the
    /// only one: the language server and a test both use this constructor with a
    /// session of their own, and a caller that has the facts already uses
    /// [`EngineContext::new`].
    pub fn from_session(session: &'a Session) -> Self {
        Self::new(
            session.interner(),
            session.source_map(),
            session.diag(),
            session.target(),
            session.options(),
        )
    }

    /// Returns the table that resolves the program's strings.
    pub fn interner(&self) -> &Arc<Interner> {
        self.interner
    }

    /// Returns the map every span belongs to.
    pub fn source_map(&self) -> &Arc<SourceMap> {
        self.source_map
    }

    /// Returns the context diagnostics are reported to.
    pub fn diag(&self) -> &DiagCtxt {
        self.diag
    }

    /// Returns the target the build compiles for.
    pub fn target(&self) -> &TargetSpec {
        self.target
    }

    /// Returns the options the build was configured with.
    pub fn options(&self) -> &Options {
        self.options
    }
}
