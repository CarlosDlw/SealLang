//! Monomorphization resolves or rejects each `raw_view` instance.

use seal_mir::{Rvalue, StatementKind};
use seal_ty::{PointerMetadata, TyKind};

use super::support::{collect_clean, collect_errors, names};

/// A generic view instantiated with a thin, string, slice, and trait-object
/// pointee.
const EVERY_SHAPE: &str = "\
    trait Shape { func area(self: *Self) -> i32; }\n\
    struct Square { side: i32 }\n\
    impl Shape for Square { func area(self: *Square) -> i32 { (*self).side } }\n\
    func view<T: ?Sized>(pointer: *raw T) -> *T {\n\
        unsafe { raw_view(pointer) }\n\
    }\n\
    func main() -> i32 {\n\
        let value = 1;\n\
        let text = \"seal\";\n\
        let bytes = [1u8, 2u8, 3u8];\n\
        let square = Square { side: 4 };\n\
        let thin = view(&value as *raw i32);\n\
        let string = view(text as *raw str);\n\
        let slice = view(&bytes[..] as *raw [u8]);\n\
        let object = view(&square as *raw dyn Shape);\n\
        if *thin != 1 { return 1; }\n\
        if string.len() != 4 { return 2; }\n\
        if slice.len() != 3 { return 3; }\n\
        object.area()\n\
    }";

#[test]
fn a_thin_raw_view_is_collected_and_keeps_its_source() {
    let (_fixture, _hir, _mir, program) = collect_clean(
        "func read(pointer: *raw i32) -> i32 {\n\
           let view = unsafe { raw_view(pointer) };\n\
           *view\n\
         }\n\
         func main() -> i32 {\n\
           let value = 1;\n\
           read(&value as *raw i32)\n\
         }",
    );
    let mut views = 0;
    for instance in program.instances() {
        for block in &instance.body.blocks {
            for statement in &block.statements {
                let StatementKind::Assign { rvalue, .. } = &statement.kind else {
                    continue;
                };
                if let Rvalue::RawView { source, .. } = rvalue {
                    views += 1;
                    assert!(source.place().is_some());
                }
            }
        }
    }
    assert_eq!(views, 1);
}

#[test]
fn a_dependent_raw_view_resolves_every_supported_shape() {
    let (fixture, hir, _mir, program) = collect_clean(EVERY_SHAPE);
    program
        .validate(&hir)
        .expect("every concrete raw-view shape is valid");

    let rendered = names(&fixture, &hir, &program);
    for expected in ["view<i32>", "view<str>", "view<[u8]>", "view<dyn Shape>"] {
        assert!(
            rendered.contains(&expected.to_owned()),
            "missing `{expected}` in {rendered:?}"
        );
    }
}

#[test]
fn a_dependent_raw_view_to_opaque_storage_is_e3108() {
    let (fixture, _hir, _mir, _program) = collect_errors(
        "extern type Opaque;\n\
         func view<T: ?Sized>(pointer: *raw T) -> *T {\n\
           unsafe { raw_view(pointer) }\n\
         }\n\
         func main() -> i32 {\n\
           let pointer = 0usize as *raw Opaque;\n\
           let value = view(pointer);\n\
           0\n\
         }",
    );
    fixture.expect(
        "E3108",
        "the safe reference `*Opaque` points at a type with no layout",
    );
}

#[test]
fn a_dependent_raw_view_to_a_c_signature_is_e3108() {
    let (fixture, _hir, _mir, _program) = collect_errors(
        "extern \"c\" { func operation(); }\n\
         func view<T: ?Sized>(pointer: *raw T) -> *T {\n\
           unsafe { raw_view(pointer) }\n\
         }\n\
         func main() -> i32 {\n\
           let pointer = unsafe { operation as *raw extern \"c\" func() };\n\
           let value = view(pointer);\n\
           0\n\
         }",
    );
    fixture.expect("E3108", "points at a type with no layout");
}

#[test]
fn no_dependent_pointer_reaches_codegen() {
    let (_fixture, hir, _mir, program) = collect_clean(EVERY_SHAPE);
    let tcx = hir.ty_ctxt();
    let mut views = 0;
    for instance in program.instances() {
        for block in &instance.body.blocks {
            for statement in &block.statements {
                let StatementKind::Assign { rvalue, .. } = &statement.kind else {
                    continue;
                };
                let Rvalue::RawView { place, ty, .. } = rvalue else {
                    continue;
                };
                views += 1;
                let Some((_, pointee)) = tcx.ref_parts(*ty) else {
                    panic!("a raw view result must be a reference");
                };
                assert!(
                    !matches!(tcx.kind(pointee), TyKind::Param(_) | TyKind::Infer(_)),
                    "a dependent target reached a specialized body"
                );
                let loan_pointee = seal_mir::place_ty(&hir, &instance.body, place);
                assert!(
                    !matches!(tcx.kind(loan_pointee), TyKind::Param(_) | TyKind::Infer(_)),
                    "a dependent loan place reached a specialized body"
                );
                assert!(
                    !matches!(
                        tcx.pointer_metadata(loan_pointee),
                        PointerMetadata::Dependent(_) | PointerMetadata::Unknown
                    ),
                    "a pointer with unresolved metadata reached a specialized body"
                );
            }
        }
    }
    assert_eq!(views, 4);
}
