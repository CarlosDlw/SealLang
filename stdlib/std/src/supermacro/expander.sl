//! Expanding another macro from a macro body.
//!
//! A body normally composes tokens. Sometimes it has to run a macro the caller
//! can see: an attribute that selects a derive, a wrapper that forwards to
//! whichever macro a path names. This module is that door.
//!
//! Resolution uses the invoking module's scope, exactly as if the call were
//! written there, and the nested run shares the chain: its steps, its depth, and
//! its cycles are the caller's, so a macro that expands itself is refused
//! instead of looping.
//!
//! Every failure is a value. A macro decides whether to report a missing name,
//! a denied capability, or a callee's diagnostics; the compiler does not emit a
//! diagnostic behind the body's back. The one exception is a chain limit, which
//! is reported (`E2326`) because the build cannot continue past it.

module supermacro::expander;

use core::option::Option;
use core::result::Result;
use supermacro::decl::Decl;
use supermacro::diagnostic::Diagnostic;
use supermacro::expansion::Expansion;
use supermacro::path::Path;
use supermacro::raw::expand_diag_at;
use supermacro::raw::expand_diag_len;
use supermacro::raw::expand_info;
use supermacro::raw::expand_info_api;
use supermacro::raw::expand_info_capability_at;
use supermacro::raw::expand_info_capability_len;
use supermacro::raw::expand_info_engine;
use supermacro::raw::expand_info_form;
use supermacro::raw::expand_info_heap;
use supermacro::raw::expand_info_helper_at;
use supermacro::raw::expand_info_helper_len;
use supermacro::raw::expand_info_mode;
use supermacro::raw::expand_info_name;
use supermacro::raw::expand_info_span;
use supermacro::raw::expand_info_steps;
use supermacro::raw::expand_outcome_diagnostics;
use supermacro::raw::expand_outcome_form;
use supermacro::raw::expand_outcome_kind;
use supermacro::raw::expand_outcome_message;
use supermacro::raw::expand_outcome_ref;
use supermacro::raw::expand_outcome_tokens;
use supermacro::raw::expand_resolve;
use supermacro::raw::expand_run;
use supermacro::stream::TokenStream;
use supermacro::ty::QueryError;

/// Which engine runs a macro.
public enum Engine {
  /// The declarative template engine.
  Declarative,
  /// The macro-body engine.
  Supermacro,
}

// An engine is a tag, so copying one copies no data.
impl Copy for Engine {}

impl Engine {
  /// Returns the engine's name, as a diagnostic spells it.
  public func name(self: *Engine) -> *str {
    match self {
      Engine::Declarative => "declarative",
      Engine::Supermacro => "supermacro",
    }
  }

  /// Returns whether the engine is the declarative one.
  public func is_declarative(self: *Engine) -> bool {
    match self {
      Engine::Declarative => true,
      Engine::Supermacro => false,
    }
  }

  /// Returns the tag the boundary carries.
  func tag(self: *Engine) -> usize {
    match self {
      Engine::Declarative => 0,
      Engine::Supermacro => 1,
    }
  }

  /// Returns the engine with this tag.
  func from_tag(tag: usize) -> Engine {
    match tag {
      0 => Engine::Declarative,
      _ => Engine::Supermacro,
    }
  }
}

/// How a macro is invoked.
public enum Form {
  /// `name!(...)` in expression, statement, type, or pattern position.
  Bang,
  /// `@name(...)` on a declaration.
  Attribute,
  /// `@derive(Name)` on a struct, union, or enum.
  Derive,
}

// A form is a tag, so copying one copies no data.
impl Copy for Form {}

impl Form {
  /// Returns the form's name, as a diagnostic spells it.
  public func name(self: *Form) -> *str {
    match self {
      Form::Bang => "bang",
      Form::Attribute => "attribute",
      Form::Derive => "derive",
    }
  }

  /// Returns whether the form annotates a declaration.
  public func is_item(self: *Form) -> bool {
    match self {
      Form::Bang => false,
      Form::Attribute => true,
      Form::Derive => true,
    }
  }

  /// Returns the tag the boundary carries.
  func tag(self: *Form) -> usize {
    match self {
      Form::Bang => 0,
      Form::Attribute => 1,
      Form::Derive => 2,
    }
  }

  /// Returns the form with this tag.
  func from_tag(tag: usize) -> Form {
    match tag {
      0 => Form::Bang,
      1 => Form::Attribute,
      _ => Form::Derive,
    }
  }
}

/// The grammar a macro produces.
public enum Mode {
  /// An expression.
  Expr,
  /// A single item.
  Item,
  /// A statement in a block.
  Stmt,
  /// A type.
  Ty,
  /// A pattern.
  Pat,
  /// One or more items.
  Items,
}

// A mode is a tag, so copying one copies no data.
impl Copy for Mode {}

impl Mode {
  /// Returns the mode's name, as a diagnostic spells it.
  public func name(self: *Mode) -> *str {
    match self {
      Mode::Expr => "Expr",
      Mode::Item => "Item",
      Mode::Stmt => "Stmt",
      Mode::Ty => "Ty",
      Mode::Pat => "Pat",
      Mode::Items => "Items",
    }
  }

  /// Returns whether the mode produces declarations.
  public func is_items(self: *Mode) -> bool {
    match self {
      Mode::Item => true,
      Mode::Items => true,
      _ => false,
    }
  }

  /// Returns the tag the boundary carries.
  func tag(self: *Mode) -> usize {
    match self {
      Mode::Expr => 0,
      Mode::Item => 1,
      Mode::Stmt => 2,
      Mode::Ty => 3,
      Mode::Pat => 4,
      Mode::Items => 5,
    }
  }

  /// Returns the mode with this tag.
  func from_tag(tag: usize) -> Mode {
    match tag {
      0 => Mode::Expr,
      1 => Mode::Item,
      2 => Mode::Stmt,
      3 => Mode::Ty,
      4 => Mode::Pat,
      _ => Mode::Items,
    }
  }
}

/// One macro a resolution found.
///
/// A reference is opaque: it names the definition the compiler resolved, and it
/// stays valid for the rest of the invocation. Passing it back is the only thing
/// a macro does with it.
public struct MacroRef {
  reference: usize,
}

// A reference is a handle, so copying one copies the number.
impl Copy for MacroRef {}

impl MacroRef {
  /// Wraps the handle a resolution returned.
  func from_handle(reference: usize) -> MacroRef {
    MacroRef { reference: reference }
  }

  /// Returns the handle the reference is known by.
  public func handle(self: *MacroRef) -> usize {
    (*self).reference
  }

  /// Returns the macro's declared facts.
  @macro_helper
  public func info(self: *MacroRef) -> Result<MacroInfo, QueryError> {
    macro_info((*self))
  }
}

/// What a resolved macro declares.
public struct MacroInfo {
  info: usize,
}

// The facts are a handle into the invocation, so copying one copies the number.
impl Copy for MacroInfo {}

impl MacroInfo {
  /// Returns which engine runs the macro.
  @macro_helper
  public func engine(self: *MacroInfo) -> Engine {
    Engine::from_tag(expand_info_engine((*self).info))
  }

  /// Returns the macro's declared name.
  @macro_helper
  public func name(self: *MacroInfo) -> *str {
    expand_info_name((*self).info)
  }

  /// Returns how the macro is invoked.
  @macro_helper
  public func form(self: *MacroInfo) -> Form {
    Form::from_tag(expand_info_form((*self).info))
  }

  /// Returns the grammar the macro produces.
  @macro_helper
  public func mode(self: *MacroInfo) -> Mode {
    Mode::from_tag(expand_info_mode((*self).info))
  }

  /// Returns the API version the declaration targets.
  @macro_helper
  public func api(self: *MacroInfo) -> usize {
    expand_info_api((*self).info)
  }

  /// Returns the declared step allowance.
  @macro_helper
  public func budget_steps(self: *MacroInfo) -> u128 {
    expand_info_steps((*self).info)
  }

  /// Returns the declared heap allowance.
  @macro_helper
  public func budget_heap(self: *MacroInfo) -> u128 {
    expand_info_heap((*self).info)
  }

  /// Returns a span handle over the declaration's name.
  @macro_helper
  public func span(self: *MacroInfo) -> usize {
    expand_info_span((*self).info)
  }

  /// Returns how many capabilities the declaration grants.
  @macro_helper
  public func capability_len(self: *MacroInfo) -> usize {
    expand_info_capability_len((*self).info)
  }

  /// Returns one granted capability, or an empty name past the end.
  @macro_helper
  public func capability(self: *MacroInfo, index: usize) -> *str {
    expand_info_capability_at((*self).info, index)
  }

  /// Returns how many helper attributes the declaration claims.
  @macro_helper
  public func helper_len(self: *MacroInfo) -> usize {
    expand_info_helper_len((*self).info)
  }

  /// Returns one claimed helper attribute, or an empty name past the end.
  @macro_helper
  public func helper(self: *MacroInfo, index: usize) -> *str {
    expand_info_helper_at((*self).info, index)
  }
}

/// The diagnostics one callee reported.
public struct DiagnosticList {
  list: usize,
}

// A list is a handle, so copying one copies the number.
impl Copy for DiagnosticList {}

impl DiagnosticList {
  /// Returns how many diagnostics the list holds.
  @macro_helper
  public func len(self: *DiagnosticList) -> usize {
    expand_diag_len((*self).list)
  }

  /// Returns one diagnostic, or `None` past the end.
  @macro_helper
  public func at(self: *DiagnosticList, index: usize) -> Option<Diagnostic> {
    if index >= (*self).len() {
      return Option::None;
    }
    Option::Some(Diagnostic::from_handle(expand_diag_at((*self).list, index)))
  }
}

/// Why a programmatic expansion produced no tokens.
public enum ExpandError {
  /// The path names no macro in the caller's scope.
  NotFound,
  /// The path names more than one macro.
  Ambiguous,
  /// The attachment does not match the callee's form.
  WrongForm(Form),
  /// The invoking package denies a capability the callee needs.
  Denied(*str),
  /// The expansion re-entered itself with the same input.
  Cycle(*str),
  /// The callee failed, and these are the diagnostics it reported.
  Failed(DiagnosticList),
  /// The chain would exceed a limit.
  Limit(*str),
}

// Every failure is a tag, a form, or a handle, so copying one copies numbers.
impl Copy for ExpandError {}

impl ExpandError {
  /// Returns a short name of the failure, for a diagnostic's own text.
  public func name(self: *ExpandError) -> *str {
    match self {
      ExpandError::NotFound => "not found",
      ExpandError::Ambiguous => "ambiguous",
      ExpandError::WrongForm(_) => "wrong form",
      ExpandError::Denied(_) => "denied",
      ExpandError::Cycle(_) => "cycle",
      ExpandError::Failed(_) => "failed",
      ExpandError::Limit(_) => "limit",
    }
  }

  /// Returns the refusal's explanation, when the failure carries one.
  public func message(self: *ExpandError) -> *str {
    match self {
      ExpandError::NotFound => "the path names no macro in this scope",
      ExpandError::Ambiguous => "the path names more than one macro",
      ExpandError::WrongForm(_) => "the attachment does not match the callee's form",
      ExpandError::Denied(message) => message,
      ExpandError::Cycle(message) => message,
      ExpandError::Failed(_) => "the callee reported errors",
      ExpandError::Limit(message) => message,
    }
  }

  /// Returns the diagnostics the callee reported, when it failed.
  public func diagnostics(self: *ExpandError) -> Option<DiagnosticList> {
    match self {
      ExpandError::Failed(list) => Option::Some(list),
      _ => Option::None,
    }
  }
}

/// Resolves a macro path at the call site.
///
/// The path's last segment names the macro; resolution uses the invoking
/// module's scope, the same one a written call would use. A name declared
/// inside the macro body is not visible to the caller and is not searched.
@macro_helper
public func resolve_macro(path: Path) -> Result<MacroRef, QueryError> {
  let outcome = expand_resolve(path.tokens().handle(), path.span());
  let kind = expand_outcome_kind(outcome);
  if kind == 0 {
    Result::Ok(MacroRef::from_handle(expand_outcome_ref(outcome)))
  } else if kind == 2 {
    Result::Err(QueryError::of(
      3,
      expand_outcome_message(outcome),
      path.span(),
    ))
  } else {
    Result::Err(QueryError::of(
      2,
      expand_outcome_message(outcome),
      path.span(),
    ))
  }
}

/// Returns the facts of a resolved macro.
///
/// The facts describe the declaration, not the invocation: name, form, mode,
/// API, capabilities, helpers, and the declared allowances. They are what a
/// wrapper needs to choose a forwarding strategy without running anything.
@macro_helper
public func macro_info(reference: MacroRef) -> Result<MacroInfo, QueryError> {
  Result::Ok(MacroInfo {
    info: expand_info(reference.handle()),
  })
}

/// Runs the macro `target` names.
///
/// `arguments` is the callee's input: the expression position input of a
/// declarative macro, or the argument stream of a body macro. `attachment` is
/// the declaration an attribute or derive callee reads; a bang callee takes
/// `None`. The produced tokens are typed by `M`, so the compiler parses them in
/// that mode at the splice site.
///
/// The nested run shares the caller's chain: its steps count against the same
/// budget, its depth adds to the same limit, and its frames join the same cycle
/// stack. A limit is reported as `E2326` and also returned as
/// [`ExpandError::Limit`], because the chain cannot continue past it.
@macro_helper
public func expand<M>(
  target: MacroRef,
  arguments: TokenStream,
  attachment: Option<Decl>,
) -> Result<Expansion<M>, ExpandError> {
  let mut has_attachment = false;
  let mut attachment_stream = arguments;
  match attachment {
    Option::Some(decl) => {
      has_attachment = true;
      attachment_stream = decl.to_tokens();
    }
    Option::None => {}
  }
  let outcome = expand_run(
    target.handle(),
    arguments.handle(),
    attachment_stream.handle(),
    has_attachment,
  );
  let kind = expand_outcome_kind(outcome);
  match kind {
    0 => Result::Ok(Expansion::of(TokenStream::from_handle(
      expand_outcome_tokens(outcome),
    ))),
    1 => Result::Err(ExpandError::NotFound),
    2 => Result::Err(ExpandError::Ambiguous),
    3 => Result::Err(ExpandError::WrongForm(Form::from_tag(
      expand_outcome_form(outcome),
    ))),
    4 => Result::Err(ExpandError::Denied(expand_outcome_message(outcome))),
    5 => Result::Err(ExpandError::Cycle(expand_outcome_message(outcome))),
    6 => Result::Err(ExpandError::Failed(DiagnosticList {
      list: expand_outcome_diagnostics(outcome),
    })),
    _ => Result::Err(ExpandError::Limit(expand_outcome_message(outcome))),
  }
}
