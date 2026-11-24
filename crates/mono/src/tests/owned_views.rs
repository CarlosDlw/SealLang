//! Monomorphization resolves or rejects each `owned_view` instance.

use seal_mir::{Rvalue, StatementKind};
use seal_ty::{PointerMetadata, TyKind};

use super::support::{collect_clean, collect_errors, names};

/// A generic owner instantiated with a thin, string, slice, and trait-object
/// pointee.
const EVERY_SHAPE: &str = "\
    trait Shape { func area(self: *Self) -> i32; }\n\
    struct Square { side: i32 }\n\
    impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }\n\
    struct Buffer<T: ?Sized> { pointer: *raw mut T }\n\
    impl<T: ?Sized> Buffer<T> {\n\
      func view(self: *mut Self) -> *mut T {\n\
        let pointer = (*self).pointer;\n\
        unsafe { owned_view(*self, pointer) }\n\
      }\n\
    }\n\
    func main() -> i32 {\n\
      let mut value = 1;\n\
      let mut thin: Buffer<i32> = Buffer { pointer: &mut value as *raw mut i32 };\n\
      if *thin.view() != 1 { return 1; }\n\
      let mut text_bytes = [115u8, 101u8, 97u8, 108u8];\n\
      let text_pointer = unsafe { (&mut text_bytes[..] as *raw mut [u8]).as_str() };\n\
      let mut string: Buffer<str> = Buffer { pointer: text_pointer };\n\
      if string.view().len() != 4 { return 2; }\n\
      let mut bytes = [1u8, 2u8, 3u8];\n\
      let mut slice: Buffer<[u8]> = Buffer {\n\
        pointer: &mut bytes[..] as *raw mut [u8],\n\
      };\n\
      if slice.view().len() != 3 { return 3; }\n\
      let mut square = Square { side: 4 };\n\
      let mut object: Buffer<dyn Shape> = Buffer {\n\
        pointer: &mut square as *raw mut dyn Shape,\n\
      };\n\
      object.view().area()\n\
    }";

#[test]
fn a_dependent_owned_view_resolves_every_supported_shape() {
    let (fixture, hir, _mir, program) = collect_clean(EVERY_SHAPE);
    program
        .validate(&hir)
        .expect("every concrete owned-view shape is valid");

    let rendered = names(&fixture, &hir, &program);
    for expected in ["view<i32>", "view<str>", "view<[u8]>", "view<dyn Shape>"] {
        assert!(
            rendered.contains(&expected.to_owned()),
            "missing `{expected}` in {rendered:?}"
        );
    }
}

#[test]
fn a_dependent_owned_view_to_opaque_storage_is_e3108() {
    let (fixture, _hir, _mir, _program) = collect_errors(
        "extern type Opaque;\n\
         struct Buffer<T: ?Sized> { pointer: *raw T }\n\
         impl<T: ?Sized> Buffer<T> {\n\
           func view(self: *Self) -> *T {\n\
             unsafe { owned_view(*self, (*self).pointer) }\n\
           }\n\
         }\n\
         func main() -> i32 {\n\
           let pointer = 0usize as *raw Opaque;\n\
           let buffer: Buffer<Opaque> = Buffer { pointer: pointer };\n\
           let view = buffer.view();\n\
           let _ = view;\n\
           0\n\
         }",
    );
    fixture.expect(
        "E3108",
        "the safe reference `*Opaque` points at a type with no layout",
    );
}

#[test]
fn a_dependent_owned_view_to_a_c_signature_is_e3108() {
    let (fixture, _hir, _mir, _program) = collect_errors(
        "extern \"c\" { func operation(); }\n\
         struct Buffer<T: ?Sized> { pointer: *raw T }\n\
         impl<T: ?Sized> Buffer<T> {\n\
           func view(self: *Self) -> *T {\n\
             unsafe { owned_view(*self, (*self).pointer) }\n\
           }\n\
         }\n\
         func main() -> i32 {\n\
           let pointer = unsafe { operation as *raw extern \"c\" func() };\n\
           let buffer = Buffer { pointer: pointer };\n\
           let view = buffer.view();\n\
           let _ = view;\n\
           0\n\
         }",
    );
    fixture.expect("E3108", "points at a type with no layout");
}

#[test]
fn no_dependent_owned_view_reaches_codegen() {
    let (_fixture, hir, _mir, program) = collect_clean(EVERY_SHAPE);
    let tcx = hir.ty_ctxt();
    let mut views = 0;
    for instance in program.instances() {
        for block in &instance.body.blocks {
            for statement in &block.statements {
                let StatementKind::Assign { rvalue, .. } = &statement.kind else {
                    continue;
                };
                let Rvalue::OwnedView { source, ty, .. } = rvalue else {
                    continue;
                };
                views += 1;
                assert!(
                    source.place().is_some(),
                    "an owned view source is a raw pointer value"
                );
                let Some((_, pointee)) = tcx.ref_parts(*ty) else {
                    panic!("an owned view result must be a reference");
                };
                assert!(
                    !matches!(tcx.kind(pointee), TyKind::Param(_) | TyKind::Infer(_)),
                    "a dependent target reached a specialized body"
                );
                assert!(
                    !matches!(
                        tcx.pointer_metadata(pointee),
                        PointerMetadata::Dependent(_) | PointerMetadata::Unknown
                    ),
                    "a pointer with unresolved metadata reached a specialized body"
                );
            }
        }
    }
    assert_eq!(views, 4);
}
