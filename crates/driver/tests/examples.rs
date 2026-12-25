//! Command-line coverage for the language examples.
//!
//! `check` runs through type checking, borrow checking, and monomorphization
//! without writing an artifact, so it proves the examples compile through the
//! same pipeline the driver uses.

use std::path::PathBuf;
use std::process::Command;

const GENERIC_EXAMPLES: [&str; 5] = [
    "027_generic_functions.sl",
    "028_generic_structs.sl",
    "029_generic_enums.sl",
    "030_generic_traits.sl",
    "031_generic_recursion.sl",
];

const TRAIT_OBJECT_EXAMPLES: [&str; 3] = [
    "032_trait_objects.sl",
    "033_trait_objects_supertraits.sl",
    "034_trait_objects_generic.sl",
];

const NUMERIC_CAST_EXAMPLES: [&str; 1] = ["035_numeric_casts.sl"];

const DEFAULT_METHOD_EXAMPLES: [&str; 1] = ["036_default_methods.sl"];

const PROTOCOL_EXAMPLES: [&str; 2] = ["037_iteration_protocols.sl", "038_index_protocols.sl"];

const GLOBAL_EXAMPLES: [&str; 3] = [
    "039_const_static.sl",
    "040_global_data.sl",
    "041_global_mutation.sl",
];

const MEM_FORGET_EXAMPLES: [&str; 1] = ["054_mem_forget.sl"];

const SIZED_BOUND_EXAMPLES: [&str; 1] = ["055_sized_bound.sl"];

const RAW_VIEW_EXAMPLES: [&str; 1] = ["056_raw_view.sl"];

const NON_NULL_EXAMPLES: [&str; 1] = ["057_non_null.sl"];

const UNION_EXAMPLES: [&str; 1] = ["058_union.sl"];

const CONST_METHOD_EXAMPLES: [&str; 1] = ["059_const_methods.sl"];

const TRY_OPERATOR_EXAMPLES: [&str; 1] = ["060_try_operator.sl"];

const OFFSET_OF_EXAMPLES: [&str; 1] = ["061_offset_of.sl"];

const NEEDS_DROP_EXAMPLES: [&str; 1] = ["062_needs_drop.sl"];

const VALUE_LAYOUT_EXAMPLES: [&str; 1] = ["063_size_of_val.sl"];

const ALLOCATOR_EXAMPLES: [&str; 1] = ["064_allocator.sl"];

const GLOBAL_ALLOCATOR_EXAMPLES: [&str; 1] = ["065_global_allocator.sl"];

const TEST_ALLOCATOR_EXAMPLES: [&str; 1] = ["066_test_allocator.sl"];

const DEFAULT_TYPE_PARAMETER_EXAMPLES: [&str; 1] = ["067_default_type_parameters.sl"];

const BOX_EXAMPLES: [&str; 1] = ["068_box.sl"];

const DST_EXAMPLES: [&str; 2] = ["069_dst_structs.sl", "070_dst_trait_tail.sl"];

const VARIANT_EXAMPLES: [&str; 2] = ["071_variant_constructors.sl", "072_glob_imports.sl"];

const ASSOCIATED_TYPE_EXAMPLES: [&str; 1] = ["073_associated_types.sl"];

const DEREF_EXAMPLES: [&str; 1] = ["074_deref.sl"];

const OWNING_UNSIZING_EXAMPLES: [&str; 1] = ["075_owning_unsizing.sl"];

const BOX_DST_EXAMPLES: [&str; 1] = ["076_box_dst.sl"];

const ENTRY_RETURN_EXAMPLES: [&str; 1] = ["077_entry_return.sl"];

const ASSOCIATED_CONST_EXAMPLES: [&str; 1] = ["082_associated_consts.sl"];

const NUMERIC_CONSTANT_EXAMPLES: [&str; 1] = ["090_numeric_constants.sl"];

const NUMERIC_METHOD_EXAMPLES: [&str; 2] = ["091_numeric_methods.sl", "092_u8_methods.sl"];

const DESTRUCTURING_EXAMPLES: [&str; 2] = ["093_destructuring.sl", "094_pattern_boundaries.sl"];

const ENV_EXAMPLES: [&str; 1] = ["083_env.sl"];

const CONST_GENERIC_EXAMPLES: [&str; 1] = ["084_const_generics.sl"];

const CONST_EXPR_EXAMPLES: [&str; 1] = ["085_const_exprs.sl"];

const SELF_RECEIVER_SELF_TYPE_EXAMPLES: [&str; 1] = ["086_self_receiver_self_type.sl"];

const FIELD_INIT_SHORTHAND_EXAMPLES: [&str; 1] = ["087_field_init_shorthand.sl"];

const ITERATOR_PROTOCOL_EXAMPLES: [&str; 2] = [
    "088_iterator_default_methods.sl",
    "089_iterator_option_methods.sl",
];

const MACRO_EXAMPLES: [(&str, i32); 4] = [
    ("078_macros.sl", 45),
    ("079_macro_items.sl", 42),
    ("080_macro_hygiene.sl", 46),
    ("081_macro_identifiers.sl", 42),
];

fn check_examples(names: &[&str]) {
    for name in names {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name);
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("check")
            .arg(&path)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{name} failed to check: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{name} reported a diagnostic: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn self_receiver_self_type_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&SELF_RECEIVER_SELF_TYPE_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/086_self_receiver_self_type.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn field_init_shorthand_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&FIELD_INIT_SHORTHAND_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/087_field_init_shorthand.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn numeric_constant_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&NUMERIC_CONSTANT_EXAMPLES);
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/090_numeric_constants.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn destructuring_examples_check_and_run_at_both_optimization_levels() {
    check_examples(&DESTRUCTURING_EXAMPLES);
    for name in DESTRUCTURING_EXAMPLES {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name);
        for level in ["0", "2"] {
            let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
                .arg("run")
                .arg(&path)
                .arg("-O")
                .arg(level)
                .output()
                .expect("the compiler runs");
            assert_eq!(
                output.status.code(),
                Some(42),
                "{name} -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "{name} -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn numeric_method_examples_check_and_run_at_both_optimization_levels() {
    check_examples(&NUMERIC_METHOD_EXAMPLES);
    for name in NUMERIC_METHOD_EXAMPLES {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name);
        for level in ["0", "2"] {
            let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
                .arg("run")
                .arg(&path)
                .arg("-O")
                .arg(level)
                .output()
                .expect("the compiler runs");
            assert_eq!(
                output.status.code(),
                Some(42),
                "{name} -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "{name} -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn iterator_protocol_examples_run_at_both_optimization_levels() {
    check_examples(&ITERATOR_PROTOCOL_EXAMPLES);
    for name in ITERATOR_PROTOCOL_EXAMPLES {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name);
        for level in ["0", "2"] {
            let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
                .arg("run")
                .arg(&path)
                .arg("-O")
                .arg(level)
                .output()
                .expect("the compiler runs");
            assert_eq!(
                output.status.code(),
                Some(42),
                "{name} -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "{name} -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn associated_const_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&ASSOCIATED_CONST_EXAMPLES);
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/082_associated_consts.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn const_generic_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&CONST_GENERIC_EXAMPLES);
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/084_const_generics.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn const_expr_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&CONST_EXPR_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/085_const_exprs.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn env_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&ENV_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/083_env.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn generic_examples_check_cleanly() {
    check_examples(&GENERIC_EXAMPLES);
}

#[test]
fn trait_object_examples_check_cleanly() {
    check_examples(&TRAIT_OBJECT_EXAMPLES);
}

#[test]
fn numeric_cast_examples_check_cleanly() {
    check_examples(&NUMERIC_CAST_EXAMPLES);
}

#[test]
fn default_method_examples_check_cleanly() {
    check_examples(&DEFAULT_METHOD_EXAMPLES);
}

#[test]
fn protocol_examples_check_cleanly() {
    check_examples(&PROTOCOL_EXAMPLES);
}

#[test]
fn global_examples_check_cleanly() {
    check_examples(&GLOBAL_EXAMPLES);
}

#[test]
fn mem_forget_example_checks_cleanly() {
    check_examples(&MEM_FORGET_EXAMPLES);
}

#[test]
fn sized_bound_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&SIZED_BOUND_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/055_sized_bound.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn raw_view_example_runs_at_both_optimization_levels() {
    check_examples(&RAW_VIEW_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/056_raw_view.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn non_null_example_runs_at_both_optimization_levels() {
    check_examples(&NON_NULL_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/057_non_null.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn union_example_runs_at_both_optimization_levels() {
    check_examples(&UNION_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/058_union.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn const_method_example_runs_at_both_optimization_levels() {
    check_examples(&CONST_METHOD_EXAMPLES);
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/059_const_methods.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(65),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn try_operator_example_runs_at_both_optimization_levels() {
    check_examples(&TRY_OPERATOR_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/060_try_operator.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn offset_of_example_runs_at_both_optimization_levels() {
    check_examples(&OFFSET_OF_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/061_offset_of.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn needs_drop_example_runs_at_both_optimization_levels() {
    check_examples(&NEEDS_DROP_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/062_needs_drop.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn allocator_example_runs_at_both_optimization_levels() {
    check_examples(&ALLOCATOR_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/064_allocator.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn global_allocator_example_runs_at_both_optimization_levels() {
    check_examples(&GLOBAL_ALLOCATOR_EXAMPLES);
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/065_global_allocator.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn test_allocator_example_runs_at_both_optimization_levels() {
    check_examples(&TEST_ALLOCATOR_EXAMPLES);
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/066_test_allocator.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn value_layout_example_runs_at_both_optimization_levels() {
    check_examples(&VALUE_LAYOUT_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/063_size_of_val.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn default_type_parameters_example_runs_at_both_optimization_levels() {
    check_examples(&DEFAULT_TYPE_PARAMETER_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/067_default_type_parameters.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn box_example_runs_at_both_optimization_levels() {
    check_examples(&BOX_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/068_box.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn dst_examples_check_and_run_at_both_optimization_levels() {
    check_examples(&DST_EXAMPLES);
    for name in DST_EXAMPLES {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name);
        for level in ["0", "2"] {
            let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
                .arg("run")
                .arg(&path)
                .arg("-O")
                .arg(level)
                .output()
                .expect("the compiler runs");
            assert_eq!(
                output.status.code(),
                Some(0),
                "{name} at -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "{name} at -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn variant_examples_check_and_run_at_both_optimization_levels() {
    check_examples(&VARIANT_EXAMPLES);
    for name in VARIANT_EXAMPLES {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name);
        for level in ["0", "2"] {
            let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
                .arg("run")
                .arg(&path)
                .arg("-O")
                .arg(level)
                .output()
                .expect("the compiler runs");
            assert_eq!(
                output.status.code(),
                Some(0),
                "{name} at -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "{name} at -O{level}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn associated_type_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&ASSOCIATED_TYPE_EXAMPLES);
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/073_associated_types.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn deref_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&DEREF_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/074_deref.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn owning_unsizing_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&OWNING_UNSIZING_EXAMPLES);
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/075_owning_unsizing.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn box_dst_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&BOX_DST_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/076_box_dst.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn entry_return_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&ENTRY_RETURN_EXAMPLES);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/077_entry_return.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// Runs one macro example at both optimization levels and returns its stdout.
fn run_macro_example(name: &str, expected: i32) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name);
    let mut stdout = String::new();
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{name} -O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{name} -O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    }
    stdout
}

#[test]
fn macro_expression_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&["078_macros.sl"]);
    run_macro_example("078_macros.sl", 45);
}

#[test]
fn macro_item_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&["079_macro_items.sl"]);
    run_macro_example("079_macro_items.sl", 42);
}

#[test]
fn macro_hygiene_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&["080_macro_hygiene.sl"]);
    run_macro_example("080_macro_hygiene.sl", 46);
}

#[test]
fn macro_identifiers_example_checks_and_runs_at_both_optimization_levels() {
    check_examples(&["081_macro_identifiers.sl"]);
    run_macro_example("081_macro_identifiers.sl", 42);
}

#[test]
fn macro_examples_have_the_expected_stdout() {
    // The examples report their result through the process status, like every
    // other single-file example, so the expected stdout is empty at both
    // levels.
    for (name, expected) in MACRO_EXAMPLES {
        let stdout = run_macro_example(name, expected);
        assert_eq!(stdout, "", "{name} writes no stdout");
    }
}

#[test]
fn deprecation_example_warns_and_runs_at_both_optimization_levels() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/deprecation/src/main.sl");
    for level in ["0", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("run")
            .arg(&path)
            .arg("-O")
            .arg(level)
            .output()
            .expect("the compiler runs");
        assert_eq!(
            output.status.code(),
            Some(42),
            "-O{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("warning[deprecated]: `old` is deprecated since 0.1.0"),
            "-O{level}: {stderr}"
        );
        assert!(
            stderr.contains("this use is deprecated"),
            "-O{level}: {stderr}"
        );
        assert!(stderr.contains("use current"), "-O{level}: {stderr}");
    }
}
