//! What a macro says when it refuses an invocation.
//!
//! A diagnostic is a value the compiler prints, not a string the macro formats:
//! it carries a severity, a message, one or more labels with their own spans,
//! notes, helps, and one replacement it can offer. The compiler is what turns
//! that structure into an error, a warning, a note, or a help, and what decides
//! how a label is drawn.
//!
//! The value is a handle: the kernel owns the parts, so a diagnostic can carry a
//! list of labels without the boundary carrying a list. Every method here is a
//! kernel operation, and a macro body calls them like any other helper.
//!
//! A span is a handle; `0` means "the invocation". A macro cannot name the call
//! it is expanding, so the compiler fills that location in: a diagnostic that
//! names no span still points at the code the author has to change.

module supermacro::diagnostic;

use supermacro::raw::diag_emit;
use supermacro::raw::diag_help;
use supermacro::raw::diag_label;
use supermacro::raw::diag_new;
use supermacro::raw::diag_note;
use supermacro::raw::diag_suggest;

/// How serious a finding is.
public enum Severity {
  /// The invocation is invalid.
  Error,
  /// The invocation is valid but suspicious.
  Warning,
  /// Context for another diagnostic.
  Note,
  /// An action the author may take.
  Help,
}

// A severity is a tag, so copying one copies no data.
impl Copy for Severity {}

/// Returns the tag the boundary uses for a severity.
///
/// The numbers are the boundary contract with the kernel, which maps them back
/// to its own severity. A new severity appends a tag; it never renumbers one.
func severity_tag(severity: Severity) -> usize {
  match severity {
    Severity::Error => 0,
    Severity::Warning => 1,
    Severity::Note => 2,
    Severity::Help => 3,
  }
}

/// How safe it is to apply a suggestion automatically.
public enum Applicability {
  /// The replacement is guaranteed to build.
  MachineApplicable,
  /// The replacement is likely correct.
  MaybeIncorrect,
  /// The replacement contains placeholders.
  HasPlaceholders,
}

// An applicability is a tag, so copying one copies no data.
impl Copy for Applicability {}

/// Returns the tag the boundary uses for an applicability.
func applicability_tag(applicability: Applicability) -> usize {
  match applicability {
    Applicability::MachineApplicable => 0,
    Applicability::MaybeIncorrect => 1,
    Applicability::HasPlaceholders => 2,
  }
}

/// A replacement a diagnostic offers.
///
/// The compiler shows it as a diff in the command-line output and applies it as
/// a fix in the editor when the applicability says it is safe.
public struct Suggestion {
  span: usize,
  replacement: *str,
  applicability: Applicability,
}

// A suggestion is a span, a string, and a tag, so copying one copies no list.
impl Copy for Suggestion {}

impl Suggestion {
  /// Creates a suggestion the compiler may apply automatically.
  public func new(span: usize, replacement: *str) -> Suggestion {
    Suggestion {
      span: span,
      replacement: replacement,
      applicability: Applicability::MachineApplicable,
    }
  }

  /// Creates a suggestion with an explicit applicability.
  public func with_applicability(
    span: usize,
    replacement: *str,
    applicability: Applicability,
  ) -> Suggestion {
    Suggestion {
      span: span,
      replacement: replacement,
      applicability: applicability,
    }
  }
}

/// One finding, built by the macro and printed by the compiler.
public struct Diagnostic {
  handle: usize,
}

// A diagnostic is a handle, so copying one copies the number, not the parts.
impl Copy for Diagnostic {}

impl Diagnostic {
  /// Wraps a diagnostic the compiler already holds.
  ///
  /// Only a value the compiler produced names `handle`: a diagnostic a callee
  /// reported, read back through an expansion failure. The handle is checked by
  /// the compiler when the diagnostic is forwarded or printed, so a number the
  /// macro made up is a bound error, not a wrong diagnostic.
  public func from_handle(handle: usize) -> Diagnostic {
    Diagnostic { handle: handle }
  }

  /// Creates an error at `span`.
  ///
  /// The message is the diagnostic's own text; the span is its primary label. A
  /// span of `0` means the invocation.
  @macro_helper
  public func error(span: usize, message: *str) -> Diagnostic {
    Diagnostic { handle: diag_new(severity_tag(Severity::Error), span, message) }
  }

  /// Creates a warning at `span`.
  @macro_helper
  public func warning(span: usize, message: *str) -> Diagnostic {
    Diagnostic { handle: diag_new(severity_tag(Severity::Warning), span, message) }
  }

  /// Creates a note at `span`.
  ///
  /// A note is context for another finding; it is never the reason a build
  /// fails.
  @macro_helper
  public func note_at(span: usize, message: *str) -> Diagnostic {
    Diagnostic { handle: diag_new(severity_tag(Severity::Note), span, message) }
  }

  /// Creates a help at `span`.
  ///
  /// A help is an action the author may take; it never fails a build on its own.
  @macro_helper
  public func help_at(span: usize, message: *str) -> Diagnostic {
    Diagnostic { handle: diag_new(severity_tag(Severity::Help), span, message) }
  }

  /// Adds a label that marks where the finding is.
  @macro_helper
  public func label(self: *Diagnostic, span: usize, message: *str) -> Diagnostic {
    Diagnostic { handle: diag_label((*self).handle, span, message, true) }
  }

  /// Adds a label that supports the finding.
  @macro_helper
  public func secondary(self: *Diagnostic, span: usize, message: *str) -> Diagnostic {
    Diagnostic { handle: diag_label((*self).handle, span, message, false) }
  }

  /// Adds context printed after the labels.
  @macro_helper
  public func note(self: *Diagnostic, message: *str) -> Diagnostic {
    Diagnostic { handle: diag_note((*self).handle, message) }
  }

  /// Adds an action the author may take.
  @macro_helper
  public func help(self: *Diagnostic, message: *str) -> Diagnostic {
    Diagnostic { handle: diag_help((*self).handle, message) }
  }

  /// Offers a replacement.
  ///
  /// One diagnostic carries one suggestion; a second call is a macro bug, which
  /// the boundary reports instead of dropping the first.
  @macro_helper
  public func suggest(self: *Diagnostic, suggestion: Suggestion) -> Diagnostic {
    Diagnostic {
      handle: diag_suggest(
        (*self).handle,
        suggestion.span,
        suggestion.replacement,
        applicability_tag(suggestion.applicability),
      ),
    }
  }

  /// Reports the finding without failing the expansion.
  ///
  /// This is how a macro reports warnings while still producing tokens: the
  /// compiler prints them in the order the macro emitted them, and the expansion
  /// is used as usual. An emitted error still fails the build, because severity
  /// decides that, not the outcome's variant.
  @macro_helper
  public func emit(self: *Diagnostic) {
    diag_emit((*self).handle);
  }
}
