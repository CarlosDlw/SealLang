//! The explicit `*` operator through the `Deref` protocols.

use seal_ty::RefKind;

use crate::{PlaceProjection, ReceiverAdjust};

use super::support::{check_clean, check_errors, expr_ty, function, tail, ty_text_with};

const WRAPPER: &str = "\
struct Wrapper { value: i32 } \
impl Deref for Wrapper { \
    type Target = i32; \
    func deref(self: *Wrapper) -> *i32 { &(*self).value } \
}";

const WRAPPER_MUT: &str = "\
struct Wrapper { value: i32 } \
impl Deref for Wrapper { \
    type Target = i32; \
    func deref(self: *Wrapper) -> *i32 { &(*self).value } \
} \
impl DerefMut for Wrapper { \
    func deref_mut(self: *mut Wrapper) -> *mut i32 { &mut (*self).value } \
}";

#[test]
fn a_shared_dereference_records_one_protocol_call_and_place() {
    let source =
        format!("{WRAPPER} func main() -> i32 {{ let value = Wrapper {{ value: 42 }}; *value }}");
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let expr = tail(&hir, body);
    assert_eq!(ty_text_with(&fixture, &hir, expr_ty(&results, expr)), "i32");
    let chain = results
        .deref_chain(expr)
        .expect("the shared dereference is a custom protocol");
    assert_eq!(chain.len(), 1);
    assert_eq!(
        chain[0].method.receiver_adjust,
        ReceiverAdjust::SharedBorrow
    );
    assert_eq!(
        ty_text_with(&fixture, &hir, chain[0].method.receiver_ty),
        "Wrapper"
    );
    assert_eq!(ty_text_with(&fixture, &hir, chain[0].method.ret_ty), "*i32");
    assert!(chain[0].instance.is_some());

    let place = results.place(expr).expect("the dereference is a place");
    assert_eq!(
        place.projections,
        [PlaceProjection::ProtocolDeref { expr, step: 0 }]
    );
    assert_eq!(place.deref, Some(RefKind::Shared));
    assert_eq!(ty_text_with(&fixture, &hir, place.ty), "i32");
}

#[test]
fn a_mutable_dereference_uses_deref_mut_and_requires_a_mutable_binding() {
    let source = format!(
        "{WRAPPER_MUT} func main() -> i32 {{ \
             let mut value = Wrapper {{ value: 41 }}; \
             *value = *value + 1; \
             *value \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let expr = tail(&hir, body);
    let chain = results
        .deref_chain(expr)
        .expect("the read uses the protocol");
    assert_eq!(
        chain[0].method.receiver_adjust,
        ReceiverAdjust::SharedBorrow
    );
    assert_eq!(
        results.place(expr).expect("the read is a place").deref,
        Some(RefKind::Shared)
    );

    let (fixture, _, _) = check_errors(&format!(
        "{WRAPPER_MUT} func main() {{ let value = Wrapper {{ value: 1 }}; *value = 2; }}"
    ));
    fixture.expect("E3017", "not declared as mutable");
}

#[test]
fn an_exclusive_dereference_records_the_exclusive_adjustment() {
    let source = format!(
        "{WRAPPER_MUT} func main() {{ \
             let mut value = Wrapper {{ value: 1 }}; \
             *value = 2; \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let mut found = None;
    for statement in &hir.block(body.root).statements {
        if let seal_hir::StmtKind::Expr(expr) = hir.stmt(*statement).kind
            && let seal_hir::ExprKind::Assign { target, .. } = hir.expr(expr).kind
        {
            found = Some(target);
        }
    }
    let target = found.expect("the write target is a dereference");
    let chain = results
        .deref_chain(target)
        .expect("the write uses the protocol");
    assert_eq!(
        chain[0].method.receiver_adjust,
        ReceiverAdjust::ExclusiveBorrow
    );
    assert_eq!(
        results.place(target).expect("the write is a place").deref,
        Some(RefKind::Exclusive)
    );
}

#[test]
fn a_shared_only_type_cannot_be_written_through() {
    let source =
        format!("{WRAPPER} func main() {{ let mut value = Wrapper {{ value: 1 }}; *value = 2; }}");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3133", "does not implement `DerefMut`");
}

#[test]
fn reading_a_non_copy_target_is_e3134() {
    let source = "\
        struct Payload { value: i32 } \
        struct Wrapper { value: Payload } \
        impl Deref for Wrapper { \
            type Target = Payload; \
            func deref(self: *Wrapper) -> *Payload { &(*self).value } \
        } \
        func main() -> Payload { let value = Wrapper { value: Payload { value: 1 } }; *value }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3134", "cannot move a value of type `Payload`");
}

#[test]
fn a_type_without_deref_is_e3012() {
    let source = "\
        struct Plain { value: i32 } \
        func main() -> i32 { let value = Plain { value: 1 }; *value }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3012", "cannot dereference a value of type `Plain`");
}

#[test]
fn a_custom_dereference_is_rejected_in_a_constant_initializer() {
    let source = format!("{WRAPPER} const VALUE: i32 = *Wrapper {{ value: 1 }};");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E4017", "cannot use a custom protocol");
}

#[test]
fn a_custom_dereference_is_rejected_in_a_const_function() {
    let source = format!("{WRAPPER} const func read(value: Wrapper) -> i32 {{ *value }}");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E4021", "cannot use a custom protocol");
}

#[test]
fn plain_reference_and_raw_dereferences_record_no_protocol_chain() {
    let source = "\
        func main() -> i32 { \
            let value = 42; \
            let reference: *i32 = &value; \
            let raw: *raw i32 = reference as *raw i32; \
            *reference + unsafe { *raw } \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let expr = tail(&hir, body);
    assert!(results.deref_chain(expr).is_none());
}
