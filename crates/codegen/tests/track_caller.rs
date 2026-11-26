//! End-to-end behavior of the `@track_caller` attribute.
//!
//! A tracked function reports the position of the call that entered it, so the
//! panic location names the caller's source line instead of the line that holds
//! the `panic` expression.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run_captured};

/// Compiles `source` at both optimization levels and returns standard error.
fn panic_message(name: &str, source: &str) -> String {
    let mut messages = Vec::new();
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new(name);
        compile(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("{name}: compilation failed at {opt_level:?}: {error}"));
        let result = run_captured(output.path());
        assert_eq!(
            result.status.code(),
            Some(101),
            "{name}: unexpected exit status at {opt_level:?}"
        );
        messages.push(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    assert_eq!(
        messages[0], messages[1],
        "{name}: the panic location changed with the optimization level"
    );
    messages.remove(0)
}

#[test]
fn a_tracked_function_reports_its_call_site() {
    let source = "\
@track_caller
func report() {
  panic(\"failure\")
}

func main() -> i32 {
  report();
  0
}
";
    assert_eq!(
        panic_message("track-caller-free", source),
        "panic: failure at <test.sl>:7:3\n"
    );
}

#[test]
fn a_tracked_function_forwards_the_outermost_call_site() {
    let source = "\
@track_caller
func inner() {
  panic(\"deep\")
}

@track_caller
func wrapper() {
  inner()
}

func main() -> i32 {
  wrapper();
  0
}
";
    assert_eq!(
        panic_message("track-caller-forward", source),
        "panic: deep at <test.sl>:12:3\n"
    );
}

#[test]
fn a_tracked_method_reports_the_receiver_call_site() {
    let source = "\
struct Token { value: i32 }

impl Token {
  @track_caller
  func fail(self: *Token) {
    panic(\"method\")
  }
}

func main() -> i32 {
  Token { value: 0 }.fail();
  0
}
";
    assert_eq!(
        panic_message("track-caller-method", source),
        "panic: method at <test.sl>:11:3\n"
    );
}

#[test]
fn an_untracked_function_reports_its_own_panic_expression() {
    let source = "\
func report() {
  panic(\"own\")
}

func main() -> i32 {
  report();
  0
}
";
    assert_eq!(
        panic_message("track-caller-none", source),
        "panic: own at <test.sl>:2:3\n"
    );
}

#[test]
fn every_instantiation_of_a_tracked_generic_reports_the_call_site() {
    let source = "\
@track_caller
func report<T>(value: T) {
  panic(\"generic\")
}

func main() -> i32 {
  report(1);
  report(true);
  0
}
";
    assert_eq!(
        panic_message("track-caller-generic", source),
        "panic: generic at <test.sl>:7:3\n"
    );
}

#[test]
fn a_tracked_entry_point_reports_the_process_entry() {
    let source = "\
@track_caller
func main() -> i32 {
  panic(\"entry\")
}
";
    assert_eq!(
        panic_message("track-caller-entry", source),
        "panic: entry at <entry>:0:0\n"
    );
}

#[test]
fn a_runtime_check_inside_a_tracked_function_reports_the_caller() {
    let source = "\
@track_caller
func divide(value: i32) -> i32 {
  value / 0
}

func main() -> i32 {
  divide(1)
}
";
    let message = panic_message("track-caller-division", source);
    assert_eq!(
        message,
        "panic: attempt to divide by zero at <test.sl>:7:3\n"
    );
}
