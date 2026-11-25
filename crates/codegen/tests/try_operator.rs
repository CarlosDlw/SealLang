//! End-to-end code generation for postfix propagation.
//!
//! The fixture declares its own carriers because the standard library does not
//! install canonical `Try` implementations yet. It exercises a successful
//! propagation, a failing propagation with a scope-local destructor, a residual
//! that accumulates context, nested `??`, and `?` inside closures.

use std::fs;

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run_captured};

/// Carrier and protocol definitions shared by the end-to-end programs.
const SUPPORT: &str = "\
enum LocalResult<T, E> { Ok(T), Err(E) } \
impl<T, E> Try<T, E> for LocalResult<T, E> { \
    func branch(self: Self) -> ControlFlow<E, T> { \
        match self { \
            LocalResult::Ok(value) => ControlFlow::Continue(value), \
            LocalResult::Err(error) => ControlFlow::Break(error), \
        } \
    } \
} \
impl<T, E> FromResidual<E> for LocalResult<T, E> { \
    func from_residual(error: E) -> Self { LocalResult::Err(error) } \
} \
struct Failure { code: i32, context: i32 } \
enum Traced<T> { Value(T), Failure(Failure) } \
impl<T> Try<T, Failure> for Traced<T> { \
    func branch(self: Self) -> ControlFlow<Failure, T> { \
        match self { \
            Traced::Value(value) => ControlFlow::Continue(value), \
            Traced::Failure(failure) => ControlFlow::Break(failure), \
        } \
    } \
} \
impl<T> FromResidual<Failure> for Traced<T> { \
    func from_residual(failure: Failure) -> Self { \
        unsafe { CONTEXT = CONTEXT + failure.context; } \
        Traced::Failure(failure) \
    } \
} \
struct Tracked { value: i32 } \
impl Drop for Tracked { \
    func drop(self: *mut Tracked) { \
        unsafe { DROPS = DROPS + 1; } \
    } \
} \
static mut DROPS: i32 = 0; \
static mut CONTEXT: i32 = 0;";

const FIXTURE: &str = "\
func local_success(value: LocalResult<i32, i32>) -> LocalResult<i32, i32> { \
    let output = value?; \
    LocalResult::Ok(output + 2) \
} \
func local_nested(value: LocalResult<LocalResult<i32, i32>, i32>) -> LocalResult<i32, i32> { \
    let output = value??; \
    LocalResult::Ok(output) \
} \
func local_failure(value: LocalResult<i32, i32>) -> LocalResult<i32, i32> { \
    let tracked = Tracked { value: 9 }; \
    let output = value?; \
    LocalResult::Ok(output) \
} \
func inner(value: Traced<i32>) -> Traced<i32> { \
    let output = value?; \
    Traced::Value(output + 1) \
} \
func outer(value: Traced<i32>) -> Traced<i32> { \
    let output = inner(value)?; \
    Traced::Value(output + 1) \
} \
func closure_success() -> i32 { \
    let callback = || -> LocalResult<i32, i32> { \
        let carrier: LocalResult<i32, i32> = LocalResult::Ok(40); \
        let value = carrier?; \
        LocalResult::Ok(value + 2) \
    }; \
    match callback() { \
        LocalResult::Ok(value) => value, \
        LocalResult::Err(_) => 1, \
    } \
} \
func closure_failure() -> i32 { \
    let callback = || -> LocalResult<i32, i32> { \
        let carrier: LocalResult<i32, i32> = LocalResult::Err(3); \
        let value = carrier?; \
        LocalResult::Ok(value) \
    }; \
    match callback() { \
        LocalResult::Ok(_) => 2, \
        LocalResult::Err(code) => code, \
    } \
} \
func main() -> i32 { \
    let success = match local_success(LocalResult::Ok(40)) { \
        LocalResult::Ok(value) => value, \
        LocalResult::Err(_) => 0, \
    }; \
    if success != 42 { return 4; } \
    let nested = match local_nested(LocalResult::Ok(LocalResult::Ok(42))) { \
        LocalResult::Ok(value) => value, \
        LocalResult::Err(_) => 0, \
    }; \
    if nested != 42 { return 6; } \
    let failure = match local_failure(LocalResult::Err(7)) { \
        LocalResult::Ok(_) => 0, \
        LocalResult::Err(code) => code, \
    }; \
    if failure != 7 { return 8; } \
    if unsafe { DROPS } != 1 { return 9; } \
    let traced = match outer(Traced::Failure(Failure { code: 7, context: 1 })) { \
        Traced::Value(_) => 0, \
        Traced::Failure(failure) => failure.code, \
    }; \
    if traced != 7 { return 11; } \
    if unsafe { CONTEXT } != 2 { return 12; } \
    if closure_success() != 42 { return 13; } \
    if closure_failure() != 3 { return 14; } \
    0 \
}";

const SUCCESS: &str = "\
func convert(value: LocalResult<i32, i32>) -> LocalResult<i32, i32> { \
    let output = value?; \
    LocalResult::Ok(output + 2) \
} \
func main() -> i32 { \
    match convert(LocalResult::Ok(40)) { \
        LocalResult::Ok(value) => value, \
        LocalResult::Err(_) => 1, \
    } \
}";

const FAILURE: &str = "\
func convert(value: LocalResult<i32, i32>) -> LocalResult<i32, i32> { \
    let tracked = Tracked { value: 9 }; \
    let output = value?; \
    LocalResult::Ok(output) \
} \
func main() -> i32 { \
    let result = convert(LocalResult::Err(7)); \
    if unsafe { DROPS } != 1 { return 1; } \
    match result { \
        LocalResult::Ok(_) => 2, \
        LocalResult::Err(code) => code, \
    } \
}";

/// Compiles `body` with the shared carriers at `O0` and `O2` and returns the
/// captured result of each executable.
fn run_both_opt_levels(body: &str, stem: &str) -> Vec<std::process::Output> {
    let source = format!("{SUPPORT} {body}");
    let mut results = Vec::new();
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, format!("{stem}-debug")),
        (OptLevel::O2, false, format!("{stem}-release")),
    ] {
        let output = TempOutput::new(&suffix);
        compile(
            &source,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .unwrap_or_else(|error| panic!("{stem} failed to compile at {opt_level:?}: {error}"));
        results.push(run_captured(output.path()));
    }
    results
}

#[test]
fn the_try_operator_fixture_runs_at_o0_and_o2() {
    for (index, result) in run_both_opt_levels(FIXTURE, "try-fixture")
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            result.status.code(),
            Some(0),
            "the fixture produced the wrong result at run {index}"
        );
        assert!(
            result.stdout.is_empty(),
            "the fixture must not write to stdout: {:?}",
            String::from_utf8_lossy(&result.stdout)
        );
        assert!(
            result.stderr.is_empty(),
            "the fixture must not write to stderr: {:?}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn the_success_path_returns_its_documented_exit_code() {
    for result in run_both_opt_levels(SUCCESS, "try-success") {
        assert_eq!(result.status.code(), Some(42));
        assert!(result.stderr.is_empty());
    }
}

#[test]
fn the_failure_path_drops_locals_and_returns_its_documented_exit_code() {
    for result in run_both_opt_levels(FAILURE, "try-failure") {
        assert_eq!(result.status.code(), Some(7));
        assert!(result.stderr.is_empty());
    }
}

#[test]
fn the_fixture_emits_no_allocator_panic_vtable_or_type_metadata() {
    let source = format!("{SUPPORT} {FIXTURE}");
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "try-fixture-assembly-debug"),
        (OptLevel::O2, false, "try-fixture-assembly-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            &source,
            output.path(),
            Emit::Assembly,
            opt_level,
            debug_info,
        )
        .unwrap_or_else(|error| panic!("assembly failed at {opt_level:?}: {error}"));
        let assembly = fs::read_to_string(output.path()).expect("the assembly is readable");

        for symbol in [
            "seal_alloc",
            "seal_alloc_zeroed",
            "seal_realloc",
            "seal_dealloc",
            "malloc",
            "calloc",
            "realloc",
            "free",
            "seal_panic",
            "seal.vtable.",
            "seal.str.",
        ] {
            assert!(
                !assembly.contains(symbol),
                "the feature introduced `{symbol}` at {opt_level:?}:\n{assembly}"
            );
        }
    }
}
