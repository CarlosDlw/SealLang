//! End-to-end coverage for the `owned_view` builtin.

mod support;

use support::{SourceFile, reject};

/// Requires exactly one diagnostic, with `code`, and the message fragment.
fn reject_single(name: &str, source: &str, code: &str, fragment: &str) {
    let output = reject(name, source, code, fragment);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.matches("error[").count(),
        1,
        "{name}: expected exactly one diagnostic, got: {stderr}"
    );
}

#[test]
fn a_generic_owner_exposes_an_owned_view() {
    let file = SourceFile::new(
        "owned-view-generic-owner",
        "trait Shape { func area(self: *Self) -> i32; }\n\
         struct Square { side: i32 }\n\
         impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }\n\
         struct Buffer<T: ?Sized> { pointer: *raw mut T }\n\
         impl<T: ?Sized> Buffer<T> {\n\
           func as_ref(self: *Self) -> *T {\n\
             let pointer = (*self).pointer;\n\
             unsafe { owned_view(*self, pointer as *raw T) }\n\
           }\n\
           func as_mut(self: *mut Self) -> *mut T {\n\
             let pointer = (*self).pointer;\n\
             unsafe { owned_view(*self, pointer) }\n\
           }\n\
         }\n\
         func exercise<T: ?Sized>(buffer: *mut Buffer<T>) -> *mut T {\n\
           let _ = buffer.as_ref();\n\
           buffer.as_mut()\n\
         }\n\
         func main() -> i32 {\n\
           let mut value = 42;\n\
           let mut integer: Buffer<i32> = Buffer { pointer: &mut value as *raw mut i32 };\n\
           if *exercise(&mut integer) != 42 { return 1; }\n\
           let mut text_bytes = [115u8, 101u8, 97u8, 108u8];\n\
           let text_pointer = unsafe { (&mut text_bytes[..] as *raw mut [u8]).as_str() };\n\
           let mut text: Buffer<str> = Buffer { pointer: text_pointer };\n\
           if exercise(&mut text).len() != 4 { return 2; }\n\
           let mut bytes = [115u8, 101u8, 97u8, 108u8];\n\
           let mut slice: Buffer<[u8]> = Buffer {\n\
             pointer: &mut bytes[..] as *raw mut [u8],\n\
           };\n\
           if exercise(&mut slice).len() != 4 { return 3; }\n\
           let mut square = Square { side: 42 };\n\
           let mut object: Buffer<dyn Shape> = Buffer {\n\
             pointer: &mut square as *raw mut dyn Shape,\n\
           };\n\
           exercise(&mut object).area()\n\
         }\n",
    );
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "the generic owner was rejected: {stderr}"
    );
    assert!(stderr.is_empty(), "unexpected diagnostic: {stderr}");
}

#[test]
fn a_generic_owner_rejects_an_opaque_instance_with_one_diagnostic() {
    reject_single(
        "owned-view-opaque-owner",
        "extern type Opaque;\n\
         struct Buffer<T: ?Sized> { pointer: *raw T }\n\
         impl<T: ?Sized> Buffer<T> {\n\
           func check(self: *Self) {\n\
             let view = unsafe { owned_view(*self, (*self).pointer) };\n\
             let _ = view;\n\
           }\n\
         }\n\
         func main() -> i32 {\n\
           let pointer = 0usize as *raw Opaque;\n\
           let buffer: Buffer<Opaque> = Buffer { pointer: pointer };\n\
           buffer.check();\n\
           0\n\
         }\n",
        "E3108",
        "the safe reference `*Opaque` points at a type with no layout",
    );
}
