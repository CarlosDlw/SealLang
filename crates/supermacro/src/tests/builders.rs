//! The `builder.*` operations.
//!
//! Each test builds one declaration through the kernel, then pins either the
//! canonical shape or the rule that refused it. A built declaration is a syntax
//! node, so the same tree and token accessors the views use read it back.

use crate::tests::support::{Fixture, boolean, integer, lex, text, tokens, word};
use crate::value::HostValue;

fn start(kernel: &mut crate::kernel::Kernel<'_>, kind: u64, anchor: &str) -> u64 {
    let anchor = tokens(kernel, anchor)[0];
    word(
        kernel,
        "builder.new",
        &[HostValue::Usize(kind), HostValue::Usize(anchor)],
    )
}

fn push(kernel: &mut crate::kernel::Kernel<'_>, builder: u64, role: u64, source: &str) -> bool {
    let stream = lex(kernel, source);
    boolean(
        kernel,
        "builder.push",
        &[
            HostValue::Usize(builder),
            HostValue::Usize(role),
            HostValue::Usize(stream),
        ],
    )
}

fn build(kernel: &mut crate::kernel::Kernel<'_>, builder: u64) -> u64 {
    word(kernel, "builder.build", &[HostValue::Usize(builder)])
}

fn valid(kernel: &mut crate::kernel::Kernel<'_>, node: u64) -> bool {
    matches!(
        crate::tests::support::call(kernel, "syntax.valid", &[HostValue::Usize(node)]),
        Ok(HostValue::Bool(true))
    )
}

fn printed(kernel: &mut crate::kernel::Kernel<'_>, node: u64) -> String {
    let tokens = word(kernel, "syntax.tokens", &[HostValue::Usize(node)]);
    text(kernel, "token.to_text", &[HostValue::Usize(tokens)])
}

fn error_rule(kernel: &mut crate::kernel::Kernel<'_>, builder: u64) -> String {
    text(kernel, "builder.error_rule", &[HostValue::Usize(builder)])
}

#[test]
fn a_struct_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "S");
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        1
    );
    let printed = printed(&mut kernel, node);
    assert!(printed.contains("struct S"), "{printed}");
    assert!(printed.contains("x"), "{printed}");
}

#[test]
fn an_enum_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 2, "E");
    assert!(push(&mut kernel, builder, 4, "A"));
    assert!(push(&mut kernel, builder, 4, "B(i32)"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        2
    );
}

#[test]
fn a_union_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 3, "U");
    assert!(push(&mut kernel, builder, 3, "a: i32"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        3
    );
}

#[test]
fn a_func_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 4, "f");
    assert!(push(&mut kernel, builder, 5, "a: i32"));
    assert!(push(&mut kernel, builder, 6, "i32"));
    assert!(push(&mut kernel, builder, 7, "{ 0 }"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        4
    );
}

#[test]
fn an_impl_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 6, "S");
    assert!(push(&mut kernel, builder, 2, "Draw"));
    assert!(push(&mut kernel, builder, 1, "S"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        6
    );
}

#[test]
fn a_trait_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 5, "T");
    assert!(push(&mut kernel, builder, 14, "Base"));
    assert!(push(&mut kernel, builder, 15, "func f();"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        5
    );
}

#[test]
fn a_type_alias_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 9, "A");
    assert!(push(&mut kernel, builder, 8, "i32"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        9
    );
}

#[test]
fn a_const_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 7, "C");
    assert!(push(&mut kernel, builder, 9, "i32"));
    assert!(push(&mut kernel, builder, 10, "1"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        7
    );
}

#[test]
fn a_static_builder_produces_a_valid_decl() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 8, "S");
    assert!(push(&mut kernel, builder, 9, "i32"));
    assert!(push(&mut kernel, builder, 10, "2"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert_eq!(
        integer(&mut kernel, "syntax.kind", &[HostValue::Usize(node)]),
        8
    );
}

#[test]
fn an_impl_builder_requires_a_type() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 6, "S");
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "self-type");
}

#[test]
fn a_field_needs_a_name_and_a_type() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "S");
    assert!(push(&mut kernel, builder, 3, "i32"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "field");
}

#[test]
fn a_variant_without_payload_is_valid() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 2, "E");
    assert!(push(&mut kernel, builder, 4, "A"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
}

#[test]
fn a_builder_rejects_a_duplicate_field() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "S");
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    assert!(push(&mut kernel, builder, 3, "x: bool"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "duplicate-field");
}

#[test]
fn a_builder_rejects_a_duplicate_variant() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 2, "E");
    assert!(push(&mut kernel, builder, 4, "A"));
    assert!(push(&mut kernel, builder, 4, "A"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "duplicate-variant");
}

#[test]
fn a_builder_rejects_a_duplicate_parameter() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 4, "f");
    assert!(push(&mut kernel, builder, 5, "a: i32"));
    assert!(push(&mut kernel, builder, 5, "a: bool"));
    assert!(push(&mut kernel, builder, 7, "{}"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "duplicate-parameter");
}

#[test]
fn a_variant_cannot_mix_field_shapes() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 2, "E");
    assert!(push(&mut kernel, builder, 4, "A(i32) { x: i32 }"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "variant-shape");
}

#[test]
fn a_self_parameter_is_only_first() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 4, "f");
    assert!(push(&mut kernel, builder, 5, "a: i32"));
    assert!(push(&mut kernel, builder, 5, "self: S"));
    assert!(push(&mut kernel, builder, 7, "{}"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "self-first");
}

#[test]
fn a_use_builder_takes_at_most_one_of_as_or_glob() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 10, "a");
    assert!(push(&mut kernel, builder, 11, "a::b"));
    assert!(push(&mut kernel, builder, 12, "c"));
    assert!(push(&mut kernel, builder, 13, ""));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "use-shape");
}

#[test]
fn visibility_is_explicit() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "S");
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    assert!(boolean(
        &mut kernel,
        "builder.visibility",
        &[HostValue::Usize(builder), HostValue::Usize(2)]
    ));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    assert!(printed(&mut kernel, node).starts_with("public struct"));
}

#[test]
fn an_attribute_builder_keeps_its_arguments() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "S");
    let attribute = lex(&mut kernel, "@derive(Copy)");
    assert!(boolean(
        &mut kernel,
        "builder.attribute",
        &[HostValue::Usize(builder), HostValue::Usize(attribute)]
    ));
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    let printed = printed(&mut kernel, node);
    assert!(printed.contains("derive"), "{printed}");
    assert!(printed.contains("Copy"), "{printed}");
}

#[test]
fn a_built_name_keeps_the_capture_context() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let anchor_tokens = tokens(&mut kernel, "S");
    let anchor = anchor_tokens[0];
    let builder = word(
        &mut kernel,
        "builder.new",
        &[HostValue::Usize(1), HostValue::Usize(anchor)],
    );
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    let node = build(&mut kernel, builder);
    let name = word(&mut kernel, "view.name", &[HostValue::Usize(node)]);
    assert_eq!(
        text(&mut kernel, "token.text", &[HostValue::Usize(name)]),
        "S"
    );
    let name_span = word(&mut kernel, "token.span", &[HostValue::Usize(name)]);
    let anchor_span = word(&mut kernel, "token.span", &[HostValue::Usize(anchor)]);
    assert_eq!(
        integer(&mut kernel, "span.start", &[HostValue::Usize(name_span)]),
        integer(&mut kernel, "span.start", &[HostValue::Usize(anchor_span)])
    );
    assert_eq!(
        integer(&mut kernel, "span.end", &[HostValue::Usize(name_span)]),
        integer(&mut kernel, "span.end", &[HostValue::Usize(anchor_span)])
    );
}

#[test]
fn a_semantic_violation_is_left_to_the_compiler() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 6, "S");
    assert!(push(&mut kernel, builder, 2, "Missing"));
    assert!(push(&mut kernel, builder, 1, "S"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node), "an incomplete impl parses");
}

#[test]
fn items_append_declarations() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let first = start(&mut kernel, 1, "A");
    assert!(push(&mut kernel, first, 3, "x: i32"));
    let second = start(&mut kernel, 2, "B");
    assert!(push(&mut kernel, second, 4, "Y"));
    let first = build(&mut kernel, first);
    let second = build(&mut kernel, second);
    let list = word(&mut kernel, "items.new", &[]);
    assert!(boolean(
        &mut kernel,
        "items.push",
        &[HostValue::Usize(list), HostValue::Usize(first)]
    ));
    assert!(boolean(
        &mut kernel,
        "items.push",
        &[HostValue::Usize(list), HostValue::Usize(second)]
    ));
    let stream = word(&mut kernel, "items.build", &[HostValue::Usize(list)]);
    assert!(!text(&mut kernel, "token.to_text", &[HostValue::Usize(stream)]).is_empty());
}
