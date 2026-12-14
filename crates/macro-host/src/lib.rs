//! The compiler side of a supermacro: definition compilation and the host.
//!
//! The engine in `seal-expansion` runs one invocation. Something has to give it
//! a definition to run, and that something is a compiler: the definition's body
//! is checked against its package's declarations, lowered to MIR, and named by a
//! structural fingerprint. This crate is that half, and it is separate from the
//! driver for the same reason the engine is — two front ends need it, the
//! command line build and the language server, and neither owns the other.
//!
//! # What a caller gets
//!
//! [`host::DefinitionHost`] implements [`seal_hir::MacroHost`]. The front end
//! installs it while it lowers, so an item-position call runs during header
//! lowering and appends the declarations it produced. A definition compiles the
//! first time a package reaches one, and only then.
//!
//! Everything else here is the machinery that decision needs: the body cache of
//! a unit ([`unit`]), the persistent expansion cache of a build ([`cache`]), the
//! batch that runs a drain's invocations ([`pool`]), and the structural
//! fingerprint of a body ([`structure`]).
//!
//! # What a caller must provide
//!
//! A [`seal_session::Session`]. It owns the string table, the source map, the
//! diagnostic context, the target, the options and the query database; a front
//! end that has no build pipeline still has a session, and the language server
//! builds one. The host never reaches past it, so the same code serves a build,
//! a test and an editor.

#![warn(missing_docs)]

pub mod cache;
pub mod host;
pub mod pool;
pub mod query_cache;
pub mod structure;
pub mod temp;
pub mod unit;

// The short module names above are the crate's own; these aliases keep the
// internal call sites on the names they were written with, and let a front end
// reach one piece by its own word (`seal_macro_host::macro_cache`).
pub use cache as macro_cache;
pub use pool as macro_pool;
pub use unit as macro_unit;

// The engine's own modules, aliased to the names this crate's call sites use.
// They were written against these names inside the driver, and the aliases keep
// that shape while the code lives here.
pub use seal_expansion::EngineContext;
pub use seal_expansion::engine as expansion;
pub use seal_expansion::input as macro_input;
pub use seal_expansion::item_source as attribute_source;
pub use seal_expansion::policy as macro_policy;
pub use seal_expansion::runtime as expansion_runtime;
pub use seal_expansion::timings;
use seal_session::Session;

pub use host::DefinitionHost;

/// Returns the engine context a phase reads through.
///
/// The session owns the five facts the engine needs — the string table, the
/// source map, the diagnostic context, the target and the options — and this
/// view hands exactly those over. A phase builds it at the call site, so the
/// engine still cannot reach the rest of the build.
pub(crate) fn engine_context(session: &Session) -> EngineContext<'_> {
    EngineContext::from_session(session)
}
