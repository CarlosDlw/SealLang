//! Construction of fat pointers from thin data pointers.

use super::support::{front_end, function_ir, lowered_module_ir};

#[test]
fn len_through_autoderef_uses_the_borrowed_fat_pointer() {
    let ir = lowered_module_ir(&front_end(
        "struct Text { value: *str }\n\
         impl Deref for Text {\n\
             type Target = str;\n\
             func deref(self: *Text) -> *str { (*self).value }\n\
         }\n\
         func length(text: Text) -> usize { text.len() }\n\
         func main() -> i32 { 0 }",
    ));
    let body = function_ir(&ir, "seal.length");
    assert!(
        body.contains("%\"string length\" = extractvalue"),
        "`str::len` must read the length word of the borrowed fat pointer:\n{body}"
    );
}

#[test]
fn slice_len_is_available_after_autoderef() {
    let ir = lowered_module_ir(&front_end(
        "struct Numbers { value: *[i32] }\n\
         impl Deref for Numbers {\n\
             type Target = [i32];\n\
             func deref(self: *Numbers) -> *[i32] { (*self).value }\n\
         }\n\
         func length(numbers: Numbers) -> usize { numbers.len() }\n\
         func main() -> i32 { 0 }",
    ));
    let body = function_ir(&ir, "seal.length");
    assert!(
        body.contains("%\"slice length\" = extractvalue"),
        "`slice::len` must read the length word of the borrowed fat pointer:\n{body}"
    );
}

#[test]
fn str_view_through_autoderef_borrows_the_fat_pointer() {
    let ir = lowered_module_ir(&front_end(
        "struct Text { value: *str }\n\
         impl Deref for Text {\n\
             type Target = str;\n\
             func deref(self: *Text) -> *str { (*self).value }\n\
         }\n\
         func bytes(text: *Text) -> *[u8] { text.as_bytes() }\n\
         func main() -> i32 { 0 }",
    ));
    let body = function_ir(&ir, "seal.bytes");
    assert!(
        body.contains("%\"string data\" = extractvalue")
            && body.contains("%\"string length\" = extractvalue"),
        "`str::as_bytes` must read the borrowed fat pointer:\n{body}"
    );
}

#[test]
fn with_len_builds_the_fat_pointer_without_exposing_provenance() {
    let ir = lowered_module_ir(&front_end(
        "func build(pointer: *raw mut u8) -> *raw mut [u8] {\n\
             unsafe { pointer.with_len(3) }\n\
         }\n\
         func main() -> i32 { 0 }",
    ));
    let body = function_ir(&ir, "seal.build");
    assert!(
        body.contains("insertvalue"),
        "the slice pointer is assembled from its words:\n{body}"
    );
    assert!(
        !body.contains("ptrtoint") && !body.contains("inttoptr"),
        "provenance must not round-trip through an integer:\n{body}"
    );
}
