//! IR shape of array initialization.

use super::support::{front_end, function_ir, lowered_module_ir};

#[test]
fn a_large_repeated_array_is_initialized_in_place() {
    let compiled = front_end(
        "func main() -> i32 { \
             let mut values: [u8; 70000] = [0u8; 70000]; \
             values[0] = 1; \
             values[0] as i32 \
         }",
    );
    let ir = lowered_module_ir(&compiled);
    let main = function_ir(&ir, "seal.main");
    assert!(
        main.contains("array.repeat.body"),
        "the repeat fills the destination through its loop:\n{main}"
    );
    assert!(
        !main.contains("load [70000 x i8]") && !main.contains("store [70000 x i8]"),
        "the repeat never materializes the whole array as one value:\n{main}"
    );
}
