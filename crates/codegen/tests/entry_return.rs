//! End-to-end code generation for the entry exit contract.
//!
//! Every test here compiles with the resolved path: type checking selects the
//! contract, the conversion becomes a monomorphization root, and code
//! generation receives the descriptor. The legacy path, which decides from the
//! return type alone, is exercised separately.

use seal_codegen::{CodegenError, Emit, EntryPointError};
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, compile_with_entry_return, run};

/// Compiles `source` with a resolved exit contract at `O0` and `O2` and asserts
/// the executable's exit status.
fn assert_status(source: &str, expected: i32, stem: &str) {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, format!("{stem}-debug")),
        (OptLevel::O2, false, format!("{stem}-release")),
    ] {
        let output = TempOutput::new(&suffix);
        compile_with_entry_return(
            source,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .unwrap_or_else(|error| panic!("{stem} failed to compile at {opt_level:?}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "{stem} produced the wrong status at {opt_level:?}"
        );
    }
}

const CUSTOM: &str = "\
enum Outcome { Failure, Success } \
impl EntryReturn for Outcome { \
    func into_exit_code(self: Outcome) -> i32 { \
        match self { \
            Outcome::Failure => 3, \
            Outcome::Success => 0, \
        } \
    } \
}";

#[test]
fn the_scalar_fast_paths_keep_their_status() {
    assert_status("func main() -> i32 { 7 }", 7, "entry-i32");
    assert_status("func main() { }", 0, "entry-unit");
}

#[test]
fn a_custom_type_returns_its_chosen_status() {
    assert_status(
        &format!("{CUSTOM} func main() -> Outcome {{ Outcome::Failure }}"),
        3,
        "entry-custom",
    );
    assert_status(
        &format!("{CUSTOM} func main() -> Outcome {{ Outcome::Success }}"),
        0,
        "entry-custom-success",
    );
}

#[test]
fn a_generic_implementation_is_collected_as_an_explicit_root() {
    let source = "\
struct Wrapper<T> { value: T } \
impl<T> EntryReturn for Wrapper<T> { \
    func into_exit_code(self: Wrapper<T>) -> i32 { 5 } \
} \
func main() -> Wrapper<i32> { Wrapper { value: 0 } }";
    assert_status(source, 5, "entry-generic");
}

#[test]
fn a_fallible_enum_maps_ok_to_zero_and_err_to_one() {
    let source = "\
enum Fallible<T, E> { Ok(T), Err(E) } \
impl<T, E> EntryReturn for Fallible<T, E> { \
    func into_exit_code(self: Fallible<T, E>) -> i32 { \
        match self { \
            Fallible::Ok(_) => 0, \
            Fallible::Err(_) => 1, \
        } \
    } \
} \
func main() -> Fallible<(), i32> { Fallible::Err(7) }";
    assert_status(source, 1, "entry-fallible");
}

#[test]
fn the_conversion_runs_exactly_once() {
    let source = "\
struct Marker { value: i32 } \
static mut CALLS: i32 = 0; \
impl EntryReturn for Marker { \
    func into_exit_code(self: Marker) -> i32 { \
        unsafe { CALLS += 1; } \
        unsafe { CALLS } \
    } \
} \
func main() -> Marker { Marker { value: 0 } }";
    assert_status(source, 1, "entry-once");
}

#[test]
fn the_conversion_drops_its_parameter_exactly_once() {
    // The conversion moves the payload out of the carrier, drops it, and only
    // then reads the counter. The status is that count: a missing drop exits
    // with `0`, and a second drop exits with `2`.
    let source = "\
struct Payload { value: i32 } \
impl Drop for Payload { \
    func drop(self: *mut Payload) { unsafe { DROPS += 1; } } \
} \
static mut DROPS: i32 = 0; \
enum Carried { Value(Payload), Nothing } \
impl EntryReturn for Carried { \
    func into_exit_code(self: Carried) -> i32 { \
        match self { \
            Carried::Value(payload) => { \
                drop(payload); \
                unsafe { DROPS } \
            } \
            Carried::Nothing => 7, \
        } \
    } \
} \
func main() -> Carried { Carried::Value(Payload { value: 1 }) }";
    assert_status(source, 1, "entry-drop-once");
}

#[test]
fn the_legacy_path_never_treats_an_aggregate_as_zero() {
    let output = TempOutput::new("entry-legacy-aggregate");
    let error = compile(
        &format!("{CUSTOM} func main() -> Outcome {{ Outcome::Failure }}"),
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect_err("an aggregate return needs a resolved contract");
    assert!(
        matches!(
            error,
            CodegenError::EntryPoint(EntryPointError::ReturnType(_))
        ),
        "expected a return-type rejection, got {error:?}"
    );
}
