//! The `raw_view` builtin: thin source typing and the unsafe boundary.

use super::support::{check_clean, check_errors, expect_ty, expr_ty, function, tail};

#[test]
fn a_thin_raw_view_returns_a_checked_reference() {
    let (fixture, hir, results) = check_clean(
        "func shared(pointer: *raw i32) -> *i32 { unsafe { raw_view(pointer) } }\n\
         func exclusive(pointer: *raw mut i32) -> *mut i32 { unsafe { raw_view(pointer) } }",
    );
    for (name, expected) in [("shared", "*i32"), ("exclusive", "*mut i32")] {
        let (_, body) = function(&fixture, &hir, name);
        expect_ty(&hir, expr_ty(&results, tail(&hir, body)), expected);
    }
}

#[test]
fn a_raw_view_requires_unsafe() {
    let (fixture, _, _) = check_errors("func f(pointer: *raw i32) -> *i32 { raw_view(pointer) }");
    fixture.expect("E3070", "requires an `unsafe` block");
}

#[test]
fn a_raw_view_source_must_be_a_raw_pointer() {
    let (fixture, _, _) =
        check_errors("func f(value: *i32) -> *i32 { unsafe { raw_view(value) } }");
    fixture.expect("E3109", "requires a raw pointer");
}

#[test]
fn a_str_raw_view_returns_a_checked_string() {
    let (fixture, hir, results) = check_clean(
        "func shared(pointer: *raw str) -> *str { unsafe { raw_view(pointer) } }\n\
         func exclusive(pointer: *raw mut str) -> *mut str { unsafe { raw_view(pointer) } }",
    );
    for (name, expected) in [("shared", "*str"), ("exclusive", "*mut str")] {
        let (_, body) = function(&fixture, &hir, name);
        expect_ty(&hir, expr_ty(&results, tail(&hir, body)), expected);
    }
}

#[test]
fn a_slice_raw_view_returns_a_checked_slice() {
    let (fixture, hir, results) = check_clean(
        "func shared(pointer: *raw [i32]) -> *[i32] { unsafe { raw_view(pointer) } }\n\
         func exclusive(pointer: *raw mut [i32]) -> *mut [i32] { unsafe { raw_view(pointer) } }",
    );
    for (name, expected) in [("shared", "*[i32]"), ("exclusive", "*mut [i32]")] {
        let (_, body) = function(&fixture, &hir, name);
        expect_ty(&hir, expr_ty(&results, tail(&hir, body)), expected);
    }
}

#[test]
fn a_trait_object_raw_view_returns_a_checked_object() {
    use seal_ty::{RefKind, TyKind};

    let (fixture, hir, results) = check_clean(
        "trait Shape { func area(self: *Self) -> i32; }\n\
         func shared(pointer: *raw dyn Shape) -> *dyn Shape { unsafe { raw_view(pointer) } }\n\
         func exclusive(pointer: *raw mut dyn Shape) -> *mut dyn Shape { unsafe { raw_view(pointer) } }",
    );
    for (name, expected) in [
        ("shared", RefKind::Shared),
        ("exclusive", RefKind::Exclusive),
    ] {
        let (_, body) = function(&fixture, &hir, name);
        let ty = expr_ty(&results, tail(&hir, body));
        let (kind, pointee) = hir.ty_ctxt().ref_parts(ty).expect("a reference result");
        assert_eq!(kind, expected);
        assert!(matches!(hir.ty_ctxt().kind(pointee), TyKind::Dyn { .. }));
    }
}

#[test]
fn a_relaxed_pointer_raw_view_is_accepted() {
    use seal_ty::{RefKind, TyKind};

    let (fixture, hir, results) = check_clean(
        "func relaxed<T: ?Sized>(pointer: *raw T) -> *T { unsafe { raw_view(pointer) } }\n\
         func sized<T>(pointer: *raw mut T) -> *mut T { unsafe { raw_view(pointer) } }",
    );
    for (name, expected) in [("relaxed", RefKind::Shared), ("sized", RefKind::Exclusive)] {
        let (_, body) = function(&fixture, &hir, name);
        let ty = expr_ty(&results, tail(&hir, body));
        let (kind, pointee) = hir.ty_ctxt().ref_parts(ty).expect("a reference result");
        assert_eq!(kind, expected);
        assert!(matches!(hir.ty_ctxt().kind(pointee), TyKind::Param(_)));
    }
}

#[test]
fn opaque_and_c_signature_raw_views_are_rejected() {
    for source in [
        "extern type Opaque;\n\
         func f(pointer: *raw Opaque) { unsafe { raw_view(pointer); } }",
        "func f(pointer: *raw extern \"c\" func(*raw c_char) -> c_int) {\n\
           unsafe { raw_view(pointer); }\n\
         }",
    ] {
        let (fixture, _, _) = check_errors(source);
        fixture.expect("E3109", "unsupported pointee type");
    }
}

#[test]
fn never_error_and_infer_pointees_are_rejected() {
    use seal_ty::{InferTyId, TyCtxt};

    use crate::checker::raw_view_pointee_supported;

    let tcx = TyCtxt::new();
    for pointee in [
        tcx.never_ty(),
        tcx.error_ty(),
        tcx.infer_ty(InferTyId::from_u32(0).expect("zero is representable")),
    ] {
        assert!(!raw_view_pointee_supported(&tcx, pointee));
    }

    // An unresolved name lowers to the error type, so the surface path also
    // proves that the error pointee is rejected with E3109.
    let (fixture, _, _) =
        check_errors("func f(pointer: *raw Missing) { unsafe { raw_view(pointer); } }");
    fixture.expect("E3109", "unsupported pointee type");
}
