//! Declarative macro definitions after compilation.
//!
//! The AST keeps a macro as written: a matcher group and template tokens. The
//! expander needs them compiled once - validated bindings, reachability of every
//! repetition, and a definition site for hygiene - so lowering compiles each
//! declaration exactly once and stores the result here. Expansion itself belongs
//! to the expander; this table only answers "what does this definition mean".

use seal_ast::MacroKind;
use seal_def::DefId;
use seal_expand::{DefSiteId, MacroDefinition};
use seal_hash::FxHashMap;
use seal_span::FileId;

use crate::ModuleId;

/// One compiled declarative macro.
///
/// The definition site names the module, file, package, and package instance of
/// the declaration. Every token written in the template carries a context built
/// from that site, which is what makes a local named in the template refer to
/// the definition's scope rather than the caller's.
#[derive(Clone, Debug)]
pub struct MacroDef {
    /// The output position the declaration promises.
    pub kind: MacroKind,
    /// The compiled rules, in source order.
    pub definition: MacroDefinition,
    /// The definition site used to build the expansion's contexts.
    pub def_site: DefSiteId,
    /// The module that declares the macro.
    pub module: ModuleId,
    /// The file that declares the macro, when it has one.
    pub file: Option<FileId>,
}

impl MacroDef {
    /// Returns `true` when the macro produces the given position.
    #[inline]
    pub fn produces(&self, kind: MacroKind) -> bool {
        self.kind == kind
    }
}

/// Every compiled macro definition, keyed by definition.
pub(crate) type MacroTable = FxHashMap<DefId, MacroDef>;
