//! Closures through real MIR: the environment, captures, and the call path.

use super::support::{Fixture, int};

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

/// Returns the value of `func()` for a function with no parameters.
fn evaluate(fixture: &Fixture, name: &str) -> u128 {
    let value = fixture
        .call(name, &[])
        .unwrap_or_else(|error| panic!("`{name}`: {error:?}"));
    int(&value)
}

#[test]
fn a_closure_runs_with_its_environment() {
    let fixture = Fixture::clean("func scope() -> i32 { let add = |x: i32| x + 1; add(41) }");
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

#[test]
fn a_captured_local_is_read_through_its_borrow() {
    let fixture = Fixture::clean(
        "func scope() -> i32 { let offset = 5; let add = |x: i32| x + offset; add(41) }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 46);
}

#[test]
fn an_exclusive_capture_writes_through() {
    let fixture = Fixture::clean(
        "func scope() -> i32 { \n\
             let mut count = 0;\n\
             let mut bump = || { count = count + 1; };\n\
             bump();\n\
             bump();\n\
             count\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 2);
}

#[test]
fn a_shared_capture_sees_an_exclusive_write() {
    // Both closures capture the same local, one by shared and one by exclusive
    // borrow: the reader must observe what the writer wrote.
    let fixture = Fixture::clean(
        "func scope() -> i32 { \n\
             let mut value = 1;\n\
             let read = || value;\n\
             let mut bump = || { value = value + 1; };\n\
             bump();\n\
             read()\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 2);
}

#[test]
fn a_move_closure_owns_its_capture() {
    let fixture = Fixture::clean(
        "func scope() -> i32 { \n\
             let mut value = 5;\n\
             let read = move || value;\n\
             value = 9;\n\
             read()\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 5);
}

#[test]
fn a_closure_through_a_bound_runs() {
    let fixture = Fixture::clean(
        "func apply<F: Fn(i32) -> i32>(f: F, value: i32) -> i32 { f(value) }\n\
         func scope() -> i32 { \n\
             let offset = 3;\n\
             apply(|x: i32| x + offset, 39)\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 42);
}

#[test]
fn a_fn_mut_bound_mutates_its_environment() {
    // The bound runs the closure several times, and each call writes through the
    // capture it was given, so the total is the environment's final value.
    let fixture = Fixture::clean(
        "func each<F: FnMut(i32)>(f: F, count: i32) {
           let mut f = f;
           let mut index = 0;
           while index < count {
             f(index + 1);
             index = index + 1;
           }
         }
         func scope() -> i32 {
           let mut total = 0;
           each(|value: i32| { total = total * 10 + value; }, 3);
           total
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 123);
}

#[test]
fn a_fn_once_bound_consumes_the_closure() {
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         func once<F: FnOnce() -> Block>(f: F) -> Block {{ f() }}\n\
         func scope() -> i32 {{\n\
             let block = new_block();\n\
             let taken = once(move || block);\n\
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
        .expect("the environment's block is released once");
    assert_eq!(outcome.heap.live_regions, 0);
}

#[test]
fn a_bounded_call_reaches_a_moved_closure() {
    let fixture = Fixture::clean(
        "func apply<F: Fn() -> i32>(f: F) -> i32 { f() }\n\
         func scope() -> i32 { \n\
             let value = 7;\n\
             apply(move || value)\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 7);
}

#[test]
fn fn_once_moves_its_environment_out() {
    // The closure owns the block and the call moves it out of the environment.
    // The returned value's destructor releases the region exactly once: the
    // environment must not release the field it no longer holds.
    let source = format!(
        "{ALLOCATOR}{BLOCK}\n\
         func scope() -> i32 {{\n\
             let block = new_block();\n\
             let take = move || block;\n\
             let taken = take();\n\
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
fn two_closures_do_not_share_an_environment() {
    let fixture = Fixture::clean(
        "func scope() -> i32 { \n\
             let left = 1;\n\
             let right = 2;\n\
             let first = || left;\n\
             let second = || right;\n\
             first() + second()\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 3);
}

#[test]
fn a_nested_closure_reads_the_outer_capture() {
    let fixture = Fixture::clean(
        "func scope() -> i32 { \n\
             let value = 4;\n\
             let outer = || { let inner = || value + 1; inner() };\n\
             outer()\n\
         }",
    );
    assert_eq!(evaluate(&fixture, "scope"), 5);
}
