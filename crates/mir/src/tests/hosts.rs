//! The host-call boundary in MIR.
//!
//! A call to a host operation is lowered to its own rvalue rather than to a call
//! with a function target: the operation has no body to call, and the interpreter
//! dispatches it into the host. The tests here check the shape of that rvalue and
//! the invariant that keeps it inside a macro body.

use seal_def::{DefId, DefKind};

use crate::rvalue::Rvalue;
use crate::statement::StatementKind;
use crate::tests::support::{lower_clean_in_stdlib, lower_in_stdlib};

/// A standard-library source with one host operation and one macro body.
const DECLARATIONS: &str = r#"
@host("token.len")
public func token_len(stream: usize) -> usize;

struct Invocation {
  text: *str,
}

struct Expr {
  length: usize,
}

enum Outcome<T> {
  Ok(T),
}

@supermacro
func count(input: Invocation) -> Outcome<Expr> {
  let length = token_len(3);
  Outcome::Ok(Expr { length: length })
}
"#;

/// Returns the host operation's definition.
fn host_definition(hir: &seal_hir::Hir) -> DefId {
    *hir.host_functions()
        .first()
        .expect("the source declares one host operation")
}

#[test]
fn a_host_call_lowers_to_a_host_rvalue() {
    let (fixture, hir, mir) = lower_clean_in_stdlib(DECLARATIONS);
    let host = host_definition(&hir);
    let body = hir
        .bodies()
        .iter()
        .find(|body| {
            hir.definitions().kind(body.owner) == DefKind::Function
                && fixture.symbol(hir.definitions().name(body.owner)) == "count"
        })
        .expect("the macro body was lowered");
    let lowered = mir.body_of(body.owner).expect("the macro body has MIR");

    let host_calls: Vec<&Rvalue> = lowered
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .filter_map(|statement| match &statement.kind {
            StatementKind::Assign { rvalue, .. } => match rvalue {
                Rvalue::HostCall { .. } => Some(rvalue),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(host_calls.len(), 1, "the body calls the operation once");
    let Rvalue::HostCall {
        def,
        args,
        arg_spans,
        ..
    } = host_calls[0]
    else {
        panic!("the rvalue is a host call");
    };
    assert_eq!(*def, host, "the rvalue names the declaration it calls");
    assert_eq!(args.len(), 1, "the declaration takes one argument");
    assert_eq!(arg_spans.len(), args.len(), "every argument has its span");
    assert_eq!(
        fixture.ty_text(&hir, lowered.local(crate::body::Body::return_local()).ty),
        "Outcome<Expr>",
        "the call's value is the declared result"
    );
    // The body calls nothing else: the aggregate it builds is not a call, and the
    // host operation is the only code the body reaches outside itself.
    let calls = lowered
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .filter(|statement| {
            matches!(
                statement.kind,
                StatementKind::Assign {
                    rvalue: Rvalue::Call { .. } | Rvalue::IndirectCall { .. },
                    ..
                }
            )
        })
        .count();
    assert_eq!(calls, 0, "no ordinary call shares the body");
}

#[test]
fn a_host_operation_cannot_be_stored_as_a_value() {
    let source = DECLARATIONS.replace(
        "  let length = token_len(3);",
        "  let stored = token_len;\n  let length = 3;\n  let _ = stored;",
    );
    let (fixture, _, _) = lower_in_stdlib(&source);
    let codes: Vec<Option<String>> = fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.code().map(|code| code.as_str().to_owned()))
        .collect();
    assert!(
        codes.contains(&Some("E2308".to_owned())),
        "a host operation has no function value: {codes:?}"
    );
    let messages: Vec<String> = fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.message().to_owned())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("`token.len` cannot be used as a value")),
        "{messages:?}"
    );
}

#[test]
fn validation_rejects_a_host_call_in_a_non_macro_body() {
    let source = DECLARATIONS.replace("@supermacro\nfunc count", "func count");
    let (fixture, hir, mir) = lower_in_stdlib(&source);
    // The call itself is reported where it is written, and the MIR invariant
    // still refuses the body: the two checks are independent.
    let codes: Vec<Option<String>> = fixture
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.code().map(|code| code.as_str().to_owned()))
        .collect();
    assert!(
        codes.contains(&Some("E2308".to_owned())),
        "the call is outside a macro body: {codes:?}"
    );
    let error = mir
        .validate_with(&hir)
        .expect_err("a host call outside a macro body breaks the invariant");
    assert!(
        matches!(
            error.error,
            crate::ValidationError::HostCallOutsideMacro { .. }
        ),
        "{error:?}"
    );
}
