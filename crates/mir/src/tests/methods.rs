//! Intrinsic method calls in MIR: receivers, side effects, and chaining.

use seal_def::{DefId, DefKind};
use seal_ty::RefKind;

use crate::body::Body;
use crate::operand::Operand;
use crate::rvalue::{CallTarget, IntrinsicReceiver, Rvalue};
use crate::terminator::TerminatorKind;

use super::support::{assignment, function, lower_clean};

fn intrinsics(body: &crate::body::Body) -> Vec<(&IntrinsicReceiver, &[crate::operand::Operand])> {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| {
            let (_, rvalue) = assignment(statement);
            match rvalue {
                Rvalue::Intrinsic { receiver, args, .. } => Some((receiver, args.as_slice())),
                _ => None,
            }
        })
        .collect()
}

#[test]
fn user_methods_lower_to_direct_calls_with_the_receiver_first() {
    let source = "struct Point { x: i32, y: i32 } \
         impl Point { \
             func new(x: i32, y: i32) -> Point { Point { x: x, y: y } } \
             func sum(self: *Point) -> i32 { (*self).x + (*self).y } \
             func shift(self: *mut Point, dx: i32, dy: i32) { (*self).x += dx; (*self).y += dy; } \
         } \
         func main() -> i32 { \
             let mut point = Point::new(1, 2); \
             point.shift(3, 4); \
             point.sum() \
         }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");

    let shift = call_named(&fixture, &hir, body, "shift").expect("shift is called");
    assert_eq!(shift.1.len(), 3, "receiver plus two arguments");
    assert_eq!(shift.2.len(), 3, "each argument has a span");

    let sum = call_named(&fixture, &hir, body, "sum").expect("sum is called");
    assert_eq!(sum.1.len(), 1, "only the receiver");

    let borrows: Vec<&Rvalue> = body
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .map(|statement| assignment(statement).1)
        .filter(|rvalue| matches!(rvalue, Rvalue::Ref { .. }))
        .collect();
    assert_eq!(borrows.len(), 2, "one exclusive and one shared receiver");
    assert!(matches!(
        borrows[0],
        Rvalue::Ref {
            kind: RefKind::Exclusive,
            ..
        }
    ));
    assert!(matches!(
        borrows[1],
        Rvalue::Ref {
            kind: RefKind::Shared,
            ..
        }
    ));
}

#[test]
fn an_exact_reference_receiver_is_passed_as_a_value() {
    let source = "struct Token { value: i32 } \
         impl Token { \
             func read(self: *Token) -> i32 { (*self).value } \
         } \
         func main() -> i32 { \
             let token = Token { value: 41 }; \
             let view: *Token = &token; \
             view.read() + 1 \
         }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let call = call_named(&fixture, &hir, body, "read").expect("read is called");
    assert_eq!(call.1.len(), 1);

    let borrows = body
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter(|statement| matches!(assignment(statement).1, Rvalue::Ref { .. }))
        .count();
    assert_eq!(borrows, 1, "only the written `&token` borrow exists");
}

#[test]
fn associated_calls_remain_ordinary_function_calls() {
    let source = "struct Token { value: i32 } \
         impl Token { func new(value: i32) -> Token { Token { value: value } } } \
         func main() -> i32 { let token = Token::new(41); token.value + 1 }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let call = call_named(&fixture, &hir, body, "new").expect("new is called");
    assert_eq!(call.1.len(), 1, "associated functions have no receiver");
}

#[test]
fn a_method_statement_keeps_its_side_effect() {
    let (fixture, hir, mir) = lower_clean("func main() { let mut a = [1, 2]; a.fill(7); }");
    let body = function(&fixture, &hir, &mir, "main");
    let calls = intrinsics(body);
    assert_eq!(calls.len(), 1);
    assert!(matches!(calls[0].0, IntrinsicReceiver::Place(_)));
    assert_eq!(calls[0].1.len(), 1);
}

#[test]
fn autoderef_to_str_passes_a_fat_pointer_to_len() {
    let source = "\
        struct Text { value: *str } \
        impl Deref for Text { \
            type Target = str; \
            func deref(self: *Text) -> *str { (*self).value } \
        } \
        func length(text: Text) -> usize { text.len() }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "length");
    let calls = intrinsics(body);
    assert_eq!(calls.len(), 1);
    let IntrinsicReceiver::Value(Operand::Copy(receiver)) = calls[0].0 else {
        panic!("`str::len` receives the fat pointer as a value");
    };
    let receiver = body.local(receiver.local_id().expect("the receiver is a local"));
    assert_eq!(
        super::support::ty_text(&hir, receiver.ty),
        "*str",
        "the intrinsic receives a reference to the autodereferenced string"
    );
    assert!(calls[0].1.is_empty(), "`len` takes no arguments");
}

fn trait_method_def(fixture: &super::support::Fixture, hir: &seal_hir::Hir, name: &str) -> DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::TraitMethod && fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no trait method named `{name}`"))
}

fn trait_method<'a>(
    fixture: &super::support::Fixture,
    hir: &seal_hir::Hir,
    mir: &'a crate::mir::Mir,
    name: &str,
) -> &'a Body {
    let owner = trait_method_def(fixture, hir, name);
    mir.body_of(owner)
        .unwrap_or_else(|| panic!("trait method `{name}` has no MIR body"))
}

fn first_call(body: &Body) -> (&CallTarget, &[crate::operand::Operand]) {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| {
            let (_, rvalue) = assignment(statement);
            match rvalue {
                Rvalue::Call { target, args, .. } => Some((target, args.as_slice())),
                _ => None,
            }
        })
        .expect("the body contains a call")
}

fn call_named<'a>(
    fixture: &super::support::Fixture,
    hir: &seal_hir::Hir,
    body: &'a crate::body::Body,
    name: &str,
) -> Option<(DefId, &'a [crate::operand::Operand], &'a [seal_span::Span])> {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| {
            let (_, rvalue) = assignment(statement);
            let Rvalue::Call {
                target,
                args,
                arg_spans,
                ..
            } = rvalue
            else {
                return None;
            };
            let function = target.instance().def;
            (fixture.symbol(hir.definitions().name(function)) == name).then_some((
                function,
                args.as_slice(),
                arg_spans.as_slice(),
            ))
        })
}

#[test]
fn a_default_body_lowers_like_a_normal_method_body() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Shape { \
            func area(self: *Self) -> i32; \
            func twice(self: *Self) -> i32 { self.area() * 2 } \
        } \
        impl Shape for Circle { func area(self: *Circle) -> i32 { (*self).radius } } \
        func main() -> i32 { \
            let circle = Circle { radius: 2 }; \
            circle.twice() \
        }";
    let (fixture, hir, mir) = lower_clean(source);

    let twice = trait_method(&fixture, &hir, &mir, "twice");
    let (target, args) = first_call(twice);
    let CallTarget::TraitMethod { instance, .. } = target else {
        panic!("the inner call must stay symbolic, got {target:?}");
    };
    assert_eq!(instance.def, trait_method_def(&fixture, &hir, "area"));
    assert_eq!(args.len(), 1, "only the receiver");

    let main = function(&fixture, &hir, &mir, "main");
    let (target, args) = first_call(main);
    let CallTarget::TraitMethod { instance, .. } = target else {
        panic!("the omitted concrete method must stay symbolic, got {target:?}");
    };
    assert_eq!(instance.def, trait_method_def(&fixture, &hir, "twice"));
    assert_eq!(args.len(), 1);
    assert!(
        main.blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| matches!(
                assignment(statement).1,
                Rvalue::Ref {
                    kind: RefKind::Shared,
                    ..
                }
            )),
        "calling the default borrows its receiver automatically"
    );
}

#[test]
fn an_override_lowers_to_a_direct_call() {
    let source = "\
        struct Circle { radius: i32 } \
        trait Shape { func area(self: *Self) -> i32 { 7 } } \
        impl Shape for Circle { func area(self: *Circle) -> i32 { 8 } } \
        func main() -> i32 { \
            let circle = Circle { radius: 2 }; \
            circle.area() \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let main = function(&fixture, &hir, &mir, "main");
    let (target, _) = first_call(main);
    assert!(
        matches!(target, CallTarget::Direct { .. }),
        "an override must not stay symbolic, got {target:?}"
    );
}

#[test]
fn default_methods_cover_shared_exclusive_and_value_receivers() {
    let source = "\
        struct Item { value: i32 } \
        trait Counter { \
            func read(self: *Self) -> i32; \
            func bump(self: *mut Self) -> i32 { self.read() } \
            func consume(self: Self) -> i32 { self.read() } \
        } \
        impl Counter for Item { \
            func read(self: *Item) -> i32 { (*self).value } \
        } \
        func main() -> i32 { \
            let mut item = Item { value: 4 }; \
            let first = item.bump(); \
            first + item.consume() \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    for name in ["bump", "consume"] {
        let body = trait_method(&fixture, &hir, &mir, name);
        let (target, args) = first_call(body);
        assert!(matches!(target, CallTarget::TraitMethod { .. }));
        assert_eq!(args.len(), 1);
    }
}

#[test]
fn a_default_body_lowers_control_flow_to_a_valid_cfg() {
    let source = "\
        trait Flow { \
            func compute(self: *Self) -> i32 { \
                let mut index = 0; \
                if index > 10 { return 1; } \
                while index < 3 { index += 1; } \
                if index == 3 { \
                    match index { 3 => 3, _ => 2 } \
                } else { \
                    0 \
                } \
            } \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = trait_method(&fixture, &hir, &mir, "compute");
    assert!(
        body.blocks.len() > 4,
        "branches and a loop need several blocks"
    );
    assert!(
        body.blocks
            .iter()
            .filter(|block| matches!(block.terminator.kind, TerminatorKind::SwitchInt { .. }))
            .count()
            >= 2,
        "the loop and the if need switches"
    );
    assert!(
        body.blocks.iter().enumerate().any(|(index, block)| {
            matches!(
                block.terminator.kind,
                TerminatorKind::Goto(target) if target.index() as usize <= index
            )
        }),
        "the while loop needs a back edge"
    );
}

#[test]
fn an_associated_default_body_has_no_receiver() {
    let (fixture, hir, mir) = lower_clean("trait Factory { func make() -> i32 { 7 } }");
    let body = trait_method(&fixture, &hir, &mir, "make");
    assert_eq!(body.arg_count, 0);
    assert_eq!(body.locals.len(), 1, "only the return local");
}

#[test]
fn slice_receivers_are_fat_pointer_values() {
    let (fixture, hir, mir) = lower_clean("func f(v: *mut [i32]) { v.reverse(); }");
    let body = function(&fixture, &hir, &mir, "f");
    let calls = intrinsics(body);
    assert_eq!(calls.len(), 1);
    assert!(matches!(calls[0].0, IntrinsicReceiver::Value(_)));
}

#[test]
fn chained_calls_lower_as_separate_intrinsics() {
    let (fixture, hir, mir) = lower_clean("func main() -> i32 { (-5).abs().min(10) }");
    let body = function(&fixture, &hir, &mir, "main");
    assert_eq!(intrinsics(body).len(), 2);
}

#[test]
fn an_exclusive_reference_receiver_gets_a_deref_projection() {
    let (fixture, hir, mir) = lower_clean("func f(flag: *mut bool) { flag.toggle(); }");
    let body = function(&fixture, &hir, &mir, "f");
    let calls = intrinsics(body);
    assert_eq!(calls.len(), 1);
    let IntrinsicReceiver::Place(place) = calls[0].0 else {
        panic!("an exclusive scalar receiver must be a place");
    };
    assert!(place.is_deref(), "the reference must be dereferenced");
}
