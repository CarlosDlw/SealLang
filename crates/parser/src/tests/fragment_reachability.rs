//! The arena reachability walk over every fragment root.
//!
//! A fragment is parsed outside a program, so nothing above it owns its nodes.
//! These cases prove that starting the walk at the fragment's root visits
//! exactly the nodes its arena holds, and that a fragment assembled from two
//! files passes reachability without the source-file cohesion check (M20).

use seal_ast::{CaptureKind, ExprKind, ItemKind, PatternKind, TypeKind};

use super::support::{Fixture, assert_fragment_invariants};
use crate::{Fragment, FragmentKind, FragmentRoot, StopSet, try_parse_fragment};

/// Parses a fragment, checks the result is clean, and walks it from its root.
fn walked(source: &str, kind: FragmentKind) -> (Fixture, Fragment) {
    let fixture = Fixture::new(source);
    let tokens = fixture.tokens();
    fixture.assert_clean();
    let fragment = try_parse_fragment(kind, &tokens, StopSet::default(), &fixture.interner)
        .unwrap_or_else(|error| panic!("fragment was rejected: {:?}", error.message));
    assert_fragment_invariants(&fragment);
    (fixture, fragment)
}

/// Returns the capture fragment kind for a capture kind.
fn capture(kind: CaptureKind) -> FragmentKind {
    FragmentKind::Capture(kind)
}

#[test]
fn an_expression_fragment_walks_every_arena_node() {
    let (_, fragment) = walked(
        "match value { 0 => a + b, _ => { let c = 1; c } }",
        capture(CaptureKind::Expr),
    );
    let ast = &fragment.ast;
    let FragmentRoot::Expr(root) = fragment.root else {
        panic!("the fragment root is an expression");
    };
    assert!(
        matches!(ast.expr(root).kind, ExprKind::Match { .. }),
        "the root is the match expression"
    );
    assert_eq!(ast.block_arena().len(), 1, "the arm block");
    assert_eq!(
        ast.stmt_arena().len(),
        1,
        "the arm body holds one statement"
    );
    assert!(
        ast.expr_arena().len() >= 6,
        "the match, its scrutinee, and every arm expression are in the arena"
    );
}

#[test]
fn control_flow_expression_fragments_walk_their_operands() {
    let (_, fragment) = walked("return 1 + 2", capture(CaptureKind::Expr));
    let FragmentRoot::Expr(root) = fragment.root else {
        panic!("the fragment root is an expression");
    };
    let ExprKind::Return(Some(value)) = &fragment.ast.expr(root).kind else {
        panic!("expected a return expression with a value");
    };
    assert!(matches!(
        &fragment.ast.expr(*value).kind,
        ExprKind::Binary { .. }
    ));

    let (_, fragment) = walked("break", capture(CaptureKind::Expr));
    let FragmentRoot::Expr(root) = fragment.root else {
        panic!("the fragment root is an expression");
    };
    assert!(matches!(fragment.ast.expr(root).kind, ExprKind::Break));

    let (_, fragment) = walked("continue", capture(CaptureKind::Expr));
    let FragmentRoot::Expr(root) = fragment.root else {
        panic!("the fragment root is an expression");
    };
    assert!(matches!(fragment.ast.expr(root).kind, ExprKind::Continue));
}

#[test]
fn a_type_fragment_walks_generics_and_function_types() {
    let (_, fragment) = walked(
        "func(*Vec<i32, A>, u8) -> Option<Item>",
        capture(CaptureKind::Ty),
    );
    let ast = &fragment.ast;
    let FragmentRoot::Type(root) = fragment.root else {
        panic!("the fragment root is a type");
    };
    assert!(
        matches!(ast.ty(root).kind, TypeKind::FnPtr { .. }),
        "the root is a function type"
    );
    assert!(
        ast.type_arena().len() >= 5,
        "the function type, its parameter types, and both return-path types are walked"
    );
}

#[test]
fn a_pattern_fragment_walks_nested_patterns() {
    let (_, fragment) = walked("(a, Some(b)) | (c, None)", capture(CaptureKind::Pat));
    let ast = &fragment.ast;
    let FragmentRoot::Pattern(root) = fragment.root else {
        panic!("the fragment root is a pattern");
    };
    assert!(
        matches!(ast.pattern(root).kind, PatternKind::Or { .. }),
        "the root is an or-pattern"
    );
    assert!(
        ast.pattern_arena().len() >= 6,
        "both alternatives and their subpatterns are walked"
    );
}

#[test]
fn a_block_fragment_walks_statements_and_tail() {
    let (_, fragment) = walked(
        "{\n    let a = 1;\n    let b = 2;\n    a + b\n}",
        capture(CaptureKind::Block),
    );
    let ast = &fragment.ast;
    let FragmentRoot::Block(root) = fragment.root else {
        panic!("the fragment root is a block");
    };
    let block = ast.block(root);
    assert_eq!(block.statements.len(), 2, "both statements are reachable");
    assert!(block.tail.is_some(), "the tail expression is reachable");
    assert_eq!(ast.block_arena().len(), 1, "the block itself is reachable");
}

#[test]
fn an_item_fragment_walks_nested_items() {
    let (_, fragment) = walked(
        "extern \"c\" {\n    func abs(value: i32) -> i32;\n    static mut errno: *raw mut i32;\n}",
        FragmentKind::Items,
    );
    let ast = &fragment.ast;
    let FragmentRoot::Items(items) = &fragment.root else {
        panic!("an item kind produces an item list");
    };
    assert_eq!(items.len(), 1, "the extern block is one item");
    let ItemKind::ExternBlock(block) = &ast.item(items[0]).kind else {
        panic!("the item is an extern block");
    };
    assert_eq!(
        block.items.len(),
        2,
        "both declarations inside the block are reachable"
    );
    assert_eq!(ast.item_arena().len(), 3, "the block and its two items");
}

#[test]
fn an_item_list_walks_every_item() {
    let (_, fragment) = walked(
        "struct Point { x: i32, y: i32 }\nfunc norm(value: Point) -> i32 { 0 }",
        FragmentKind::Items,
    );
    let ast = &fragment.ast;
    let FragmentRoot::Items(items) = &fragment.root else {
        panic!("an item kind produces an item list");
    };
    assert_eq!(items.len(), 2, "both items are in the list");
    assert_eq!(ast.item_arena().len(), 2, "neither item is left out");
    assert_eq!(ast.field_arena().len(), 2, "both fields are walked");
}

#[test]
fn a_statement_list_walks_every_statement() {
    let (_, fragment) = walked("let a = 1; a = 2; return a;", FragmentKind::Stmts);
    let ast = &fragment.ast;
    let FragmentRoot::Stmts(stmts) = &fragment.root else {
        panic!("a statement kind produces a statement list");
    };
    assert_eq!(stmts.len(), 3, "all three statements are in the list");
    assert_eq!(ast.stmt_arena().len(), 3, "neither statement is left out");
}

#[test]
fn a_path_fragment_walks_its_generic_arguments() {
    let (_, fragment) = walked("pkg::Vec<i32, A>::new", capture(CaptureKind::Path));
    let FragmentRoot::Path(path) = &fragment.root else {
        panic!("the fragment root is a path");
    };
    assert_eq!(
        path.segments.len(),
        2,
        "the path keeps every segment after the root"
    );
    assert!(
        path.args.is_none(),
        "the arguments belong to the segment that wrote them"
    );
    assert!(
        path.segments.iter().any(|segment| segment.args.is_some()),
        "the generic arguments of a segment are kept"
    );
    assert_eq!(
        fragment.ast.type_arena().len(),
        2,
        "both generic arguments are walked"
    );
}

#[test]
fn an_attribute_fragment_walks_its_arguments() {
    let (_, fragment) = walked(
        "@cfg(target.os == \"linux\" && feature(\"std\"))",
        capture(CaptureKind::Attr),
    );
    let FragmentRoot::Attr(attribute) = &fragment.root else {
        panic!("the fragment root is an attribute");
    };
    let args = attribute
        .args
        .as_ref()
        .expect("the attribute has arguments");
    assert_eq!(args.args.len(), 1, "the cfg predicate is an argument");
}

#[test]
fn owned_roots_walk_an_empty_arena() {
    for (source, kind) in [
        ("answer", capture(CaptureKind::Ident)),
        ("42", capture(CaptureKind::Literal)),
        ("public", capture(CaptureKind::Vis)),
        ("[a, b]", capture(CaptureKind::Tt)),
    ] {
        let (_, fragment) = walked(source, kind);
        assert_eq!(
            fragment.ast.item_arena().len()
                + fragment.ast.expr_arena().len()
                + fragment.ast.type_arena().len(),
            0,
            "the owned root {source:?} owns no arena nodes"
        );
    }
}

#[test]
fn a_fragment_from_two_files_passes_reachability_without_cohesion() {
    let fixture = Fixture::new("a");
    let mut tokens = fixture.tokens();
    tokens.extend(fixture.tokens_of(" + b"));
    let fragment = try_parse_fragment(
        capture(CaptureKind::Expr),
        &tokens,
        StopSet::default(),
        &fixture.interner,
    )
    .expect("the combined tokens parse as one expression");
    assert_fragment_invariants(&fragment);

    let FragmentRoot::Expr(root) = fragment.root else {
        panic!("the fragment root is an expression");
    };
    let span = fragment.ast.expr(root).span;
    assert!(
        fixture.map.file_of(span).is_some(),
        "the fragment root span names a registered file"
    );
}
