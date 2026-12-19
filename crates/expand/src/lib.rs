//! The declarative macro expansion engine.
//!
//! This crate is a pure engine: it reads token trees, matches them, and emits
//! tokens with fresh syntax contexts. It has no access to files, environment,
//! network, the clock, or user code, and it does not allocate AST nodes. The
//! caller owns the world — modules, imports, visibility, and the fixed point
//! that appends generated items — and asks this crate one question at a time.
//!
//! # Lifetime of one expansion
//!
//! 1. A [`MacroDefinition`] is compiled once from the token trees the parser
//!    recorded. Compilation validates every rule and produces lints.
//! 2. [`Expander::expand`] flattens the call's argument trees, tries the rules
//!    in order, emits the first match's template, and records a trace.
//! 3. The caller parses the emitted tokens as a fragment in the declared
//!    grammar and lowers them.
//!
//! # Determinism
//!
//! Marks come from a counter, rules and captures are ordered vectors, and no
//! decision depends on hash iteration. Two clean builds of the same source
//! produce identical tokens, contexts, marks, and traces.
//!
//! # Example
//!
//! ```text
//! let compiled = seal_expand::compile(&source, &Limits::LANGUAGE, &interner)?;
//! let mut expander = seal_expand::Expander::new(&interner);
//! let expansion = expander.expand(
//!     &compiled.definition,
//!     arguments,
//!     caller_ctx,
//!     call_site,
//!     None,
//!     &mut budget,
//! )?;
//! ```

#![warn(missing_docs)]

mod definition;
mod error;
mod hygiene;
mod ident;
mod limits;
mod matcher;
mod print;
mod template;
mod token_tree;
mod trace;

#[cfg(test)]
mod tests;

use std::ops::Deref;
use std::sync::Arc;

use seal_ast::{MacroKind, TokenTree};
use seal_hash::{Fingerprint, StableHasher};
use seal_lexer::Token;
use seal_parser::{FragmentKind, StopSet, try_parse_fragment};
use seal_span::Span;
use seal_symbol::{Interner, SyntaxContextId};

pub use definition::{
    CaptureInfo, CompileResult, CompiledDefinition, Lint, MacroDefinition, MacroSource,
    MatcherNode, NodeList, RepeatOp, Rule, RuleSource, compile, fingerprint_matcher,
};
pub use error::{ExpandError, RuleAttempt};
pub use hygiene::{
    ContextInfo, ContextKey, ContextSnapshot, DefSite, DefSiteId, Hygiene, HygieneError, MarkId,
};
pub use ident::{IdentPart, IdentTemplate};
pub use limits::{Budget, LimitKind, Limits};
pub use matcher::{Captures, Input, MatchOutcome, Value, try_match};
pub use print::{Printed, print_tokens, print_tokens_spanned, print_tree, spelling, token_text};
pub use template::{EmitContext, Template, TemplatePart, emit, emit as emit_template};
pub use token_tree::{
    MAX_TREE_DEPTH, TreeError, build, close_kind, delimiter_of_close, delimiter_of_open, flatten,
    flatten_into, matching_delimiters, open_kind, token_count,
};
pub use trace::{CaptureRecord, ExpansionRecord, TraceId, TraceTable};

/// The result of one successful expansion.
#[derive(Clone, Debug, PartialEq)]
pub struct Expansion {
    /// The emitted tokens, in source order.
    pub tokens: Vec<Token>,
    /// The output position the template declared.
    pub kind: MacroKind,
    /// The mark allocated for this expansion.
    pub mark: MarkId,
    /// The context this expansion's body tokens carry.
    pub ctx: SyntaxContextId,
    /// The trace identifier of this expansion.
    pub trace: TraceId,
    /// The captures that supplied the template.
    pub captures: Vec<CaptureRecord>,
}

/// How an expansion engine holds the symbol table it resolves names with.
#[derive(Clone)]
enum InternerRef<'a> {
    /// Borrowed for one synchronous compilation.
    Borrowed(&'a Interner),
    /// Shared with a cached lowering snapshot that outlives one call.
    Shared(Arc<Interner>),
}

impl Deref for InternerRef<'_> {
    type Target = Interner;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(interner) => interner,
            Self::Shared(interner) => interner,
        }
    }
}

/// The expansion engine.
///
/// One engine lives for one compilation. [`Expander::reset`] returns it to its
/// initial state; reusing it across compilations without a reset would let a
/// previous run's marks leak into the next one.
#[derive(Clone)]
pub struct Expander<'a> {
    interner: InternerRef<'a>,
    hygiene: Hygiene,
    traces: TraceTable,
    limits: Limits,
}

impl std::fmt::Debug for Expander<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Expander")
            .field("limits", &self.limits)
            .field("contexts", &self.hygiene.len())
            .field("traces", &self.traces.len())
            .finish_non_exhaustive()
    }
}

impl<'a> Expander<'a> {
    /// Creates an engine with the language limits.
    pub fn new(interner: &'a Interner) -> Self {
        Self::with_limits(interner, Limits::LANGUAGE)
    }

    /// Creates an engine with explicit limits, for tests and tooling.
    pub fn with_limits(interner: &'a Interner, limits: Limits) -> Self {
        Self {
            interner: InternerRef::Borrowed(interner),
            hygiene: Hygiene::new(),
            traces: TraceTable::new(),
            limits,
        }
    }

    /// Creates an engine over an intern table shared with a cached snapshot.
    pub fn shared(interner: Arc<Interner>) -> Self {
        Self::with_limits_shared(interner, Limits::LANGUAGE)
    }

    /// Creates an engine over a shared intern table with explicit limits.
    pub fn with_limits_shared(interner: Arc<Interner>, limits: Limits) -> Self {
        Self {
            interner: InternerRef::Shared(interner),
            hygiene: Hygiene::new(),
            traces: TraceTable::new(),
            limits,
        }
    }

    /// Returns an owned copy that no longer borrows its intern table.
    ///
    /// A snapshot always owns its intern table, so the conversion is an
    /// identity after the shared handle is installed.
    pub fn into_owned(self) -> Option<Expander<'static>> {
        let Self {
            interner,
            hygiene,
            traces,
            limits,
        } = self;
        let InternerRef::Shared(interner) = interner else {
            return None;
        };
        Some(Expander {
            interner: InternerRef::Shared(interner),
            hygiene,
            traces,
            limits,
        })
    }

    /// Returns the limits the engine enforces.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Returns the context table.
    pub fn hygiene(&self) -> &Hygiene {
        &self.hygiene
    }

    /// Returns the context table mutably, for the caller that interns sites.
    pub fn hygiene_mut(&mut self) -> &mut Hygiene {
        &mut self.hygiene
    }

    /// Returns the trace table.
    pub fn traces(&self) -> &TraceTable {
        &self.traces
    }

    /// Returns the intern table the engine was built with.
    pub fn interner(&self) -> &Interner {
        &self.interner
    }

    /// Interns a definition site.
    pub fn intern_def_site(&mut self, site: DefSite) -> DefSiteId {
        self.hygiene.intern_site(site)
    }

    /// Discards every context, mark, and trace.
    pub fn reset(&mut self) {
        self.hygiene.reset();
        self.traces.reset();
    }

    /// Expands one call.
    ///
    /// `arguments` are the trees between the call's delimiters; the outer
    /// delimiter is transparent and is not part of the matcher. `caller_ctx` is
    /// the context of the call's name token, `call_site` is the call's span, and
    /// `parent` is the trace of the expansion that contains the call.
    pub fn expand(
        &mut self,
        definition: &MacroDefinition,
        arguments: &[TokenTree],
        caller_ctx: SyntaxContextId,
        call_site: Span,
        parent: Option<TraceId>,
        budget: &mut Budget,
    ) -> Result<Expansion, ExpandError> {
        budget.enter().map_err(|kind| ExpandError::Budget {
            span: call_site,
            kind,
            limit: budget.limit(kind),
            chain: Vec::new(),
        })?;
        let result =
            self.expand_inner(definition, arguments, caller_ctx, call_site, parent, budget);
        budget.leave();
        result
    }

    fn expand_inner(
        &mut self,
        definition: &MacroDefinition,
        arguments: &[TokenTree],
        caller_ctx: SyntaxContextId,
        call_site: Span,
        parent: Option<TraceId>,
        budget: &mut Budget,
    ) -> Result<Expansion, ExpandError> {
        let tokens = flatten(arguments);
        let input = Input::new(tokens);
        let (rule_index, captures) =
            match try_match(&definition.rules, &input, budget, &self.interner)? {
                MatchOutcome::Matched { rule, captures } => (rule, captures),
                MatchOutcome::NoMatch { attempts } => {
                    return Err(ExpandError::NoRule {
                        span: call_site,
                        attempts,
                    });
                }
            };
        let rule = &definition.rules[rule_index];
        let (ctx, mark) = self.hygiene.fresh(definition.def_site);
        let mut emit_context = EmitContext {
            captures: &rule.captures,
            values: &captures,
            ctx,
            definition_ctx: definition.def_ctx,
            caller_ctx,
            interner: &self.interner,
            budget,
        };
        let emitted = template::emit(&rule.template, &mut emit_context)?;

        if rule.template.has_splice() {
            let kind = FragmentKind::of_macro(definition.kind);
            if let Err(error) = try_parse_fragment(kind, &emitted, StopSet::new(), &self.interner) {
                let span = rule
                    .template
                    .splices()
                    .first()
                    .copied()
                    .unwrap_or(call_site);
                return Err(ExpandError::SpliceParse {
                    span,
                    message: error.message,
                });
            }
        }

        let captures = capture_records(rule, &captures);
        let trace = self.traces.record(ExpansionRecord {
            id: TraceId::default(),
            macro_name: definition.name,
            rule_index,
            call_site,
            parent,
            mark,
            ctx,
            template_span: rule.span,
            argument_fingerprint: argument_fingerprint(&input),
            captures: captures.clone(),
        });
        Ok(Expansion {
            tokens: emitted,
            kind: definition.kind,
            mark,
            ctx,
            trace,
            captures,
        })
    }
}

/// Builds the trace records for one expansion.
fn capture_records(rule: &Rule, values: &Captures) -> Vec<CaptureRecord> {
    rule.captures
        .iter()
        .map(|capture| {
            let mut tokens = Vec::new();
            if let Some(value) = values.value(capture.index) {
                collect_leaves(value, &mut tokens);
            }
            CaptureRecord {
                name: capture.name,
                kind: capture.kind,
                span: capture.span,
                tokens,
            }
        })
        .collect()
}

/// Appends every leaf of a capture value in match order.
fn collect_leaves(value: &Value, out: &mut Vec<Token>) {
    match value {
        Value::Empty => {}
        Value::Leaf(tokens) => out.extend_from_slice(tokens),
        Value::List(items) => {
            for item in items {
                collect_leaves(item, out);
            }
        }
    }
}

/// Returns a fingerprint of argument tokens that ignores spans and contexts.
pub fn argument_fingerprint(input: &Input) -> Fingerprint {
    let mut hasher = StableHasher::new();
    for token in input.tokens() {
        print::hash_token(token, &mut hasher);
    }
    hasher.finish()
}
