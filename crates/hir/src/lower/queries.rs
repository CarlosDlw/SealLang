//! Answering a macro's type query from the live lowering pass.
//!
//! A query is asked while an expansion runs, which means the pass is suspended
//! in the middle of lowering the call site. That position is exactly the one a
//! written type needs: the current module, file, imports, and generic scopes are
//! the enclosing item's, and the context-to-site table maps a macro-built token
//! back to the definition site it resolves in.
//!
//! The pass therefore answers the query itself instead of a second resolver.
//! There is one implementation of every type rule, so a resolved type cannot
//! disagree with the type the pass would lower for the same annotation at the
//! same place. The query is the only part that differs: diagnostics are captured
//! and turned into a value, and the records a source type would add to the tree
//! are skipped, because the type exists only inside the invocation.

use std::io;
use std::sync::{Arc, Mutex};

use seal_ast::{CaptureKind, TraitPath};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_lexer::Token;
use seal_parser::{FragmentKind, FragmentRoot, StopSet, try_parse_fragment};
use seal_span::{SourceMap, Span};
use seal_ty::TraitRef;

use super::Lowering;
use super::ast_ref::AstRef;
use crate::{TypeQueries, TypeQueryError, TypeQueryKind};

/// Collects the diagnostics one query emits.
///
/// The emitter is shared so the caller keeps a handle after the context that
/// owns it moves into the pass. A query never re-emits these: they are the
/// reason its answer is a value.
#[derive(Clone, Default)]
struct Collector(Arc<Mutex<Vec<Diagnostic>>>);

impl Collector {
    fn diagnostics(&self) -> Vec<Diagnostic> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

impl Emitter for Collector {
    fn emit(&mut self, diagnostic: &Diagnostic, _source_map: &SourceMap) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(diagnostic.clone());
        Ok(())
    }
}

impl TypeQueries for Lowering<'_> {
    fn resolve_type(
        &mut self,
        tokens: &[Token],
        span: Span,
    ) -> Result<seal_ty::TyId, TypeQueryError> {
        let fragment = match try_parse_fragment(
            FragmentKind::Capture(CaptureKind::Ty),
            tokens,
            StopSet::new(),
            self.interner,
        ) {
            Ok(fragment) => fragment,
            Err(error) => {
                return Err(TypeQueryError::new(
                    TypeQueryKind::NotAType,
                    error.message,
                    error.span,
                ));
            }
        };
        let FragmentRoot::Type(ty) = fragment.root else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotAType,
                "the tokens do not form one type",
                span,
            ));
        };
        // The probe parser tolerates trailing tokens so a capture can stop at
        // its matcher's boundary. A query is the whole view, so a token after
        // the type means the view is not a type.
        if let Some(extra) = tokens.get(fragment.consumed) {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotAType,
                "unexpected token after the type",
                extra.span,
            ));
        }

        let collector = Collector::default();
        let captured = DiagCtxt::new(Box::new(collector.clone()), Arc::new(SourceMap::new()));
        let previous_ast = std::mem::replace(&mut self.ast, AstRef::owned(fragment.ast));
        let previous_suppress = std::mem::replace(&mut self.suppress_projection_errors, false);
        let previous_query = self.query_dcx.replace(captured);
        debug_assert!(
            previous_query.is_none(),
            "a type query cannot start while another one runs"
        );
        let lowered = self.lower_type(ty);
        self.query_dcx = previous_query;
        self.suppress_projection_errors = previous_suppress;
        self.ast = previous_ast;

        let diagnostics = collector.diagnostics();
        if let Some(diagnostic) = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.level().is_error())
        {
            return Err(refusal(diagnostic, span));
        }
        // A failure that was already reported at its declaration (a poisoned
        // import, for example) returns the error type without a new diagnostic.
        if lowered == self.hir.ty_ctxt().error_ty() {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotFound,
                "the type did not resolve",
                span,
            ));
        }
        Ok(lowered)
    }

    fn resolve_trait(
        &mut self,
        self_ty: seal_ty::TyId,
        tokens: &[Token],
        span: Span,
    ) -> Result<TraitRef, TypeQueryError> {
        let fragment = match try_parse_fragment(
            FragmentKind::Capture(CaptureKind::Path),
            tokens,
            StopSet::new(),
            self.interner,
        ) {
            Ok(fragment) => fragment,
            Err(error) => {
                return Err(TypeQueryError::new(
                    TypeQueryKind::NotATrait,
                    error.message,
                    error.span,
                ));
            }
        };
        let FragmentRoot::Path(path) = fragment.root else {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotATrait,
                "the tokens do not form one trait path",
                span,
            ));
        };
        if let Some(extra) = tokens.get(fragment.consumed) {
            return Err(TypeQueryError::new(
                TypeQueryKind::NotATrait,
                "unexpected token after the trait name",
                extra.span,
            ));
        }
        // A trait bound is one name resolved through imports, so a path with a
        // qualifier is not a trait the language can name in this position. The
        // answer says so instead of silently picking the last segment.
        if path.absolute || !path.segments.is_empty() {
            return Err(TypeQueryError::new(
                TypeQueryKind::Unsupported,
                "a trait here is one name; import the trait or write its name",
                path.span,
            ));
        }
        let ctx = tokens
            .first()
            .map_or(seal_symbol::SyntaxContextId::ROOT, |token| token.ctx);
        let trait_path = TraitPath {
            name: path.root,
            name_span: path.root_span,
            ctx,
            args: path.args,
            span: path.span,
        };

        let collector = Collector::default();
        let captured = DiagCtxt::new(Box::new(collector.clone()), Arc::new(SourceMap::new()));
        let previous_ast = std::mem::replace(&mut self.ast, AstRef::owned(fragment.ast));
        let previous_suppress = std::mem::replace(&mut self.suppress_projection_errors, false);
        let previous_query = self.query_dcx.replace(captured);
        debug_assert!(
            previous_query.is_none(),
            "a trait query cannot start while another one runs"
        );
        let lowered = self.lower_bound_trait_path(&trait_path, Some(self_ty));
        self.query_dcx = previous_query;
        self.suppress_projection_errors = previous_suppress;
        self.ast = previous_ast;

        let diagnostics = collector.diagnostics();
        if let Some(diagnostic) = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.level().is_error())
        {
            return Err(refusal(diagnostic, span));
        }
        let lowered = lowered.ok_or_else(|| {
            TypeQueryError::new(TypeQueryKind::NotFound, "the trait did not resolve", span)
        })?;
        Ok(TraitRef::new(lowered.trait_def, self_ty, lowered.args).with_bindings(lowered.bindings))
    }
}

/// Turns the first diagnostic of a query into a refusal value.
fn refusal(diagnostic: &Diagnostic, fallback: Span) -> TypeQueryError {
    let span = diagnostic
        .labels()
        .first()
        .map_or(fallback, |label| label.span);
    let code = diagnostic.code().map_or("", |code| code.as_str());
    TypeQueryError::new(classify(code), diagnostic.message().to_owned(), span)
}

/// Maps the pass's error code onto the query vocabulary.
///
/// The codes already distinguish every reason a type cannot be answered here, so
/// a query reuses them instead of inventing a parallel classification. The
/// mapping is the one the design documents: a missing or ambiguous name is about
/// the target, a parameter or projection outside its context is about the phase,
/// and an unsupported form says the phase sees the type but cannot use it.
fn classify(code: &str) -> TypeQueryKind {
    match code {
        "E2105" => TypeQueryKind::Ambiguous,
        "E2055" => TypeQueryKind::PhaseUnavailable,
        "E3123" | "E3129" => TypeQueryKind::PhaseUnavailable,
        "E3087" | "E3089" | "E2052" => TypeQueryKind::Unsupported,
        "E2011" | "E2027" => TypeQueryKind::NotAType,
        "E2060" => TypeQueryKind::NotATrait,
        _ => TypeQueryKind::NotFound,
    }
}
