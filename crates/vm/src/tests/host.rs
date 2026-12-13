//! The host-call boundary, end to end.
//!
//! A macro body is compiled like any other body, except that the operations it
//! calls have no body in the program: they are dispatched by the interpreter into
//! the host it was given. These tests compile a real macro against the real
//! standard library, run it with a real kernel, and check that the number the
//! kernel answered with is the number the macro returned.

use std::sync::Arc;

use seal_interp::ConstValue;
use seal_span::Span;
use seal_supermacro::{
    BudgetHandle, BudgetLimits, Grants, Host, HostError, HostValue, Kernel, OpSpec,
};

use crate::tests::stdlib::StdFixture;
use crate::tests::support::{Arg, budget, budget_with_host_calls};
use crate::{Limits, Outcome, VmError};

/// A macro that builds its result out of a host operation's answer.
///
/// `Invocation` and `Expr` are the fixture's own stub types: the surface module
/// that will define the real ones is a later slice, and a test macro does not
/// need the authoring API to exercise the boundary.
const COUNT: &str = r#"
use std::supermacro::raw::token_len;
use std::supermacro::raw::token_lex;

type Invocation = usize;

struct Expr {
  length: usize,
}

enum Outcome<T> {
  Ok(T),
  Failed(usize),
}

@supermacro
func count(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let stream = token_lex("a b c");
  let length = token_len(stream);
  if length == 3 {
    Outcome::Ok(Expr { length: length })
  } else {
    Outcome::Failed(length)
  }
}

func main() {}
"#;

/// Runs `count` with `host`, charging `budget` under the given limits.
fn run(
    fixture: &StdFixture,
    budget: &BudgetHandle,
    limits: Limits,
    host: Option<&mut dyn Host>,
) -> Result<Outcome, VmError> {
    let def = fixture.definition("count");
    let values = fixture.values("count", &[Arg::Int(0)]);
    let vm = fixture.vm();
    match host {
        Some(host) => vm.run_with_host(def, &values, budget, limits, host),
        None => vm.run_with(def, &values, budget, limits),
    }
}

/// Returns the kernel a test dispatches into.
fn kernel(fixture: &StdFixture) -> Kernel<'_> {
    Kernel::new(
        Arc::clone(&fixture.map),
        &fixture.interner,
        Grants::always(),
    )
}

/// Reads the `length` field of the `Ok(Expr { length })` a run produced.
fn length_of(outcome: &Outcome) -> u64 {
    let ConstValue::Variant {
        variant, fields, ..
    } = &outcome.value
    else {
        panic!("the macro returned a variant, found {:?}", outcome.value);
    };
    assert_eq!(variant.index(), 0, "the macro returned the `Ok` variant");
    let ConstValue::Struct { fields, .. } = &fields[0].1 else {
        panic!("`Ok` holds an `Expr` struct");
    };
    match &fields[0].1 {
        ConstValue::Int { bits, .. } => *bits as u64,
        other => panic!("`Expr::length` is an integer, found {other:?}"),
    }
}

#[test]
fn a_macro_body_reads_the_length_the_kernel_answered_with() {
    let fixture = StdFixture::clean(COUNT);
    let mut kernel = kernel(&fixture);
    let budget = budget();
    let outcome = run(&fixture, &budget, Limits::default(), Some(&mut kernel))
        .expect("a macro body may call a host operation");
    assert_eq!(
        budget.host_calls(),
        2,
        "both calls were charged to the chain"
    );
    assert_eq!(length_of(&outcome), 3, "`a b c` is three tokens");
    assert_eq!(kernel.stats().calls, 2, "`token.lex` then `token.len`");
    assert_eq!(kernel.stats().tokens, 3);
    kernel.finish();
    assert_eq!(kernel.live(), (0, 0, 0));
}

#[test]
fn a_host_call_without_a_host_is_e2328() {
    let fixture = StdFixture::clean(COUNT);
    let error = run(&fixture, &budget(), Limits::default(), None)
        .expect_err("a run with no host cannot dispatch an operation");
    assert_eq!(error.code().code(), "E2328", "{error}");
    assert!(
        error.to_string().contains("without a host installed"),
        "{error}"
    );
}

#[test]
fn one_million_host_calls_is_e2325() {
    let fixture = StdFixture::clean(COUNT);
    assert_eq!(BudgetLimits::default().host_calls, 1_000_000);
    // The budget is per chain, so a run that may make one call fails on its
    // second, with both numbers in the error.
    let mut kernel = kernel(&fixture);
    let error = run(
        &fixture,
        &budget_with_host_calls(1),
        Limits::default(),
        Some(&mut kernel),
    )
    .expect_err("the second call is over budget");
    assert_eq!(error.code().code(), "E2325", "{error}");
    match error {
        VmError::HostCallLimit { limit, used, .. } => {
            assert_eq!((limit, used), (1, 2));
        }
        other => panic!("expected a host-call limit, found {other:?}"),
    }
}

/// A macro that dispatches one query per iteration.
///
/// The query reads the chain's step counter, so the test can prove both that a
/// call allocates nothing and that the count an operation sees is the count the
/// run has settled.
const SPIN: &str = r#"
use std::supermacro::raw::budget_remaining_steps;

type Invocation = usize;

struct Expr {
  remaining: u128,
}

enum Outcome<T> {
  Ok(T),
  Failed(usize),
}

@supermacro
func spin(input: Invocation) -> Outcome<Expr> {
  let mut i: usize = 0;
  let mut last: u128 = 0;
  while i < input {
    last = budget_remaining_steps();
    i = i + 1;
  }
  Outcome::Ok(Expr { remaining: last })
}

func main() {}
"#;

/// Runs `spin` with `iterations` host calls.
fn spin(
    fixture: &StdFixture,
    budget: &BudgetHandle,
    host: &mut dyn Host,
    iterations: u128,
) -> Result<Outcome, VmError> {
    let def = fixture.definition("spin");
    let values = fixture.values("spin", &[Arg::Int(iterations)]);
    fixture
        .vm()
        .run_with_host(def, &values, budget, Limits::default(), host)
}

#[test]
fn a_host_call_allocates_nothing() {
    let fixture = StdFixture::clean(SPIN);
    let mut kernel = kernel(&fixture);
    let budget = budget();
    // A first run warms the kernel's tables up. What follows is the run's own
    // cost: a call reuses its argument buffer and copies nothing, so the count
    // cannot depend on how many calls the body makes.
    spin(&fixture, &budget, &mut kernel, 8).expect("the loop finishes");
    let before = seal_alloc_count::count();
    spin(&fixture, &budget, &mut kernel, 1).expect("one call finishes");
    let one = seal_alloc_count::count() - before;
    let before = seal_alloc_count::count();
    spin(&fixture, &budget, &mut kernel, 1_000).expect("a thousand calls finish");
    let many = seal_alloc_count::count() - before;
    assert_eq!(
        one, many,
        "a thousand host calls allocate exactly what one call does"
    );
    assert_eq!(budget.host_calls(), 8 + 1 + 1_000);
}

/// A host that records every call before answering it.
struct Recorder<'a> {
    kernel: Kernel<'a>,
    seen: Vec<String>,
    spans: Vec<Span>,
}

impl Host for Recorder<'_> {
    fn call(&mut self, op: &str, args: &[HostValue], span: Span) -> Result<HostValue, HostError> {
        self.seen.push(op.to_owned());
        self.spans.push(span);
        self.kernel.call(op, args, span)
    }

    fn call_spec(
        &mut self,
        spec: &'static OpSpec,
        args: &[HostValue],
        span: Span,
    ) -> Result<HostValue, HostError> {
        self.seen.push(spec.name.to_owned());
        self.spans.push(span);
        self.kernel.call_spec(spec, args, span)
    }
}

#[test]
fn the_budget_is_charged_before_the_handler() {
    let fixture = StdFixture::clean(COUNT);
    let mut host = Recorder {
        kernel: kernel(&fixture),
        seen: Vec::new(),
        spans: Vec::new(),
    };
    let error = run(
        &fixture,
        &budget_with_host_calls(1),
        Limits::default(),
        Some(&mut host),
    )
    .expect_err("out of budget");
    assert_eq!(error.code().code(), "E2325", "{error}");
    assert_eq!(
        host.seen,
        ["token.lex"],
        "the call over budget never reached the host"
    );
    assert_eq!(
        host.spans.len(),
        1,
        "the span of the charge that did reach it"
    );
    assert_eq!(host.kernel.stats().calls, 1);
}

#[test]
fn a_host_failure_is_reported_at_the_call() {
    let fixture = StdFixture::clean(COUNT);
    // A kernel with no `source` grant refuses `span.text` with `E2351`; a run
    // that needed it would stop there rather than continue with a wrong answer.
    let mut kernel = Kernel::new(Arc::clone(&fixture.map), &fixture.interner, Grants::none());
    let error = run(&fixture, &budget(), Limits::default(), Some(&mut kernel))
        .expect_err("no capability at all, so no operation");
    assert_eq!(error.code().code(), "E2351", "{error}");
    assert_eq!(kernel.stats().denied, 1);
    assert_eq!(kernel.stats().calls, 0);
}

#[test]
fn the_host_call_allowance_belongs_to_the_chain() {
    let fixture = StdFixture::clean(COUNT);
    let mut kernel = kernel(&fixture);
    // The macro makes two calls per run. Three calls is a chain-wide allowance:
    // the first run fits, and the second run's second call is the fourth.
    let budget = budget_with_host_calls(3);
    run(&fixture, &budget, Limits::default(), Some(&mut kernel)).expect("two of the three");
    assert_eq!(budget.host_calls(), 2);
    let error = run(&fixture, &budget, Limits::default(), Some(&mut kernel))
        .expect_err("the fourth call crosses the chain's allowance");
    assert_eq!(error.code().code(), "E2325", "{error}");
    match error {
        VmError::HostCallLimit { limit, used, .. } => {
            assert_eq!((limit, used), (3, 4));
        }
        other => panic!("expected a host-call limit, found {other:?}"),
    }
    assert_eq!(budget.host_calls(), 4, "the refused call is charged too");
}
