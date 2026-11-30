//! Declarative macro definitions after compilation.
//!
//! The AST keeps a macro as written: a matcher group and template tokens. The
//! expander needs them compiled once - validated bindings, reachability of every
//! repetition, and a definition site for hygiene - so lowering compiles each
//! declaration exactly once and stores the result here. Expansion itself belongs
//! to the expander; this table only answers "what does this definition mean".

use seal_ast::MacroKind;
use seal_def::DefId;
use seal_expand::{DefSiteId, MacroDefinition, MarkId, TraceId};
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
    /// The generated unit that declared the macro, when an expansion produced
    /// it.
    ///
    /// A macro and the other declarations of its unit share a scope, so this is
    /// what lets two generated macros call each other by spelling even when
    /// their names are private. `None` for a macro written in source, whose
    /// unit is the caller's own.
    pub(crate) group: Option<usize>,
    /// The rules as the source spells them, printed canonically.
    ///
    /// A tool that documents or compares a definition needs the matcher and
    /// template text, not the compiled nodes: the text is what a reader can
    /// reproduce, and it carries no spans or comments.
    pub rules: Vec<MacroRuleText>,
}

/// One macro rule rendered for tools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroRuleText {
    /// The matcher, printed with its delimiters.
    pub matcher: String,
    /// The template, printed with its delimiters and semicolons.
    pub template: String,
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

/// One completed expansion, in the order it ran.
///
/// The record is what lets a tool answer "where did this come from": the call
/// site, the definition, the mark and syntax context the body carries, and the
/// trace identifier the engine allocated for it.
#[derive(Clone, Debug)]
pub struct ExpansionRecord {
    /// The macro that produced the tokens.
    pub definition: DefId,
    /// The span of the call that triggered it, including its argument group.
    pub call_span: seal_span::Span,
    /// The span of the macro path in the call, without the arguments.
    pub call_path: seal_span::Span,
    /// The context every template token carries.
    pub ctx: seal_symbol::SyntaxContextId,
    /// The mark allocated for this expansion.
    pub mark: MarkId,
    /// The trace identifier of this expansion.
    pub trace: TraceId,
    /// The index of the rule that matched, zero-based.
    pub rule_index: usize,
    /// The trace of the expansion that contains this call, when it is nested.
    pub parent: Option<u32>,
    /// What the call produced.
    pub kind: MacroKind,
    /// The fingerprint of the argument tokens the call passed, ignoring spans
    /// and contexts. Two calls with the same macro and the same arguments are
    /// the same step of an expansion chain.
    pub arguments: seal_hash::Fingerprint,
    /// The captures the call supplied, in matcher order.
    pub captures: Vec<MacroCapture>,
    /// The tokens the template printed, rendered the way `seal expand` shows
    /// them.
    pub printed: String,
}

/// One capture as the call supplied it.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroCapture {
    /// The capture name, without the leading `$`.
    pub name: seal_symbol::Symbol,
    /// The capture grammar, as the matcher spells it.
    pub kind: &'static str,
    /// The capture's position in the matcher.
    pub span: seal_span::Span,
    /// The source extent the call supplied, when its tokens carry one.
    pub extent: seal_span::Span,
    /// The tokens the capture matched, printed for the tool that reads this
    /// record.
    pub tokens: String,
}
