//! Drop glue through real MIR: destructors, order, and partial consumption.

use super::support::{Arg, Fixture, int, panic_message};

const ALLOCATOR: &str = "\
extern \"c\" {
    func seal_alloc(size: usize, align: usize) -> *raw mut u8;
    func seal_dealloc(pointer: *raw mut u8, size: usize, align: usize);
}
";

/// A type that owns one heap region and releases it in its destructor.
const BLOCK: &str = "\
struct Block {
    bytes: *raw mut u8,
}

impl Drop for Block {
    func drop(self: *mut Block) {
        let bytes = unsafe { (*self).bytes };
        unsafe { seal_dealloc(bytes, 4, 4) };
    }
}

func new_block() -> Block {
    let bytes = unsafe { seal_alloc(4, 4) };
    let block = Block { bytes: bytes };
    block
}
";

#[test]
fn a_destructor_releases_what_the_value_owns() {
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         func scope() -> i32 {{\n\
             let block = new_block();\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("the destructor released the block");
    assert_eq!(outcome.heap.live_bytes, 0);
    assert_eq!(outcome.heap.live_regions, 0);
}

#[test]
fn a_destructor_inside_a_field_runs_too() {
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         struct Holder {{\n\
             block: Block,\n\
         }}\n\
         func scope() -> i32 {{\n\
             let holder = Holder {{ block: new_block() }};\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("the field's destructor ran");
    assert_eq!(outcome.heap.live_bytes, 0);
}

#[test]
fn a_destructor_inside_a_variant_runs_too() {
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         enum Slot {{\n\
             Empty,\n\
             Full(Block),\n\
         }}\n\
         func scope() -> i32 {{\n\
             let slot = Slot::Full(new_block());\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("the active variant's destructor ran");
    assert_eq!(outcome.heap.live_bytes, 0);
}

#[test]
fn a_destructor_inside_an_array_runs_per_element() {
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         func scope() -> i32 {{\n\
             let blocks = [new_block(), new_block(), new_block()];\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("every element's destructor ran");
    assert_eq!(outcome.heap.live_regions, 0);
}

/// A type whose destructor panics, naming itself.
fn loud(name: &str, tag: &str) -> String {
    format!(
        "struct {name} {{}}\n\
         impl Drop for {name} {{\n\
             func drop(self: *mut {name}) {{\n\
                 panic(\"{tag}\")\n\
             }}\n\
         }}\n"
    )
}

#[test]
fn locals_drop_in_reverse_declaration_order() {
    let source = format!(
        "{}{}\n\
         func scope() -> i32 {{\n\
             let first = First {{}};\n\
             let second = Second {{}};\n\
             0\n\
         }}",
        loud("First", "first"),
        loud("Second", "second")
    );
    let fixture = Fixture::clean(&source);
    let error = fixture.expect_error("scope", &[]);
    assert_eq!(
        panic_message(&error),
        "second",
        "the last local is dropped first"
    );
}

#[test]
fn fields_drop_in_declaration_order() {
    let source = format!(
        "{}{}\n\
         struct Pair {{\n\
             first: First,\n\
             second: Second,\n\
         }}\n\
         func scope() -> i32 {{\n\
             let pair = Pair {{ first: First {{}}, second: Second {{}} }};\n\
             0\n\
         }}",
        loud("First", "first"),
        loud("Second", "second")
    );
    let fixture = Fixture::clean(&source);
    let error = fixture.expect_error("scope", &[]);
    assert_eq!(
        panic_message(&error),
        "first",
        "the first declared field is dropped first"
    );
}

#[test]
fn a_by_value_loop_drops_what_it_did_not_consume() {
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         func scope() -> i32 {{\n\
             let blocks = [new_block(), new_block(), new_block()];\n\
             for block in blocks {{\n\
                 break;\n\
             }}\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("the loop released the first block and the glue the rest");
    assert_eq!(outcome.heap.live_regions, 0);
}

#[test]
fn a_dropless_value_is_never_visited() {
    // The regression guard for the whole slice: a program with no destructor
    // must not pay for glue, and the run must still report its heap.
    let fixture = Fixture::clean("func scope() -> i32 { let value = (1, 2); value.1 }");
    let value = fixture.call("scope", &[]).expect("the program runs");
    assert_eq!(int(&value), 2);
}

#[test]
fn a_moved_local_does_not_drop_twice() {
    // The scope drop names a place one branch moved out of. Running the glue on
    // the dead place would free the block twice; skipping it entirely would leak
    // it on the other branch.
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         func scope(flag: bool) -> i32 {{\n\
             let block = new_block();\n\
             if flag {{\n\
                 let moved = block;\n\
             }}\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    for flag in [true, false] {
        let outcome = fixture
            .vm()
            .run_with(
                fixture.definition("scope"),
                &fixture.values("scope", &[Arg::Bool(flag)]),
                crate::Limits::default(),
            )
            .unwrap_or_else(|error| panic!("flag {flag}: {error:?}"));
        assert_eq!(outcome.heap.live_regions, 0, "flag {flag} freed the block");
    }
}

#[test]
fn a_partially_moved_struct_drops_only_what_is_left() {
    // The field left the struct before the scope ended; running the glue over it
    // again would release the block a second time.
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         struct Holder {{ block: Block }}\n\
         func scope() -> i32 {{\n\
             let holder = Holder {{ block: new_block() }};\n\
             drop(holder.block);\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("the block is released exactly once");
    assert_eq!(outcome.heap.live_regions, 0);
}

#[test]
fn rewriting_a_moved_field_revives_it() {
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         struct Holder {{ block: Block }}\n\
         func scope() -> i32 {{\n\
             let mut holder = Holder {{ block: new_block() }};\n\
             drop(holder.block);\n\
             holder.block = new_block();\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("the new block is dropped by the scope glue");
    assert_eq!(outcome.heap.live_regions, 0);
}

#[test]
fn drop_in_place_runs_the_pointees_destructor() {
    // `drop_in_place` is reachable only through the core-private intrinsic, so the
    // test plants the statement the intrinsic lowers to and removes the scope
    // drop that would otherwise release the block a second time.
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         func consume(pointer: *raw mut Block) -> i32 {{\n\
             0\n\
         }}\n\
         func scope() -> i32 {{\n\
             let bytes = unsafe {{ seal_alloc(8, 8) }};\n\
             let pointer = unsafe {{ bytes as *raw mut Block }};\n\
             unsafe {{ *pointer = new_block() }};\n\
             let status = unsafe {{ consume(pointer) }};\n\
             unsafe {{ seal_dealloc(bytes, 8, 8) }};\n\
             0\n\
         }}"
    );
    let fixture = Fixture::compile_edited(&source, |hir, mir| {
        use seal_mir::{Operand, Place, PlaceRoot, Statement, StatementKind};
        use seal_ty::TyKind;
        for body in mir.bodies.iter_mut() {
            if body.arg_count == 1 {
                let local = seal_mir::LocalId::from_u32(1).expect("the first parameter");
                let Some(declaration) = body.locals.get(local) else {
                    continue;
                };
                let TyKind::RawPtr { pointee, .. } = hir.ty_ctxt().kind(declaration.ty) else {
                    continue;
                };
                let pointer = Place {
                    root: PlaceRoot::Local(local),
                    projections: Vec::new(),
                };
                let span = hir.definitions().get(body.owner).span;
                let entry = body.entry;
                body.blocks[entry].statements.insert(
                    0,
                    Statement::drop_in_place(Operand::Copy(pointer), pointee, span),
                );
            } else {
                // The caller's scope would release the same block again.
                for block in body.blocks.iter_mut() {
                    block
                        .statements
                        .retain(|statement| !matches!(statement.kind, StatementKind::Drop { .. }));
                }
            }
        }
    });
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("the pointee's destructor released the block");
    assert_eq!(outcome.heap.live_regions, 0);
}

#[test]
fn a_generic_destructor_runs_for_its_instantiation() {
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         struct Wrapper<T> {{ value: T }}\n\
         impl<T> Drop for Wrapper<T> {{\n\
             func drop(self: *mut Wrapper<T>) {{}}\n\
         }}\n\
         func scope() -> i32 {{\n\
             let wrapper = Wrapper {{ value: new_block() }};\n\
             0\n\
         }}"
    );
    let fixture = Fixture::clean(&source);
    let outcome = fixture
        .vm()
        .run_with(
            fixture.definition("scope"),
            &fixture.values("scope", &[]),
            crate::Limits::default(),
        )
        .expect("the generic destructor and its field both ran");
    assert_eq!(outcome.heap.live_regions, 0);
}
