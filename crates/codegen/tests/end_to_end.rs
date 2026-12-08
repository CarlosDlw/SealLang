//! End-to-end code generation tests.
//!
//! Each test runs the full front end, checks the MIR invariants, lowers to
//! LLVM, and exercises the produced artifact. Executable tests assert the
//! language-level exit status; artifact tests inspect the emitted file.

use std::process::Command;

use seal_codegen::{CodegenError, Emit, EntryPointError};
use seal_session::OptLevel;

mod support;

use support::{
    TempOutput, compile, compile_for_target, compile_for_target_with_runtime, contains, run,
    run_captured,
};

const STRUCTS: &str = include_str!("../../../examples/006_structs.sl");
const RUNTIME_PANIC: &str = include_str!("../../../examples/007_runtime_panic.sl");
const EXCLUSIVE: &str = include_str!("../../../examples/008_exclusive_references.sl");
const ARRAYS: &str = include_str!("../../../examples/009_arrays.sl");
const SLICES: &str = include_str!("../../../examples/010_slices.sl");
const METHODS: &str = include_str!("../../../examples/011_methods.sl");
const USER_METHODS: &str = include_str!("../../../examples/012_user_methods.sl");
const METHOD_BORROWS: &str = include_str!("../../../examples/013_method_borrows.sl");
const METHOD_NAMESPACES: &str = include_str!("../../../examples/014_method_namespaces.sl");
const TRAITS: &str = include_str!("../../../examples/015_traits.sl");
const TRAIT_RECEIVERS: &str = include_str!("../../../examples/016_trait_receivers.sl");
const ENUMS: &str = include_str!("../../../examples/017_enums.sl");
const TUPLE_VARIANTS: &str = include_str!("../../../examples/018_tuple_variants.sl");
const MATCH: &str = include_str!("../../../examples/019_match.sl");
const ADVANCED_MATCH: &str = include_str!("../../../examples/020_match_advanced.sl");
const SLICE_MATCH: &str = include_str!("../../../examples/021_match_slice.sl");
const REFERENCE_MATCH: &str = include_str!("../../../examples/022_match_reference.sl");
const FOR_LOOP: &str = include_str!("../../../examples/023_for.sl");
const IF_LET: &str = include_str!("../../../examples/024_if_let.sl");
const WHILE_LET: &str = include_str!("../../../examples/025_while_let.sl");
const TUPLES: &str = include_str!("../../../examples/026_tuples.sl");
const NUMERIC_CASTS: &str = include_str!("../../../examples/035_numeric_casts.sl");
const STRINGS: &str = include_str!("../../../examples/052_strings.sl");

/// A program that returns zero only when every cast family produces its
/// documented value, including saturation and NaN handling.
const CAST_MATRIX: &str = "\
func take(value: u8) -> u8 { value }\n\
func main() -> i32 {
  if 300 as u8 != 44u8 { return 1; }
  if 255 as i8 != -1i8 { return 2; }
  if -1 as u32 != 4294967295u32 { return 3; }
  if -5 as i64 != -5i64 { return 4; }
  if 7 as f64 != 7.0 { return 5; }
  if 1.9 as i32 != 1 { return 6; }
  if -1.9 as i32 != -1 { return 7; }
  if 1.0e300 as i32 != 2147483647 { return 8; }
  if -1.0e300 as i32 != -2147483648 { return 9; }
  if 1.0e300 as u32 != 4294967295u32 { return 10; }
  if -1.5 as u32 != 0 { return 11; }
  if 1.0e300 as i64 != 9223372036854775807i64 { return 12; }
  if 1.0e300 as i128 != 170141183460469231731687303715884105727i128 { return 13; }
  if 1.0e300 as f32 < 3.0e38f32 { return 14; }
  if 1.5f32 as f64 != 1.5 { return 15; }
  if (0.0 / 0.0) as i32 != 0 { return 16; }
  if (0.0 / 0.0) as u64 != 0u64 { return 17; }
  if (1.0 / 0.0) as i32 != 2147483647 { return 18; }
  if (-1.0 / 0.0) as i32 != -2147483648 { return 19; }
  if 200 as i8 as i64 != -56i64 { return 20; }
  if 255 as u8 as i64 != 255i64 { return 21; }
  if -1 as i64 as u128 != 340282366920938463463374607431768211455u128 { return 22; }
  if 1.0e300 as u128 != 340282366920938463463374607431768211455u128 { return 23; }
  if -1.0e300 as i128 != -170141183460469231731687303715884105728i128 { return 24; }
  if 0 as u8 != 0u8 { return 25; }
  if -1 as u8 != 255u8 { return 26; }
  if (-2147483648) as u32 != 2147483648u32 { return 27; }
  if (-0.0) as i32 != 0 { return 28; }
  if (9223372036854775807i64 as f64) != 9223372036854775808.0 { return 29; }
  if (18446744073709551615u64 as f64) != 18446744073709551616.0 { return 30; }
  if 1 as i32 != 1 { return 31; }
  let matched = match 300 as u8 { 44 => 1, _ => 0 };
  if matched != 1 { return 32; }
  let mut total = 0;
  for index in 0..3 { total += index as i32; }
  if total != 3 { return 33; }
  if take(300 as u8) != 44u8 { return 34; }
  if (200 as i8) as i64 != -56i64 { return 35; }
  1 as u8;
  0
}
";

#[test]
fn the_numeric_cast_example_produces_its_documented_result() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "cast-example-debug"),
        (OptLevel::O2, false, "cast-example-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            NUMERIC_CASTS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(46),
            "the example produced the wrong result at {opt_level:?}"
        );
    }
}

#[test]
fn the_string_example_produces_its_documented_result() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "string-example-debug"),
        (OptLevel::O2, false, "string-example-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            STRINGS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the string example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(0),
            "the string example produced the wrong result at {opt_level:?}"
        );
    }
}

#[test]
fn numeric_casts_produce_their_documented_values() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "cast-debug"),
        (OptLevel::O2, false, "cast-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            CAST_MATRIX,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("cast code generation succeeds");
        assert_eq!(
            run(output.path()).code(),
            Some(0),
            "a cast family produced the wrong value at {opt_level:?}"
        );
    }
}

#[test]
fn debug_and_release_executables_produce_the_language_result() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "debug"),
        (OptLevel::O2, false, "release"),
        (OptLevel::O2, true, "release-debug"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            STRUCTS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("code generation succeeds");
        assert_eq!(
            run(output.path()).code(),
            Some(10),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn debug_executable_contains_dwarf_types_functions_and_variables() {
    let output = TempOutput::new("dwarf");
    compile(STRUCTS, output.path(), Emit::Executable, OptLevel::O0, true)
        .expect("code generation succeeds");

    let bytes = std::fs::read(output.path()).expect("artifact is readable");
    for section in [
        b".debug_info".as_slice(),
        b".debug_abbrev".as_slice(),
        b".debug_line".as_slice(),
        b".debug_str".as_slice(),
    ] {
        assert!(
            contains(&bytes, section),
            "missing {}",
            String::from_utf8_lossy(section)
        );
    }

    // The dump is a supplemental check; the section assertions above are the
    // deterministic contract. CI images that ship LLVM have the tool installed.
    if let Ok(dump) = Command::new("llvm-dwarfdump")
        .arg("--debug-info")
        .arg(output.path())
        .output()
    {
        assert!(dump.status.success(), "llvm-dwarfdump rejects the artifact");
        let text = String::from_utf8_lossy(&dump.stdout);
        for expected in [
            "DW_TAG_subprogram",
            "DW_TAG_variable",
            "\"main\"",
            "\"segment\"",
        ] {
            assert!(text.contains(expected), "debug info is missing {expected}");
        }
    }
}

#[test]
fn a_dereference_of_a_returned_reference_runs() {
    let source = "func identity(p: *i32) -> *i32 {\n  p\n}\n\n\
                  func main() -> i32 {\n  let x = 41;\n  *identity(&x) + 1\n}\n";
    let output = TempOutput::new("deref-reference-value");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("code generation succeeds");
    assert_eq!(run(output.path()).code(), Some(42));
}

#[test]
fn a_borrow_through_a_reference_value_runs() {
    let source = "func identity(p: *i32) -> *i32 {\n  p\n}\n\n\
                  func main() -> i32 {\n  let x = 41;\n  let r = &*identity(&x);\n  *r + 1\n}\n";
    let output = TempOutput::new("borrow-reference-value");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("code generation succeeds");
    assert_eq!(run(output.path()).code(), Some(42));
}

#[test]
fn a_dyn_pointer_reborrow_copies_its_pair_from_a_local_and_a_call() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; }
        struct Square { side: i32 }
        impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }
        func identity(object: *dyn Shape) -> *dyn Shape { object }
        func main() -> i32 {
            let square = Square { side: 42 };
            let object: *dyn Shape = &square;
            let from_local = &*object;
            let from_call = &*identity(object);
            if from_local.area() != 42 { return 1; }
            from_call.area()
        }";
    assert_exit_at_both_levels(source, 42, "dyn-reborrow");
}

#[test]
fn an_exclusive_dyn_reborrow_keeps_the_exclusive_kind() {
    let source = "\
        trait Bump { func bump(self: *mut Self); }
        struct Counter { value: i32 }
        impl Bump for Counter { func bump(self: *mut Counter) { (*self).value += 1; } }
        func identity(object: *mut dyn Bump) -> *mut dyn Bump { object }
        func main() -> i32 {
            let mut counter = Counter { value: 41 };
            let object: *mut dyn Bump = &mut counter;
            let exclusive = &mut *identity(object);
            exclusive.bump();
            counter.value
        }";
    assert_exit_at_both_levels(source, 42, "dyn-reborrow-exclusive");
}

#[test]
fn a_str_reborrow_copies_the_data_and_length_words() {
    let source = "\
        func identity(text: *str) -> *str { text }
        func main() -> i32 {
            let text = \"hello\";
            let from_local = &*text;
            let from_call = &*identity(text);
            if from_local.len() != 5 { return 1; }
            if from_call.len() != 5 { return 2; }
            42
        }";
    assert_exit_at_both_levels(source, 42, "str-reborrow");
}

#[test]
fn a_slice_reborrow_copies_the_data_and_length_words() {
    let source = "\
        func identity(values: *[i32]) -> *[i32] { values }
        func main() -> i32 {
            let values = [40, 2];
            let slice = &values[..];
            let from_local = &*slice;
            let from_call = &*identity(slice);
            if from_local[0] != 40 { return 1; }
            from_call[0] + from_call[1]
        }";
    assert_exit_at_both_levels(source, 42, "slice-reborrow");
}

#[test]
fn exclusive_references_write_through_the_pointer() {
    let output = TempOutput::new("exclusive-references");
    compile(
        EXCLUSIVE,
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("code generation succeeds");
    assert_eq!(run(output.path()).code(), Some(43));
}

#[test]
fn exclusive_field_writes_run() {
    let source = "struct Point {\n  x: i32,\n  y: i32,\n}\n\n\
                  func fill(point: *mut Point) {\n  (*point).x = 40;\n  (*point).y = 2;\n}\n\n\
                  func main() -> i32 {\n  let mut point = Point { x: 0, y: 0 };\n  fill(&mut point);\n  point.x + point.y\n}\n";
    let output = TempOutput::new("exclusive-fields");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("code generation succeeds");
    assert_eq!(run(output.path()).code(), Some(42));
}

#[test]
fn object_and_assembly_output_do_not_require_an_entry_point() {
    let source = "func add(a: i32, b: i32) -> i32 { a + b }";

    let object = TempOutput::new("helper.o");
    compile(source, object.path(), Emit::Object, OptLevel::O2, false)
        .expect("object emission succeeds");
    assert!(
        std::fs::metadata(object.path())
            .expect("object exists")
            .len()
            > 0
    );

    let assembly = TempOutput::new("helper.s");
    compile(source, assembly.path(), Emit::Assembly, OptLevel::O2, false)
        .expect("assembly emission succeeds");
    let text = std::fs::read_to_string(assembly.path()).expect("assembly is UTF-8");
    assert!(
        text.contains(".globl"),
        "assembly has no global function directive"
    );
    assert!(text.contains("seal.add"), "assembly lost the symbol name");
}

#[test]
fn entry_point_errors_are_reported() {
    let output = TempOutput::new("entry");
    let missing = compile(
        "func helper() -> i32 { 1 }",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect_err("a program without main cannot be linked");
    assert!(matches!(
        missing,
        CodegenError::EntryPoint(EntryPointError::Missing)
    ));

    let parameters = compile(
        "func main(value: i32) -> i32 { value }",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect_err("main cannot take parameters");
    assert!(matches!(
        parameters,
        CodegenError::EntryPoint(EntryPointError::Parameters(1))
    ));

    let returns = compile(
        "func main() -> i64 { 0 }",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect_err("main must return i32 or unit");
    assert!(matches!(
        returns,
        CodegenError::EntryPoint(EntryPointError::ReturnType(_))
    ));

    let generic = compile(
        "func main<T>() -> i32 { 0 }",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect_err("main cannot be generic");
    assert!(matches!(
        generic,
        CodegenError::EntryPoint(EntryPointError::Generic(1))
    ));
}

#[test]
fn a_unit_main_exits_with_zero() {
    let output = TempOutput::new("unit-main");
    compile(
        "func main() { let value = 1; }",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        true,
    )
    .expect("unit main compiles");
    assert_eq!(run(output.path()).code(), Some(0));
}

#[test]
fn float_comparisons_select_the_expected_branch() {
    let output = TempOutput::new("float");
    compile(
        "func main() -> i32 { let a: f32 = 1.5; let b: f32 = 2.0; if a < b { 0 } else { 1 } }",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("float comparison compiles");
    assert_eq!(run(output.path()).code(), Some(0));
}

#[test]
fn string_literals_lower_to_fat_pointers() {
    let output = TempOutput::new("string");
    compile(
        "func ignore(text: *str) -> i32 { 0 }\nfunc main() -> i32 { ignore(\"seal\") }",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect("string literal compiles");
    assert_eq!(run(output.path()).code(), Some(0));
}

#[test]
fn cross_target_executables_require_a_matching_runtime() {
    let triple = if cfg!(target_arch = "x86_64") {
        "aarch64-unknown-linux-gnu"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let target = seal_target::TargetTriple::parse(triple).expect("test triple is valid");
    let source = "func main() -> i32 { 0 }";

    let executable = TempOutput::new("cross");
    let error = compile_for_target(
        source,
        executable.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
        target.clone(),
    )
    .expect_err("an executable needs a runtime for its target");
    match error {
        CodegenError::Artifact { detail, .. } => {
            assert!(detail.contains("embedded runtime"));
            assert!(detail.contains("--runtime-archive"));
            assert!(detail.contains("--emit=obj"));
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let object = TempOutput::new("cross.o");
    compile_for_target(
        source,
        object.path(),
        Emit::Object,
        OptLevel::O0,
        false,
        target,
    )
    .expect("object emission does not need the runtime");
    assert!(
        std::fs::metadata(object.path())
            .expect("object exists")
            .len()
            > 0
    );
}

#[test]
fn cross_target_aggregates_are_e6002_until_their_abi_exists() {
    let triple = if cfg!(target_arch = "x86_64") {
        "aarch64-unknown-linux-gnu"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let target = seal_target::TargetTriple::parse(triple).expect("test triple is valid");
    let source = r#"
        extern struct Point { x: c_int, y: c_int }
        extern "c" { func ffi_point_sum(point: Point) -> c_int; }
        func main() -> i32 {
            unsafe { ffi_point_sum(Point { x: 1, y: 2 }) }
        }"#;
    let object = TempOutput::new("cross-aggregate.o");
    let error = compile_for_target(
        source,
        object.path(),
        Emit::Object,
        OptLevel::O0,
        false,
        target,
    )
    .expect_err("the aggregate ABI is not implemented for this target");
    assert_eq!(
        error.diag_code(),
        Some(seal_error_codes::E6002.diag_code()),
        "an unimplemented aggregate ABI is E6002: {error}"
    );
    assert!(
        error.to_string().contains("C aggregates by value"),
        "the message explains the missing ABI: {error}"
    );
    assert!(!object.path().exists(), "no object is written");
}

#[test]
fn cross_target_objects_compile_external_declarations() {
    let triple = if cfg!(target_arch = "x86_64") {
        "aarch64-unknown-linux-gnu"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    let target = seal_target::TargetTriple::parse(triple).expect("test triple is valid");
    let source = r#"
        extern "c" { func abs(value: c_int) -> c_int; }
        func main() -> i32 {
            unsafe { abs(-7) }
        }"#;
    let object = TempOutput::new("cross-extern.o");
    compile_for_target(
        source,
        object.path(),
        Emit::Object,
        OptLevel::O0,
        false,
        target,
    )
    .expect("an external declaration does not need a cross-target runtime");
    assert!(
        std::fs::metadata(object.path())
            .expect("object exists")
            .len()
            > 0
    );
}

#[test]
fn external_runtime_archives_are_read_and_validated() {
    let source = "func main() -> i32 { 0 }";
    let host = seal_target::host_triple();

    let missing = TempOutput::new("missing-runtime.a");
    let _ = std::fs::remove_file(missing.path());
    let error = compile_for_target_with_runtime(
        source,
        missing.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
        host.clone(),
        Some(missing.path().to_path_buf()),
    )
    .expect_err("a missing runtime archive cannot be read");
    match error {
        CodegenError::Artifact { detail, .. } => {
            assert!(detail.contains("cannot read runtime archive"));
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let empty = TempOutput::new("empty-runtime.a");
    std::fs::write(empty.path(), []).expect("empty archive is written");
    let error = compile_for_target_with_runtime(
        source,
        empty.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
        host,
        Some(empty.path().to_path_buf()),
    )
    .expect_err("an empty runtime archive is rejected");
    match error {
        CodegenError::Artifact { detail, .. } => {
            assert!(detail.contains("is empty"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn division_by_zero_panics_with_the_source_location() {
    let output = TempOutput::new("division-zero");
    compile(
        "// one\n// two\nfunc main() -> i32 {\n    let zero = 0;\n    10 / zero\n}\n",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect("division compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "panic: attempt to divide by zero at <test.sl>:5:5\n"
    );
}

#[test]
fn nested_division_panics_at_the_expression_span() {
    let output = TempOutput::new("nested-division-panic");
    compile(
        "func main() -> i32 {\n    let zero = 0;\n    1 + 10 / zero\n}\n",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect("the nested division compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "panic: attempt to divide by zero at <test.sl>:3:9\n"
    );
}

#[test]
fn runtime_panic_example_matches_the_documented_contract() {
    let output = TempOutput::new("runtime-panic-example");
    compile(
        RUNTIME_PANIC,
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect("the runtime panic example compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "panic: attempt to divide by zero at <test.sl>:5:3\n"
    );
}

#[test]
fn signed_division_overflow_panics() {
    let output = TempOutput::new("division-overflow");
    compile(
        "func main() -> i32 {\n    let minimum: i32 = -2147483647 - 1;\n    let minus_one: i32 = -1;\n    minimum / minus_one\n}\n",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("division compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "panic: attempt to divide with overflow at <test.sl>:4:5\n"
    );
}

#[test]
fn remainder_by_zero_panics() {
    let output = TempOutput::new("remainder-zero");
    compile(
        "// one\n// two\n// three\n// four\n// five\n// six\n// seven\n// eight\n// nine\nfunc main() -> i32 {\n    let zero = 0;\n    10 % zero\n}\n",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect("remainder compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "panic: attempt to calculate the remainder with a divisor of zero at <test.sl>:12:5\n"
    );
}

#[test]
fn signed_remainder_overflow_panics() {
    let output = TempOutput::new("remainder-overflow");
    compile(
        "func main() -> i32 {\n    let minimum: i32 = -2147483647 - 1;\n    let minus_one: i32 = -1;\n    minimum % minus_one\n}\n",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("remainder compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    assert_eq!(
        String::from_utf8_lossy(&result.stderr),
        "panic: attempt to calculate the remainder with overflow at <test.sl>:4:5\n"
    );
}

#[test]
fn arrays_work_in_debug_and_release_builds() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "arrays-debug"),
        (OptLevel::O2, false, "arrays-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            ARRAYS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("array example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(71),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn slices_coerce_range_index_and_measure_length() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "debug"),
        (OptLevel::O2, false, "release"),
    ] {
        let output = TempOutput::new(&format!("slices-{suffix}"));
        compile(
            SLICES,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("slice example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(120),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn methods_produce_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "methods-debug"),
        (OptLevel::O2, false, "methods-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            METHODS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("method example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(89),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn user_methods_produce_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "user-methods-debug"),
        (OptLevel::O2, false, "user-methods-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            USER_METHODS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the user method example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(47),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn method_receiver_borrows_follow_the_borrow_checker() {
    let output = TempOutput::new("method-borrows");
    compile(
        METHOD_BORROWS,
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("the method borrow example compiles");
    assert_eq!(run(output.path()).code(), Some(52));
}

#[test]
fn same_named_methods_on_different_types_get_distinct_symbols() {
    let output = TempOutput::new("method-namespaces");
    compile(
        METHOD_NAMESPACES,
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("same-named methods on different types compile");
    assert_eq!(run(output.path()).code(), Some(16));
}

#[test]
fn traits_dispatch_statically_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "traits-debug"),
        (OptLevel::O2, false, "traits-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            TRAITS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the trait example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(52),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn a_mutable_receiver_reborrows_shared_for_trait_methods() {
    let output = TempOutput::new("trait-receivers");
    compile(
        TRAIT_RECEIVERS,
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("the trait receiver example compiles");
    assert_eq!(run(output.path()).code(), Some(42));
}

#[test]
fn enums_construct_and_move_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "enums-debug"),
        (OptLevel::O2, false, "enums-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            ENUMS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the enum example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn tuple_variants_construct_and_move_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "tuple-variants-debug"),
        (OptLevel::O2, false, "tuple-variants-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            TUPLE_VARIANTS,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the tuple variant example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn match_produces_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "match-debug"),
        (OptLevel::O2, false, "match-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            MATCH,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the match example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn advanced_match_produces_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "advanced-match-debug"),
        (OptLevel::O2, false, "advanced-match-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            ADVANCED_MATCH,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the advanced match example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn slice_match_produces_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "slice-match-debug"),
        (OptLevel::O2, false, "slice-match-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            SLICE_MATCH,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the slice match example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn for_loops_produce_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "for-loop-debug"),
        (OptLevel::O2, false, "for-loop-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            FOR_LOOP,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the for-loop example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(89),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn if_let_produces_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "if-let-debug"),
        (OptLevel::O2, false, "if-let-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            IF_LET,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the if-let example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn while_let_produces_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "while-let-debug"),
        (OptLevel::O2, false, "while-let-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            WHILE_LET,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the while-let example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn tuples_produce_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "tuples-debug"),
        (OptLevel::O2, false, "tuples-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            TUPLES,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the tuple example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(130),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn reference_match_produces_the_language_result_in_debug_and_release() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "reference-match-debug"),
        (OptLevel::O2, false, "reference-match-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            REFERENCE_MATCH,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the reference match example compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(61),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn non_copy_reference_bindings_run_through_arrays_and_alternatives() {
    let source = "struct Token { value: i32 }\n\
         enum Maybe { Empty, First(Token), Second(Token) }\n\
         func read_array(values: *[Token; 2]) -> i32 {\n\
           match values { [first, second] => (*first).value + (*second).value }\n\
         }\n\
         func read_slice(values: *[Token]) -> i32 {\n\
           match values {\n\
             [first, ..] => (*first).value,\n\
             _ => 0,\n\
           }\n\
         }\n\
         func read_alt(value: *Maybe) -> i32 {\n\
           match value {\n\
             Maybe::First(token) | Maybe::Second(token) => (*token).value,\n\
             Maybe::Empty => 0,\n\
           }\n\
         }\n\
         func write(value: *mut Maybe) -> i32 {\n\
           match value {\n\
             Maybe::First(token) => {\n\
               (*token).value = 5;\n\
               (*token).value\n\
             }\n\
             _ => 0,\n\
           }\n\
         }\n\
         func main() -> i32 {\n\
           let tokens = [Token { value: 20 }, Token { value: 10 }];\n\
           let mut maybe = Maybe::First(Token { value: 7 });\n\
           read_array(&tokens)\n\
             + read_slice(&tokens[..])\n\
             + read_alt(&maybe)\n\
             + write(&mut maybe)\n\
         }\n";
    let output = TempOutput::new("reference-bindings-non-copy");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("non-Copy reference bindings compile");
    assert_eq!(run(output.path()).code(), Some(62));
}

#[test]
fn a_method_named_main_is_not_the_entry_point() {
    let output = TempOutput::new("method-main-missing");
    let inherent = compile(
        "struct App { value: i32 }\n\
         impl App { func main(self: *App) -> i32 { (*self).value } }\n",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect_err("an inherent method is not an entry point");
    assert!(matches!(
        inherent,
        CodegenError::EntryPoint(EntryPointError::Missing)
    ));

    let trait_method = compile(
        "struct App { value: i32 }\n\
         trait Run { func main(self: *Self) -> i32; }\n\
         impl Run for App { func main(self: *App) -> i32 { (*self).value } }\n",
        output.path(),
        Emit::Executable,
        OptLevel::O0,
        false,
    )
    .expect_err("a trait method is not an entry point");
    assert!(matches!(
        trait_method,
        CodegenError::EntryPoint(EntryPointError::Missing)
    ));
}

#[test]
fn a_free_main_takes_precedence_over_a_method_named_main() {
    let output = TempOutput::new("method-main-free");
    compile(
        "struct App { value: i32 }\n\
         impl App { func main(self: *App) -> i32 { (*self).value } }\n\
         func main() -> i32 { let app = App { value: 7 }; app.main() + 35 }\n",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("the free function is the entry point");
    assert_eq!(run(output.path()).code(), Some(42));
}

#[test]
fn a_trait_method_with_a_value_receiver_moves_the_value() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "trait-value-debug"),
        (OptLevel::O2, false, "trait-value-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            "struct Token { value: i32 }\n\
             trait Consume { func consume(self: Self) -> i32; }\n\
             impl Consume for Token { func consume(self: Token) -> i32 { self.value } }\n\
             func main() -> i32 { let token = Token { value: 42 }; token.consume() }\n",
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("a value receiver compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn a_value_receiver_accepts_a_temporary_receiver() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "trait-value-temporary-debug"),
        (OptLevel::O2, false, "trait-value-temporary-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            "struct Token { value: i32 }\n\
             trait Consume { func consume(self: Self) -> i32; }\n\
             impl Consume for Token { func consume(self: Token) -> i32 { self.value } }\n\
             func main() -> i32 { Token { value: 21 }.consume() * 2 }\n",
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("a temporary receiver compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn a_value_receiver_moves_a_field_out_of_a_struct() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "trait-value-field-debug"),
        (OptLevel::O2, false, "trait-value-field-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            "struct Token { value: i32 }\n\
             struct Holder { token: Token }\n\
             trait Consume { func consume(self: Self) -> i32; }\n\
             impl Consume for Token { func consume(self: Token) -> i32 { self.value } }\n\
             func main() -> i32 {\n\
               let token = Token { value: 21 };\n\
               let holder = Holder { token: token };\n\
               holder.token.consume() * 2\n\
             }\n",
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("a field receiver compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn sibling_fields_stay_usable_after_moving_a_trait_receiver_field() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "trait-value-sibling-debug"),
        (OptLevel::O2, false, "trait-value-sibling-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            "struct Token { value: i32 }\n\
             struct Holder { token: Token, bonus: i32 }\n\
             trait Consume { func consume(self: Self) -> i32; }\n\
             impl Consume for Token { func consume(self: Token) -> i32 { self.value } }\n\
             func main() -> i32 {\n\
               let holder = Holder { token: Token { value: 21 }, bonus: 21 };\n\
               holder.token.consume() + holder.bonus\n\
             }\n",
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("a sibling field stays usable");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn a_shared_receiver_borrows_through_a_slice_and_an_explicit_dereference() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "receiver-auto-borrow-debug"),
        (OptLevel::O2, false, "receiver-auto-borrow-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            "struct Counter { value: i32 }\n\
             trait ReadValue { func read(self: *Self) -> i32; }\n\
             impl ReadValue for Counter { func read(self: *Counter) -> i32 { (*self).value } }\n\
             func first(counters: *[Counter; 1]) -> i32 { counters[0].read() }\n\
             func peek(counter: *mut Counter) -> i32 { (*counter).read() }\n\
             func main() -> i32 {\n\
               let counters = [Counter { value: 21 }];\n\
               let mut counter = Counter { value: 21 };\n\
               first(&counters) + peek(&mut counter)\n\
             }\n",
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("auto-borrowed receivers compile");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn shared_and_exclusive_receivers_borrow_mutable_array_elements() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "receiver-mutable-element-debug"),
        (OptLevel::O2, false, "receiver-mutable-element-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            "struct Counter { value: i32 }\n\
             trait ReadValue { func read(self: *Self) -> i32; }\n\
             trait Bump { func bump(self: *mut Self); }\n\
             impl ReadValue for Counter { func read(self: *Counter) -> i32 { (*self).value } }\n\
             impl Bump for Counter { func bump(self: *mut Counter) { (*self).value += 1; } }\n\
             func peek(counters: *mut [Counter; 1]) -> i32 {\n\
               counters[0].bump();\n\
               counters[0].read()\n\
             }\n\
             func main() -> i32 {\n\
               let mut counters = [Counter { value: 20 }];\n\
               peek(&mut counters) * 2\n\
             }\n",
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("mutable element receivers compile");
        assert_eq!(
            run(output.path()).code(),
            Some(42),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn swap_reverse_and_fill_handle_non_copy_elements() {
    let source = "struct Point { x: i32 }\n\
                  func main() -> i32 {\n\
                    let mut points = [Point { x: 1 }, Point { x: 2 }, Point { x: 3 }];\n\
                    points.reverse();\n\
                    points.swap(0, 2);\n\
                    points[0].x + points[1].x + points[2].x\n\
                  }\n";
    let output = TempOutput::new("methods-non-copy");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("non-Copy sequence methods compile");
    assert_eq!(run(output.path()).code(), Some(6));
}

#[test]
fn empty_sequences_accept_reverse_and_fill() {
    let source = "func main() -> i32 {\n    let mut values: [i32; 0] = [];\n    values.reverse();\n    values.fill(9);\n    if values.len() == 0usize { 0 } else { 1 }\n}\n";
    let output = TempOutput::new("methods-empty");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("empty sequence methods compile");
    assert_eq!(run(output.path()).code(), Some(0));
}

#[test]
fn swap_checks_both_indices_before_writing() {
    let output = TempOutput::new("methods-swap-bounds");
    compile(
        "func main() {\n    let mut values = [1, 2, 3];\n    let index: usize = 3;\n    values.swap(0, index);\n}\n",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("the swap bounds check compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("index out of bounds"), "{stderr}");
    assert!(stderr.contains("at <test.sl>:4:5"), "{stderr}");
}

#[test]
fn clamp_reports_an_inverted_range() {
    let output = TempOutput::new("methods-clamp-bounds");
    compile(
        "func main() -> i32 { 1.clamp(5, 2) }",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("the clamp check compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("minimum <= maximum"), "{stderr}");
}

#[test]
fn toggle_through_an_exclusive_reference_writes_the_pointee() {
    let source = "func main() -> i32 {\n\
                    let mut flag = false;\n\
                    let reference: *mut bool = &mut flag;\n\
                    reference.toggle();\n\
                    if flag { 42 } else { 7 }\n\
                  }\n";
    let output = TempOutput::new("methods-toggle-reference");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("toggle through a reference compiles");
    assert_eq!(run(output.path()).code(), Some(42));
}

#[test]
fn saturating_i128_and_nan_aware_float_methods_run() {
    let source = "func main() -> i32 {\n\
                    let maximum: i128 = 170141183460469231731687303715884105727i128;\n\
                    let nan = 0.0 / 0.0;\n\
                    if maximum.saturating_add(1i128) == maximum\n\
                       && nan.min(3.0) == 3.0\n\
                       && 3.0.max(nan) == 3.0 { 0 } else { 1 }\n\
                  }\n";
    let output = TempOutput::new("methods-edge-values");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("edge-value methods compile");
    assert_eq!(run(output.path()).code(), Some(0));
}

#[test]
fn slices_of_structs_keep_their_element_layout() {
    let output = TempOutput::new("slice-structs");
    compile(
        "struct Point { x: i32 }\n\
         func main() -> i32 {\n\
           let points = [Point { x: 3 }, Point { x: 4 }];\n\
           let slice = &points[..];\n\
           slice[1].x\n\
         }\n",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("a slice of structs compiles");
    assert_eq!(run(output.path()).code(), Some(4));
}

#[test]
fn a_slice_end_out_of_bounds_panics_before_the_access() {
    let output = TempOutput::new("slice-bounds");
    compile(
        "func main() -> i32 {\n\
           let values = [1, 2, 3];\n\
           let index: usize = 4;\n\
           let slice = &values[1..index];\n\
           slice[0]\n\
         }\n",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("the range check compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("slice range end is out of bounds"),
        "{stderr}"
    );
    assert!(stderr.contains("at <test.sl>:4:13"), "{stderr}");
}

#[test]
fn a_dynamic_array_index_panics_before_the_access() {
    let output = TempOutput::new("array-bounds");
    compile(
        "func main() -> i32 {\n  let a = [1, 2, 3];\n  let i: usize = 3;\n  a[i]\n}\n",
        output.path(),
        Emit::Executable,
        OptLevel::O2,
        false,
    )
    .expect("the bounds check compiles");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("index out of bounds: the length is 3"),
        "{stderr}"
    );
    assert!(stderr.contains("at <test.sl>:4:5"), "{stderr}");
}

#[test]
fn arrays_of_structs_and_structs_with_array_fields_run() {
    let source = "struct Row { values: [i32; 2] }\n\
                  func main() -> i32 {\n\
                    let row = Row { values: [40, 1] };\n\
                    let rows = [row, Row { values: [0, 1] }];\n\
                    rows[0].values[0] + rows[0].values[1]\n\
                  }\n";
    let output = TempOutput::new("array-aggregates");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("aggregate arrays compile");
    assert_eq!(run(output.path()).code(), Some(41));
}

#[test]
fn zero_length_arrays_and_copy_assignments_run() {
    let source = "func main() -> i32 {\n\
                    let empty: [i32; 0] = [];\n\
                    let values = [1, 2];\n\
                    let copy = values;\n\
                    values[0] + copy[0]\n\
                  }\n";
    let output = TempOutput::new("array-empty-copy");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("empty arrays and copies compile");
    assert_eq!(run(output.path()).code(), Some(2));
}

#[test]
fn dynamic_array_writes_round_trip() {
    let source = "func main() -> i32 {\n\
                    let mut a = [1, 2, 3, 4];\n\
                    let i: usize = 1;\n\
                    let j: usize = 3;\n\
                    a[i] = 10;\n\
                    a[j] = a[i] + 5;\n\
                    a[0] + a[1] + a[2] + a[3]\n\
                  }\n";
    let output = TempOutput::new("array-writes");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("dynamic writes compile");
    assert_eq!(run(output.path()).code(), Some(29));
}

#[test]
fn a_large_repeated_array_does_not_overflow_the_backend() {
    assert_exit_at_both_levels(
        "func main() -> i32 {\n\
           let mut values: [u8; 70000] = [0u8; 70000];\n\
           values[0] = 1;\n\
           values[69999] = 2;\n\
           (values[0] + values[69999]) as i32\n\
         }\n",
        3,
        "array-repeat-large",
    );
}

#[test]
fn a_repeated_array_inside_a_loop_allocates_its_temporary_once() {
    let source = "func main() -> i32 {\n\
                    let mut i = 0;\n\
                    let mut total = 0;\n\
                    while i < 1000 {\n\
                      let values = [1; 4];\n\
                      total += values[0];\n\
                      i += 1;\n\
                    }\n\
                    total\n\
                  }\n";
    let output = TempOutput::new("array-repeat-loop");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("repeat inside a loop compiles");
    assert_eq!(run(output.path()).code(), Some(232));
}

fn assert_exit_at_both_levels(source: &str, expected: i32, tag: &str) {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "debug"),
        (OptLevel::O2, false, "release"),
    ] {
        let output = TempOutput::new(&format!("{tag}-{suffix}"));
        compile(
            source,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("the default-method program compiles");
        assert_eq!(
            run(output.path()).code(),
            Some(expected),
            "wrong result for {tag} at {opt_level:?}"
        );
    }
}

#[test]
fn default_method_returns_value() {
    assert_exit_at_both_levels(
        "struct Circle { radius: i32 }\n\
         trait Shape { func area(self: *Self) -> i32 { 7 } }\n\
         impl Shape for Circle { }\n\
         func main() -> i32 {\n\
             let circle = Circle { radius: 1 };\n\
             circle.area()\n\
         }\n",
        7,
        "default-returns",
    );
}

#[test]
fn override_wins_over_default() {
    assert_exit_at_both_levels(
        "struct Circle { radius: i32 }\n\
         trait Shape { func area(self: *Self) -> i32 { 7 } }\n\
         impl Shape for Circle { func area(self: *Circle) -> i32 { 9 } }\n\
         func main() -> i32 {\n\
             let circle = Circle { radius: 1 };\n\
             circle.area()\n\
         }\n",
        9,
        "default-override",
    );
}

#[test]
fn default_dispatches_to_override() {
    assert_exit_at_both_levels(
        "struct Circle { radius: i32 }\n\
         trait Shape {\n\
             func area(self: *Self) -> i32;\n\
             func twice(self: *Self) -> i32 { self.area() * 2 }\n\
         }\n\
         impl Shape for Circle {\n\
             func area(self: *Circle) -> i32 { (*self).radius }\n\
         }\n\
         func main() -> i32 {\n\
             let circle = Circle { radius: 4 };\n\
             circle.twice()\n\
         }\n",
        8,
        "default-symbolic",
    );
}

#[test]
fn dyn_dispatch_uses_default_slot() {
    assert_exit_at_both_levels(
        "struct Circle { radius: i32 }\n\
         trait Shape { func area(self: *Self) -> i32 { 7 } }\n\
         impl Shape for Circle { }\n\
         func dispatch(shape: *dyn Shape) -> i32 { shape.area() }\n\
         func main() -> i32 {\n\
             let circle = Circle { radius: 1 };\n\
             dispatch(&circle)\n\
         }\n",
        7,
        "dyn-default",
    );
}

#[test]
fn dyn_dispatch_uses_override_slot() {
    assert_exit_at_both_levels(
        "struct Circle { radius: i32 }\n\
         trait Shape { func area(self: *Self) -> i32 { 7 } }\n\
         impl Shape for Circle { func area(self: *Circle) -> i32 { 11 } }\n\
         func dispatch(shape: *dyn Shape) -> i32 { shape.area() }\n\
         func main() -> i32 {\n\
             let circle = Circle { radius: 1 };\n\
             dispatch(&circle)\n\
         }\n",
        11,
        "dyn-override",
    );
}

#[test]
fn generic_trait_default() {
    assert_exit_at_both_levels(
        "struct Wrapper<T> { value: T }\n\
         trait Convert<T> {\n\
             func value(self: *Self) -> T;\n\
             func twice(self: *Self) -> T { self.value() }\n\
         }\n\
         impl Convert<i32> for Wrapper<i32> {\n\
             func value(self: *Wrapper<i32>) -> i32 { (*self).value * 2 }\n\
         }\n\
         func main() -> i32 {\n\
             let wrapper = Wrapper { value: 5 };\n\
             wrapper.twice()\n\
         }\n",
        10,
        "generic-default",
    );
}

#[test]
fn supertrait_default() {
    assert_exit_at_both_levels(
        "struct Circle { radius: i32 }\n\
         trait Root { func value(self: *Self) -> i32 { 13 } }\n\
         trait Leaf: Root { }\n\
         impl Root for Circle { }\n\
         impl Leaf for Circle { }\n\
         func read<T: Leaf>(value: *T) -> i32 { value.value() }\n\
         func main() -> i32 {\n\
             let circle = Circle { radius: 1 };\n\
             read(&circle)\n\
         }\n",
        13,
        "supertrait-default",
    );
}

#[test]
fn default_receivers_run_at_both_levels() {
    assert_exit_at_both_levels(
        "struct Item { value: i32 }\n\
         trait Counter {\n\
             func read(self: *Self) -> i32;\n\
             func increment(self: *mut Self);\n\
             func bump(self: *mut Self) -> i32 { self.increment(); self.read() }\n\
             func consume(self: Self) -> i32 { self.read() }\n\
         }\n\
         impl Counter for Item {\n\
             func read(self: *Item) -> i32 { (*self).value }\n\
             func increment(self: *mut Item) { (*self).value += 1; }\n\
         }\n\
         func main() -> i32 {\n\
             let mut item = Item { value: 3 };\n\
             let bumped = item.bump();\n\
             let consumed = item.consume();\n\
             bumped * 10 + consumed\n\
         }\n",
        44,
        "default-receivers",
    );
}

#[test]
fn associated_default_function_returns_value() {
    assert_exit_at_both_levels(
        "struct Circle { radius: i32 }\n\
         trait Factory { func unit() -> i32 { 1 } }\n\
         impl Factory for Circle { }\n\
         func main() -> i32 { Circle::unit() }\n",
        1,
        "associated-default",
    );
}

#[test]
fn self_associated_default_dispatches_to_override() {
    assert_exit_at_both_levels(
        "struct Circle { radius: i32 }\n\
         trait Factory {\n\
             func unit() -> i32 { 1 }\n\
             func twice() -> i32 { Self::unit() * 2 }\n\
         }\n\
         impl Factory for Circle { func unit() -> i32 { 5 } }\n\
         func main() -> i32 { Circle::twice() }\n",
        10,
        "associated-self-override",
    );
}

#[test]
fn primitive_associated_functions_call_impl_and_default_bodies() {
    assert_exit_at_both_levels(
        "trait Direct { func direct(value: i32) -> i32; }\n\
         trait Defaulted { func defaulted() -> i32 { 20 } }\n\
         impl Direct for i32 { func direct(value: i32) -> i32 { value } }\n\
         impl Defaulted for i32 { }\n\
         func main() -> i32 { i32::direct(20) + i32::defaulted() + 2 }\n",
        42,
        "primitive-associated",
    );
}

#[test]
fn arrays_pass_by_value_through_function_parameters() {
    let source = "func first(values: [i32; 3]) -> i32 { values[0] }\n\
                  func main() -> i32 { first([41, 1, 2]) + 1 }\n";
    let output = TempOutput::new("array-parameter");
    compile(source, output.path(), Emit::Executable, OptLevel::O2, false)
        .expect("array parameters compile");
    assert_eq!(run(output.path()).code(), Some(42));
}

#[test]
fn raw_pointer_locals_compile_without_runtime_work() {
    assert_exit_at_both_levels(
        "func main() { let pointer: *raw i32; }",
        0,
        "raw-pointer-local",
    );
}

#[test]
fn a_raw_pointer_read_and_write_use_the_pointee() {
    let source = "\
        func main() -> i32 {
            let mut value = 41;
            let pointer: *raw mut i32 = &mut value as *raw mut i32;
            unsafe { *pointer = 42; }
            unsafe { *pointer }
        }";
    assert_exit_at_both_levels(source, 42, "raw-deref-write");
}

#[test]
fn a_reborrow_of_a_raw_pointer_reads_the_pointee() {
    let source = "\
        func main() -> i32 {
            let value = 41;
            let pointer = &value as *raw i32;
            unsafe { let borrowed = &*pointer; *borrowed + 1 }
        }";
    assert_exit_at_both_levels(source, 42, "raw-reborrow");
}

#[test]
fn raw_pointer_field_and_slice_projections_reach_the_pointee() {
    let source = "\
        struct Point { x: i32, y: i32 }
        func main() -> i32 {
            let point = Point { x: 40, y: 1 };
            let object = &point as *raw Point;
            let values = [40, 41, 42];
            let slice = &values[..] as *raw [i32];
            unsafe { (*object).y + (*slice)[1] }
        }";
    assert_exit_at_both_levels(source, 42, "raw-projections");
}

#[test]
fn a_mutable_reborrow_writes_through_a_raw_pointer() {
    let source = "\
        func main() -> i32 {
            let mut value = 41;
            let pointer = &mut value as *raw mut i32;
            unsafe { let borrowed = &mut *pointer; *borrowed = 42; }
            value
        }";
    assert_exit_at_both_levels(source, 42, "raw-mutable-reborrow");
}

#[test]
fn a_non_copy_value_moves_through_a_raw_pointer() {
    let source = "\
        struct Payload { value: i32 }
        func main() -> i32 {
            let payload = Payload { value: 41 };
            let pointer = &payload as *raw Payload;
            let moved = unsafe { *pointer };
            moved.value + 1
        }";
    assert_exit_at_both_levels(source, 42, "raw-move");
}

#[test]
fn raw_pointer_casts_round_trip_an_address() {
    let source = "\
        func main() -> i32 {
            let mut value: i32 = 41;
            let pointer: *raw mut i32 = &mut value as *raw mut i32;
            let shared: *raw i32 = pointer as *raw i32;
            let address: usize = shared as usize;
            let again: *raw mut i32 = address as *raw mut i32;
            if again as usize == address { 42 } else { 0 }
        }";
    assert_exit_at_both_levels(source, 42, "raw-pointer-cast-round-trip");
}

#[test]
fn a_null_raw_pointer_cast_keeps_zero() {
    assert_exit_at_both_levels(
        "func main() -> i32 { let pointer = 0usize as *raw i32; if pointer as usize == 0 { 42 } else { 0 } }",
        42,
        "raw-pointer-null-cast",
    );
}

#[test]
fn a_fat_raw_pointer_cast_exposes_its_data_address() {
    let source = "\
        func main() -> i32 {
            let values = [1, 2, 3];
            let slice: *raw [i32] = &values[..] as *raw [i32];
            if slice as usize != 0 { 42 } else { 0 }
        }";
    assert_exit_at_both_levels(source, 42, "raw-slice-cast");
}

#[test]
fn raw_pointer_arithmetic_reaches_the_expected_elements() {
    let source = "\
        func main() -> i32 {
            let values = [10, 20, 30, 40];
            let base = &values[0] as *raw i32;
            unsafe {
                if base.add(1).read() != 20 { return 1; }
                if base.sub(0).read() != 10 { return 2; }
                if base.offset(2).read() != 30 { return 3; }
                if base.byte_add(4).read() != 20 { return 4; }
                if base.byte_offset(8).read() != 30 { return 5; }
                if base.wrapping_add(3).read() != 40 { return 6; }
                if base.wrapping_sub(1).addr() + 4 != base.addr() { return 7; }
                if base.wrapping_offset(-1).addr() + 4 != base.addr() { return 8; }
                if base.add(2).offset_from(base) != 2isize { return 9; }
            }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-pointer-arithmetic");
}

#[test]
fn raw_pointer_queries_preserve_the_address() {
    let source = "\
        func main() -> i32 {
            let value = 41;
            let pointer = &value as *raw i32;
            if pointer.is_null() { return 1; }
            let address = pointer.addr();
            if address == 0 { return 2; }
            if pointer.expose_addr() != address { return 3; }
            let same = pointer.with_addr(address);
            unsafe { if same.read() != 41 { return 4; } }
            let null = 0usize as *raw i32;
            if !null.is_null() { return 5; }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-pointer-queries");
}

#[test]
fn raw_fat_pointer_metadata_is_read_and_discarded() {
    let source = "\
        func main() -> i32 {
            let values = [41, 42, 43];
            let slice = &values[..] as *raw [i32];
            if slice.len() != 3 { return 1; }
            if unsafe { slice.data().read() } != 41 { return 2; }
            if unsafe { slice.data().add(1).read() } != 42 { return 3; }
            let text = \"abc\";
            let message = text as *raw str;
            if message.len() != 3 { return 4; }
            if unsafe { message.data().read() } != 97u8 { return 5; }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-fat-metadata");
}

#[test]
fn raw_pointer_read_write_and_copy_reach_memory() {
    let source = "\
        struct Payload { value: i32 }
        func main() -> i32 {
            let mut value = 1;
            let pointer = &mut value as *raw mut i32;
            unsafe {
                pointer.write(41);
                if pointer.read() != 41 { return 1; }
                pointer.write_unaligned(42);
                if pointer.read_unaligned() != 42 { return 2; }
            }
            let source = [1, 2, 3];
            let mut target = [0, 0, 0];
            let src = &source[0] as *raw i32;
            let dst = &mut target[0] as *raw mut i32;
            unsafe { dst.copy(src, 3); }
            if target[0] + target[1] + target[2] != 6 { return 3; }
            let mut other = [0, 0, 0];
            let other_dst = &mut other[0] as *raw mut i32;
            unsafe { other_dst.copy_nonoverlapping(src, 3); }
            if other[0] + other[1] + other[2] != 6 { return 4; }
            let payload = Payload { value: 41 };
            let payload_pointer = &payload as *raw Payload;
            let moved = unsafe { payload_pointer.read() };
            moved.value + 1
        }";
    assert_exit_at_both_levels(source, 42, "raw-read-write-copy");
}

#[test]
fn unaligned_raw_access_reaches_a_misaligned_address() {
    let source = "\
        func main() -> i32 {
            let mut words = [0u32; 2];
            let aligned = &mut words[0] as *raw mut u32;
            let base = aligned as *raw mut u8;
            unsafe {
                let unaligned = base.add(1) as *raw mut u32;
                if unaligned.addr() % 4 != 1 { return 1; }
                unaligned.write_unaligned(42u32);
                if unaligned.read_unaligned() != 42u32 { return 2; }
            }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-unaligned");
}

#[test]
fn zero_length_raw_copy_is_a_no_op() {
    let source = "\
        func main() -> i32 {
            let mut words = [1, 2];
            let base = &mut words[0] as *raw mut i32;
            unsafe {
                base.copy(base as *raw i32, 0);
                base.copy_nonoverlapping(base as *raw i32, 0);
                if base.read() != 1 || base.add(1).read() != 2 { return 1; }
            }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-zero-copy");
}

#[test]
fn raw_pointer_zst_read_and_write() {
    let source = "\
        func main() -> i32 {
            let mut unit = ();
            let pointer = &mut unit as *raw mut ();
            unsafe {
                pointer.write(());
                let read = pointer.read();
                let _ = read;
            }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-zst-access");
}

#[test]
fn raw_pointer_generics_instantiate_per_pointee() {
    let source = "\
        func identity<T>(value: *raw T) -> *raw T { value }
        func main() -> i32 {
            let number = 41;
            let flag = true;
            let number_pointer = &number as *raw i32;
            let flag_pointer = &flag as *raw bool;
            unsafe {
                if *identity(number_pointer) + 1 != 42 { return 1; }
                if !(*identity(flag_pointer)) { return 2; }
            }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-generic-mono");
}

#[test]
fn an_unsafe_function_call_runs_inside_an_unsafe_block() {
    let source = "\
        unsafe func bump(pointer: *raw mut i32) {
            unsafe { *pointer = *pointer + 1; }
        }
        func main() -> i32 {
            let mut value = 41;
            unsafe { bump(&mut value as *raw mut i32); }
            value
        }";
    assert_exit_at_both_levels(source, 42, "unsafe-function");
}

#[test]
fn a_const_unsafe_function_runs_during_const_evaluation() {
    let source = "\
        const unsafe func twice(value: i32) -> i32 { value * 2 }
        const VALUE: i32 = unsafe { twice(2) };
        func main() -> i32 { VALUE }";
    assert_exit_at_both_levels(source, 4, "const-unsafe-function");
}

#[test]
fn raw_pointer_zst_arithmetic_preserves_the_address() {
    let source = "\
        func main() -> i32 {
            let unit = ();
            let pointer = &unit as *raw ();
            unsafe {
                if pointer.add(1).addr() != pointer.addr() { return 1; }
                if pointer.offset_from(pointer.add(1)) != 0isize { return 2; }
            }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-zst-arithmetic");
}

#[test]
fn raw_pointer_copies_emit_memmove_and_memcpy() {
    let source = "\
        func copy_elements(destination: *raw mut i32, source: *raw i32, count: usize) {
            unsafe { destination.copy(source, count); }
        }
        func copy_new_elements(destination: *raw mut i32, source: *raw i32, count: usize) {
            unsafe { destination.copy_nonoverlapping(source, count); }
        }
        func main() -> i32 {
            let source = [1; 100];
            let mut first = [0; 100];
            let mut second = [0; 100];
            let src = &source[0] as *raw i32;
            let first_dst = &mut first[0] as *raw mut i32;
            let second_dst = &mut second[0] as *raw mut i32;
            copy_elements(first_dst, src, 100usize);
            copy_new_elements(second_dst, src, 100usize);
            first[0] + second[0]
        }";
    let output = TempOutput::new("raw-copy-ir");
    compile(source, output.path(), Emit::Assembly, OptLevel::O0, false)
        .expect("raw pointer copies compile");
    let assembly = std::fs::read(output.path()).expect("assembly is readable");
    let text = String::from_utf8_lossy(&assembly);
    let calls: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("mem") || line.contains("call"))
        .collect();
    assert!(
        contains(&assembly, b"memmove"),
        "a raw copy emits memmove semantics; calls: {calls:?}"
    );
    assert!(
        contains(&assembly, b"memcpy"),
        "a non-overlapping raw copy emits memcpy semantics; calls: {calls:?}"
    );
}

#[test]
fn overlapping_raw_copy_uses_move_semantics() {
    let source = "\
        func main() -> i32 {
            let mut values = [1, 2, 3, 4];
            let base = &mut values[0] as *raw mut i32;
            unsafe { base.add(1).copy(base as *raw i32, 3); }
            if values[0] != 1 || values[1] != 1 || values[2] != 2 || values[3] != 3 {
                return 1;
            }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-overlapping-copy");
}

#[test]
fn an_external_c_function_runs_with_the_c_abi() {
    let source = r#"
        extern "c" { func abs(value: i32) -> i32; }
        func main() -> i32 {
            unsafe { abs(-41) }
        }"#;
    assert_exit_at_both_levels(source, 41, "extern-abs");
}

#[test]
fn an_external_link_name_selects_the_symbol() {
    let source = r#"
        extern "c" {
            func absolute(value: i32) -> i32 link_name "abs";
        }
        func main() -> i32 {
            unsafe { absolute(-41) }
        }"#;
    assert_exit_at_both_levels(source, 41, "extern-link-name");
}

#[test]
fn an_external_function_with_side_effects_runs() {
    let source = r#"
        extern "c" { func getpid() -> i32; }
        func main() -> i32 {
            let pid = unsafe { getpid() };
            if pid <= 0 { return 1; }
            42
        }"#;
    assert_exit_at_both_levels(source, 42, "extern-getpid");
}

#[test]
fn a_void_external_function_is_callable() {
    let source = r#"
        extern "c" { func srand(seed: u32) -> (); }
        func main() -> i32 {
            unsafe { srand(7u32); }
            42
        }"#;
    assert_exit_at_both_levels(source, 42, "extern-void");
}

#[cfg(unix)]
#[test]
fn an_external_static_is_resolved_by_the_linker() {
    let source = r#"
        extern "c" { static mut environ: *raw mut *raw mut c_char; }
        func main() -> i32 {
            unsafe {
                if environ as usize == 0 { return 1; }
            }
            42
        }"#;
    assert_exit_at_both_levels(source, 42, "extern-environ");
}

#[cfg(unix)]
#[test]
fn a_mutable_external_static_can_be_written_and_read() {
    let source = r#"
        extern "c" { static mut optind: c_int; }
        func main() -> i32 {
            unsafe {
                optind = 3;
                if optind != 3 { return 1; }
            }
            42
        }"#;
    assert_exit_at_both_levels(source, 42, "extern-optind");
}

#[test]
fn a_reference_unsizes_into_a_raw_trait_object() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; }
        struct Square { side: i32 }
        impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }
        func main() -> i32 {
            let square = Square { side: 42 };
            let object: *raw dyn Shape = &square as *raw dyn Shape;
            if object as usize != 0 { 42 } else { 0 }
        }";
    assert_exit_at_both_levels(source, 42, "raw-dyn-cast");
}

#[test]
fn a_thin_raw_view_reads_and_writes() {
    let source = "\
        func shared(pointer: *raw mut i32) -> *i32 {
            unsafe { raw_view(pointer as *raw i32) }
        }
        func exclusive(pointer: *raw mut i32) -> *mut i32 {
            unsafe { raw_view(pointer) }
        }
        func main() -> i32 {
            let mut value = 40;
            let pointer = &mut value as *raw mut i32;
            let view = shared(pointer);
            if *view != 40 { return 1; }
            let edit = exclusive(pointer);
            unsafe { *edit = 42; }
            value
        }";
    assert_exit_at_both_levels(source, 42, "raw-view-thin");
}

#[test]
fn a_fat_raw_view_reads_a_string_a_slice_and_a_trait_object() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; }
        struct Square { side: i32 }
        impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }
        func text_view(pointer: *raw str) -> *str {
            unsafe { raw_view(pointer) }
        }
        func slice_view(pointer: *raw [i32]) -> *[i32] {
            unsafe { raw_view(pointer) }
        }
        func object_view(pointer: *raw dyn Shape) -> *dyn Shape {
            unsafe { raw_view(pointer) }
        }
        func main() -> i32 {
            let text = \"hello\";
            let view = text_view(text as *raw str);
            if view.len() != 5 { return 1; }
            if view != \"hello\" { return 2; }
            let values = [40, 41, 42];
            let slice = slice_view(&values[..] as *raw [i32]);
            if slice.len() != 3 { return 3; }
            if slice[0] + slice[2] != 82 { return 4; }
            let square = Square { side: 42 };
            let object = object_view(&square as *raw dyn Shape);
            object.area()
        }";
    assert_exit_at_both_levels(source, 42, "raw-view-fat");
}

#[test]
fn a_dependent_raw_view_uses_the_concrete_shape() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; }
        struct Square { side: i32 }
        impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }
        func view<T: ?Sized>(pointer: *raw T) -> *T {
            unsafe { raw_view(pointer) }
        }
        func main() -> i32 {
            let value = 40;
            let thin = view(&value as *raw i32);
            if *thin != 40 { return 1; }
            let text = \"hello\";
            let string = view(text as *raw str);
            if string.len() != 5 { return 2; }
            let values = [40, 41, 42];
            let slice = view(&values[..] as *raw [i32]);
            if slice.len() != 3 { return 3; }
            if slice[0] + slice[2] != 82 { return 4; }
            let square = Square { side: 42 };
            let object = view(&square as *raw dyn Shape);
            object.area()
        }";
    assert_exit_at_both_levels(source, 42, "raw-view-dependent");
}

#[test]
fn an_owned_dyn_view_dispatches_through_the_source_vtable() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; }
        struct Square { side: i32 }
        impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }
        struct Buffer<T: ?Sized> { pointer: *raw mut T }
        impl<T: ?Sized> Buffer<T> {
            func view(self: *mut Self) -> *mut T {
                let pointer = (*self).pointer;
                unsafe { owned_view(*self, pointer) }
            }
        }
        func main() -> i32 {
            let mut square = Square { side: 42 };
            let mut buffer: Buffer<dyn Shape> = Buffer {
                pointer: &mut square as *raw mut dyn Shape,
            };
            buffer.view().area()
        }";
    assert_exit_at_both_levels(source, 42, "owned-view-dyn");
}

#[test]
fn a_fat_raw_view_never_reaches_the_raw_deref_internal_error() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; }
        struct Square { side: i32 }
        impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }
        func main() -> i32 {
            let text = \"abc\";
            let text_pointer = text as *raw str;
            let text_view = unsafe { raw_view(text_pointer) };
            let values = [1, 2, 3];
            let slice_pointer = &values[..] as *raw [i32];
            let slice_view = unsafe { raw_view(slice_pointer) };
            let square = Square { side: 42 };
            let object_pointer = &square as *raw dyn Shape;
            let object_view = unsafe { raw_view(object_pointer) };
            if text_view.len() != 3 { return 1; }
            if slice_view.len() != 3 { return 2; }
            object_view.area()
        }";
    assert_exit_at_both_levels(source, 42, "raw-view-fat-no-raw-deref");
}

#[test]
fn raw_view_empty_strings_slices_and_zsts_are_copied() {
    let source = "\
        func main() -> i32 {
            let empty: [i32; 0] = [];
            let empty_slice = unsafe { raw_view(&empty[..] as *raw [i32]) };
            if empty_slice.len() != 0 { return 1; }
            let text = \"\";
            let empty_text = unsafe { raw_view(text as *raw str) };
            if empty_text.len() != 0 { return 2; }
            let unit = ();
            let unit_view = unsafe { raw_view(&unit as *raw ()) };
            let read = *unit_view;
            let _ = read;
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-view-boundaries");
}

#[test]
fn a_raw_view_evaluates_its_source_once() {
    let source = "\
        unsafe func count_and_return(
            counter: *raw mut i32,
            pointer: *raw mut i32,
        ) -> *raw mut i32 {
            unsafe { *counter = *counter + 1; }
            pointer
        }
        func main() -> i32 {
            let mut value = 7;
            let mut calls = 0;
            let pointer = &mut value as *raw mut i32;
            let counter = &mut calls as *raw mut i32;
            let view = unsafe { raw_view(count_and_return(counter, pointer)) };
            if calls != 1 { return 1; }
            if *view != 7 { return 2; }
            42
        }";
    assert_exit_at_both_levels(source, 42, "raw-view-once");
}

#[test]
fn a_generic_pointer_layout_query_is_specialized_per_instance() {
    let source = "\
        trait Marker {}
        struct Point { value: i32 }
        impl Marker for Point {}
        func span<T: ?Sized>() -> usize { size_of::<*T>() + align_of::<*T>() }
        func main() -> i32 {
            let word = size_of::<usize>();
            let thin = word + word;
            let fat = word * 2 + word;
            if span::<i32>() != thin { return 1; }
            if span::<str>() != fat { return 2; }
            if span::<[u8]>() != fat { return 3; }
            if span::<dyn Marker>() != fat { return 4; }
            0
        }";
    assert_exit_at_both_levels(source, 0, "sized-pointer-layout");
}
