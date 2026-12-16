//! The `view.*` operations.
//!
//! A view is a checked cast over the node the parser already built. The tests
//! pin what each accessor returns, that reading a view costs no parse, and that
//! a cast of the wrong kind yields an invalid handle instead of a node of
//! another kind.

use crate::capability::{Capability, Grants};
use crate::tests::support::{Fixture, call, integer, lex, text, word};
use crate::value::HostValue;

fn decl(kernel: &mut crate::kernel::Kernel<'_>, source: &str) -> u64 {
    let stream = lex(kernel, source);
    word(kernel, "syntax.decl", &[HostValue::Usize(stream)])
}

fn cast(kernel: &mut crate::kernel::Kernel<'_>, node: u64, tag: u64) -> u64 {
    word(
        kernel,
        "view.cast",
        &[HostValue::Usize(node), HostValue::Usize(tag)],
    )
}

fn valid(kernel: &mut crate::kernel::Kernel<'_>, node: u64) -> bool {
    matches!(
        crate::tests::support::call(kernel, "syntax.valid", &[HostValue::Usize(node)]),
        Ok(HostValue::Bool(true))
    )
}

fn kind(kernel: &mut crate::kernel::Kernel<'_>, node: u64) -> u64 {
    integer(kernel, "syntax.kind", &[HostValue::Usize(node)])
}

fn list_len(kernel: &mut crate::kernel::Kernel<'_>, list: u64) -> u64 {
    integer(kernel, "syntax.list_len", &[HostValue::Usize(list)])
}

fn list_at(kernel: &mut crate::kernel::Kernel<'_>, list: u64, index: u64) -> u64 {
    word(
        kernel,
        "syntax.list_at",
        &[HostValue::Usize(list), HostValue::Usize(index)],
    )
}

fn name(kernel: &mut crate::kernel::Kernel<'_>, node: u64) -> String {
    let token = word(kernel, "view.name", &[HostValue::Usize(node)]);
    text(kernel, "token.text", &[HostValue::Usize(token)])
}

fn names(kernel: &mut crate::kernel::Kernel<'_>, list: u64) -> Vec<String> {
    let length = list_len(kernel, list);
    let mut entries = Vec::new();
    for index in 0..length {
        let node = list_at(kernel, list, index);
        entries.push(name(kernel, node));
    }
    entries
}

fn view_list(kernel: &mut crate::kernel::Kernel<'_>, node: u64, op: &str) -> u64 {
    word(kernel, op, &[HostValue::Usize(node)])
}

fn find_descendant(kernel: &mut crate::kernel::Kernel<'_>, node: u64, wanted: u64) -> u64 {
    if kind(kernel, node) == wanted {
        return node;
    }
    let children = word(kernel, "syntax.children", &[HostValue::Usize(node)]);
    let length = list_len(kernel, children);
    for index in 0..length {
        let child = list_at(kernel, children, index);
        let found = find_descendant(kernel, child, wanted);
        if found != 0 {
            return found;
        }
    }
    0
}

#[test]
fn a_struct_view_reads_its_parts() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "struct S { x: i32, y: bool }");
    let view = cast(&mut kernel, node, 1);
    assert!(valid(&mut kernel, view));
    assert_eq!(name(&mut kernel, view), "S");
    let fields = view_list(&mut kernel, view, "view.fields");
    assert_eq!(names(&mut kernel, fields), ["x", "y"]);
}

#[test]
fn fields_are_in_declaration_order() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "struct S { z: i32, a: bool, m: u8 }");
    let fields = view_list(&mut kernel, node, "view.fields");
    assert_eq!(names(&mut kernel, fields), ["z", "a", "m"]);
}

#[test]
fn variants_are_in_declaration_order() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "enum E { Z, A, M }");
    let variants = view_list(&mut kernel, node, "view.variants");
    assert_eq!(names(&mut kernel, variants), ["Z", "A", "M"]);
}

#[test]
fn a_tuple_field_has_no_name() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "enum E { A(i32) }");
    let variants = view_list(&mut kernel, node, "view.variants");
    let variant = list_at(&mut kernel, variants, 0);
    let children = view_list(&mut kernel, variant, "syntax.children");
    let length = list_len(&mut kernel, children);
    let mut tuple_field = 0;
    for index in 0..length {
        let child = list_at(&mut kernel, children, index);
        if kind(&mut kernel, child) == 22 {
            tuple_field = child;
        }
    }
    assert!(
        valid(&mut kernel, tuple_field),
        "the variant has a tuple field"
    );
    let name = word(&mut kernel, "view.name", &[HostValue::Usize(tuple_field)]);
    assert!(!valid(&mut kernel, name));
}

#[test]
fn a_variant_view_reads_its_payload_fields() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(
        &mut kernel,
        "enum E { Unit, Named { x: i32 }, Pair(i32, bool) }",
    );
    let variants = view_list(&mut kernel, node, "view.variants");

    let named = list_at(&mut kernel, variants, 1);
    let named_fields = view_list(&mut kernel, named, "view.fields");
    assert_eq!(names(&mut kernel, named_fields), ["x"]);

    let tuple = list_at(&mut kernel, variants, 2);
    let fields = view_list(&mut kernel, tuple, "view.fields");
    assert_eq!(
        list_len(&mut kernel, fields),
        2,
        "both payload fields are read"
    );
    let first = list_at(&mut kernel, fields, 0);
    assert_eq!(kind(&mut kernel, first), 22);

    let unit = list_at(&mut kernel, variants, 0);
    let unit_fields = view_list(&mut kernel, unit, "view.fields");
    assert_eq!(list_len(&mut kernel, unit_fields), 0);
}

#[test]
fn a_generics_list_reads_its_parameters() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "struct S<T: Copy, U> { first: T, second: U }");
    let params = view_list(&mut kernel, node, "view.generics");
    assert_eq!(names(&mut kernel, params), ["T", "U"]);
}

#[test]
fn a_generics_list_reads_const_parameters() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "struct Buffer<T, const N: usize> { first: T }");
    let params = view_list(&mut kernel, node, "view.generics");
    assert_eq!(names(&mut kernel, params), ["T", "N"]);
}

#[test]
fn a_func_view_reads_params_and_return() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "func f(a: i32, b: bool) -> i32 { 0 }");
    let params = view_list(&mut kernel, node, "view.params");
    assert_eq!(names(&mut kernel, params), ["a", "b"]);
    let return_type = word(&mut kernel, "view.return_type", &[HostValue::Usize(node)]);
    assert_eq!(kind(&mut kernel, return_type), 33);
    let body = word(&mut kernel, "view.body", &[HostValue::Usize(node)]);
    assert_eq!(kind(&mut kernel, body), 30);
}

#[test]
fn an_impl_view_reads_self_type_and_trait() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "impl Draw for S { func f() {} }");
    let self_type = word(&mut kernel, "view.self_type", &[HostValue::Usize(node)]);
    assert_eq!(kind(&mut kernel, self_type), 33);
    let trait_path = word(&mut kernel, "view.trait_path", &[HostValue::Usize(node)]);
    assert_eq!(
        text(
            &mut kernel,
            "token.to_text",
            &[HostValue::Usize(trait_path)]
        )
        .trim(),
        "Draw"
    );
}

#[test]
fn a_trait_view_reads_items() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "trait Draw: Base { func f(); }");
    let items = view_list(&mut kernel, node, "view.items");
    assert_eq!(list_len(&mut kernel, items), 1);
    let item = list_at(&mut kernel, items, 0);
    assert_eq!(kind(&mut kernel, item), 20);
}

#[test]
fn a_type_alias_view_reads_its_target() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "type A = i32;");
    let target = word(&mut kernel, "view.target_type", &[HostValue::Usize(node)]);
    assert_eq!(kind(&mut kernel, target), 33);
}

#[test]
fn a_const_view_reads_type_and_value() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "const C: i32 = 1 + 2;");
    let type_syntax = word(&mut kernel, "view.type_syntax", &[HostValue::Usize(node)]);
    assert_eq!(kind(&mut kernel, type_syntax), 33);
    let value = word(&mut kernel, "view.value", &[HostValue::Usize(node)]);
    assert_eq!(kind(&mut kernel, value), 32);
}

#[test]
fn an_attribute_view_keeps_its_arguments() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "@derive(Clone, Copy) struct S {}");
    let attributes = view_list(&mut kernel, node, "view.attributes");
    let attribute = list_at(&mut kernel, attributes, 0);
    let name = word(
        &mut kernel,
        "view.attribute_name",
        &[HostValue::Usize(attribute)],
    );
    assert_eq!(
        text(&mut kernel, "token.text", &[HostValue::Usize(name)]),
        "derive"
    );
    let arguments = word(
        &mut kernel,
        "view.attribute_arguments",
        &[HostValue::Usize(attribute)],
    );
    assert!(integer(&mut kernel, "token.len", &[HostValue::Usize(arguments)]) >= 5);
}

#[test]
fn a_decl_prints_back_byte_identical() {
    let fixtures = [
        "struct S { x: i32, y: bool }",
        "enum E { A, B(i32), C { x: bool } }",
        "union U { x: i32, y: bool }",
        "trait T: Base { func f(); }",
        "impl Draw for S { func f() {} }",
        "func f(a: i32) -> i32 { 0 }",
        "const C: i32 = 1;",
        "static S: i32 = 2;",
        "type A = i32;",
    ];
    for source in fixtures {
        let fixture = Fixture::new();
        let mut kernel = fixture.kernel_with(Grants::from_capabilities([
            Capability::Emit,
            Capability::Source,
        ]));
        let node = decl(&mut kernel, source);
        assert_eq!(
            text(&mut kernel, "syntax.text", &[HostValue::Usize(node)]),
            source,
            "{source}"
        );
    }
}

#[test]
fn a_doc_comment_is_preserved() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel_with(Grants::from_capabilities([
        Capability::Emit,
        Capability::Source,
    ]));
    let source = "@derive(Copy)\n/// The answer.\nstruct S { x: i32 }";
    let node = decl(&mut kernel, source);
    let printed = text(&mut kernel, "syntax.text", &[HostValue::Usize(node)]);
    assert!(printed.contains("/// The answer."), "{printed}");
}

#[test]
fn a_view_does_not_reparse() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "struct S { x: i32 }");
    let before = kernel.stats().parses;
    let view = cast(&mut kernel, node, 1);
    let _ = view_list(&mut kernel, view, "view.fields");
    let _ = name(&mut kernel, view);
    assert_eq!(kernel.stats().parses, before);
}

#[test]
fn a_view_is_immutable() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel_with(Grants::from_capabilities([
        Capability::Emit,
        Capability::Source,
    ]));
    let node = decl(&mut kernel, "struct S { x: i32 }");
    let first = cast(&mut kernel, node, 1);
    let second = cast(&mut kernel, node, 1);
    assert_eq!(
        text(&mut kernel, "syntax.text", &[HostValue::Usize(first)]),
        text(&mut kernel, "syntax.text", &[HostValue::Usize(second)])
    );
}

#[test]
fn a_trait_view_reads_supertraits() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "trait T: Base {}");
    let supertrait = find_descendant(&mut kernel, node, 28);
    assert!(valid(&mut kernel, supertrait), "the trait has a supertrait");
    let tokens = word(
        &mut kernel,
        "syntax.tokens",
        &[HostValue::Usize(supertrait)],
    );
    assert_eq!(
        text(&mut kernel, "token.to_text", &[HostValue::Usize(tokens)]).trim(),
        "Base"
    );
}

#[test]
fn a_view_tokenizes_to_its_tokens() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "struct S { x: i32 }");
    let fields = view_list(&mut kernel, node, "view.fields");
    let field = list_at(&mut kernel, fields, 0);
    let tokens = word(&mut kernel, "syntax.tokens", &[HostValue::Usize(field)]);
    assert_eq!(
        text(&mut kernel, "token.to_text", &[HostValue::Usize(tokens)]).trim(),
        "x : i32"
    );
}

#[test]
fn a_path_view_reads_its_segments() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let stream = lex(&mut kernel, "a::b::c");
    let node = word(
        &mut kernel,
        "syntax.parse",
        &[HostValue::Usize(8), HostValue::Usize(stream)],
    );
    let view = cast(&mut kernel, node, 17);
    assert!(valid(&mut kernel, view));
    let segments = view_list(&mut kernel, view, "view.path_segments");
    assert_eq!(names(&mut kernel, segments), ["a", "b", "c"]);
}

#[test]
fn a_name_read_from_a_view_splices_into_a_template() {
    // Splicing a name into a `quote!` group goes through `token.balanced`, which
    // reads the origin of every token it flattens. A name read from the
    // annotated item is a caller token, so its origin is its own span; a name
    // without one turns every derive that writes `self.#field` into a refused
    // expansion at run time instead of an expanded struct.
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "struct User { id: u64 }");
    let token = word(&mut kernel, "view.name", &[HostValue::Usize(node)]);
    let one = word(&mut kernel, "token.stream", &[HostValue::Usize(token)]);
    let balanced = call(&mut kernel, "token.balanced", &[HostValue::Usize(one)]);
    assert!(
        matches!(balanced, Ok(HostValue::Bool(true))),
        "a name splice is balanced: {balanced:?}"
    );
}

#[test]
fn a_wrong_cast_is_an_invalid_handle() {
    let fixture = Fixture::new();
    let mut kernel = fixture.kernel();
    let node = decl(&mut kernel, "func f() {}");
    let view = cast(&mut kernel, node, 1);
    assert!(!valid(&mut kernel, view));
}
