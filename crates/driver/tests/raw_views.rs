//! End-to-end coverage for the `raw_view` builtin.

mod support;

use support::{SourceFile, reject};

/// Requires exactly one diagnostic, with `code`, and the message fragment.
fn reject_single(name: &str, source: &str, code: &str, fragment: &str) {
    let file = SourceFile::new(name, source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{name}: expected exit status 1, got {:?}: {stderr}",
        output.status
    );
    assert_eq!(
        stderr.matches("error[").count(),
        1,
        "{name}: expected exactly one diagnostic, got: {stderr}"
    );
    assert!(
        stderr.contains(&format!("error[{code}]")),
        "{name}: expected {code}, got: {stderr}"
    );
    assert!(
        stderr.contains(fragment),
        "{name}: expected {fragment:?} in: {stderr}"
    );
}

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

#[test]
fn a_generic_handle_exposes_as_ref_and_as_mut() {
    let file = SourceFile::new(
        "raw-view-generic-handle",
        "trait Shape { func area(self: *Self) -> i32; }\n\
         struct Square { side: i32 }\n\
         impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }\n\
         struct Handle<T: ?Sized> { pointer: *raw mut T }\n\
         impl<T: ?Sized> Handle<T> {\n\
           func as_ref(self: *Self) -> *T {\n\
             let pointer = (*self).pointer;\n\
             unsafe { raw_view(pointer as *raw T) }\n\
           }\n\
           func as_mut(self: *mut Self) -> *mut T {\n\
             let pointer = (*self).pointer;\n\
             unsafe { raw_view(pointer) }\n\
           }\n\
         }\n\
         func exercise<T: ?Sized>(handle: *mut Handle<T>) -> *mut T {\n\
           let _ = handle.as_ref();\n\
           handle.as_mut()\n\
         }\n\
         func main() -> i32 {\n\
           let mut value = 42;\n\
           let mut integer: Handle<i32> = Handle { pointer: &mut value as *raw mut i32 };\n\
           if *exercise(&mut integer) != 42 { return 1; }\n\
           let mut bytes = [115u8, 101u8, 97u8, 108u8];\n\
           let mut slice: Handle<[u8]> = Handle { pointer: &mut bytes[..] as *raw mut [u8] };\n\
           if exercise(&mut slice).len() != 4 { return 2; }\n\
           let mut text_bytes = [115u8, 101u8, 97u8, 108u8];\n\
           let text_pointer = unsafe { (&mut text_bytes[..] as *raw mut [u8]).as_str() };\n\
           let mut text: Handle<str> = Handle { pointer: text_pointer };\n\
           if exercise(&mut text).len() != 4 { return 3; }\n\
           let mut square = Square { side: 42 };\n\
           let mut object: Handle<dyn Shape> = Handle {\n\
             pointer: &mut square as *raw mut dyn Shape,\n\
           };\n\
           exercise(&mut object).area()\n\
         }\n",
    );
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "the generic handle was rejected: {stderr}"
    );
    assert!(stderr.is_empty(), "unexpected diagnostic: {stderr}");
}

#[test]
fn a_generic_handle_rejects_an_opaque_instance_with_one_diagnostic() {
    reject_single(
        "raw-view-opaque-handle",
        "extern type Opaque;\n\
         struct Handle<T: ?Sized> { pointer: *raw T }\n\
         impl<T: ?Sized> Handle<T> {\n\
           func check(self: *Self) {\n\
             let view = unsafe { raw_view((*self).pointer) };\n\
           }\n\
         }\n\
         func main() -> i32 {\n\
           let pointer = 0usize as *raw Opaque;\n\
           let handle: Handle<Opaque> = Handle { pointer: pointer };\n\
           handle.check();\n\
           0\n\
         }\n",
        "E3108",
        "the safe reference `*Opaque` points at a type with no layout",
    );
}
