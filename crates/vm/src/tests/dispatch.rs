//! First-class functions and dynamic dispatch through real MIR.

use super::support::{Fixture, int};

/// Returns the value of `func()` for a function with no parameters.
fn evaluate(fixture: &Fixture, name: &str) -> u128 {
    let value = fixture
        .call(name, &[])
        .unwrap_or_else(|error| panic!("`{name}`: {error:?}"));
    int(&value)
}

#[test]
fn a_function_pointer_is_called_indirectly() {
    let fixture = Fixture::clean(
        "func add(a: i32, b: i32) -> i32 { a + b }\n\
         func scope() -> i32 { \n\
             let sum: func(i32, i32) -> i32 = add;\n\
             sum(20, 22)\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

#[test]
fn a_captureless_closure_becomes_a_function_pointer() {
    let fixture = Fixture::clean(
        "func scope() -> i32 { \n\
             let add = |x: i32| x + 1;\n\
             let pointer: func(i32) -> i32 = add;\n\
             pointer(41)\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

#[test]
fn a_function_pointer_in_a_struct_field_is_called() {
    let fixture = Fixture::clean(
        "struct Ops { run: func(i32) -> i32 }\n\
         func add_one(value: i32) -> i32 { value + 1 }\n\
         func scope() -> i32 { \n\
             let ops = Ops { run: add_one };\n\
             let run = ops.run;\n\
             run(41)\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

#[test]
fn a_selected_function_pointer_runs() {
    let fixture = Fixture::clean(
        "func add_one(value: i32) -> i32 { value + 1 }\n\
         func double(value: i32) -> i32 { value * 2 }\n\
         func choose(flag: bool) -> func(i32) -> i32 { \n\
             if flag { add_one } else { double }\n\
         }\n\
         func scope() -> i32 { \n\
             let pointer = choose(false);\n\
             pointer(21)\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

#[test]
fn a_pointer_satisfies_a_fn_bound() {
    let fixture = Fixture::clean(
        "func apply<F: Fn(i32) -> i32>(f: F, value: i32) -> i32 { f(value) }\n\
         func add_one(value: i32) -> i32 { value + 1 }\n\
         func scope() -> i32 { apply(add_one, 41) }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

const SHAPES: &str = "
trait Shape {
  func area(self: *Self) -> i32;
}

struct Square { side: i32 }

impl Shape for Square {
  func area(self: *Square) -> i32 { (*self).side * (*self).side }
}

func measure(shape: *dyn Shape) -> i32 { shape.area() }
";

#[test]
fn an_object_in_a_struct_field_is_dispatched() {
    let fixture = Fixture::clean(&format!(
        "{SHAPES}\n\
         struct Holder {{ view: *dyn Shape }}\n\
         func read(holder: Holder) -> i32 {{ holder.view.area() }}\n\
         func scope() -> i32 {{ \n\
             let square = Square {{ side: 7 }};\n\
             let holder = Holder {{ view: &square }};\n\
             read(holder)\n\
         }}"
    ));
    assert_eq!(evaluate(&fixture, "scope"), 49);
}

#[test]
fn a_default_body_dispatches_through_the_object_it_received() {
    let fixture = Fixture::clean(
        "trait Twice {
           func base(self: *Self) -> i32;
           func twice(self: *Self) -> i32 { self.base() + self.base() }
         }
         trait Thrice {
           func base(self: *Self) -> i32;
         }
         struct Five { spare: i32 }
         impl Twice for Five { func base(self: *Five) -> i32 { 5 } }
         impl Thrice for Five { func base(self: *Five) -> i32 { 3 } }
         func doubled(value: *dyn Twice) -> i32 { value.twice() }
         func scope() -> i32 {
             let five = Five { spare: 0 };
             let object: *dyn Twice = &five;
             doubled(object)
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 10);
}

#[test]
fn a_symbolic_trait_method_resolves_from_its_concrete_receiver() {
    let fixture = Fixture::clean(
        "trait Named { func name(self: *Self) -> i32; }
         struct Seven { spare: i32 }
         impl Named for Seven { func name(self: *Seven) -> i32 { 7 } }
         func report<T: Named>(value: *T) -> i32 { value.name() }
         func scope() -> i32 {
             let seven = Seven { spare: 0 };
             report(&seven)
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 7);
}

#[test]
fn a_call_naming_a_method_of_another_trait_is_refused() {
    let source = format!(
        "{SHAPES}\n\
         func scope() -> i32 {{ \n\
             let square = Square {{ side: 6 }};\n\
             let object: *dyn Shape = &square;\n\
             measure(object)\n\
         }}"
    );
    let fixture = Fixture::compile_edited(&source, |hir, mir| {
        use seal_mir::{Rvalue, StatementKind};
        // The implementation of the method is not the trait's declaration, so an
        // object whose vtable names the trait must refuse it.
        let Some(implementation_method) = hir
            .trait_impls()
            .into_iter()
            .flat_map(|implementation| implementation.methods)
            .next()
            .map(|(_, def)| def)
        else {
            panic!("the program has one trait implementation");
        };
        for body in mir.bodies.iter_mut() {
            for block in body.blocks.iter_mut() {
                for statement in &mut block.statements {
                    if let StatementKind::Assign {
                        rvalue: Rvalue::DynamicCall { method, .. },
                        ..
                    } = &mut statement.kind
                    {
                        *method = implementation_method;
                    }
                }
            }
        }
    });
    let error = fixture.expect_code("scope", &[], "E2329");
    assert!(
        matches!(error, crate::VmError::Fault { .. }),
        "expected a fault, found {error:?}"
    );
}

#[test]
fn a_trait_object_dispatches_to_the_concrete_method() {
    let fixture = Fixture::clean(&format!(
        "{SHAPES}\n\
         func scope() -> i32 {{ \n\
             let square = Square {{ side: 6 }};\n\
             let object: *dyn Shape = &square;\n\
             measure(object)\n\
         }}"
    ));
    assert_eq!(evaluate(&fixture, "scope"), 36);
}

#[test]
fn two_objects_run_their_own_bodies() {
    let fixture = Fixture::clean(&format!(
        "{SHAPES}
         struct Rect {{ width: i32, height: i32 }}
         impl Shape for Rect {{
           func area(self: *Rect) -> i32 {{ (*self).width * (*self).height }}
         }}
         func scope() -> i32 {{
             let square = Square {{ side: 3 }};
             let rect = Rect {{ width: 4, height: 5 }};
             let first: *dyn Shape = &square;
             let second: *dyn Shape = &rect;
             measure(first) + measure(second)
         }}"
    ));
    assert_eq!(evaluate(&fixture, "scope"), 29);
}

#[test]
fn a_method_the_impl_omits_runs_its_default_body() {
    let fixture = Fixture::clean(
        "trait Named {
           func name(self: *Self) -> i32;
           func doubled(self: *Self) -> i32 { self.name() * 2 }
         }
         struct Seven { spare: i32 }
         impl Named for Seven { func name(self: *Seven) -> i32 { 7 } }
         func report(value: *dyn Named) -> i32 { value.doubled() }
         func scope() -> i32 {
             let seven = Seven { spare: 0 };
             let object: *dyn Named = &seven;
             report(object)
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 14);
}

#[test]
fn a_dynamic_call_passes_arguments() {
    let fixture = Fixture::clean(
        "trait Scaled {
           func scale(self: *Self, factor: i32) -> i32;
         }
         struct Value { raw: i32 }
         impl Scaled for Value {
           func scale(self: *Value, factor: i32) -> i32 { (*self).raw * factor }
         }
         func apply(value: *dyn Scaled) -> i32 { value.scale(6) }
         func scope() -> i32 {
             let value = Value { raw: 7 };
             let object: *dyn Scaled = &value;
             apply(object)
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

#[test]
fn a_dynamic_method_writes_through_the_object() {
    let fixture = Fixture::clean(
        "trait Counter {
           func add(self: *mut Self, amount: i32);
         }
         struct Cell { value: i32 }
         impl Counter for Cell {
           func add(self: *mut Cell, amount: i32) { (*self).value += amount; }
         }
         func bump(counter: *mut dyn Counter, amount: i32) { counter.add(amount); }
         func scope() -> i32 {
             let mut cell = Cell { value: 40 };
             let object: *mut dyn Counter = &mut cell;
             bump(object, 2);
             cell.value
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

#[test]
fn a_trait_object_calls_the_impl_method() {
    // The object names the principal trait and the concrete type: the call runs
    // the implementation that type declares, not the trait's declaration.
    let fixture = Fixture::clean(&format!(
        "{SHAPES}\n\
         struct Rect {{ width: i32, height: i32 }}\n\
         impl Shape for Rect {{\n\
           func area(self: *Rect) -> i32 {{ (*self).width * (*self).height }}\n\
         }}\n\
         func first(square: *Square, rect: *Rect) -> i32 {{\n\
             let left: *dyn Shape = square;\n\
             let right: *dyn Shape = rect;\n\
             measure(left) * 100 + measure(right)\n\
         }}\n\
         func scope() -> i32 {{\n\
             let square = Square {{ side: 4 }};\n\
             let rect = Rect {{ width: 3, height: 6 }};\n\
             first(&square, &rect)\n\
         }}"
    ));
    // 16 from the square and 18 from the rectangle, both through the object.
    assert_eq!(evaluate(&fixture, "scope"), 1618);
}

#[test]
fn a_default_method_body_runs() {
    // The object's vtable has no override for `doubled`, so the call reaches the
    // trait's own body, which then dispatches `name` through the same object.
    let fixture = Fixture::clean(
        "trait Named {
           func name(self: *Self) -> i32;
           func doubled(self: *Self) -> i32 { self.name() * 2 }
           func quadrupled(self: *Self) -> i32 { self.doubled() * 2 }
         }
         struct Nine { spare: i32 }
         impl Named for Nine { func name(self: *Nine) -> i32 { 9 } }
         func report(value: *dyn Named) -> i32 { value.quadrupled() }
         func scope() -> i32 {
             let nine = Nine { spare: 0 };
             let object: *dyn Named = &nine;
             report(object)
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 36);
}

#[test]
fn a_vtable_from_another_type_is_e2329() {
    // A call whose recorded method belongs to the implementation rather than to
    // the trait cannot name a slot in the object's vtable.
    let source = format!(
        "{SHAPES}\n\
         func scope() -> i32 {{ \n\
             let square = Square {{ side: 2 }};\n\
             let object: *dyn Shape = &square;\n\
             measure(object)\n\
         }}"
    );
    let fixture = Fixture::compile_edited(&source, |hir, mir| {
        use seal_mir::{Rvalue, StatementKind};
        let Some(implementation) = hir
            .trait_impls()
            .into_iter()
            .flat_map(|implementation| implementation.methods)
            .next()
            .map(|(_, def)| def)
        else {
            panic!("the program has one trait implementation");
        };
        for body in mir.bodies.iter_mut() {
            for block in body.blocks.iter_mut() {
                for statement in &mut block.statements {
                    if let StatementKind::Assign {
                        rvalue: Rvalue::DynamicCall { method, .. },
                        ..
                    } = &mut statement.kind
                    {
                        *method = implementation;
                    }
                }
            }
        }
    });
    let error = fixture.expect_code("scope", &[], "E2329");
    assert!(
        matches!(error, crate::VmError::Fault { .. }),
        "expected a fault, found {error:?}"
    );
}

#[test]
fn an_object_safe_trait_with_a_generic_method_is_rejected_earlier() {
    // Object safety is a front-end rule: a generic method has no single slot, so
    // the `dyn` use is refused and the VM never sees the program.
    let fixture = Fixture::compile(
        "trait Convert {
           func convert(value: i32) -> i32;
           func widen<T>(value: T) -> i32;
         }
         func scope(object: *dyn Convert) -> i32 { 1 }",
    );
    let offending: Vec<_> = fixture
        .diagnostics()
        .into_iter()
        .filter(|diagnostic| {
            diagnostic
                .code()
                .is_some_and(|code| code.as_str() == "E2065")
        })
        .collect();
    assert!(
        !offending.is_empty(),
        "expected E2065 for a generic method, got {:?}",
        fixture.codes()
    );
    assert!(
        fixture.codes().iter().any(|code| code == "E2065"),
        "the rejection is the only one the front end reports"
    );
}

#[test]
fn a_pointer_in_a_tuple_is_called() {
    let fixture = Fixture::clean(
        "func add_one(value: i32) -> i32 { value + 1 }\n\
         func scope() -> i32 { \n\
             let pair: (func(i32) -> i32, i32) = (add_one, 41);\n\
             let run = pair.0;\n\
             run(pair.1)\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}
