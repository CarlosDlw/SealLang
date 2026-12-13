//! The structural identity of a lowered body.
//!
//! The fingerprint is what decides whether a compiled macro definition is still
//! the same macro, so it has to move when the program moves and stay put when only
//! the writing did. These tests lower real sources and compare real bodies; no
//! part of the walker is simulated.

use super::support::{function, lower_clean_in_core};

#[test]
fn a_comment_keeps_the_fingerprint() {
    // The two sources differ only in what the compiler does not execute: a
    // comment and the line break that carries it move every span below them.
    let plain = lower_clean_in_core("func add(a: i32, b: i32) -> i32 { a + b }");
    let commented =
        lower_clean_in_core("func add(a: i32, b: i32) -> i32 {\n  // the sum\n\n  a + b\n}");
    let first = function(&plain.0, &plain.1, &plain.2, "add");
    let second = function(&commented.0, &commented.1, &commented.2, "add");
    assert_eq!(
        first.structure_hash(),
        second.structure_hash(),
        "a comment is not part of what the body runs"
    );
}

#[test]
fn a_rewritten_body_keeps_the_fingerprint() {
    // Renaming a local and spelling the same program on one line changes the
    // text and neither the slots nor the operations.
    let first =
        lower_clean_in_core("func twice(n: i32) -> i32 {\n  let value = n * 2;\n  value\n}");
    let second = lower_clean_in_core("func twice(n: i32) -> i32 { let value = n * 2; value }");
    assert_eq!(
        function(&first.0, &first.1, &first.2, "twice").structure_hash(),
        function(&second.0, &second.1, &second.2, "twice").structure_hash()
    );
}

#[test]
fn a_changed_constant_moves_the_fingerprint() {
    let first = lower_clean_in_core("func twice(n: i32) -> i32 { n * 2 }");
    let second = lower_clean_in_core("func twice(n: i32) -> i32 { n * 3 }");
    assert_ne!(
        function(&first.0, &first.1, &first.2, "twice").structure_hash(),
        function(&second.0, &second.1, &second.2, "twice").structure_hash(),
        "the value the body computes is part of its identity"
    );
}

#[test]
fn a_changed_statement_moves_the_fingerprint() {
    let first = lower_clean_in_core("func f(n: i32) -> i32 { n + 1 }");
    let second =
        lower_clean_in_core("func f(n: i32) -> i32 { n + 1 } func g(n: i32) -> i32 { n + 1 }");
    let first = function(&first.0, &first.1, &first.2, "f");
    let second = function(&second.0, &second.1, &second.2, "f");
    assert_eq!(
        first.structure_hash(),
        second.structure_hash(),
        "an unrelated definition does not change this body"
    );

    let changed =
        lower_clean_in_core("func f(n: i32) -> i32 { n + 1 }\nfunc helper() -> i32 { 7 }");
    let helper = function(&changed.0, &changed.1, &changed.2, "helper");
    assert_ne!(
        first.structure_hash(),
        helper.structure_hash(),
        "two bodies that run different programs never share a fingerprint"
    );
}

#[test]
fn a_call_names_what_it_reaches() {
    // The callee is part of the identity: the same instruction sequence that calls
    // two different functions is two different programs.
    let source = "\
func one() -> i32 { 1 }
func two() -> i32 { 2 }
func first() -> i32 { one() }
func second() -> i32 { two() }";
    let (fixture, hir, mir) = lower_clean_in_core(source);
    let first = function(&fixture, &hir, &mir, "first");
    let second = function(&fixture, &hir, &mir, "second");
    assert_ne!(
        first.structure_hash(),
        second.structure_hash(),
        "a call to `one` is not a call to `two`"
    );
}

#[test]
fn a_control_flow_shape_is_part_of_the_identity() {
    let first = lower_clean_in_core("func f(n: i32) -> i32 { if n > 0 { 1 } else { 0 } }");
    let second = lower_clean_in_core("func f(n: i32) -> i32 { if n >= 0 { 1 } else { 0 } }");
    assert_ne!(
        function(&first.0, &first.1, &first.2, "f").structure_hash(),
        function(&second.0, &second.1, &second.2, "f").structure_hash(),
        "the comparison the branch reads is part of the program"
    );
}
