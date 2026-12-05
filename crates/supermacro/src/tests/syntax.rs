//! The `syntax.*` operations.
//!
//! The tests pin the observable contract: a declaration becomes a tree whose
//! root has the declaration's kind, children are reachable by index, an error
//! node keeps the parser's message, and handles are checked like every other
//! object at the boundary.

use crate::capability::{Capability, Grants};
use crate::error::HostError;
use crate::tests::support::{Fixture, call, integer, lex, text, word};
use crate::value::HostValue;

fn node(kernel: &mut crate::kernel::Kernel<'_>, stream: u64) -> u64 {
    word(kernel, "syntax.decl", &[HostValue::Usize(stream)])
}

fn node_lossy(kernel: &mut crate::kernel::Kernel<'_>, stream: u64) -> u64 {
    word(kernel, "syntax.decl_lossy", &[HostValue::Usize(stream)])
}

#[test]
fn a_decl_parses_into_a_tree() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "func f() {}");
    let node = node(&mut kernel, stream);
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        4
    );
}

#[test]
fn a_failed_decl_is_an_error_node() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "struct");
    let node = node_lossy(&mut kernel, stream);
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        35
    );
    assert!(
        !text(
            &mut kernel,
            "syntax.error_message",
            &[HostValue::Usize(node)]
        )
        .is_empty()
    );
}

#[test]
fn a_strict_decl_reports_the_parse_failure() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "struct A {} struct B {}");
    let error = call(&mut kernel, "syntax.decl", &[HostValue::Usize(stream)])
        .expect_err("two items are not one declaration");
    assert!(matches!(error, HostError::Parse { .. }));
}

#[test]
fn a_tree_holds_its_tokens() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "const A: i32 = 1;");
    let node = node(&mut kernel, stream);
    let tokens = word(&mut kernel, "syntax.tokens", &[HostValue::Usize(node)]);
    assert_eq!(
        integer(&mut kernel, "token.len", &[HostValue::Usize(tokens)]),
        7
    );
}

#[test]
fn children_are_reachable_by_index() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "struct A { x: i32, y: bool }");
    let node = node(&mut kernel, stream);
    let children = word(&mut kernel, "syntax.children", &[HostValue::Usize(node)]);
    let length = integer(
        &mut kernel,
        "syntax.list_len",
        &[HostValue::Usize(children)],
    );
    assert!(length >= 2, "two fields and their types");
    for index in 0..length {
        let child = word(
            &mut kernel,
            "syntax.list_at",
            &[HostValue::Usize(children), HostValue::Usize(index)],
        );
        assert!(matches!(
            call(&mut kernel, "syntax.valid", &[HostValue::Usize(child)]),
            Ok(HostValue::Bool(true))
        ));
    }
}

#[test]
fn a_child_index_out_of_range_is_e2328() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "struct A { x: i32 }");
    let node = node(&mut kernel, stream);
    let children = word(&mut kernel, "syntax.children", &[HostValue::Usize(node)]);
    let length = integer(
        &mut kernel,
        "syntax.list_len",
        &[HostValue::Usize(children)],
    );
    let error = call(
        &mut kernel,
        "syntax.list_at",
        &[HostValue::Usize(children), HostValue::Usize(length)],
    )
    .expect_err("the index is past the end");
    assert_eq!(error.code().code(), "E2328");
}

#[test]
fn a_handle_from_a_finished_invocation_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "struct A {}");
    let node = node(&mut kernel, stream);
    kernel.finish();
    let error = call(&mut kernel, "syntax.kind", &[HostValue::Usize(node)])
        .expect_err("the invocation is over");
    assert_eq!(error.code().code(), "E2327");
}

#[test]
fn a_parse_is_charged() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "struct A {}");
    node(&mut kernel, stream);
    assert_eq!(kernel.stats().parses, 1);
    assert_eq!(kernel.stats().trees, 1);
}

#[test]
fn a_handle_of_another_kind_is_refused() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "struct A {}");
    let error = call(&mut kernel, "syntax.kind", &[HostValue::Usize(stream)])
        .expect_err("a stream is not a syntax node");
    assert_eq!(error.code().code(), "E2328");
}

#[test]
fn a_root_has_no_parent() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "struct A { x: i32 }");
    let node = node(&mut kernel, stream);
    let parent = word(&mut kernel, "syntax.parent", &[HostValue::Usize(node)]);
    assert_eq!(parent, 0);
    assert!(matches!(
        call(&mut kernel, "syntax.valid", &[HostValue::Usize(parent)]),
        Ok(HostValue::Bool(false))
    ));
}

#[test]
fn text_needs_the_source_capability() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel_with(Grants::from_capabilities([Capability::Emit]));
    let stream = lex(&mut kernel, "struct A { x: i32 }");
    let node = node(&mut kernel, stream);
    let error = call(&mut kernel, "syntax.text", &[HostValue::Usize(node)])
        .expect_err("the default grant has no source authority");
    assert_eq!(error.code().code(), "E2351");
}

#[test]
fn text_returns_the_source_bytes() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel_with(Grants::from_capabilities([
        Capability::Emit,
        Capability::Source,
    ]));
    let stream = lex(&mut kernel, "struct A { /* kept */ x: i32 }");
    let node = node(&mut kernel, stream);
    assert_eq!(
        text(&mut kernel, "syntax.text", &[HostValue::Usize(node)]),
        "struct A { /* kept */ x: i32 }"
    );
}

#[test]
fn an_expression_node_names_its_form() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "1 + 2");
    let node = word(
        &mut kernel,
        "syntax.parse",
        &[HostValue::Usize(4), HostValue::Usize(stream)],
    );
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        32
    );
    assert_eq!(
        text(&mut kernel, "syntax.detail", &[HostValue::Usize(node)]),
        "binary"
    );
}
