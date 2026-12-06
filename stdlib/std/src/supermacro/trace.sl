//! Trace events a macro reports.
//!
//! An event names the step the macro is tracing and carries a message. Events
//! are observations, not authority: they never change the tokens an expansion
//! produces, and a build that does not request a trace discards them.

module supermacro::trace;

use supermacro::raw::trace_event;

/// Reports one trace event.
@macro_helper
public func event(target: *str, message: *str) -> bool {
  trace_event(target, message)
}
