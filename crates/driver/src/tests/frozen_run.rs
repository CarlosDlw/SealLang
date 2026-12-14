//! A definition runs the same way without the live pass.
//!
//! The pool hands a worker a frozen program and no pass. These tests run one
//! invocation that way, over a snapshot, and compare the tokens with the ones
//! the live lowering produced for the same call.

use seal_diagnostics::{Diagnostic, Emitter};
use seal_lexer::TokenKind;
use seal_session::{Options, Session};
use seal_span::SourceMap;
use seal_supermacro::ChainBudget;
use seal_vm::Snapshot;

use crate::expansion::{Invocation, Plan, build_facts, run};
use crate::tests::support::lower_source;
use seal_expansion::EngineContext;
use seal_expansion::pool::{Job as PoolJob, Pool};

/// A definition that reads its input and emits it back.
const PASSTHROUGH: &str = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome};

@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

";

/// An emitter that keeps every diagnostic the test's session emits.
#[derive(Clone, Default)]
struct Capture(std::sync::Arc<std::sync::Mutex<Vec<Diagnostic>>>);

impl Emitter for Capture {
    fn emit(&mut self, diagnostic: &Diagnostic, _: &SourceMap) -> std::io::Result<()> {
        self.0
            .lock()
            .expect("the capture is not poisoned")
            .push(diagnostic.clone());
        Ok(())
    }
}

/// Creates a session that keeps its diagnostics for the test to read.
fn session() -> (Session, Capture) {
    let capture = Capture::default();
    let session = Session::with_emitter(Options::default(), Some(Box::new(capture.clone())))
        .expect("the session is created");
    (session, capture)
}

/// Returns the tokens written between the parentheses of the call to `name`.
fn argument_tokens(
    session: &Session,
    name: &str,
    file: seal_span::FileId,
    occurrence: usize,
) -> Vec<seal_lexer::Token> {
    let file = session.source_map().file(file).expect("the file is loaded");
    let lexed = seal_lexer::lex(&file, session.diag(), session.interner());
    let start = lexed
        .tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| match token.kind {
            TokenKind::Ident(symbol) => session.interner().resolve(symbol) == name,
            _ => false,
        })
        .nth(occurrence)
        .map(|(index, _)| index)
        .expect("the call is written");
    let mut depth = 0usize;
    let mut tokens = Vec::new();
    for token in &lexed.tokens[start..] {
        match token.kind {
            TokenKind::LParen => {
                depth += 1;
                if depth == 1 {
                    continue;
                }
            }
            TokenKind::RParen => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        tokens.push(*token);
    }
    tokens
}

#[test]
fn a_frozen_run_produces_the_tokens_of_the_live_run() {
    let (session, capture) = session();
    let source = format!("{PASSTHROUGH}func main() -> i32 {{ pass!(7) as i32 }}\n");
    let (file, lowered) = lower_source(&session, "frozen-run.sl", "frozen-run", &source, 1)
        .expect("the program lowers");
    let context = EngineContext::from_session(&session);
    let calls = argument_tokens(&session, "pass", file, 0);
    let trees: Vec<seal_ast::TokenTree> = calls
        .iter()
        .map(|token| seal_ast::TokenTree::Token(*token))
        .collect();
    let definition = lowered
        .macro_defs
        .iter()
        .map(|(_, definition)| definition)
        .find(|definition| definition.name == "pass")
        .expect("the call compiled its definition");
    let timings = crate::timings::MacroTimings::disabled();
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let record = &hir.supermacro_expansions()[0];
    // The definition calls the standard library's `Expansion` and `Invocation`,
    // whose bodies live in the unit: the snapshot copies the same table the live
    // run reads, and a worker gets the same one from the definition host.
    let typeck = seal_typeck::check(&hir, session.diag(), session.interner(), 64);
    let mut bodies = seal_mir::lower(&hir, &typeck);
    seal_mir::elaborate_drops(&hir, &mut bodies)
        .expect("drop elaboration preserves its invariants");
    let snapshot = Snapshot::new(&hir, &bodies, std::sync::Arc::clone(session.interner()));
    let policy = crate::macro_policy::MacroPolicy::for_call(
        &context,
        &hir,
        session.interner(),
        record.call_span,
        record.definition,
    );
    // The chain's allowance is the definition's, capped by the package: the run
    // refuses a declaration whose heap the machine cannot provide, so the budget
    // has to be the one the policy computes.
    let budget = ChainBudget::new(policy.limits_for(&definition.limits)).shared();
    let plan = Plan {
        policy: &policy,
        build: build_facts(&hir, record.module),
        surface: crate::macro_input::surface(&hir, session.interner()),
        signature: hir
            .supermacro_spec(record.definition)
            .and_then(|spec| spec.signature.clone()),
        owner: record.definition,
        position: record.position,
        call_span: record.call_span,
        call_path: record.call_span,
        module: record.module,
        ctx: record.context,
        chain: &[],
        arguments: &[],
        tree: &trees,
        target: &[],
        arguments_span: record.call_span,
        attribute: None,
        derive: None,
        attribute_arguments: &[],
        attribute_argument_tokens: &[],
    };
    let expansion = run(
        context,
        session.diag(),
        &snapshot,
        Invocation {
            definition,
            rebuilt: None,
            runtime: None,
            spent: seal_hir::ExpansionCost {
                steps: 0,
                tokens: 0,
                host_calls: 0,
                expansions: 0,
            },
            timings: &timings,
        },
        &plan,
        None,
        &budget,
    );
    assert!(
        !expansion.record.failed,
        "a definition that needs no pass runs without one: {:?}",
        capture
            .0
            .lock()
            .expect("the capture is not poisoned")
            .iter()
            .map(|diagnostic| (diagnostic.code(), diagnostic.message()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        expansion.tokens.len(),
        calls.len(),
        "the frozen run emits what the live lowering emitted"
    );
    for (produced, written) in expansion.tokens.iter().zip(&calls) {
        assert_eq!(
            produced.span, written.span,
            "every emitted token keeps its position"
        );
        assert_eq!(produced.kind, written.kind, "and its spelling");
    }
}

#[test]
fn eight_workers_produce_what_one_worker_produces() {
    let (session, capture) = session();
    let source = format!("{PASSTHROUGH}func main() -> i32 {{ (pass!(7) + pass!(9)) as i32 }}\n");
    let (file, lowered) =
        lower_source(&session, "pooled.sl", "pooled", &source, 1).expect("the program lowers");
    let context = EngineContext::from_session(&session);
    let definition = lowered
        .macro_defs
        .iter()
        .map(|(_, definition)| definition.clone())
        .find(|definition| definition.name == "pass")
        .expect("the call compiled its definition");
    let timings = crate::timings::MacroTimings::disabled();
    let hir = lowered.hir.lock().expect("the HIR is not poisoned");
    let record = &hir.supermacro_expansions()[0];
    let policy = crate::macro_policy::MacroPolicy::for_call(
        &context,
        &hir,
        session.interner(),
        record.call_span,
        record.definition,
    );
    let limits = policy.limits_for(&definition.limits);
    let build = build_facts(&hir, record.module);
    let surface = crate::macro_input::surface(&hir, session.interner());
    let signature = hir
        .supermacro_spec(record.definition)
        .and_then(|spec| spec.signature.clone());
    let cancellation = sale_cancellation(&session);
    let mut jobs = Vec::new();
    for occurrence in 0..2 {
        let calls = argument_tokens(&session, "pass", file, occurrence);
        jobs.push(PoolJob {
            definition: definition.clone(),
            policy: policy.clone(),
            build,
            surface,
            signature: signature.clone(),
            owner: record.definition,
            position: record.position,
            call_span: record.call_span,
            call_path: record.call_span,
            module: record.module,
            ctx: record.context,
            tree: calls
                .iter()
                .map(|token| seal_ast::TokenTree::Token(*token))
                .collect(),
            arguments: calls,
            target: Vec::new(),
            arguments_span: record.call_span,
            attribute: None,
            derive: None,

            limits,
            cancellation: std::sync::Arc::clone(&cancellation),
            lexed: std::sync::Arc::new(seal_expansion::item_source::Lexed::new()),
        });
    }
    let mut bodies = seal_mir::lower(
        &hir,
        &seal_typeck::check(&hir, session.diag(), session.interner(), 64),
    );
    seal_mir::elaborate_drops(&hir, &mut bodies)
        .expect("drop elaboration preserves its invariants");
    let frozen = Snapshot::new(&hir, &bodies, std::sync::Arc::clone(session.interner()));
    let one = Pool::serial().run_all(context, &timings, &frozen, &jobs);
    let eight = Pool::new(8).run_all(context, &timings, &frozen, &jobs);
    assert_eq!(one.len(), 2, "one outcome per job");
    assert_eq!(eight.len(), 2, "one outcome per job");
    for (single, parallel) in one.iter().zip(&eight) {
        let single = single.expansion.as_ref().expect("one worker ran the job");
        let parallel = parallel
            .expansion
            .as_ref()
            .expect("eight workers ran the job");
        assert_eq!(
            single.value.record.failed, parallel.value.record.failed,
            "the same run fails or succeeds with either worker count"
        );
        assert_eq!(
            single.value.tokens.len(),
            parallel.value.tokens.len(),
            "the same tokens come back"
        );
        for (a, b) in single.value.tokens.iter().zip(parallel.value.tokens.iter()) {
            assert_eq!((a.span, a.kind), (b.span, b.kind), "byte for byte");
        }
    }
    assert!(
        capture
            .0
            .lock()
            .expect("the capture is not poisoned")
            .is_empty(),
        "the pooled runs report nothing: {:?}",
        capture
            .0
            .lock()
            .expect("the capture is not poisoned")
            .iter()
            .map(|diagnostic| diagnostic.message())
            .collect::<Vec<_>>()
    );
}

/// Returns the build's cancellation flag, which every pooled chain observes.
fn sale_cancellation(session: &Session) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    session.cancellation_flag()
}
