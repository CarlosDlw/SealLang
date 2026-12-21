//! Return sources: the parameters a call's result may continue.
//!
//! A result that carries a reference through another item's declaration names no
//! region in the callee's own signature. The call site then reads the callee's
//! body: only the parameters that actually reach the result keep their loans.

use super::support::{Fixture, check_clean, check_errors};

/// A failure type whose payload carries a reference, and a value to borrow.
///
/// The payload's region is elided where the type is declared, so no signature
/// that mentions `Failure` can name it.
const FIXTURE: &str = "enum Failure { Name(*str) } \
                       struct Bag { name: *str } \
                       func make() -> Bag { Bag { name: \"bag\" } } ";

fn source(body: &str) -> String {
    format!("{FIXTURE}{body}")
}

#[test]
fn a_result_that_carries_no_reference_does_not_freeze_the_argument() {
    check_clean(&source(
        "func plain(bag: *Bag) -> Failure { \
             let _ = bag; Failure::Name(\"none\") \
         } \
         func build() -> Failure { \
             let bag = make(); \
             plain(&bag) \
         }",
    ));
}

#[test]
fn a_method_result_that_carries_no_reference_does_not_freeze_the_receiver() {
    check_clean(&source(
        "impl Bag { \
             func plain(self: *Bag) -> Failure { \
                 let _ = self; Failure::Name(\"none\") \
             } \
         } \
         func build() -> Failure { \
             let bag = make(); \
             bag.plain() \
         }",
    ));
}

#[test]
fn a_result_that_carries_the_argument_reference_still_freezes_it() {
    let fixture = check_errors(&source(
        "func leak(bag: *Bag) -> Failure { Failure::Name((*bag).name) } \
         func build() -> Failure { \
             let bag = make(); \
             leak(&bag) \
         }",
    ));
    fixture.expect("E5004", "local");
}

#[test]
fn a_result_built_from_a_literal_carries_no_argument_loan() {
    check_clean(&source(
        "func pick(other: *Bag) -> Failure { \
             let _ = other; Failure::Name(\"none\") \
         } \
         func build() -> Failure { \
             let bag = make(); \
             pick(&bag) \
         }",
    ));
}

#[test]
fn a_recursive_callee_reaches_its_answer() {
    // The recursive arm returns the reference, so the summary includes the
    // parameter and the caller keeps the loan.
    let fixture = check_errors(&source(
        "func echo(bag: *Bag, again: bool) -> Failure { \
             if again { echo(bag, false) } else { Failure::Name((*bag).name) } \
         } \
         func build() -> Failure { \
             let bag = make(); \
             echo(&bag, true) \
         }",
    ));
    fixture.expect("E5004", "local");
}

#[test]
fn a_recursive_callee_that_returns_nothing_carries_nothing() {
    check_clean(&source(
        "func echo(bag: *Bag, again: bool) -> Failure { \
             if again { echo(bag, false) } else { Failure::Name(\"none\") } \
         } \
         func build() -> Failure { \
             let bag = make(); \
             echo(&bag, true) \
         }",
    ));
}

#[test]
fn a_callee_without_a_body_keeps_the_union() {
    // A function pointer names no body, so the call site cannot know what the
    // result continues and keeps every argument.
    let fixture = check_errors(&source(
        "func build(apply: func(*Bag) -> Failure) -> Failure { \
             let bag = make(); \
             apply(&bag) \
         }",
    ));
    fixture.expect("E5004", "local");
}

#[test]
fn a_result_field_without_reference_keeps_the_receiver_free() {
    let fixture = Fixture::new(
        "enum Result<T, E> { Ok(T), Err(E) } \
         enum Failure { Name(*str) } \
         struct Status { code: i32 } \
         impl Copy for Status {} \
         struct State { status: Status } \
         impl State { \
             func read(self: *mut State) -> Result<Status, Failure> { \
                 Result::Ok((*self).status) \
             } \
         } \
         func run() -> i32 { \
             let mut state = State { status: Status { code: 7 } }; \
             let result = state.read(); \
             drop(state); \
             match result { \
                 Result::Ok(status) => status.code, \
                 Result::Err(_) => 1, \
             } \
         }",
    );
    fixture.check();
    fixture.assert_clean();
}

#[test]
fn a_result_reference_payload_still_ties_the_result_to_the_receiver() {
    let fixture = check_errors(
        "enum Result<T, E> { Ok(T), Err(E) } \
         enum Failure { Name(*str) } \
         struct State { name: *str } \
         impl State { \
             func read(self: *mut State) -> Result<*str, Failure> { \
                 Result::Ok((*self).name) \
             } \
         } \
         func run() -> Result<*str, Failure> { \
             let mut state = State { name: \"state\" }; \
             state.read() \
         }",
    );
    fixture.expect("E5004", "local");
}

#[test]
fn a_loop_does_not_grow_a_source_path_through_a_pointer_load() {
    // A value loaded through a pointer names every parameter. Reading its
    // fields inside a loop feeds those fields back into the same value, so
    // without a type-driven path bound the source path grows on every
    // iteration and the summary never reaches a fixed point.
    check_clean(
        "struct Node { children: [usize; 7] } \
         impl Copy for Node {} \
         func read(node: *Node, index: usize) -> Node { \
             let _ = index; *node \
         } \
         func find(self: *Node, start: usize) -> usize { \
             let mut current = start; \
             while current != 0 { \
                 let node = read(self, current); \
                 current = node.children[0]; \
             } \
             current \
         }",
    );
}

#[test]
fn a_signature_that_spells_a_reference_still_follows_the_body() {
    // A result that spells an unannotated reference no longer needs the union
    // of every argument when the body is in this unit: the body says which
    // argument it returns, so an unrelated argument does not freeze the local.
    check_clean(&source(
        "func names(bag: *Bag, other: *str) -> *str { \
             let _ = bag; other \
         } \
         func build() -> *str { \
             let bag = make(); \
             names(&bag, \"none\") \
         }",
    ));
    // The same signature that returns the borrowed argument keeps the loan.
    let fixture = check_errors(&source(
        "func names(bag: *Bag, other: *str) -> *str { \
             let _ = other; (*bag).name \
         } \
         func build() -> *str { \
             let bag = make(); \
             names(&bag, \"none\") \
         }",
    ));
    fixture.expect("E5004", "local");
}
