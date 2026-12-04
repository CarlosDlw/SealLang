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

use seal_diagnostics::DiagCtxt;
use seal_hir::{
    Expansion, ExpansionCost, ExpansionForm, ExpansionMode, ExpansionOrigin, ExpansionRequest, Hir,
    InvocationPosition, Provenance, SupermacroExpansion,
};
use seal_interp::ConstValue;
use seal_lexer::Token;
use seal_session::Session;
use seal_span::Span;
use seal_supermacro::Origin as HostOrigin;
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

/// Runs `definition` for `request` and returns what it produced.
///
/// The record always comes back, including for an invocation that refused the
/// call: a build that failed still has to say which invocation failed and what
/// it cost. `tokens` is empty when the invocation failed, and the front end
/// turns the call into an error expression, so a failed expansion never leaves
/// half of its output in the tree.
pub(crate) fn run(
    session: &Session,
    dcx: &DiagCtxt,
    hir: &Hir,
    mir: &seal_mir::Mir,
    definition: &MacroDef,
    request: &ExpansionRequest<'_>,
    budget: &mut ChainBudget,
) -> Expansion {
    let spent = cost(budget);
    let errors_before = dcx.error_count();
    let produced = if !check_form(dcx, definition, request.call_span)
        || !check_position(dcx, definition, request)
    {
        None
    } else if let Err(exhausted) = budget.enter() {
        report_budget(dcx, request.call_span, definition, &exhausted);
        None
    } else {
        let produced = execute(session, dcx, hir, mir, definition, request, budget);
        budget.leave();
        produced
    };
    let failed = produced.is_none();
    let produced = produced.unwrap_or_default();
    let tokens: Vec<Token> = produced.iter().map(|(token, _)| *token).collect();
    let record = SupermacroExpansion {
        definition: request.owner,
        form: form_of(definition.form),
        mode: mode_of(definition.mode),
        position: request.position,
        call_span: request.call_span,
        call_path: request.call_path,
        module: request.module,
        arguments: tokens_fingerprint(request.arguments),
        output: tokens_fingerprint(&tokens),
        grants: grants_of(definition),
        cost: cost_since(spent, budget),
        diagnostics: dcx
            .error_count()
            .saturating_sub(errors_before)
            .try_into()
            .unwrap_or(u32::MAX),
        printed: seal_expand::print_tokens(&tokens, session.interner()),
        provenance: provenance_of(&produced),
        failed,
    };
    Expansion { tokens, record }
}

/// Maps the kernel's origins onto the record's, in stream order.
fn provenance_of(produced: &[(Token, HostOrigin)]) -> Vec<Provenance> {
    produced
        .iter()
        .enumerate()
        .map(|(index, (_, origin))| Provenance {
            token: index.try_into().unwrap_or(u32::MAX),
            origin: match *origin {
                HostOrigin::Source(span) => ExpansionOrigin::Source(span),
                HostOrigin::Expanded { site, span } => ExpansionOrigin::Expanded { site, span },
            },
        })
        .collect()
}

/// Returns what the chain has spent so far.
fn cost(budget: &ChainBudget) -> ExpansionCost {
    ExpansionCost {
        steps: budget.steps_used(),
        tokens: budget.tokens_emitted(),
        host_calls: budget.host_calls(),
        expansions: u64::from(budget.expansions()),
    }
}

/// Returns what the invocation spent, as the difference from `spent`.
fn cost_since(spent: ExpansionCost, budget: &ChainBudget) -> ExpansionCost {
    let now = cost(budget);
    ExpansionCost {
        steps: now.steps.saturating_sub(spent.steps),
        tokens: now.tokens.saturating_sub(spent.tokens),
        host_calls: now.host_calls.saturating_sub(spent.host_calls),
        expansions: now.expansions.saturating_sub(spent.expansions),
    }
}

/// Returns the fingerprint of `tokens`, ignoring spans and contexts.
///
/// Two calls that pass the same tokens are the same step of a chain; where they
/// were written does not change what the macro sees.
pub(crate) fn tokens_fingerprint(tokens: &[Token]) -> seal_hash::Fingerprint {
    seal_expand::argument_fingerprint(&seal_expand::Input::new(tokens.to_vec()))
}

/// Returns the declared capabilities, in the order a tool prints them.
fn grants_of(definition: &MacroDef) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = definition
        .capabilities
        .iter()
        .map(|capability| capability.name())
        .collect();
    names.sort_unstable();
    names
}

/// Maps the engine's form onto the front end's vocabulary.
fn form_of(form: Form) -> ExpansionForm {
    match form {
        Form::Bang => ExpansionForm::Bang,
        Form::Attribute => ExpansionForm::Attribute,
        Form::Derive => ExpansionForm::Derive,
    }
}

/// Maps the engine's mode onto the front end's vocabulary.
fn mode_of(mode: seal_supermacro::Mode) -> ExpansionMode {
    match mode {
        seal_supermacro::Mode::Expr => ExpansionMode::Expr,
        seal_supermacro::Mode::Ty => ExpansionMode::Ty,
        seal_supermacro::Mode::Pat => ExpansionMode::Pat,
        seal_supermacro::Mode::Stmt => ExpansionMode::Stmt,
        seal_supermacro::Mode::Item => ExpansionMode::Item,
        seal_supermacro::Mode::Items => ExpansionMode::Items,
    }
}

/// Checks that the definition is called with the syntax its form declares.
///
/// A bang definition is the only form invoked with `!` in an expression; the
/// other forms are invoked by an attribute, which the attribute slice owns. The
/// check comes first because it needs nothing but the declaration, so a
/// misplaced call costs no execution.
fn check_form(dcx: &DiagCtxt, definition: &MacroDef, call_span: Span) -> bool {
    if definition.form == Form::Bang {
        return true;
    }
    error(
        dcx,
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
fn check_position(dcx: &DiagCtxt, definition: &MacroDef, request: &ExpansionRequest<'_>) -> bool {
    let position = position_of(request.position);
    if definition.mode.accepts(position) {
        return true;
    }
    error(
        dcx,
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
    dcx: &DiagCtxt,
    hir: &Hir,
    mir: &seal_mir::Mir,
    definition: &MacroDef,
    request: &ExpansionRequest<'_>,
    budget: &mut ChainBudget,
) -> Option<Vec<(Token, HostOrigin)>> {
    let mut kernel = Kernel::new(
        Arc::clone(session.source_map()),
        session.interner(),
        grants(definition),
    );
    let argument = bind_invocation(dcx, hir, definition, request, &mut kernel)?;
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
            report_runtime(dcx, request.call_span, definition, &failure);
            return None;
        }
    };
    let produced = read_outcome(
        Report { session, dcx },
        hir,
        definition,
        request,
        &kernel,
        &value,
        budget,
    );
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
    dcx: &DiagCtxt,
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
            dcx,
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

/// The session and the sink one expansion reports through.
#[derive(Clone, Copy)]
struct Report<'a> {
    session: &'a Session,
    dcx: &'a DiagCtxt,
}

/// Reads the outcome a macro returned.
fn read_outcome(
    report: Report<'_>,
    hir: &Hir,
    definition: &MacroDef,
    request: &ExpansionRequest<'_>,
    kernel: &Kernel<'_>,
    value: &ConstValue,
    budget: &mut ChainBudget,
) -> Option<Vec<(Token, HostOrigin)>> {
    let ConstValue::Variant {
        adt,
        variant,
        fields,
        ..
    } = value
    else {
        report_contract(
            report.dcx,
            request.call_span,
            definition,
            "it returned a value that is not an outcome",
        );
        return None;
    };
    let variant_of = |name: &str| hir.variant(*adt, report.session.interner().intern(name));
    let ok = variant_of("Ok");
    let failed = variant_of("Failed");
    let partial = variant_of("Partial");
    if Some(*variant) == ok && fields.len() == 1 {
        let tokens = stream_field(
            report.dcx,
            definition,
            request.call_span,
            kernel,
            &fields[0].1,
        )?;
        return charge(report.dcx, request.call_span, definition, budget, tokens);
    }
    if Some(*variant) == failed && fields.len() == 1 {
        let message = text_field(report.session, &fields[0].1).unwrap_or_default();
        error(
            report.dcx,
            request.call_span,
            seal_error_codes::E2301,
            format!("`{}` refused the invocation: {message}", definition.name),
        )
        .help("fix the invocation the macro rejected, or report the gap to its author")
        .emit();
        return None;
    }
    if Some(*variant) == partial && fields.len() == 2 {
        let tokens = stream_field(
            report.dcx,
            definition,
            request.call_span,
            kernel,
            &fields[0].1,
        )?;
        let message = text_field(report.session, &fields[1].1).unwrap_or_default();
        // A message the macro chose is not a compiler code: the diagnostics the
        // standard library's surface reports carry the macro's own code, which
        // arrives with that surface.
        report
            .dcx
            .warning(format!("`{}`: {message}", definition.name))
            .primary(request.call_span, "reported by this expansion")
            .emit();
        return charge(report.dcx, request.call_span, definition, budget, tokens);
    }
    report_contract(
        report.dcx,
        request.call_span,
        definition,
        "it returned an outcome without `Ok`, `Failed`, or `Partial`",
    );
    None
}

/// Reads a stream payload, reporting a payload that is not a live stream.
fn stream_field(
    dcx: &DiagCtxt,
    definition: &MacroDef,
    call_span: Span,
    kernel: &Kernel<'_>,
    field: &ConstValue,
) -> Option<Vec<(Token, HostOrigin)>> {
    let tokens = stream_word(field).and_then(|word| kernel.stream_tokens(HostValue::Usize(word)));
    if tokens.is_none() {
        report_contract(
            dcx,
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
    dcx: &DiagCtxt,
    call_span: Span,
    definition: &MacroDef,
    budget: &mut ChainBudget,
    tokens: Vec<(Token, HostOrigin)>,
) -> Option<Vec<(Token, HostOrigin)>> {
    if let Err(exhausted) = budget.charge_tokens(tokens.len() as u64) {
        report_budget(dcx, call_span, definition, &exhausted);
        return None;
    }
    Some(tokens)
}

/// Reports an exhausted chain budget at the invocation.
pub(crate) fn report_budget(
    dcx: &DiagCtxt,
    call_span: Span,
    definition: &MacroDef,
    exhausted: &BudgetExhausted,
) {
    let code = match exhausted.kind {
        BudgetKind::EmittedTokens => seal_error_codes::E2324,
        _ => seal_error_codes::E2326,
    };
    error(
        dcx,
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
    dcx: &DiagCtxt,
    call_span: Span,
    definition: &MacroDef,
    failure: &seal_vm::VmError,
) {
    let mut builder = error(
        dcx,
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
fn report_contract(dcx: &DiagCtxt, call_span: Span, definition: &MacroDef, detail: &str) {
    error(
        dcx,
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
    dcx: &'a DiagCtxt,
    span: Span,
    code: seal_error_codes::ErrorCode,
    message: impl Into<String>,
) -> seal_diagnostics::ErrorBuilder<'a> {
    dcx.error(message)
        .code(code.diag_code())
        .primary(span, "here")
}
