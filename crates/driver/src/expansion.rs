//! Running one invocation of a supermacro.
//!
//! Everything between "the front end found a call" and "the tokens came back"
//! lives here: the shape checks that must pass before anything runs, the binding
//! of the caller's tokens to the definition's parameter, the run in the MIR
//! interpreter, the chain's budget, and the outcome protocol.
//!
//! The protocol is the compiler's half of the standard library's surface. A bang
//! definition takes the invocation's token stream as its only parameter and
//! returns an outcome:
//!
//! - `Ok(stream)` — the expansion; the front end parses it in the position the
//!   call occupies.
//! - `Failed(message)` — the macro refused the invocation; the message is
//!   reported at the call and the expansion produces nothing.
//! - `Partial(stream, message)` — the expansion, with a message reported as a
//!   warning at the call.
//!
//! The driver recognizes the outcome by variant name, because the enum is
//! declared in the standard library (`std::supermacro::Outcome`) and compiled by
//! the same front end as any other type; a fixture that declares the same enum
//! is the same contract. The stream is the integer handle the kernel handed to
//! the macro.

use std::sync::Arc;

use seal_hir::{ExpansionRequest, Hir, InvocationPosition};
use seal_interp::ConstValue;
use seal_lexer::Token;
use seal_session::Session;
use seal_span::Span;
use seal_supermacro::{
    BudgetExhausted, BudgetKind, Capability, ChainBudget, Form, Grants, HostToken, HostValue,
    Kernel, MacroDef, Position,
};
use seal_vm::{Limits, Vm};

/// The local index the invocation's tokens are bound to.
///
/// Local zero is the return place, so the first parameter is local one. The
/// contract pass validates the parameter list, so a definition that reaches this
/// point has exactly one.
const INVOCATION_PARAMETER: u32 = 1;

/// Runs `definition` for `request` and returns the tokens it produced.
///
/// `None` means the invocation failed and the diagnostic was reported; the front
/// end turns the call into an error expression, so a failed expansion never
/// leaves half of its output in the tree.
pub(crate) fn run(
    session: &Session,
    hir: &Hir,
    mir: &seal_mir::Mir,
    definition: &MacroDef,
    request: &ExpansionRequest<'_>,
    budget: &mut ChainBudget,
) -> Option<Vec<Token>> {
    if !check_form(session, definition, request.call_span) {
        return None;
    }
    if !check_position(session, definition, request) {
        return None;
    }
    if let Err(exhausted) = budget.enter() {
        report_budget(session, request.call_span, definition, &exhausted);
        return None;
    }
    let produced = execute(session, hir, mir, definition, request, budget);
    budget.leave();
    produced
}

/// Checks that the definition is called with the syntax its form declares.
///
/// A bang definition is the only form invoked with `!` in an expression; the
/// other forms are invoked by an attribute, which the attribute slice owns. The
/// check comes first because it needs nothing but the declaration, so a
/// misplaced call costs no execution.
fn check_form(session: &Session, definition: &MacroDef, call_span: Span) -> bool {
    if definition.form == Form::Bang {
        return true;
    }
    error(
        session,
        call_span,
        seal_error_codes::E2316,
        format!(
            "`{}` is declared with the `{}` form, so it is not called with `!`",
            definition.name,
            definition.form.name()
        ),
    )
    .help("invoke it with an attribute, where its form applies")
    .emit();
    false
}

/// Checks that the position the call occupies is the one the mode produces.
///
/// This is `E2311`: the invocation never runs, so a macro declared to produce
/// items cannot run as an expression and then be refused after its effects.
fn check_position(
    session: &Session,
    definition: &MacroDef,
    request: &ExpansionRequest<'_>,
) -> bool {
    let position = position_of(request.position);
    if definition.mode.accepts(position) {
        return true;
    }
    error(
        session,
        request.call_span,
        seal_error_codes::E2311,
        format!(
            "`{}` produces `{}`, but a call here needs {}",
            definition.name,
            definition.mode.name(),
            position.name()
        ),
    )
    .note(format!(
        "`{}` is declared `@supermacro(mode = \"{}\")`",
        definition.name,
        definition.mode.name()
    ))
    .help("call it where its mode applies, or change the mode its declaration promises")
    .emit();
    false
}

/// Runs the macro body and reads its outcome.
fn execute(
    session: &Session,
    hir: &Hir,
    mir: &seal_mir::Mir,
    definition: &MacroDef,
    request: &ExpansionRequest<'_>,
    budget: &mut ChainBudget,
) -> Option<Vec<Token>> {
    let mut kernel = Kernel::new(
        Arc::clone(session.source_map()),
        session.interner(),
        grants(definition),
    );
    let argument = bind_invocation(session, hir, definition, request, &mut kernel)?;
    let vm = Vm::new(
        hir,
        mir,
        session.interner(),
        session.target().pointer_width(),
    );
    let value = match vm.run_with_host(
        request.owner,
        &[argument],
        budget,
        Limits::default(),
        &mut kernel,
    ) {
        Ok(outcome) => outcome.value,
        Err(failure) => {
            report_runtime(session, request.call_span, definition, &failure);
            return None;
        }
    };
    let produced = read_outcome(session, hir, definition, request, &kernel, &value, budget);
    kernel.finish();
    produced
}

/// Builds the value the definition's parameter receives: the caller's tokens.
///
/// The parameter is the invocation's token stream, so its declared type is an
/// integer the kernel hands out as a handle. A definition whose parameter is not
/// one is rejected here instead of running with a value that cannot mean
/// anything.
fn bind_invocation(
    session: &Session,
    hir: &Hir,
    definition: &MacroDef,
    request: &ExpansionRequest<'_>,
    kernel: &mut Kernel<'_>,
) -> Option<ConstValue> {
    let parameter = seal_mir::LocalId::from_u32(INVOCATION_PARAMETER)
        .and_then(|local| definition.body.locals.get(local))?;
    let stream = kernel.push_stream(
        request
            .arguments
            .iter()
            .copied()
            .map(HostToken::plain)
            .collect(),
    );
    let word = stream.as_usize()?;
    let Some(value) = invocation_value(hir, parameter.ty, word) else {
        error(
            session,
            request.call_span,
            seal_error_codes::E2301,
            format!(
                "`{}` cannot receive the invocation: its parameter has type `{}`, which does not \
                 hold a token stream",
                definition.name,
                hir.ty_ctxt().display(parameter.ty)
            ),
        )
        .help("declare the parameter as the input type of the form, such as `Invocation`")
        .emit();
        return None;
    };
    Some(value)
}

/// Builds the parameter's value from the stream handle.
///
/// The input type is opaque to the macro, and its runtime representation is the
/// handle the kernel handed out: an integer, or a newtype over one. A type that
/// holds anything else cannot be built from the invocation's tokens, so it is
/// rejected instead of being given a value that does not mean what its type says.
fn invocation_value(hir: &Hir, ty: seal_ty::TyId, word: u64) -> Option<ConstValue> {
    let tcx = hir.ty_ctxt();
    match tcx.kind(ty) {
        seal_ty::TyKind::Int(int) => Some(ConstValue::Int {
            bits: truncate(word, int.bits().map_or(64, u32::from)),
            ty,
        }),
        seal_ty::TyKind::Uint(uint) => Some(ConstValue::Int {
            bits: truncate(word, uint.bits().map_or(64, u32::from)),
            ty,
        }),
        seal_ty::TyKind::Adt { adt, args } => {
            let declaration = tcx.adt(adt);
            if !declaration.is_struct() || declaration.fields.len() != 1 {
                return None;
            }
            let field = &declaration.fields[0];
            let inner = invocation_value(hir, tcx.substitute(field.ty, args), word)?;
            Some(ConstValue::Struct {
                adt: declaration.def,
                args,
                fields: vec![(field.def, inner)],
            })
        }
        _ => None,
    }
}

/// Reads the outcome a macro returned.
fn read_outcome(
    session: &Session,
    hir: &Hir,
    definition: &MacroDef,
    request: &ExpansionRequest<'_>,
    kernel: &Kernel<'_>,
    value: &ConstValue,
    budget: &mut ChainBudget,
) -> Option<Vec<Token>> {
    let ConstValue::Variant {
        adt,
        variant,
        fields,
        ..
    } = value
    else {
        report_contract(
            session,
            request.call_span,
            definition,
            "it returned a value that is not an outcome",
        );
        return None;
    };
    let variant_of = |name: &str| hir.variant(*adt, session.interner().intern(name));
    let ok = variant_of("Ok");
    let failed = variant_of("Failed");
    let partial = variant_of("Partial");
    if Some(*variant) == ok && fields.len() == 1 {
        let tokens = stream_field(session, definition, request.call_span, kernel, &fields[0].1)?;
        return charge(session, request.call_span, definition, budget, tokens);
    }
    if Some(*variant) == failed && fields.len() == 1 {
        let message = text_field(session, &fields[0].1).unwrap_or_default();
        error(
            session,
            request.call_span,
            seal_error_codes::E2301,
            format!("`{}` refused the invocation: {message}", definition.name),
        )
        .help("fix the invocation the macro rejected, or report the gap to its author")
        .emit();
        return None;
    }
    if Some(*variant) == partial && fields.len() == 2 {
        let tokens = stream_field(session, definition, request.call_span, kernel, &fields[0].1)?;
        let message = text_field(session, &fields[1].1).unwrap_or_default();
        // A message the macro chose is not a compiler code: the diagnostics the
        // standard library's surface reports carry the macro's own code, which
        // arrives with that surface.
        session
            .diag()
            .warning(format!("`{}`: {message}", definition.name))
            .primary(request.call_span, "reported by this expansion")
            .emit();
        return charge(session, request.call_span, definition, budget, tokens);
    }
    report_contract(
        session,
        request.call_span,
        definition,
        "it returned an outcome without `Ok`, `Failed`, or `Partial`",
    );
    None
}

/// Reads a stream payload, reporting a payload that is not a live stream.
fn stream_field(
    session: &Session,
    definition: &MacroDef,
    call_span: Span,
    kernel: &Kernel<'_>,
    field: &ConstValue,
) -> Option<Vec<Token>> {
    let tokens = stream_word(field).and_then(|word| kernel.stream_tokens(HostValue::Usize(word)));
    if tokens.is_none() {
        report_contract(
            session,
            call_span,
            definition,
            "its outcome does not carry a token stream",
        );
    }
    tokens
}

/// Returns the stream handle an expansion value carries.
///
/// The handle is an integer, and the expansion that carries it is a newtype over
/// one: the standard library's `Expansion<M>` is such a struct, so a value of the
/// macro's own type is followed to the handle it holds.
fn stream_word(value: &ConstValue) -> Option<u64> {
    match value {
        ConstValue::Int { bits, .. } => u64::try_from(*bits).ok(),
        ConstValue::Struct { fields, .. } if fields.len() == 1 => stream_word(&fields[0].1),
        _ => None,
    }
}

/// Reads a message payload, when it is one.
fn text_field(session: &Session, field: &ConstValue) -> Option<String> {
    match field {
        ConstValue::Str { value, .. } => Some(session.interner().resolve(*value).to_owned()),
        _ => None,
    }
}

/// Charges the expansion's tokens against the chain and returns them.
///
/// The count is what the macro produced, not what parses: a macro that emits far
/// more than the invocation can use is refused before the front end parses any of
/// it.
fn charge(
    session: &Session,
    call_span: Span,
    definition: &MacroDef,
    budget: &mut ChainBudget,
    tokens: Vec<Token>,
) -> Option<Vec<Token>> {
    if let Err(exhausted) = budget.charge_tokens(tokens.len() as u64) {
        report_budget(session, call_span, definition, &exhausted);
        return None;
    }
    Some(tokens)
}

/// Reports an exhausted chain budget at the invocation.
fn report_budget(
    session: &Session,
    call_span: Span,
    definition: &MacroDef,
    exhausted: &BudgetExhausted,
) {
    let code = match exhausted.kind {
        BudgetKind::EmittedTokens => seal_error_codes::E2324,
        _ => seal_error_codes::E2326,
    };
    error(
        session,
        call_span,
        code,
        format!(
            "`{}` exhausted the chain's {} limit of {}",
            definition.name,
            exhausted.kind.as_str(),
            exhausted.limit
        ),
    )
    .help("make the expansion do less work, or split it into smaller macros")
    .emit();
}

/// Reports a run that failed in the interpreter.
fn report_runtime(
    session: &Session,
    call_span: Span,
    definition: &MacroDef,
    failure: &seal_vm::VmError,
) {
    let mut builder = error(
        session,
        call_span,
        failure.code(),
        format!("`{}` failed while running: {failure}", definition.name),
    );
    let depth = failure.backtrace().len();
    if depth > 1 {
        builder = builder.note(format!(
            "the run went through {depth} calls, innermost first"
        ));
    }
    builder.emit();
}

/// Reports an outcome that does not follow the contract.
fn report_contract(session: &Session, call_span: Span, definition: &MacroDef, detail: &str) {
    error(
        session,
        call_span,
        seal_error_codes::E2301,
        format!(
            "`{}` returned an invalid outcome: {detail}",
            definition.name
        ),
    )
    .help("return `Ok(stream)`, `Failed(message)`, or `Partial(stream, message)`")
    .emit();
}

/// Returns the granted capabilities of one definition.
///
/// Always-on capabilities are granted without being declared, which is what
/// [`MacroDef::grants`] encodes; the kernel is built from the same answer so the
/// authority a macro declares is the authority its run has.
fn grants(definition: &MacroDef) -> Grants {
    let mut grants = Grants::from_capabilities(Capability::ALWAYS);
    for capability in &definition.capabilities {
        grants.insert(*capability);
    }
    grants
}

/// Truncates `bits` to an integer of `width` bits, as the type requires.
fn truncate(bits: u64, width: u32) -> u128 {
    match width {
        64 => u128::from(bits),
        width => u128::from(bits & ((1u64 << width) - 1)),
    }
}

/// Maps the front end's position onto the runtime's.
fn position_of(position: InvocationPosition) -> Position {
    match position {
        InvocationPosition::Expr => Position::Expr,
        InvocationPosition::Ty => Position::Ty,
        InvocationPosition::Pat => Position::Pat,
        InvocationPosition::Stmt => Position::Stmt,
        InvocationPosition::Item => Position::Item,
    }
}

/// Starts an error at `span` with the given code.
fn error<'a>(
    session: &'a Session,
    span: Span,
    code: seal_error_codes::ErrorCode,
    message: impl Into<String>,
) -> seal_diagnostics::ErrorBuilder<'a> {
    session
        .diag()
        .error(message)
        .code(code.diag_code())
        .primary(span, "here")
}
