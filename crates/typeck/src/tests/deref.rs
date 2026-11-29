//! The `Deref` protocols in `*` expressions, autoderef, and coercion sites.

use seal_ty::RefKind;

use crate::{Coercion, DerefStep, MethodKind, PlaceProjection, ReceiverAdjust};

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

const SHAPE: &str = "\
trait Shape { func area(self: *Self) -> i32; } \
struct Circle { radius: i32 } \
impl Shape for Circle { \
    func area(self: *Self) -> i32 { (*self).radius } \
}";

const HOLDER_SHAPE: &str = "\
struct Holder { circle: Circle } \
impl Deref for Holder { \
    type Target = Circle; \
    func deref(self: *Holder) -> *Circle { &(*self).circle } \
}";

const SLICE_BOX: &str = "\
struct SliceBox<T: ?Sized> { head: i32, tail: T } \
struct SliceHolder { inner: SliceBox<[i32; 3]> } \
impl Deref for SliceHolder { \
    type Target = SliceBox<[i32; 3]>; \
    func deref(self: *SliceHolder) -> *SliceBox<[i32; 3]> { &(*self).inner } \
}";

#[test]
fn a_shared_dereference_records_one_protocol_call_and_place() {
    let source =
        format!("{WRAPPER} func main() -> i32 {{ let value = Wrapper {{ value: 42 }}; *value }}");
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let expr = tail(body);
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, expr)),
        "i32"
    );
    let chain = results
        .deref_chain(body, expr)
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

    let place = results
        .place(body, expr)
        .expect("the dereference is a place");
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
    let expr = tail(body);
    let chain = results
        .deref_chain(body, expr)
        .expect("the read uses the protocol");
    assert_eq!(
        chain[0].method.receiver_adjust,
        ReceiverAdjust::SharedBorrow
    );
    assert_eq!(
        results
            .place(body, expr)
            .expect("the read is a place")
            .deref,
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
    for statement in &body.block(body.root).statements {
        if let seal_hir::StmtKind::Expr(expr) = body.stmt(*statement).kind
            && let seal_hir::ExprKind::Assign { target, .. } = body.expr(expr).kind
        {
            found = Some(target);
        }
    }
    let target = found.expect("the write target is a dereference");
    let chain = results
        .deref_chain(body, target)
        .expect("the write uses the protocol");
    assert_eq!(
        chain[0].method.receiver_adjust,
        ReceiverAdjust::ExclusiveBorrow
    );
    assert_eq!(
        results
            .place(body, target)
            .expect("the write is a place")
            .deref,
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
    let expr = tail(body);
    assert!(results.deref_chain(body, expr).is_none());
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
    let call = tail(body);
    let resolved = results.method(body, call).expect("read is resolved");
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
    let resolved = results.method(body, tail(body)).expect("read is resolved");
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
    let bump = statements(body)[1];
    let bump = super::support::expr_statement(body, bump);
    let resolved = results.method(body, bump).expect("bump is resolved");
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
    let resolved = results.method(body, tail(body)).expect("read is resolved");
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
    let resolved = results.method(body, tail(body)).expect("read is resolved");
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
    let resolved = results.method(body, tail(body)).expect("read is resolved");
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
        .method(body, tail(body))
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
    let resolved = results.method(body, tail(body)).expect("read is resolved");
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
        .method(body, tail(body))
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

/// Returns the target of the first assignment in `body`.
fn first_write_target(body: &seal_hir::Body) -> seal_hir::HirExprId {
    for statement in &body.block(body.root).statements {
        if let seal_hir::StmtKind::Expr(expr) = body.stmt(*statement).kind
            && let seal_hir::ExprKind::Assign { target, .. } = body.expr(expr).kind
        {
            return target;
        }
    }
    panic!("the body writes through a field");
}

#[test]
fn autoderef_reads_a_field_on_the_target() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 42 }} }}; \
             wrapper.value \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let field = tail(body);
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, field)),
        "i32"
    );
    let place = results.place(body, field).expect("the field is a place");
    assert!(matches!(
        place.projections.as_slice(),
        [PlaceProjection::ProtocolDeref { expr, step: 0 }, PlaceProjection::Field(_)]
            if *expr == field
    ));
    assert_eq!(place.deref, Some(RefKind::Shared));
    let chain = results
        .deref_chain(body, field)
        .expect("the field records its chain");
    assert_eq!(chain.len(), 1);
    assert_eq!(
        chain[0].method.receiver_adjust,
        ReceiverAdjust::SharedBorrow
    );
}

#[test]
fn autoderef_prefers_a_field_on_the_base_type() {
    let source = format!(
        "struct Wrapper {{ value: i32, content: Content }} \
         {CONTENT} \
         impl Deref for Wrapper {{ \
             type Target = Content; \
             func deref(self: *Wrapper) -> *Content {{ &(*self).content }} \
         }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ value: 42, content: Content {{ value: 7 }} }}; \
             wrapper.value \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let field = tail(body);
    assert!(results.deref_chain(body, field).is_none());
    let place = results.place(body, field).expect("the field is a place");
    assert!(matches!(
        place.projections.as_slice(),
        [PlaceProjection::Field(_)]
    ));
}

#[test]
fn autoderef_walks_several_steps_for_a_field() {
    let source = "\
        struct Content { value: i32 } \
        struct Middle { content: Content } \
        impl Deref for Middle { \
            type Target = Content; \
            func deref(self: *Middle) -> *Content { &(*self).content } \
        } \
        struct Outer { middle: Middle } \
        impl Deref for Outer { \
            type Target = Middle; \
            func deref(self: *Outer) -> *Middle { &(*self).middle } \
        } \
        func main() -> i32 { \
            let outer = Outer { middle: Middle { content: Content { value: 42 } } }; \
            outer.value \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let field = tail(body);
    let place = results.place(body, field).expect("the field is a place");
    assert!(matches!(
        place.projections.as_slice(),
        [
            PlaceProjection::ProtocolDeref { expr: first, step: 0 },
            PlaceProjection::ProtocolDeref { expr: second, step: 1 },
            PlaceProjection::Field(_),
        ] if *first == field && *second == field
    ));
    assert_eq!(
        results.deref_chain(body, field).map(|chain| chain.len()),
        Some(2)
    );
}

#[test]
fn autoderef_writes_a_field_with_deref_mut() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.value = 2; \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let target = first_write_target(body);
    let place = results.place(body, target).expect("the write is a place");
    assert!(matches!(
        place.projections.as_slice(),
        [PlaceProjection::ProtocolDeref { expr, step: 0 }, PlaceProjection::Field(_)]
            if *expr == target
    ));
    assert_eq!(place.deref, Some(RefKind::Exclusive));
    let chain = results
        .deref_chain(body, target)
        .expect("the write records a chain");
    assert_eq!(
        chain[0].method.receiver_adjust,
        ReceiverAdjust::ExclusiveBorrow
    );
}

#[test]
fn a_field_write_needs_a_mutable_binding() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT_MUT} func main() {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.value = 2; \
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3017", "not declared as mutable");
}

#[test]
fn a_shared_only_field_write_reports_e3133() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} func main() {{ \
             let mut wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.value = 2; \
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3133", "does not implement `DerefMut`");
}

#[test]
fn reading_a_non_copy_field_through_deref_is_e3134() {
    let source = "\
        struct Leaf { value: i32 } \
        struct Payload { leaf: Leaf } \
        struct Wrapper { payload: Payload } \
        impl Deref for Wrapper { \
            type Target = Payload; \
            func deref(self: *Wrapper) -> *Payload { &(*self).payload } \
        } \
        func main() -> Leaf { \
            let wrapper = Wrapper { payload: Payload { leaf: Leaf { value: 1 } } }; \
            wrapper.leaf \
        }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3134", "cannot move a value of type `Leaf`");
}

#[test]
fn a_field_through_a_reference_records_a_reference_step() {
    let source = "\
        struct Point { x: i32 } \
        func main() -> i32 { \
            let point = Point { x: 42 }; \
            let reference: *Point = &point; \
            reference.x \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let field = tail(body);
    let place = results.place(body, field).expect("the field is a place");
    assert!(matches!(
        place.projections.as_slice(),
        [PlaceProjection::Deref, PlaceProjection::Field(_)]
    ));
    assert_eq!(place.deref, Some(RefKind::Shared));
    assert!(results.deref_chain(body, field).is_none());
}

#[test]
fn raw_pointer_field_access_stays_e3015() {
    let source = "\
        struct Point { x: i32 } \
        func main() -> i32 { \
            let mut point = Point { x: 1 }; \
            let raw: *raw mut Point = &mut point as *raw mut Point; \
            unsafe { raw.x } \
        }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3015", "has no fields");
}

#[test]
fn a_missing_field_names_the_innermost_target() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} func main() -> i32 {{ \
             let wrapper = Wrapper {{ content: Content {{ value: 1 }} }}; \
             wrapper.missing \
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E2007", "the type `Content` has no field `missing`");
}

#[test]
fn a_field_cycle_reports_e3132() {
    let source = "\
        struct Loop { value: i32 } \
        impl Deref for Loop { \
            type Target = Loop; \
            func deref(self: *Loop) -> *Loop { self } \
        } \
        func main() -> i32 { let value = Loop { value: 1 }; value.missing }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3132", "does not terminate");
}

#[test]
fn a_field_chain_reports_the_sixteen_step_limit() {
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
    let source = format!("{declarations} func main() {{ let value = {value}; value.missing; }}");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3132", "exceeds 16 steps");
}

#[test]
fn field_autoderef_is_rejected_in_a_const_function() {
    let source = format!(
        "{CONTENT} {WRAPPER_CONTENT} const func read(value: Wrapper) -> i32 {{ value.value }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E4021", "cannot use a custom protocol");
}

#[test]
fn autoderef_reads_a_tuple_element_on_the_target() {
    let source = "\
        struct PairHolder { pair: (i32, i32) } \
        impl Deref for PairHolder { \
            type Target = (i32, i32); \
            func deref(self: *PairHolder) -> *(i32, i32) { &(*self).pair } \
        } \
        impl DerefMut for PairHolder { \
            func deref_mut(self: *mut PairHolder) -> *mut (i32, i32) { &mut (*self).pair } \
        } \
        func main() -> i32 { \
            let mut holder = PairHolder { pair: (41, 1) }; \
            holder.0 += 1; \
            holder.0 + holder.1 \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let target = first_write_target(body);
    let place = results.place(body, target).expect("the write is a place");
    assert!(matches!(
        place.projections.as_slice(),
        [PlaceProjection::ProtocolDeref { expr, step: 0 }, PlaceProjection::TupleField(0)]
            if *expr == target
    ));
    assert_eq!(place.deref, Some(RefKind::Exclusive));
}

#[test]
fn patterns_do_not_follow_deref() {
    let source = "\
        struct Point { x: i32 } \
        struct Wrapper { point: Point } \
        impl Deref for Wrapper { \
            type Target = Point; \
            func deref(self: *Wrapper) -> *Point { &(*self).point } \
        } \
        func main(wrapper: Wrapper) -> i32 { \
            match wrapper { Point { x } => x, } \
        }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn a_union_field_through_deref_keeps_the_active_field_rule() {
    let source = "\
        union Word { integer: i32, float: f32 } \
        struct Holder { word: Word } \
        impl Deref for Holder { \
            type Target = Word; \
            func deref(self: *Holder) -> *Word { &(*self).word } \
        } \
        func main() -> i32 { \
            let holder = Holder { word: Word { integer: 1 } }; \
            holder.float \
        }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3110", "not the proven active union field");
}

#[test]
fn a_union_write_through_deref_clears_the_active_field_proof() {
    let source = "\
        union Word { integer: i32, float: f32 } \
        struct Holder { word: Word } \
        impl Deref for Holder { \
            type Target = Word; \
            func deref(self: *Holder) -> *Word { &(*self).word } \
        } \
        impl DerefMut for Holder { \
            func deref_mut(self: *mut Holder) -> *mut Word { &mut (*self).word } \
        } \
        func main() -> i32 { \
            let mut holder = Holder { word: Word { integer: 1 } }; \
            unsafe { holder.float = 2.0; } \
            holder.integer \
        }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3110", "not the proven active union field");
}

/// Returns the first argument of the call in a function's tail position.
fn call_argument(body: &seal_hir::Body) -> seal_hir::HirExprId {
    match body.expr(tail(body)).kind {
        seal_hir::ExprKind::Call { ref args, .. } => args[0],
        ref other => panic!("the tail is a call, got {other:?}"),
    }
}

#[test]
fn an_argument_coerces_through_one_deref_step() {
    let source = format!(
        "{WRAPPER} func take(value: *i32) -> i32 {{ *value }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ value: 42 }}; \
             let reference: *Wrapper = &wrapper; \
             take(reference) \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let argument = call_argument(body);
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, argument)),
        "*i32"
    );
    let coercion = results
        .deref_coercion(body, argument)
        .expect("the argument coerces through Deref");
    assert_eq!(ty_text_with(&fixture, &hir, coercion.source), "*Wrapper");
    assert_eq!(ty_text_with(&fixture, &hir, coercion.intermediate), "*i32");
    assert_eq!(ty_text_with(&fixture, &hir, coercion.target), "*i32");
    assert_eq!(coercion.steps.len(), 1);
    assert!(matches!(
        coercion.steps[0],
        DerefStep::Protocol(ref call)
            if call.method.receiver_adjust == ReceiverAdjust::SharedBorrow
    ));
    assert!(coercion.unsize.is_none());
}

#[test]
fn an_exclusive_argument_coerces_through_deref_mut() {
    let source = format!(
        "{WRAPPER_MUT} func take(value: *mut i32) -> i32 {{ *value }} \
         func main() -> i32 {{ \
             let mut wrapper = Wrapper {{ value: 42 }}; \
             let reference: *mut Wrapper = &mut wrapper; \
             take(reference) \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let argument = call_argument(body);
    let coercion = results
        .deref_coercion(body, argument)
        .expect("the argument coerces through DerefMut");
    assert!(matches!(
        coercion.steps.as_slice(),
        [DerefStep::Protocol(call)]
            if call.method.receiver_adjust == ReceiverAdjust::ExclusiveBorrow
    ));
    assert_eq!(
        ty_text_with(&fixture, &hir, coercion.intermediate),
        "*mut i32"
    );
}

#[test]
fn a_coercion_chain_records_every_step() {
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
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let coercion = results
        .deref_coercion(body, call_argument(body))
        .expect("the chain coerces");
    assert_eq!(coercion.steps.len(), 3);
    assert!(
        coercion
            .steps
            .iter()
            .all(|step| matches!(step, DerefStep::Protocol(_)))
    );
    assert_eq!(ty_text_with(&fixture, &hir, coercion.intermediate), "*i32");
}

#[test]
fn a_coercion_composes_with_trait_object_unsizing() {
    let source = format!(
        "{SHAPE} {HOLDER_SHAPE} \
         func take(shape: *dyn Shape) -> i32 {{ shape.area() }} \
         func main() -> i32 {{ \
             let holder = Holder {{ circle: Circle {{ radius: 42 }} }}; \
             let reference: *Holder = &holder; \
             take(reference) \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let argument = call_argument(body);
    let coercion = results
        .deref_coercion(body, argument)
        .expect("the chain ends in a trait object");
    assert_eq!(coercion.steps.len(), 1);
    let Some(Coercion::TraitObject { source, target }) = coercion.unsize else {
        panic!("the final step is a trait-object unsize");
    };
    assert_eq!(ty_text_with(&fixture, &hir, source), "*Circle");
    assert_eq!(ty_text_with(&fixture, &hir, target), "*dyn Shape");
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, argument)),
        "*dyn Shape"
    );
}

#[test]
fn a_coercion_composes_with_a_custom_dst() {
    let source = format!(
        "{SLICE_BOX} \
         func take(value: *SliceBox<[i32]>) -> i32 {{ (*value).head }} \
         func main() -> i32 {{ \
             let holder = SliceHolder {{ inner: SliceBox {{ head: 42, tail: [1, 2, 3] }} }}; \
             let reference: *SliceHolder = &holder; \
             take(reference) \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let coercion = results
        .deref_coercion(body, call_argument(body))
        .expect("the chain ends in a custom DST");
    assert_eq!(coercion.steps.len(), 1);
    assert!(matches!(coercion.unsize, Some(Coercion::Unsized { .. })));
}

#[test]
fn an_owned_value_does_not_coerce() {
    let source = format!(
        "{WRAPPER} func take(value: *i32) -> i32 {{ *value }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ value: 42 }}; \
             take(wrapper) \
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn a_shared_source_does_not_coerce_to_an_exclusive_target() {
    let source = format!(
        "{WRAPPER_MUT} func take(value: *mut i32) -> i32 {{ *value }} \
         func main() -> i32 {{ \
             let wrapper = Wrapper {{ value: 42 }}; \
             let reference: *Wrapper = &wrapper; \
             take(reference) \
         }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn a_chain_that_stops_on_another_type_is_e3001() {
    let source = format!("{WRAPPER} func convert(value: *Wrapper) -> *u8 {{ value }}");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3001", "mismatched types");
}

#[test]
fn a_plain_reference_layer_coerces_without_a_protocol_call() {
    let source = "\
        func take(value: *i32) -> i32 { *value } \
        func main() -> i32 { \
            let value = 42; \
            let reference: *i32 = &value; \
            let double: **i32 = &reference; \
            take(double) \
        }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "main");
    let coercion = results
        .deref_coercion(body, call_argument(body))
        .expect("a plain reference layer coerces");
    assert_eq!(
        coercion.steps,
        [DerefStep::Ref {
            kind: RefKind::Shared
        }]
    );
}

#[test]
fn a_direct_object_implementor_wins_over_its_deref_target() {
    let source = format!(
        "{SHAPE} {HOLDER_SHAPE} \
         impl Shape for Holder {{ \
             func area(self: *Self) -> i32 {{ 7 }} \
         }} \
         func take(shape: *dyn Shape) -> i32 {{ shape.area() }} \
         func main() -> i32 {{ \
             let holder = Holder {{ circle: Circle {{ radius: 42 }} }}; \
             let reference: *Holder = &holder; \
             take(reference) \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let argument = call_argument(body);
    assert!(matches!(
        results.coercion(body, argument),
        Some(Coercion::TraitObject { .. })
    ));
    assert!(results.deref_coercion(body, argument).is_none());
}

#[test]
fn a_generic_bound_target_coerces() {
    let source = "\
        func convert<T: Deref<Target = i32>>(value: *T) -> *i32 { value }";
    let (fixture, hir, results) = check_clean(source);
    let (_, body) = function(&fixture, &hir, "convert");
    let value = tail(body);
    let coercion = results
        .deref_coercion(body, value)
        .expect("the bound supplies the target");
    assert_eq!(coercion.steps.len(), 1);
}

#[test]
fn an_associated_type_target_normalizes_before_the_coercion() {
    let source = format!(
        "{WRAPPER} \
         trait HasValue {{ type Value; }} \
         struct Thing {{ tag: i32 }} \
         impl HasValue for Thing {{ type Value = i32; }} \
         func convert(value: *Wrapper) -> *<Thing as HasValue>::Value {{ value }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "convert");
    let coercion = results
        .deref_coercion(body, tail(body))
        .expect("the associated type normalizes to i32");
    assert_eq!(coercion.steps.len(), 1);
}

#[test]
fn a_cyclic_coercion_chain_is_e3132() {
    let source = "\
        struct Wrapper { value: i32 } \
        impl Deref for Wrapper { \
            type Target = Wrapper; \
            func deref(self: *Wrapper) -> *Wrapper { self } \
        } \
        func convert(value: *Wrapper) -> *i32 { value }";
    let (fixture, _, _) = check_errors(source);
    fixture.expect("E3132", "does not terminate while coercing");
}

#[test]
fn a_coercion_chain_over_the_limit_is_e3132() {
    let mut source = String::new();
    for index in 0..17 {
        let target = if index == 16 {
            "i32".to_owned()
        } else {
            format!("W{}", index + 1)
        };
        source.push_str(&format!(
            "struct W{index} {{ value: {target} }} \
             impl Deref for W{index} {{ \
                 type Target = {target}; \
                 func deref(self: *W{index}) -> *{target} {{ &(*self).value }} \
             }} "
        ));
    }
    source.push_str("func convert(value: *W0) -> *i32 { value }");
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E3132", "exceeds 16 steps while coercing");
}

#[test]
fn a_deref_coercion_is_rejected_in_a_constant_initializer() {
    let source = format!(
        "{WRAPPER} const func take(value: *i32) -> i32 {{ *value }} \
         static WRAPPER: Wrapper = Wrapper {{ value: 41 }}; \
         const VALUE: i32 = take(&WRAPPER);"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E4017", "cannot use a custom protocol");
}

#[test]
fn a_deref_coercion_is_rejected_in_a_const_function() {
    let source = format!(
        "{WRAPPER} const func take(value: *i32) -> i32 {{ *value }} \
         const func read(value: *Wrapper) -> i32 {{ take(value) }}"
    );
    let (fixture, _, _) = check_errors(&source);
    fixture.expect("E4021", "cannot use a custom protocol");
}

#[test]
fn a_coercion_at_a_let_annotation_records_the_target_type() {
    let source = format!(
        "{WRAPPER} func main() -> i32 {{ \
             let wrapper = Wrapper {{ value: 42 }}; \
             let reference: *Wrapper = &wrapper; \
             let view: *i32 = reference; \
             *view \
         }}"
    );
    let (fixture, hir, results) = check_clean(&source);
    let (_, body) = function(&fixture, &hir, "main");
    let statement = statements(body)[2];
    let seal_hir::StmtKind::Let {
        init: Some(init), ..
    } = body.stmt(statement).kind
    else {
        panic!("expected an initialized local");
    };
    assert_eq!(
        ty_text_with(&fixture, &hir, expr_ty(&results, body, init)),
        "*i32"
    );
    assert!(results.deref_coercion(body, init).is_some());
}
