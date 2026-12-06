//! Kernel tests: the order of checks at the boundary and the tables it owns.

use crate::capability::{Capability, Grants};
use crate::error::HostError;
use crate::handle::Handle;
use crate::origin::Origin;
use crate::queries::{ConfigValue, ConstValue, Queries, QueryError, QueryOutcome};
use crate::tests::support::{Fixture, call, integer, lex, word};
use crate::value::HostValue;
use seal_lexer::{Token, TokenKind};
use seal_span::Span;

/// A provider with fixed answers, so the boundary is what the test checks.
struct Fake {
    answer: QueryOutcome,
    layout: QueryOutcome,
}

impl Fake {
    fn answering(answer: QueryOutcome) -> Self {
        Self {
            answer,
            layout: QueryOutcome::Layout { size: 4, align: 4 },
        }
    }
}

impl Queries for Fake {
    fn resolve_type(&mut self, _tokens: &[Token], _span: Span) -> QueryOutcome {
        self.answer.clone()
    }

    fn type_name(&mut self, _ty: u64) -> String {
        "i32".to_owned()
    }

    fn type_source(&mut self, _ty: u64) -> String {
        "i32".to_owned()
    }

    fn type_layout(&mut self, _ty: u64) -> QueryOutcome {
        self.layout.clone()
    }

    fn type_def(&mut self, _ty: u64) -> QueryOutcome {
        QueryOutcome::Def(3)
    }

    fn def_kind(&mut self, _def: u64) -> u64 {
        1
    }

    fn def_name(&mut self, _def: u64) -> String {
        "Pair".to_owned()
    }

    fn def_named(&mut self, _def: u64) -> bool {
        true
    }

    fn def_fields(&mut self, _def: u64) -> QueryOutcome {
        QueryOutcome::DefList(vec![1, 2])
    }

    fn def_variants(&mut self, _def: u64) -> QueryOutcome {
        QueryOutcome::DefList(vec![3, 4])
    }

    fn def_methods(&mut self, _def: u64) -> QueryOutcome {
        QueryOutcome::DefList(vec![5])
    }

    fn def_type(&mut self, _def: u64) -> QueryOutcome {
        QueryOutcome::Type(7)
    }

    fn implements(&mut self, _ty: u64, _tokens: &[Token], _span: Span) -> QueryOutcome {
        QueryOutcome::Bool(true)
    }

    fn impls_of(&mut self, _tokens: &[Token], _span: Span) -> QueryOutcome {
        QueryOutcome::DefList(vec![8, 9])
    }

    fn def_visibility(&mut self, _def: u64) -> u64 {
        2
    }

    fn def_span(&mut self, _def: u64) -> QueryOutcome {
        QueryOutcome::Span(Span::default())
    }

    fn def_name_span(&mut self, _def: u64) -> QueryOutcome {
        QueryOutcome::Span(Span::default())
    }

    fn def_has_docs(&mut self, _def: u64) -> bool {
        true
    }

    fn def_docs(&mut self, _def: u64) -> String {
        "documented".to_owned()
    }

    fn def_attribute_count(&mut self, _def: u64) -> u64 {
        1
    }

    fn resolve_definition(&mut self, _tokens: &[Token], _span: Span) -> QueryOutcome {
        QueryOutcome::Def(3)
    }

    fn def_declared_type(&mut self, _def: u64) -> QueryOutcome {
        QueryOutcome::Type(7)
    }

    fn type_is_copy(&mut self, _ty: u64) -> QueryOutcome {
        QueryOutcome::Bool(true)
    }

    fn type_needs_drop(&mut self, _ty: u64) -> QueryOutcome {
        QueryOutcome::Bool(false)
    }

    fn type_is_sized(&mut self, _ty: u64) -> QueryOutcome {
        QueryOutcome::Bool(true)
    }

    fn module_items(&mut self, _tokens: &[Token], _span: Span) -> QueryOutcome {
        QueryOutcome::DefList(vec![10, 11])
    }

    fn const_value(&mut self, _def: u64) -> QueryOutcome {
        QueryOutcome::Const(ConstValue::Int(42))
    }

    fn expression_type(&mut self, _tokens: &[Token], _span: Span) -> QueryOutcome {
        QueryOutcome::Error(QueryError {
            kind: 5,
            message: "type checking runs after expansion".to_owned(),
            span: Span::default(),
        })
    }

    fn config_get(&mut self, _key: &str) -> QueryOutcome {
        QueryOutcome::Config(ConfigValue::Integer(7))
    }

    fn config_keys(&mut self) -> QueryOutcome {
        QueryOutcome::Config(ConfigValue::List(vec![ConfigValue::Text("key".to_owned())]))
    }

    fn env_get(&mut self, _name: &str) -> QueryOutcome {
        QueryOutcome::Text("value".to_owned())
    }

    fn source_read(&mut self, _path: &str) -> QueryOutcome {
        QueryOutcome::Text("source".to_owned())
    }
}

#[test]
fn a_query_answer_is_part_of_the_invocation_fingerprint() {
    let ask = |answer: QueryOutcome| {
        let fixture = Fixture::new();
        let mut kernel = fixture
            .kernel()
            .with_queries(Box::new(Fake::answering(answer)));
        let stream = word(&mut kernel, "token.empty", &[]);
        let _ = word(
            &mut kernel,
            "query.resolve_type",
            &[HostValue::Usize(stream)],
        );
        kernel.stats().query_fingerprint
    };

    let first = ask(QueryOutcome::Type(7));
    let same = ask(QueryOutcome::Type(7));
    let different = ask(QueryOutcome::Type(8));
    assert_eq!(first, same, "the same answer is the same observation");
    assert_ne!(
        first, different,
        "a different answer changes what the invocation observed"
    );
}

#[test]
fn a_type_answer_carries_its_type_layout_and_source() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Type(7))));
    let span = Span::default();
    let stream = word(&mut kernel, "token.empty", &[]);
    let answer = word(
        &mut kernel,
        "query.resolve_type",
        &[HostValue::Usize(stream)],
    );
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(answer)]),
        0,
        "a resolved type is kind zero"
    );
    let ty = word(&mut kernel, "query.ty", &[HostValue::Usize(answer)]);
    match call(&mut kernel, "query.ty_name", &[HostValue::Usize(ty)]) {
        Ok(HostValue::Text(name)) => assert_eq!(name, "i32"),
        other => panic!("`query.ty_name` did not return text: {other:?}"),
    }
    let layout = word(&mut kernel, "query.ty_layout", &[HostValue::Usize(ty)]);
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(layout)]),
        1,
        "a layout is kind one"
    );
    assert_eq!(
        word(&mut kernel, "query.size", &[HostValue::Usize(layout)]),
        4
    );
    assert_eq!(
        word(&mut kernel, "query.align", &[HostValue::Usize(layout)]),
        4
    );
    let source = word(&mut kernel, "query.ty_source", &[HostValue::Usize(ty)]);
    let tokens = kernel
        .stream_tokens(HostValue::Usize(source))
        .expect("a live stream");
    assert_eq!(tokens.len(), 1, "`i32` is one token");
    assert_eq!(tokens[0].0.span, span);
}

#[test]
fn a_refused_answer_carries_its_kind_message_and_span() {
    let fixture = Fixture::new();
    let span = Span::default();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Error(QueryError {
            kind: 2,
            message: "no such type".to_owned(),
            span,
        }))));
    let stream = word(&mut kernel, "token.empty", &[]);
    let answer = word(
        &mut kernel,
        "query.resolve_type",
        &[HostValue::Usize(stream)],
    );
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(answer)]),
        2
    );
    match call(&mut kernel, "query.message", &[HostValue::Usize(answer)]) {
        Ok(HostValue::Text(message)) => assert_eq!(message, "no such type"),
        other => panic!("`query.message` did not return text: {other:?}"),
    }
    let reported = word(&mut kernel, "query.span", &[HostValue::Usize(answer)]);
    assert!(
        matches!(
            call(&mut kernel, "span.start", &[HostValue::Usize(reported)]),
            Ok(HostValue::Usize(_))
        ),
        "the refusal keeps the span the provider reported"
    );
}

#[test]
fn asking_a_refusal_for_its_type_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Error(QueryError {
            kind: 2,
            message: "no such type".to_owned(),
            span: Span::default(),
        }))));
    let stream = word(&mut kernel, "token.empty", &[]);
    let answer = word(
        &mut kernel,
        "query.resolve_type",
        &[HostValue::Usize(stream)],
    );
    assert!(matches!(
        call(&mut kernel, "query.ty", &[HostValue::Usize(answer)]),
        Err(HostError::Invalid { .. })
    ));
}

#[test]
fn a_kernel_without_a_provider_refuses_type_questions() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = word(&mut kernel, "token.empty", &[]);
    assert!(matches!(
        call(
            &mut kernel,
            "query.resolve_type",
            &[HostValue::Usize(stream)]
        ),
        Err(HostError::Invalid { .. })
    ));
}

#[test]
fn a_query_handle_does_not_survive_the_invocation() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Type(7))));
    let stream = word(&mut kernel, "token.empty", &[]);
    let answer = word(
        &mut kernel,
        "query.resolve_type",
        &[HostValue::Usize(stream)],
    );
    kernel.finish();
    assert!(
        call(&mut kernel, "query.kind", &[HostValue::Usize(answer)]).is_err(),
        "a handle from a finished invocation is stale"
    );
}

#[test]
fn a_lexed_token_carries_the_macro_body_site() {
    let fixture = Fixture::new();
    // Registering the caller first keeps the synthetic file from being file 0,
    // which is the site's file here.
    fixture
        .source_map
        .add_file_distinct(
            seal_span::FileName::virtual_name("caller.sl"),
            "m".to_owned(),
        )
        .expect("caller file");
    let mut kernel = fixture.kernel();
    let site = Span::default();
    let stream = match kernel.call("token.lex", &[HostValue::Text("a".to_owned())], site) {
        Ok(HostValue::Usize(word)) => word,
        other => panic!("`token.lex` did not return a handle: {other:?}"),
    };
    let tokens = kernel
        .stream_tokens(HostValue::Usize(stream))
        .expect("a live stream");
    assert_eq!(tokens.len(), 1);
    match tokens[0].1 {
        Origin::Expanded {
            site: recorded,
            span,
        } => {
            assert_eq!(recorded, site, "the site is the macro-body call");
            assert_ne!(
                span.file(),
                site.file(),
                "the lexed token lives in its synthetic file"
            );
        }
        other => panic!("a lexed token is generated, not passed through: {other:?}"),
    }
}

#[test]
fn a_caller_token_keeps_its_own_span() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let span = Span::default();
    let token = Token::new(TokenKind::Comma, span, false);
    let token = crate::token::HostToken::plain(token);
    let stream = kernel.push_stream(vec![token]);
    let tokens = kernel.stream_tokens(stream).expect("a live stream");
    assert_eq!(tokens.len(), 1);
    assert_eq!(
        tokens[0].1,
        Origin::Source(span),
        "a token the caller wrote keeps its own source"
    );
}

#[test]
fn an_unknown_op_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error = call(&mut kernel, "token.nope", &[]).expect_err("no such operation");
    assert_eq!(
        error,
        HostError::UnknownOperation {
            op: "token.nope".to_owned()
        }
    );
    assert_eq!(error.code().code(), "E2328");
    assert_eq!(kernel.stats().calls, 0, "a refused call is not dispatched");
}

#[test]
fn a_wrong_arity_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a");
    let error = call(&mut kernel, "token.len", &[]).expect_err("no argument");
    assert_eq!(
        error,
        HostError::WrongArity {
            op: "token.len",
            expected: 1,
            found: 0
        }
    );
    assert_eq!(error.code().code(), "E2328");
    let error = call(
        &mut kernel,
        "token.len",
        &[HostValue::Usize(stream), HostValue::Usize(0)],
    )
    .expect_err("one argument too many");
    assert_eq!(
        error,
        HostError::WrongArity {
            op: "token.len",
            expected: 1,
            found: 2
        }
    );
}

#[test]
fn a_wrong_argument_kind_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let error =
        call(&mut kernel, "token.lex", &[HostValue::Bool(true)]).expect_err("lex takes text");
    assert_eq!(
        error,
        HostError::WrongArgument {
            op: "token.lex",
            position: 0,
            expected: "text",
            found: "bool",
        }
    );
    assert_eq!(error.code().code(), "E2328");
    let error = call(&mut kernel, "token.len", &[HostValue::Text("a".to_owned())])
        .expect_err("len takes a stream");
    assert_eq!(
        error,
        HostError::WrongArgument {
            op: "token.len",
            position: 0,
            expected: "TokenStream",
            found: "text",
        }
    );
}

#[test]
fn a_stale_handle_is_e2327() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a + b");
    kernel.finish();
    let error = call(&mut kernel, "token.len", &[HostValue::Usize(stream)])
        .expect_err("the invocation finished");
    assert_eq!(error, HostError::Stale { op: "token.len" });
    assert_eq!(error.code().code(), "E2327");
}

#[test]
fn a_handle_from_an_earlier_invocation_is_e2327() {
    let fixture = Fixture::new();
    // A kernel is one session's table: the invocation that runs in it ends with
    // `finish`, and the next invocation starts from empty slots whose
    // generations have moved on.
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a + b");
    kernel.finish();
    let reissued = lex(&mut kernel, "x");
    let error = call(&mut kernel, "token.len", &[HostValue::Usize(stream)])
        .expect_err("the handle belongs to the invocation that finished");
    assert_eq!(error, HostError::Stale { op: "token.len" });
    assert_eq!(error.code().code(), "E2327");
    assert_ne!(reissued, stream, "a new object never reuses a live word");
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(reissued)]),
        1
    );
}

#[test]
fn a_handle_index_out_of_range_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a");
    // The word keeps the stream's kind and generation and names a slot that was
    // never allocated.
    let forged = (stream & !0xffff_ffff) | 7;
    let error = call(&mut kernel, "token.len", &[HostValue::Usize(forged)])
        .expect_err("there is no seventh stream");
    assert!(matches!(error, HostError::Invalid { .. }));
    assert_eq!(error.code().code(), "E2328");
    // The real stream is untouched by the refused call.
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(stream)]),
        1
    );
}

#[test]
fn a_negative_index_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a b");
    // An index is a `usize` at the boundary, so "negative" arrives as a value
    // past the end of any stream. It is refused, not wrapped around.
    let error = call(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(stream), HostValue::Usize(u64::MAX)],
    )
    .expect_err("past the end");
    assert!(matches!(error, HostError::Invalid { .. }));
    assert_eq!(error.code().code(), "E2328");
    let error = call(
        &mut kernel,
        "token.slice",
        &[
            HostValue::Usize(stream),
            HostValue::Usize(u64::MAX),
            HostValue::Usize(0),
        ],
    )
    .expect_err("a range that starts past the end");
    assert!(matches!(error, HostError::Invalid { .. }));
}

#[test]
fn a_forged_handle_word_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // A grant is a value the driver builds from a declaration; a macro cannot
    // construct one, and it cannot construct a handle either. Every invented
    // word is refused at the boundary instead of being looked up, and a live
    // handle of another kind is refused rather than reinterpreted.
    let tokens = crate::tests::support::tokens(&mut kernel, "a");
    let span = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[0])]);
    for word in [0, 1, u64::MAX, span] {
        let error = call(&mut kernel, "token.len", &[HostValue::Usize(word)])
            .expect_err("an invented word names no stream");
        assert_eq!(error.code().code(), "E2328");
    }
    assert_eq!(kernel.live(), (1, 1, 1));
}

#[test]
fn a_denied_capability_is_e2351() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    // `span.text` reads source text, which is the one capability the default
    // grant withholds.
    let tokens = crate::tests::support::tokens(&mut kernel, "a + b");
    let span = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[0])]);
    let mut kernel = fixture.kernel();
    let error = call(&mut kernel, "span.text", &[HostValue::Usize(span)])
        .expect_err("the default grant has no `source`");
    assert_eq!(
        error,
        HostError::Denied {
            op: "span.text",
            capability: Capability::Source
        }
    );
    assert_eq!(error.code().code(), "E2351");
    assert_eq!(kernel.stats().denied, 1);
    assert_eq!(
        kernel.stats().calls,
        0,
        "a denied call never runs a handler"
    );
    assert!(!Grants::always().contains(Capability::Source));
}

#[test]
fn a_host_call_charges_the_budget() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a b");
    assert_eq!(kernel.stats().streams, 1);
    assert_eq!(kernel.stats().tokens, 2);
    for _ in 0..3 {
        assert_eq!(
            integer(&mut kernel, "token.len", &[HostValue::Usize(stream)]),
            2
        );
    }
    assert_eq!(kernel.stats().calls, 4, "lex once, then three length reads");
    assert_eq!(kernel.stats().denied, 0);
}

#[test]
fn the_handle_table_is_empty_after_the_invocation() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let tokens = crate::tests::support::tokens(&mut kernel, "a + b");
    let _ = word(&mut kernel, "token.span", &[HostValue::Usize(tokens[0])]);
    assert_eq!(kernel.live(), (1, 3, 1));
    kernel.finish();
    assert_eq!(kernel.live(), (0, 0, 0));
    // A fresh invocation starts from empty tables, and the finished one's words
    // are stale rather than aliased.
    let next = lex(&mut kernel, "c");
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(next)]),
        1
    );
}

#[test]
fn handles_are_dense_and_order_stable() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let first = lex(&mut kernel, "a");
    let second = lex(&mut kernel, "b");
    let third = lex(&mut kernel, "c");
    let index = |word: u64| Handle::from_word(word).expect("a handle word").index();
    assert_eq!((index(first), index(second), index(third)), (0, 1, 2));
    assert_eq!(kernel.live().0, 3);
    assert_eq!(crate::tests::support::printed(&mut kernel, second), "b");
}

#[test]
fn a_freed_handle_is_not_reused_in_the_same_invocation() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let first = lex(&mut kernel, "a + b");
    kernel.finish();
    let second = lex(&mut kernel, "x");
    let index = |word: u64| Handle::from_word(word).expect("a handle word").index();
    assert_eq!(index(first), index(second), "the slot is reused");
    assert_ne!(first, second, "the word is not");
    assert_eq!(
        call(&mut kernel, "token.len", &[HostValue::Usize(first)]).expect_err("stale"),
        HostError::Stale { op: "token.len" }
    );
}

/// Resolves one type through the fake provider and returns its handle.
fn resolved_type(kernel: &mut crate::Kernel<'_>) -> u64 {
    let stream = word(kernel, "token.empty", &[]);
    let answer = word(kernel, "query.resolve_type", &[HostValue::Usize(stream)]);
    word(kernel, "query.ty", &[HostValue::Usize(answer)])
}

#[test]
fn a_definition_answer_carries_items_and_a_boolean() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Type(7))));
    let ty = resolved_type(&mut kernel);

    let answer = word(&mut kernel, "query.ty_def", &[HostValue::Usize(ty)]);
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(answer)]),
        16,
        "a definition is kind sixteen"
    );
    let def = word(&mut kernel, "query.def", &[HostValue::Usize(answer)]);
    assert_eq!(
        word(&mut kernel, "query.def_kind", &[HostValue::Usize(def)]),
        1
    );
    match call(&mut kernel, "query.def_name", &[HostValue::Usize(def)]) {
        Ok(HostValue::Text(name)) => assert_eq!(name, "Pair"),
        other => panic!("`query.def_name` did not return text: {other:?}"),
    }
    assert!(matches!(
        call(&mut kernel, "query.def_named", &[HostValue::Usize(def)]),
        Ok(HostValue::Bool(true))
    ));
    assert_eq!(
        word(
            &mut kernel,
            "query.def_visibility",
            &[HostValue::Usize(def)]
        ),
        2
    );
    assert_eq!(
        word(
            &mut kernel,
            "query.def_attribute_count",
            &[HostValue::Usize(def)]
        ),
        1
    );
    assert!(matches!(
        call(&mut kernel, "query.def_has_docs", &[HostValue::Usize(def)]),
        Ok(HostValue::Bool(true))
    ));
    match call(&mut kernel, "query.def_docs", &[HostValue::Usize(def)]) {
        Ok(HostValue::Text(docs)) => assert_eq!(docs, "documented"),
        other => panic!("`query.def_docs` did not return text: {other:?}"),
    }
    let span_answer = word(&mut kernel, "query.def_span", &[HostValue::Usize(def)]);
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(span_answer)]),
        19,
        "a span is kind nineteen"
    );
    let span = word(&mut kernel, "query.span", &[HostValue::Usize(span_answer)]);
    assert_eq!(
        word(&mut kernel, "span.start", &[HostValue::Usize(span)]),
        0
    );

    let fields = word(&mut kernel, "query.def_fields", &[HostValue::Usize(def)]);
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(fields)]),
        17,
        "a definition list is kind seventeen"
    );
    let list = word(&mut kernel, "query.def_list", &[HostValue::Usize(fields)]);
    assert_eq!(
        word(&mut kernel, "query.def_list_len", &[HostValue::Usize(list)]),
        2
    );
    let first = word(
        &mut kernel,
        "query.def_list_at",
        &[HostValue::Usize(list), HostValue::Usize(0)],
    );
    match call(&mut kernel, "query.def_name", &[HostValue::Usize(first)]) {
        Ok(HostValue::Text(name)) => assert_eq!(name, "Pair"),
        other => panic!("`query.def_name` did not return text: {other:?}"),
    }

    let answer = word(&mut kernel, "query.def_type", &[HostValue::Usize(def)]);
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(answer)]),
        0,
        "a field's type is a type answer"
    );

    let stream = word(&mut kernel, "token.empty", &[]);
    let answer = word(
        &mut kernel,
        "query.implements",
        &[HostValue::Usize(ty), HostValue::Usize(stream)],
    );
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(answer)]),
        18,
        "a yes-or-no answer is kind eighteen"
    );
    assert!(matches!(
        call(&mut kernel, "query.bool", &[HostValue::Usize(answer)]),
        Ok(HostValue::Bool(true))
    ));

    let answer = word(&mut kernel, "query.impls_of", &[HostValue::Usize(stream)]);
    assert_eq!(
        word(&mut kernel, "query.kind", &[HostValue::Usize(answer)]),
        17,
        "an implementation set is a definition list"
    );
    let list = word(&mut kernel, "query.def_list", &[HostValue::Usize(answer)]);
    assert_eq!(
        word(&mut kernel, "query.def_list_len", &[HostValue::Usize(list)]),
        2
    );
}

#[test]
fn a_definition_list_index_past_the_end_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Type(7))));
    let ty = resolved_type(&mut kernel);
    let answer = word(&mut kernel, "query.ty_def", &[HostValue::Usize(ty)]);
    let def = word(&mut kernel, "query.def", &[HostValue::Usize(answer)]);
    let fields = word(&mut kernel, "query.def_fields", &[HostValue::Usize(def)]);
    let list = word(&mut kernel, "query.def_list", &[HostValue::Usize(fields)]);
    assert!(matches!(
        call(
            &mut kernel,
            "query.def_list_at",
            &[HostValue::Usize(list), HostValue::Usize(2)],
        ),
        Err(HostError::Invalid { .. })
    ));
}

#[test]
fn a_definition_or_list_handle_does_not_survive_the_invocation() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Type(7))));
    let ty = resolved_type(&mut kernel);
    let answer = word(&mut kernel, "query.ty_def", &[HostValue::Usize(ty)]);
    let def = word(&mut kernel, "query.def", &[HostValue::Usize(answer)]);
    let fields = word(&mut kernel, "query.def_fields", &[HostValue::Usize(def)]);
    let list = word(&mut kernel, "query.def_list", &[HostValue::Usize(fields)]);
    kernel.finish();
    assert!(call(&mut kernel, "query.def_kind", &[HostValue::Usize(def)]).is_err());
    assert!(call(&mut kernel, "query.def_list_len", &[HostValue::Usize(list)]).is_err());
}

#[test]
fn asking_a_type_answer_for_its_definition_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Type(7))));
    let stream = word(&mut kernel, "token.empty", &[]);
    let answer = word(
        &mut kernel,
        "query.resolve_type",
        &[HostValue::Usize(stream)],
    );
    assert!(matches!(
        call(&mut kernel, "query.def", &[HostValue::Usize(answer)]),
        Err(HostError::Invalid { .. })
    ));
}

#[test]
fn asking_a_definition_answer_for_its_type_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture
        .kernel()
        .with_queries(Box::new(Fake::answering(QueryOutcome::Type(7))));
    let ty = resolved_type(&mut kernel);
    let answer = word(&mut kernel, "query.ty_def", &[HostValue::Usize(ty)]);
    assert!(matches!(
        call(&mut kernel, "query.ty", &[HostValue::Usize(answer)]),
        Err(HostError::Invalid { .. })
    ));
}
