//! The explicit `*` operator through the `Deref` protocols.

use seal_ty::RefKind;

use crate::{DerefStep, MethodKind, PlaceProjection, ReceiverAdjust};

use super::support::{
    check_clean, check_errors, expr_ty, function, statements, tail, ty_text_with,
};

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

const CONTENT: &str = "\
struct Content { value: i32 } \
impl Content { \
    func read(self: *Content) -> i32 { (*self).value } \
    func bump(self: *mut Content) { (*self).value += 1; } \
    func consume(self: Content) -> i32 { self.value } \
}";

const WRAPPER_CONTENT: &str = "\
struct Wrapper { content: Content } \
impl Deref for Wrapper { \
    type Target = Content; \
    func deref(self: *Wrapper) -> *Content { &(*self).content } \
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

#[test]
fn autoderef_resolves_an_inherent_method_on_the_target() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 42 }} }}; \
             wrapper.read() \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let call = tail(&hir, body);
    let resolved = results.method(call).expect("read is resolved");
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::SharedBorrow);
    assert_eq!(resolved.receiver_derefs, 0);
    assert_eq!(
        ty_text_with(&fixture, &hir, resolved.receiver_ty),
        "Content"
    );
    let [DerefStep::Protocol(step)] = resolved.receiver_chain.as_slice() else {
        panic!("read needs exactly one Deref step");
    };
    assert_eq!(step.method.receiver_adjust, ReceiverAdjust::SharedBorrow);
    assert_eq!(
        ty_text_with(&fixture, &hir, step.method.receiver_ty),
        "Wrapper"
    );
    assert_eq!(ty_text_with(&fixture, &hir, step.method.ret_ty), "*Content");
}

#[test]
fn autoderef_prefers_a_method_on_the_original_receiver() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} \
         impl Wrapper {{ func read(self: *Wrapper) -> i32 {{ 7 }} }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 42 }} }}; \
             wrapper.read() \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(tail(&hir, body)).expect("read is resolved");
    assert!(resolved.receiver_chain.is_empty());
    assert_eq!(
        ty_text_with(&fixture, &hir, resolved.receiver_ty),
        "Wrapper"
    );
}

#[test]
fn autoderef_uses_deref_mut_for_an_exclusive_target_method() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() -> i32 {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 41 }} }}; \
             wrapper.bump(); \
             wrapper.read() \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let bump = statements(&hir, body)[1];
    let bump = super::support::expr_statement(&hir, bump);
    let resolved = results.method(bump).expect("bump is resolved");
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::ExclusiveBorrow);
    let [DerefStep::Protocol(step)] = resolved.receiver_chain.as_slice() else {
        panic!("bump needs exactly one DerefMut step");
    };
    assert_eq!(step.method.receiver_adjust, ReceiverAdjust::ExclusiveBorrow);
    assert_eq!(
        ty_text_with(&fixture, &hir, step.method.ret_ty),
        "*mut Content"
    );
}

#[test]
fn autoderef_walks_several_protocol_steps_in_order() {
    let source = format!(
        "{CONTENT} {MIDDLE_CONTENT} {OUTER_MIDDLE} func main() -> i32 {{ \
             let outer = Outer {{ middle: Middle {{ content: Content {{ value: 42 }} }} }}; \
             outer.read() \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(tail(&hir, body)).expect("read is resolved");
    assert_eq!(resolved.receiver_chain.len(), 2);
    let [DerefStep::Protocol(first), DerefStep::Protocol(second)] =
        resolved.receiver_chain.as_slice()
    else {
        panic!("read walks two Deref steps");
    };
    assert_eq!(
        ty_text_with(&fixture, &hir, first.method.receiver_ty),
        "Outer"
    );
    assert_eq!(ty_text_with(&fixture, &hir, first.method.ret_ty), "*Middle");
    assert_eq!(
        ty_text_with(&fixture, &hir, second.method.receiver_ty),
        "Middle"
    );
    assert_eq!(
        ty_text_with(&fixture, &hir, second.method.ret_ty),
        "*Content"
    );
    assert_eq!(
        ty_text_with(&fixture, &hir, resolved.receiver_ty),
        "Content"
    );
}

#[test]
fn autoderef_dispatches_a_method_on_a_trait_object_target() {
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
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(tail(&hir, body)).expect("read is resolved");
    assert!(matches!(resolved.kind, MethodKind::Dynamic { .. }));
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::SharedBorrow);
    let [DerefStep::Protocol(step)] = resolved.receiver_chain.as_slice() else {
        panic!("the dynamic target is reached through one Deref step");
    };
    assert_eq!(
        ty_text_with(&fixture, &hir, step.method.receiver_ty),
        "Holder"
    );
    assert_eq!(
        ty_text_with(&fixture, &hir, step.method.ret_ty),
        "*dyn Show"
    );
}

#[test]
fn autoderef_uses_the_target_of_a_generic_deref_bound() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} \
         func call<T: Deref<Target = Content>>(value: *T) -> i32 {{ value.read() }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 42 }} }}; \
             call(&wrapper) \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "call");
    let resolved = results.method(tail(&hir, body)).expect("read is resolved");
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::SharedBorrow);
    assert_eq!(
        ty_text_with(&fixture, &hir, resolved.receiver_ty),
        "Content"
    );
    assert!(
        resolved
            .receiver_chain
            .iter()
            .any(|step| matches!(step, DerefStep::Protocol(_))),
        "the bound contributes a protocol step"
    );
}

#[test]
fn autoderef_finds_a_trait_method_on_the_target() {
    let source = "\
        trait Readable { func describe(self: *Self) -> i32; } \
        struct Item { value: i32 } \
        impl Readable for Item { \
            func describe(self: *Self) -> i32 { (*self).value } \
        } \
        struct Holder { item: Item } \
        impl Deref for Holder { \
            type Target = Item; \
            func deref(self: *Holder) -> *Item { &(*self).item } \
        } \
        func main() -> i32 { \
            let holder = Holder { item: Item { value: 42 } }; \
            holder.describe() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results
        .method(tail(&hir, body))
        .expect("describe is resolved");
    assert!(matches!(resolved.kind, MethodKind::Trait { .. }));
    assert_eq!(resolved.receiver_chain.len(), 1);
}

#[test]
fn autoderef_shadowing_continues_at_each_target_layer() {
    let source = format!(
        "{CONTENT} {MIDDLE_CONTENT} {OUTER_MIDDLE} \
         impl Middle {{ func read(self: *Middle) -> i32 {{ 7 }} }} \
         func main() -> i32 {{ \
             let outer = Outer {{ middle: Middle {{ content: Content {{ value: 42 }} }} }}; \
             outer.read() \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results.method(tail(&hir, body)).expect("read is resolved");
    assert_eq!(resolved.receiver_chain.len(), 1);
    assert_eq!(ty_text_with(&fixture, &hir, resolved.receiver_ty), "Middle");
}

#[test]
fn autoderef_allows_a_by_value_method_for_a_copy_target() {
    let source = "\
        struct CopyContent { value: i32 } \
        impl Copy for CopyContent {} \
        impl CopyContent { \
            func consume(self: CopyContent) -> i32 { self.value } \
        } \
        struct Holder { content: CopyContent } \
        impl Deref for Holder { \
            type Target = CopyContent; \
            func deref(self: *Holder) -> *CopyContent { &(*self).content } \
        } \
        func main() -> i32 { \
            let holder = Holder { content: CopyContent { value: 42 } }; \
            holder.consume() \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let resolved = results
        .method(tail(&hir, body))
        .expect("consume is resolved");
    assert_eq!(resolved.receiver_adjust, ReceiverAdjust::None);
    assert_eq!(resolved.receiver_chain.len(), 1);
}

#[test]
fn autoderef_is_rejected_in_a_const_function() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} const func read(value: Wrapper) -> i32 {{ value.read() }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E4021", "cannot use a custom protocol");
}

#[test]
fn autoderef_requires_a_bound_target_associated_type() {
    let source = "\
        struct Content { value: i32 } \
        impl Content { func read(self: *Content) -> i32 { (*self).value } } \
        func call<T: Deref>(value: *T) -> i32 { value.read() }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect(
        "E3129",
        "cannot resolve the associated type `Target` of `T`",
    );
}

#[test]
fn autoderef_requires_deref_mut_for_an_exclusive_target_method() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} func main() {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.bump(); \
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3133", "does not implement `DerefMut`");
}

#[test]
fn autoderef_requires_a_writable_wrapper_for_an_exclusive_target_method() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.bump(); \
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3029", "needs to modify its receiver");
}

#[test]
fn autoderef_rejects_moving_a_non_copy_target() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.consume() \
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3134", "cannot move a value of type `Content`");
}

#[test]
fn autoderef_reports_a_cycle() {
    let source = "\
        struct Loop { value: i32 } \
        impl Deref for Loop { \
            type Target = Loop; \
            func deref(self: *Loop) -> *Loop { self } \
        } \
        func main() { let value = Loop { value: 1 }; value.missing(); }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3132", "does not terminate");
}

#[test]
fn autoderef_reports_the_sixteen_step_limit() {
    let mut declarations = String::new();
    for index in 0..16 {
        declarations.push_str(&format!(
            "struct W{index} {{ next: W{next} }} \
             impl Deref for W{index} {{ \
                 type Target = W{next}; \
                 func deref(self: *W{index}) -> *W{next} {{ &(*self).next }} \
             }}",
            next = index + 1
        ));
    }
    declarations.push_str("struct W16 { value: i32 }");
    let mut value = "W16 { value: 1 }".to_owned();
    for index in (0..16).rev() {
        value = format!("W{index} {{ next: {value} }}");
    }
    let source = format!("{declarations} func main() {{ let value = {value}; value.missing(); }}");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3132", "exceeds 16 steps");
}

#[test]
fn autoderef_is_rejected_in_a_constant_initializer() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} const VALUE: i32 = Wrapper {{ content: Content {{ value: 1 }} }}.read();"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E4017", "cannot use a custom protocol");
}
