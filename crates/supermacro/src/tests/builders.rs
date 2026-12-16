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

fn error_span(kernel: &mut crate::kernel::Kernel<'_>, builder: u64) -> u64 {
    word(kernel, "builder.error_span", &[HostValue::Usize(builder)])
}

fn span_start(kernel: &mut crate::kernel::Kernel<'_>, span: u64) -> u64 {
    integer(kernel, "span.start", &[HostValue::Usize(span)])
}

fn span_end(kernel: &mut crate::kernel::Kernel<'_>, span: u64) -> u64 {
    integer(kernel, "span.end", &[HostValue::Usize(span)])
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
fn a_generic_struct_and_where_clause_assemble_in_order() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "Pair");
    assert!(push(&mut kernel, builder, 16, "T: Copy"));
    assert!(push(&mut kernel, builder, 17, "where T: Copy"));
    assert!(push(&mut kernel, builder, 3, "value: T"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    let printed = printed(&mut kernel, node);
    assert!(
        printed.contains("struct Pair < T : Copy > where T : Copy"),
        "{printed}"
    );
}

#[test]
fn a_bounded_function_assembles_generics_and_where() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 4, "id");
    assert!(push(&mut kernel, builder, 16, "T: Copy"));
    assert!(push(&mut kernel, builder, 5, "value: T"));
    assert!(push(&mut kernel, builder, 6, "T"));
    assert!(push(&mut kernel, builder, 17, "where T: Copy"));
    assert!(push(&mut kernel, builder, 7, "{ value }"));
    let node = build(&mut kernel, builder);
    assert!(valid(&mut kernel, node));
    let printed = printed(&mut kernel, node);
    assert!(
        printed.contains("func id < T : Copy >") && printed.contains(") -> T where T : Copy"),
        "{printed}"
    );
}

#[test]
fn generic_roles_assemble_for_every_supported_kind() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();

    let enumeration = start(&mut kernel, 2, "E");
    assert!(push(&mut kernel, enumeration, 16, "T"));
    assert!(push(&mut kernel, enumeration, 17, "where T: Copy"));
    assert!(push(&mut kernel, enumeration, 4, "A"));
    let node = build(&mut kernel, enumeration);
    assert!(valid(&mut kernel, node));
    assert!(printed(&mut kernel, node).contains("enum E < T > where T : Copy"));

    let union = start(&mut kernel, 3, "U");
    assert!(push(&mut kernel, union, 16, "T"));
    assert!(push(&mut kernel, union, 17, "where T: Copy"));
    assert!(push(&mut kernel, union, 3, "value: T"));
    let node = build(&mut kernel, union);
    assert!(valid(&mut kernel, node));
    assert!(printed(&mut kernel, node).contains("union U < T > where T : Copy"));

    let contract = start(&mut kernel, 5, "Tr");
    assert!(push(&mut kernel, contract, 16, "T"));
    assert!(push(&mut kernel, contract, 17, "where T: Copy"));
    assert!(push(&mut kernel, contract, 15, "func f();"));
    let node = build(&mut kernel, contract);
    assert!(valid(&mut kernel, node));
    assert!(printed(&mut kernel, node).contains("trait Tr < T > where T : Copy"));

    let implementation = start(&mut kernel, 6, "S");
    assert!(push(&mut kernel, implementation, 16, "T"));
    assert!(push(&mut kernel, implementation, 17, "where T: Copy"));
    assert!(push(&mut kernel, implementation, 1, "S"));
    let node = build(&mut kernel, implementation);
    assert!(valid(&mut kernel, node));
    assert!(printed(&mut kernel, node).contains("impl < T > S where T : Copy"));

    let alias = start(&mut kernel, 9, "A");
    assert!(push(&mut kernel, alias, 16, "T"));
    assert!(push(&mut kernel, alias, 17, "where T: Copy"));
    assert!(push(&mut kernel, alias, 8, "i32"));
    let node = build(&mut kernel, alias);
    assert!(valid(&mut kernel, node));
    assert!(printed(&mut kernel, node).contains("type A < T > where T : Copy"));
}

#[test]
fn const_generic_parameters_assemble_for_every_supported_kind() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();

    let structure = start(&mut kernel, 1, "Buffer");
    assert!(push(&mut kernel, structure, 16, "const N: usize"));
    assert!(push(&mut kernel, structure, 3, "data: [u8; N]"));
    let node = build(&mut kernel, structure);
    assert!(valid(&mut kernel, node));
    assert!(
        printed(&mut kernel, node).contains("struct Buffer < const N : usize >"),
        "{}",
        printed(&mut kernel, node)
    );

    let function = start(&mut kernel, 4, "fill");
    assert!(push(&mut kernel, function, 16, "const N: usize = 3"));
    assert!(push(&mut kernel, function, 5, "value: [u8; N]"));
    assert!(push(&mut kernel, function, 6, "[u8; N]"));
    assert!(push(&mut kernel, function, 7, "{ value }"));
    let node = build(&mut kernel, function);
    assert!(valid(&mut kernel, node));
    assert!(
        printed(&mut kernel, node).contains("func fill < const N : usize = 3 >"),
        "{}",
        printed(&mut kernel, node)
    );

    let alias = start(&mut kernel, 9, "Inner");
    assert!(push(&mut kernel, alias, 16, "T"));
    assert!(push(&mut kernel, alias, 16, "const N: usize"));
    assert!(push(&mut kernel, alias, 8, "[T; N]"));
    let node = build(&mut kernel, alias);
    assert!(valid(&mut kernel, node));
    assert!(
        printed(&mut kernel, node).contains("type Inner < T , const N : usize >"),
        "{}",
        printed(&mut kernel, node)
    );
}

#[test]
fn malformed_const_generic_parameters_are_a_build_error() {
    for piece in ["const", "const N"] {
        let fixture = Fixture::new();
        let mut kernel = fixture.kernel();
        let builder = start(&mut kernel, 1, "S");
        assert!(push(&mut kernel, builder, 16, piece));
        assert!(push(&mut kernel, builder, 3, "x: i32"));
        let node = build(&mut kernel, builder);
        assert!(!valid(&mut kernel, node), "{piece}");
        assert_eq!(error_rule(&mut kernel, builder), "generic", "{piece}");
    }
}

#[test]
fn duplicate_generic_parameters_are_a_build_error() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "S");
    assert!(push(&mut kernel, builder, 16, "T"));
    let second = lex(&mut kernel, "T");
    let offending = word(
        &mut kernel,
        "token.at",
        &[HostValue::Usize(second), HostValue::Usize(0)],
    );
    assert!(boolean(
        &mut kernel,
        "builder.push",
        &[
            HostValue::Usize(builder),
            HostValue::Usize(16),
            HostValue::Usize(second)
        ]
    ));
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "duplicate-generic");
    let token_span = word(&mut kernel, "token.span", &[HostValue::Usize(offending)]);
    let error = error_span(&mut kernel, builder);
    assert_eq!(
        span_start(&mut kernel, error),
        span_start(&mut kernel, token_span)
    );
    assert_eq!(
        span_end(&mut kernel, error),
        span_end(&mut kernel, token_span)
    );
}

#[test]
fn an_empty_generic_or_where_piece_is_a_build_error() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "S");
    assert!(push(&mut kernel, builder, 16, ""));
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "generic");

    let builder = start(&mut kernel, 1, "S");
    assert!(push(&mut kernel, builder, 17, "T: Copy"));
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    let node = build(&mut kernel, builder);
    assert!(!valid(&mut kernel, node));
    assert_eq!(error_rule(&mut kernel, builder), "where");
}

#[test]
fn a_build_is_idempotent() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let builder = start(&mut kernel, 1, "S");
    assert!(push(&mut kernel, builder, 3, "x: i32"));
    let first = build(&mut kernel, builder);
    let second = build(&mut kernel, builder);
    let first_stream = word(&mut kernel, "syntax.tokens", &[HostValue::Usize(first)]);
    let second_stream = word(&mut kernel, "syntax.tokens", &[HostValue::Usize(second)]);
    let first_len = integer(&mut kernel, "token.len", &[HostValue::Usize(first_stream)]);
    let second_len = integer(&mut kernel, "token.len", &[HostValue::Usize(second_stream)]);
    assert_eq!(first_len, second_len);
    for index in 0..first_len {
        let first_token = word(
            &mut kernel,
            "token.at",
            &[HostValue::Usize(first_stream), HostValue::Usize(index)],
        );
        let second_token = word(
            &mut kernel,
            "token.at",
            &[HostValue::Usize(second_stream), HostValue::Usize(index)],
        );
        assert_eq!(
            integer(&mut kernel, "token.kind", &[HostValue::Usize(first_token)]),
            integer(&mut kernel, "token.kind", &[HostValue::Usize(second_token)])
        );
        assert_eq!(
            text(&mut kernel, "token.text", &[HostValue::Usize(first_token)]),
            text(&mut kernel, "token.text", &[HostValue::Usize(second_token)])
        );
        let first_span = word(&mut kernel, "token.span", &[HostValue::Usize(first_token)]);
        let second_span = word(&mut kernel, "token.span", &[HostValue::Usize(second_token)]);
        assert_eq!(
            span_start(&mut kernel, first_span),
            span_start(&mut kernel, second_span)
        );
        assert_eq!(
            span_end(&mut kernel, first_span),
            span_end(&mut kernel, second_span)
        );
    }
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
