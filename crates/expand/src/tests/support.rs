//! Fixtures shared by the engine tests.
//!
//! A fixture owns one symbol table, one source map, and one diagnostic context.
//! Test sources are lexed into it, so spans, contexts, and symbols are real and
//! the engine sees exactly what the compiler will hand it.

use std::io;
use std::sync::{Arc, Mutex};

use seal_ast::{MacroKind, TokenTree};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_lexer::{Token, TokenKind};
use seal_span::{FileName, SourceFile, SourceMap, Span};
use seal_symbol::{Interner, SyntaxContextId};

use crate::{
    Budget, CompileResult, DefSiteId, ExpandError, Expander, Expansion, Limits, MacroDefinition,
    MacroSource, RuleSource, TraceId, TreeError, build, compile, print_tokens, spelling,
};

/// Collects diagnostics so a test can assert that lexing stayed clean.
#[derive(Clone, Default)]
struct Collector(Arc<Mutex<Vec<Diagnostic>>>);

impl Emitter for Collector {
    fn emit(&mut self, diagnostic: &Diagnostic, _source_map: &SourceMap) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(diagnostic.clone());
        Ok(())
    }
}

impl Collector {
    fn diagnostics(&self) -> Vec<Diagnostic> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

/// One test's compilation context.
pub(crate) struct Fixture {
    pub(crate) interner: Interner,
    pub(crate) dcx: DiagCtxt,
    pub(crate) map: Arc<SourceMap>,
    collector: Collector,
}

impl Fixture {
    /// Creates an empty fixture.
    pub(crate) fn new() -> Self {
        let map = Arc::new(SourceMap::new());
        let collector = Collector::default();
        let dcx = DiagCtxt::new(Box::new(collector.clone()), Arc::clone(&map));
        Self {
            interner: Interner::new(),
            dcx,
            map,
            collector,
        }
    }

    /// Returns the diagnostics reported so far.
    pub(crate) fn diagnostics(&self) -> Vec<Diagnostic> {
        self.collector.diagnostics()
    }

    /// Lexes `text` into a file of its own and returns the tokens before `Eof`.
    pub(crate) fn tokens(&self, text: &str) -> Vec<Token> {
        self.lexed(text).tokens
    }

    /// Lexes `text` and returns the significant tokens, asserting a clean lex.
    pub(crate) fn lexed(&self, text: &str) -> seal_lexer::Lexed {
        // The file name is derived from the text, so lexing the same text twice
        // returns the same file and the same spans, while different texts never
        // share a file. Tests compare tokens with the trees built from them.
        let name = FileName::virtual_name(format!("fixture-{text:?}"));
        let id = self
            .map
            .add_file(name, text.to_owned())
            .expect("fixture source registers");
        let file: Arc<SourceFile> = self.map.file(id).expect("fixture file exists");
        let lexed = seal_lexer::lex(&file, &self.dcx, &self.interner);
        let diagnostics = self.diagnostics();
        assert!(
            diagnostics.is_empty(),
            "fixture lexing reported {:?} for {text:?}",
            diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code(), diagnostic.message()))
                .collect::<Vec<_>>()
        );
        seal_lexer::Lexed {
            tokens: lexed
                .tokens
                .into_iter()
                .filter(|token| token.kind != TokenKind::Eof)
                .collect(),
            trivia: lexed.trivia,
        }
    }

    /// Builds token trees from `text`.
    pub(crate) fn trees(&self, text: &str) -> Vec<TokenTree> {
        self.try_trees(text).expect("fixture is balanced")
    }

    /// Builds token trees, reporting the tree error.
    pub(crate) fn try_trees(&self, text: &str) -> Result<Vec<TokenTree>, TreeError> {
        build(&self.tokens(text))
    }

    /// Turns one rule text into a rule source.
    pub(crate) fn rule(&self, text: &str) -> RuleSource {
        let mut trees = self.trees(text).into_iter();
        let matcher = trees
            .next()
            .expect("a rule text starts with a matcher group");
        let rest: Vec<TokenTree> = trees.collect();
        let template = match rest.first() {
            Some(TokenTree::Token(token)) if token.kind == TokenKind::FatArrow => {
                rest[1..].to_vec()
            }
            _ => rest,
        };
        RuleSource {
            span: matcher.span(),
            matcher,
            template,
        }
    }

    /// Compiles a definition from rule texts.
    pub(crate) fn try_definition(&self, kind: MacroKind, rules: &[&str]) -> CompileResult {
        self.try_definition_with(kind, rules, Limits::LANGUAGE)
    }

    /// Compiles a definition with explicit limits.
    pub(crate) fn try_definition_with(
        &self,
        kind: MacroKind,
        rules: &[&str],
        limits: Limits,
    ) -> CompileResult {
        let source = MacroSource {
            name: self.interner.intern("sample"),
            kind,
            def_site: DefSiteId::ROOT,
            def_ctx: seal_symbol::SyntaxContextId::ROOT,
            rules: rules.iter().map(|text| self.rule(text)).collect(),
        };
        compile(&source, &limits, &self.interner)
    }

    /// Compiles a definition at an explicit site, failing the test if rejected.
    pub(crate) fn definition_at(
        &self,
        site: DefSiteId,
        kind: MacroKind,
        rules: &[&str],
    ) -> MacroDefinition {
        let source = MacroSource {
            name: self.interner.intern("sample"),
            kind,
            def_site: site,
            def_ctx: seal_symbol::SyntaxContextId::ROOT,
            rules: rules.iter().map(|text| self.rule(text)).collect(),
        };
        match compile(&source, &Limits::LANGUAGE, &self.interner) {
            Ok(compiled) => compiled.definition,
            Err(errors) => panic!(
                "definition was rejected: {:?}",
                errors
                    .iter()
                    .map(|error| (error.code().code(), error.message()))
                    .collect::<Vec<_>>()
            ),
        }
    }

    /// Compiles a definition, failing the test if it is rejected.
    pub(crate) fn definition(&self, kind: MacroKind, rules: &[&str]) -> MacroDefinition {
        match self.try_definition(kind, rules) {
            Ok(compiled) => compiled.definition,
            Err(errors) => panic!(
                "definition was rejected: {:?}",
                errors
                    .iter()
                    .map(|error| (error.code().code(), error.message()))
                    .collect::<Vec<_>>()
            ),
        }
    }

    /// Compiles a definition with explicit limits, failing the test if rejected.
    pub(crate) fn definition_with(
        &self,
        kind: MacroKind,
        rules: &[&str],
        limits: Limits,
    ) -> MacroDefinition {
        match self.try_definition_with(kind, rules, limits) {
            Ok(compiled) => compiled.definition,
            Err(errors) => panic!(
                "definition was rejected: {:?}",
                errors
                    .iter()
                    .map(|error| (error.code().code(), error.message()))
                    .collect::<Vec<_>>()
            ),
        }
    }

    /// Asserts that a definition is rejected with `code` and returns the errors.
    pub(crate) fn expect_definition_error(
        &self,
        kind: MacroKind,
        rules: &[&str],
        code: &str,
    ) -> Vec<ExpandError> {
        let errors = match self.try_definition(kind, rules) {
            Ok(_) => panic!("definition was accepted, expected {code}"),
            Err(errors) => errors,
        };
        let codes = errors
            .iter()
            .map(|error| error.code().code())
            .collect::<Vec<_>>();
        assert!(codes.contains(&code), "expected {code}, got {codes:?}");
        errors
    }

    /// Expands one call with language limits.
    pub(crate) fn call<'a>(&'a self, definition: &MacroDefinition, arguments: &str) -> Expand<'a> {
        self.call_with(definition, arguments, Limits::LANGUAGE, None)
    }

    /// Expands one call with explicit limits and caller context.
    pub(crate) fn call_with<'a>(
        &'a self,
        definition: &MacroDefinition,
        arguments: &str,
        limits: Limits,
        caller: Option<SyntaxContextId>,
    ) -> Expand<'a> {
        let mut expander = Expander::with_limits(&self.interner, limits);
        let result = self.expand_in(&mut expander, definition, arguments, caller, None);
        Expand { result, expander }
    }

    /// Expands a call through an existing engine.
    pub(crate) fn expand_in(
        &self,
        expander: &mut Expander<'_>,
        definition: &MacroDefinition,
        arguments: &str,
        caller: Option<SyntaxContextId>,
        parent: Option<TraceId>,
    ) -> Result<Expansion, ExpandError> {
        self.expand_raw(expander, definition, &self.trees(arguments), caller, parent)
    }

    /// Expands a call from token trees the test built itself.
    pub(crate) fn expand_raw(
        &self,
        expander: &mut Expander<'_>,
        definition: &MacroDefinition,
        arguments: &[TokenTree],
        caller: Option<SyntaxContextId>,
        parent: Option<TraceId>,
    ) -> Result<Expansion, ExpandError> {
        let mut budget = Budget::new(*expander.limits());
        expander.expand(
            definition,
            arguments,
            caller.unwrap_or(SyntaxContextId::ROOT),
            Span::default(),
            parent,
            &mut budget,
        )
    }

    /// Returns the source spelling of one token.
    pub(crate) fn spelling(&self, token: Token) -> String {
        match token.kind {
            TokenKind::Ident(symbol) => self.interner.resolve(symbol).to_owned(),
            TokenKind::Int { .. }
            | TokenKind::Float { .. }
            | TokenKind::Str(_)
            | TokenKind::CStr(_)
            | TokenKind::Char(_)
            | TokenKind::Byte(_)
            | TokenKind::Backtick(_)
            | TokenKind::Lifetime(_) => print_tokens(&[token], &self.interner).trim().to_owned(),
            kind => spelling(kind).map_or_else(|| format!("{kind:?}"), str::to_owned),
        }
    }

    /// Returns the source spelling of every token.
    pub(crate) fn spellings(&self, tokens: &[Token]) -> Vec<String> {
        tokens.iter().map(|token| self.spelling(*token)).collect()
    }

    /// Prints tokens with the canonical printer.
    pub(crate) fn printed(&self, tokens: &[Token]) -> String {
        print_tokens(tokens, &self.interner)
    }

    /// Asserts that the flattened tokens spell `expected`.
    pub(crate) fn assert_spelling(&self, tokens: &[Token], expected: &str) {
        let found = self.spellings(tokens);
        let wanted: Vec<&str> = expected.split_whitespace().collect();
        assert_eq!(found, wanted, "unexpected tokens");
    }

    /// Returns `true` when the tokens spell `expected`.
    pub(crate) fn spells(&self, tokens: &[Token], expected: &str) -> bool {
        self.spellings(tokens) == expected.split_whitespace().collect::<Vec<_>>()
    }
}

/// An expansion result together with the engine that produced it.
pub(crate) struct Expand<'a> {
    pub(crate) result: Result<Expansion, ExpandError>,
    #[allow(dead_code)]
    pub(crate) expander: Expander<'a>,
}

impl Expand<'_> {
    /// Returns the expansion, failing the test with the error.
    pub(crate) fn ok(self) -> Expansion {
        match self.result {
            Ok(expansion) => expansion,
            Err(error) => panic!(
                "expansion failed: {} {}",
                error.code().code(),
                error.message()
            ),
        }
    }

    /// Returns the error, failing the test when the expansion succeeded.
    pub(crate) fn err(self) -> ExpandError {
        match self.result {
            Ok(expansion) => panic!(
                "expansion succeeded unexpectedly: {:?}",
                expansion.tokens.len()
            ),
            Err(error) => error,
        }
    }
}
