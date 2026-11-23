//! End-to-end coverage for the thin `raw_view` builtin.

mod support;

use support::{SourceFile, reject};

#[test]
fn a_thin_raw_view_checks_through_the_driver() {
    let file = SourceFile::new(
        "raw-view",
        "func read(pointer: *raw mut i32) -> i32 {\n\
           let view = unsafe { raw_view(pointer as *raw i32) };\n\
           *view\n\
         }\n\
         func main() -> i32 {\n\
           let mut value = 42;\n\
           read(&mut value as *raw mut i32)\n\
         }\n",
    );
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "the raw view program was rejected: {stderr}"
    );
    assert!(stderr.is_empty(), "unexpected diagnostic: {stderr}");
}

#[test]
fn a_non_raw_source_reports_e3109() {
    reject(
        "raw-view-source",
        "func main() -> i32 {\n\
           let value = 1;\n\
           unsafe { *raw_view(&value) }\n\
         }\n",
        "E3109",
        "requires a raw pointer",
    );
}

#[test]
fn a_constant_raw_view_reports_e4036() {
    reject(
        "raw-view-constant",
        "static DATA: [i32; 1] = [7];\n\
         const VIEW: *i32 = unsafe { raw_view(&DATA[0] as *raw i32) };\n\
         func main() -> i32 { 0 }\n",
        "E4036",
        "cannot appear in a constant",
    );
}
