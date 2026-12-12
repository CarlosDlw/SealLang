//! Lowering of custom `Deref` and `DerefMut` calls.
//!
//! Type checking records the protocol call. Lowering must emit exactly one
//! reference-producing call, store its result in a temporary, and continue from
//! the dereference of that temporary.

use crate::body::Body;
use crate::place::{Place, Projection};
use crate::rvalue::{CallTarget, Rvalue};

use super::support::{assignment, function, lower_clean};

const WRAPPER_MUT: &str = "\
struct Wrapper { value: i32 } \
impl Deref for Wrapper { \
    type Target = i32; \
    func deref(self: *Wrapper) -> *i32 { &(*self).value } \
} \
impl DerefMut for Wrapper { \
    func deref_mut(self: *mut Wrapper) -> *mut i32 { &mut (*self).value } \
}";

const CONTENT: &str = "\
struct Content { value: i32 } \
impl Content { \
    func read(self: *Content) -> i32 { (*self).value } \
    func bump(self: *mut Content) { (*self).value += 1; } \
}";

const WRAPPER_CONTENT_MUT: &str = "\
struct Wrapper { content: Content } \
impl Deref for Wrapper { \
    type Target = Content; \
    func deref(self: *Wrapper) -> *Content { &(*self).content } \
} \
impl DerefMut for Wrapper { \
    func deref_mut(self: *mut Wrapper) -> *mut Content { &mut (*self).content } \
}";

const MIDDLE_CONTENT: &str = "\
struct Middle { content: Content } \
impl Deref for Middle { \
    type Target = Content; \
    func deref(self: *Middle) -> *Content { &(*self).content } \
}";

const OUTER_MIDDLE: &str = "\
struct Outer { middle: Middle } \
impl Deref for Outer { \
    type Target = Middle; \
    func deref(self: *Outer) -> *Middle { &(*self).middle } \
}";

fn assignments(body: &Body) -> Vec<(&Place, &Rvalue)> {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .map(assignment)
        .collect()
}

fn is_call(
    fixture: &super::support::Fixture,
    hir: &seal_hir::Hir,
    rvalue: &Rvalue,
    name: &str,
) -> bool {
    let Rvalue::Call { target, .. } = rvalue else {
        return false;
    };
    let CallTarget::Direct { instance, .. } = target else {
        return false;
    };
    fixture.symbol(hir.definitions().name(instance.def)) == name
}

fn is_symbolic_call(
    fixture: &super::support::Fixture,
    hir: &seal_hir::Hir,
    rvalue: &Rvalue,
    name: &str,
) -> bool {
    let Rvalue::Call { target, .. } = rvalue else {
        return false;
    };
    let CallTarget::TraitMethod { instance, .. } = target else {
        return false;
    };
    fixture.symbol(hir.definitions().name(instance.def)) == name
}

#[test]
fn a_custom_dereference_read_calls_deref_once_and_reads_its_reference() {
    let source = format!(
        "{WRAPPER_MUT} func main() -> i32 {{ let value = Wrapper {{ value: 7 }}; *value }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    let (call_place, _) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
        .copied()
        .expect("the read calls Deref::deref");
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1,
        "the protocol call runs exactly once"
    );

    let (target, rvalue) = values
        .iter()
        .find(|(place, _)| place.expect_local() == Body::return_local())
        .expect("the return place is written");
    assert!(target.is_whole());
    let Rvalue::Use(crate::operand::Operand::Copy(place)) = rvalue else {
        panic!("the read copies the dereferenced place");
    };
    assert_eq!(place.expect_local(), call_place.expect_local());
    assert_eq!(place.projections(), [Projection::Deref]);
}

#[test]
fn a_custom_dereference_write_calls_deref_mut_and_writes_through_its_reference() {
    let source = format!(
        "{WRAPPER_MUT} func main() {{ let mut value = Wrapper {{ value: 1 }}; *value = 2; }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    let (call_place, _) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref_mut"))
        .copied()
        .expect("the write calls DerefMut::deref_mut");
    let deref = Place::with_projections(call_place.expect_local(), vec![Projection::Deref]);
    assert!(
        values.iter().any(|(place, rvalue)| {
            *place == &deref
                && matches!(
                    rvalue,
                    Rvalue::Use(crate::operand::Operand::Constant(
                        crate::operand::Constant::Int { value: 2, .. }
                    ))
                )
        }),
        "the assignment writes through the returned pointer"
    );
    assert!(
        values
            .iter()
            .all(|(_, rvalue)| !is_call(&fixture, &hir, rvalue, "deref")),
        "an exclusive write does not call Deref::deref"
    );
}

#[test]
fn autoderef_calls_deref_once_and_passes_its_pointee_to_the_method() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 7 }} }}; \
             wrapper.read() \
         }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1,
        "autoderef calls Deref::deref exactly once"
    );
    let (_, rvalue) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "read"))
        .copied()
        .expect("the target method is called");
    let Rvalue::Call { args, .. } = rvalue else {
        panic!("the target method is a call");
    };
    let crate::operand::Operand::Copy(receiver) = &args[0] else {
        panic!("the target method receives a reference");
    };
    let (call_place, _) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
        .copied()
        .expect("the deref call has a destination");
    assert!(
        values.iter().any(|(place, rvalue)| {
            place.expect_local() == receiver.expect_local()
                && matches!(
                    rvalue,
                    Rvalue::Ref { place, .. }
                        if place.expect_local() == call_place.expect_local() && place.is_deref()
                )
        }),
        "the target method receives a reference to the deref result"
    );
}

#[test]
fn autoderef_uses_deref_mut_for_an_exclusive_method_and_never_deref() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.bump(); \
         }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref_mut"))
            .count(),
        1,
        "autoderef calls DerefMut::deref_mut exactly once"
    );
    assert!(
        values
            .iter()
            .all(|(_, rvalue)| !is_call(&fixture, &hir, rvalue, "deref")),
        "an exclusive chain never calls Deref::deref"
    );
    assert!(
        values
            .iter()
            .any(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "bump")),
        "the target method is called"
    );
}

#[test]
fn autoderef_lowers_each_step_of_a_long_chain_once() {
    let source = format!(
        "{CONTENT} {MIDDLE_CONTENT} {OUTER_MIDDLE} func main() -> i32 {{ \
             let outer = Outer {{ middle: Middle {{ content: Content {{ value: 7 }} }} }}; \
             outer.read() \
         }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        2,
        "each protocol step runs exactly once"
    );
}

#[test]
fn autoderef_lowers_a_trait_object_target_with_one_protocol_call() {
    let source = "\
        trait Show { func read(self: *Self) -> i32; } \
        struct Content { value: i32 } \
        impl Show for Content { func read(self: *Self) -> i32 { (*self).value } } \
        struct Holder { value: *dyn Show } \
        impl Deref for Holder { \
            type Target = dyn Show; \
            func deref(self: *Holder) -> *dyn Show { (*self).value } \
        } \
        func main() -> i32 { \
            let content = Content { value: 42 }; \
            let view: *dyn Show = &content; \
            let holder = Holder { value: view }; \
            holder.read() \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1
    );
    assert!(
        values
            .iter()
            .any(|(_, rvalue)| matches!(rvalue, Rvalue::DynamicCall { .. })),
        "the target is called through its vtable"
    );
}

#[test]
fn autoderef_lowers_a_generic_deref_bound_chain() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} \
         func call<T: Deref<Target = Content>>(value: *T) -> i32 {{ value.read() }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 7 }} }}; \
             call(&wrapper) \
         }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "call");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_symbolic_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1
    );
    assert!(
        values
            .iter()
            .any(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "read")),
        "the target method is called"
    );
}

#[test]
fn autoderef_field_read_calls_deref_once_and_projects_the_field() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 7 }} }}; \
             wrapper.value \
         }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    let (call_place, _) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
        .copied()
        .expect("the field read calls Deref::deref");
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1,
        "the protocol call runs exactly once"
    );

    let (_, rvalue) = values
        .iter()
        .find(|(place, _)| place.expect_local() == Body::return_local())
        .expect("the return place is written");
    let Rvalue::Use(crate::operand::Operand::Copy(place)) = rvalue else {
        panic!("the read copies the projected field");
    };
    assert_eq!(place.expect_local(), call_place.expect_local());
    assert!(matches!(
        place.projections(),
        [Projection::Deref, Projection::Field(_)]
    ));
}

#[test]
fn autoderef_field_write_calls_deref_mut_and_writes_the_field() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.value = 2; \
         }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    let (call_place, _) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref_mut"))
        .copied()
        .expect("the field write calls DerefMut::deref_mut");
    assert!(
        values
            .iter()
            .all(|(_, rvalue)| !is_call(&fixture, &hir, rvalue, "deref")),
        "an exclusive field write does not call Deref::deref"
    );
    assert!(
        values.iter().any(|(place, rvalue)| {
            place.expect_local() == call_place.expect_local()
                && matches!(
                    place.projections(),
                    [Projection::Deref, Projection::Field(_)]
                )
                && matches!(
                    rvalue,
                    Rvalue::Use(crate::operand::Operand::Constant(
                        crate::operand::Constant::Int { value: 2, .. }
                    ))
                )
        }),
        "the assignment writes the field through the returned reference"
    );
}

#[test]
fn autoderef_tuple_field_read_projects_the_element() {
    let source = "\
        struct PairHolder { pair: (i32, i32) } \
        impl Deref for PairHolder { \
            type Target = (i32, i32); \
            func deref(self: *PairHolder) -> *(i32, i32) { &(*self).pair } \
        } \
        func main() -> i32 { \
            let holder = PairHolder { pair: (7, 1) }; \
            holder.0 \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    let (call_place, _) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
        .copied()
        .expect("the tuple read calls Deref::deref");
    let (_, rvalue) = values
        .iter()
        .find(|(place, _)| place.expect_local() == Body::return_local())
        .expect("the return place is written");
    let Rvalue::Use(crate::operand::Operand::Copy(place)) = rvalue else {
        panic!("the read copies the projected element");
    };
    assert_eq!(place.expect_local(), call_place.expect_local());
    assert!(matches!(
        place.projections(),
        [Projection::Deref, Projection::TupleField(0)]
    ));
}

#[test]
fn plain_reference_and_raw_dereferences_emit_no_protocol_call() {
    let source = "\
        func main() -> i32 { \
            let value = 42; \
            let reference: *i32 = &value; \
            let raw: *raw i32 = reference as *raw i32; \
            *reference + unsafe { *raw } \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert!(
        values.iter().all(|(_, rvalue)| {
            !matches!(rvalue, Rvalue::Call { .. })
                || (!is_call(&fixture, &hir, rvalue, "deref")
                    && !is_call(&fixture, &hir, rvalue, "deref_mut"))
        }),
        "built-in dereferences must not lower to protocol calls"
    );
}

const COERCIBLE_WRAPPER: &str = "\
struct Wrapper { value: i32 } \
impl Deref for Wrapper { \
    type Target = i32; \
    func deref(self: *Wrapper) -> *i32 { &(*self).value } \
}";

#[test]
fn an_argument_deref_coercion_calls_deref_once() {
    let source = format!(
        "{COERCIBLE_WRAPPER} func take(value: *i32) -> i32 {{ *value }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ value: 42 }}; \
             let reference: *Wrapper = &wrapper; \
             take(reference) \
         }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1,
        "the coercion calls Deref::deref exactly once"
    );
    let (_, rvalue) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "take"))
        .copied()
        .expect("the callee receives the coerced reference");
    let Rvalue::Call { args, .. } = rvalue else {
        panic!("the callee is a call");
    };
    let crate::operand::Operand::Copy(argument) = &args[0] else {
        panic!("the coerced argument is a reference copy");
    };
    let expected = hir
        .ty_ctxt()
        .ref_ty_with(seal_ty::RefKind::Shared, i32_type(&hir));
    assert_eq!(body.local(argument.expect_local()).ty, expected);
}

#[test]
fn a_deref_coercion_chain_calls_each_step_once() {
    let source = "\
        struct Inner { value: i32 } \
        impl Deref for Inner { \
            type Target = i32; \
            func deref(self: *Inner) -> *i32 { &(*self).value } \
        } \
        struct Middle { inner: Inner } \
        impl Deref for Middle { \
            type Target = Inner; \
            func deref(self: *Middle) -> *Inner { &(*self).inner } \
        } \
        struct Outer { middle: Middle } \
        impl Deref for Outer { \
            type Target = Middle; \
            func deref(self: *Outer) -> *Middle { &(*self).middle } \
        } \
        func take(value: *i32) -> i32 { *value } \
        func main() -> i32 { \
            let outer = Outer { middle: Middle { inner: Inner { value: 42 } } }; \
            let reference: *Outer = &outer; \
            take(reference) \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        3,
        "each protocol step runs exactly once"
    );
}

#[test]
fn a_trait_object_deref_coercion_emits_the_unsize_once() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; } \
        struct Circle { radius: i32 } \
        impl Shape for Circle { func area(self: *Self) -> i32 { (*self).radius } } \
        struct Holder { circle: Circle } \
        impl Deref for Holder { \
            type Target = Circle; \
            func deref(self: *Holder) -> *Circle { &(*self).circle } \
        } \
        func take(shape: *dyn Shape) -> i32 { shape.area() } \
        func main() -> i32 { \
            let holder = Holder { circle: Circle { radius: 42 } }; \
            let reference: *Holder = &holder; \
            take(reference) \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1
    );
    let unsizes: Vec<_> = values
        .iter()
        .filter_map(|(_, rvalue)| match rvalue {
            Rvalue::MakeTraitObject {
                source_ty,
                target_ty,
                ..
            } => Some((*source_ty, *target_ty)),
            _ => None,
        })
        .collect();
    assert_eq!(unsizes.len(), 1, "the final unsize runs exactly once");
    let (source_ty, target_ty) = unsizes[0];
    assert!(matches!(
        hir.ty_ctxt().kind(source_ty),
        seal_ty::TyKind::Ref { pointee, .. }
            if matches!(hir.ty_ctxt().kind(pointee), seal_ty::TyKind::Adt { .. })
    ));
    assert!(matches!(
        hir.ty_ctxt().kind(target_ty),
        seal_ty::TyKind::Ref { pointee, .. }
            if matches!(hir.ty_ctxt().kind(pointee), seal_ty::TyKind::Dyn { .. })
    ));
}

#[test]
fn a_region_annotated_deref_still_unsizes_to_a_trait_object() {
    // The protocol call returns `*'a Circle`, whose region the caller's place
    // does not carry. Region identity is not type identity, so validation must
    // compare the two by shape or the coercion looks like a type mismatch.
    let source = "\
        trait Shape { func area(self: *Self) -> i32; } \
        struct Circle { radius: i32 } \
        impl Shape for Circle { func area(self: *Self) -> i32 { (*self).radius } } \
        struct Holder { circle: Circle } \
        impl<'a> Deref<'a> for Holder { \
            type Target = Circle; \
            func deref(self: *'a Holder) -> *'a Circle { &(*self).circle } \
        } \
        func take(shape: *dyn Shape) -> i32 { shape.area() } \
        func main() -> i32 { \
            let holder = Holder { circle: Circle { radius: 42 } }; \
            let reference: *Holder = &holder; \
            take(reference) \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1,
        "the protocol step runs exactly once"
    );
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| matches!(rvalue, Rvalue::MakeTraitObject { .. }))
            .count(),
        1,
        "the final unsize runs exactly once"
    );
}

#[test]
fn a_plain_reference_deref_coercion_emits_no_call() {
    let source = "\
        func take(value: *i32) -> i32 { *value } \
        func main() -> i32 { \
            let value = 42; \
            let reference: *i32 = &value; \
            let double: **i32 = &reference; \
            take(double) \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert!(
        values
            .iter()
            .all(|(_, rvalue)| !is_call(&fixture, &hir, rvalue, "deref")),
        "a plain reference peel needs no protocol call"
    );
    let (_, rvalue) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "take"))
        .copied()
        .expect("the callee receives the peeled reference");
    let Rvalue::Call { args, .. } = rvalue else {
        panic!("the callee is a call");
    };
    let crate::operand::Operand::Copy(argument) = &args[0] else {
        panic!("the peeled argument is a reference copy");
    };
    let expected = hir
        .ty_ctxt()
        .ref_ty_with(seal_ty::RefKind::Shared, i32_type(&hir));
    assert_eq!(body.local(argument.expect_local()).ty, expected);
    assert!(
        values.iter().any(|(_, rvalue)| {
            matches!(
                rvalue,
                Rvalue::Use(crate::operand::Operand::Copy(place)) if place.is_deref()
            )
        }),
        "the coercion copies the inner reference value"
    );
}

fn i32_type(hir: &seal_hir::Hir) -> seal_ty::TyId {
    hir.ty_ctxt()
        .lookup(seal_ty::TyKind::Int(seal_ty::IntTy::I32))
        .expect("i32 is interned")
}

#[test]
fn a_custom_dst_deref_coercion_emits_the_unsize_once() {
    let source = "\
        struct SliceBox<T: ?Sized> { head: i32, tail: T } \
        struct Holder { inner: SliceBox<[i32; 3]> } \
        impl Deref for Holder { \
            type Target = SliceBox<[i32; 3]>; \
            func deref(self: *Holder) -> *SliceBox<[i32; 3]> { &(*self).inner } \
        } \
        func take(value: *SliceBox<[i32]>) -> i32 { (*value).head } \
        func main() -> i32 { \
            let holder = Holder { inner: SliceBox { head: 42, tail: [1, 2, 3] } }; \
            let reference: *Holder = &holder; \
            take(reference) \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1
    );
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| matches!(rvalue, Rvalue::MakeUnsized { .. }))
            .count(),
        1,
        "the final structural unsize runs exactly once"
    );
}
