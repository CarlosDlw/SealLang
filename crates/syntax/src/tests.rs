//! Unit tests for the syntax tree.

use std::sync::Arc;

use seal_diagnostics::{DiagCtxt, SilentEmitter};
use seal_lexer::{Token, TokenKind, lex};
use seal_parser::FragmentKind;
use seal_span::{FileName, SourceMap, Span};
use seal_symbol::Interner;

use crate::{NodeKind, Tree, text};

struct Fixture {
    source_map: Arc<SourceMap>,
    interner: Interner,
    tokens: Vec<Token>,
    source: String,
}

impl Fixture {
    fn new(source: &str) -> Self {
        let source_map = Arc::new(SourceMap::new());
        let file = source_map
            .add_file(FileName::virtual_name("test.sl"), source.to_owned())
            .expect("the fixture registers");
        let file = source_map.file(file).expect("the source map keeps it");
        let interner = Interner::new();
        let dcx = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::clone(&source_map));
        let lexed = lex(&file, &dcx, &interner);
        let tokens = lexed
            .tokens
            .into_iter()
            .filter(|token| token.kind != TokenKind::Eof)
            .collect();
        Self {
            source_map,
            interner,
            tokens,
            source: source.to_owned(),
        }
    }

    fn tree(&self) -> Tree {
        Tree::build(FragmentKind::Item, &self.tokens, &self.interner)
            .expect("the fixture is one item")
    }

    fn print(&self, tree: &Tree, node: crate::NodeId) -> String {
        text(tree, node, &self.source_map, &self.interner)
    }

    /// Returns the fixture's tokens with every span replaced by one span.
    fn generated(&self) -> Vec<Token> {
        let span = self
            .tokens
            .first()
            .map_or_else(Span::default, |token| token.span);
        self.tokens
            .iter()
            .map(|token| Token {
                kind: token.kind,
                span,
                preceded_by_newline: token.preceded_by_newline,
                ctx: token.ctx,
            })
            .collect()
    }
}

fn nodes(tree: &Tree) -> Vec<crate::NodeId> {
    (0..256)
        .map(crate::NodeId::from_u32)
        .filter(|id| tree.node(*id).is_some())
        .collect()
}

mod extent {
    use super::*;

    #[test]
    fn every_node_extent_is_a_token_range() {
        let fixture = Fixture::new("struct A { x: i32, y: bool }");
        let tree = fixture.tree();
        for id in nodes(&tree) {
            let range = tree.range(id).expect("every node has a range");
            assert!(range.lo() <= range.hi());
            assert!(range.hi() as usize <= tree.tokens().len());
        }
    }

    #[test]
    fn every_view_node_has_an_extent() {
        let fixture = Fixture::new("func f(a: i32) -> i32 { let b = a + 1; b }");
        let tree = fixture.tree();
        let mut seen = 0;
        for id in nodes(&tree) {
            assert!(!tree.node(id).expect("a node").range.is_empty());
            seen += 1;
        }
        assert!(seen > 5, "the fixture exposes more than an item");
    }

    #[test]
    fn a_child_range_is_inside_its_parent() {
        let fixture = Fixture::new("struct A { x: i32 }");
        let tree = fixture.tree();
        for id in nodes(&tree) {
            let outer = tree.range(id).expect("a range");
            for child in tree.children(id) {
                assert!(outer.contains_range(tree.range(*child).expect("a child range")));
            }
        }
    }

    #[test]
    fn children_are_in_source_order() {
        let fixture = Fixture::new("func f(a: i32, b: bool) { let c = a; }");
        let tree = fixture.tree();
        for id in nodes(&tree) {
            let children = tree.children(id);
            for pair in children.windows(2) {
                assert!(
                    tree.range(pair[0]).expect("range").lo()
                        <= tree.range(pair[1]).expect("range").lo()
                );
            }
        }
    }

    #[test]
    fn an_item_extent_includes_its_prefix() {
        let fixture = Fixture::new("public @deprecated struct A { x: i32 }");
        let tree = fixture.tree();
        let root = tree.roots()[0];
        let printed = fixture.print(&tree, root);
        assert!(
            printed.starts_with("public @deprecated struct"),
            "{printed}"
        );
    }

    #[test]
    fn an_item_extent_includes_its_terminator() {
        let fixture = Fixture::new("use core::mem;");
        let tree = fixture.tree();
        let printed = fixture.print(&tree, tree.roots()[0]);
        assert!(printed.ends_with(';'), "{printed}");
    }

    #[test]
    fn a_generated_decl_has_extents_despite_shared_spans() {
        let fixture = Fixture::new("struct A { x: i32 }");
        let tokens = fixture.generated();
        let tree = Tree::build(FragmentKind::Item, &tokens, &fixture.interner)
            .expect("the generated text is one item");
        let ranges: Vec<_> = nodes(&tree)
            .into_iter()
            .map(|id| tree.range(id).expect("a range"))
            .collect();
        assert!(ranges.iter().any(|range| range.len() > 1));
        assert!(ranges.iter().any(|range| *range != ranges[0]));
    }

    #[test]
    fn reference_pattern_nodes_record_their_walker_detail() {
        let fixture = Fixture::new(
            "func f(value: *mut i32) -> i32 { match value { &mut ref mut named => named } }",
        );
        let tree = fixture.tree();
        let details: Vec<String> = nodes(&tree)
            .into_iter()
            .filter(|id| tree.kind(*id) == Some(NodeKind::Pattern))
            .filter_map(|id| tree.detail(id))
            .map(|detail| fixture.interner.resolve(detail).to_owned())
            .collect();
        assert!(
            details.iter().any(|detail| detail == "reference"),
            "the reference pattern node is recorded: {details:?}"
        );
        assert!(
            details.iter().any(|detail| detail == "binding"),
            "the inner binding node is recorded: {details:?}"
        );
    }

    #[test]
    fn a_function_fixture_exposes_every_construct() {
        let fixture = Fixture::new("func f(a: i32) -> i32 { let b = a + 1; match b { _ => 0 } }");
        let tree = fixture.tree();
        let kinds: Vec<NodeKind> = nodes(&tree)
            .into_iter()
            .filter_map(|id| tree.kind(id))
            .collect();
        for kind in [
            NodeKind::Block,
            NodeKind::Stmt,
            NodeKind::Expr,
            NodeKind::Type,
            NodeKind::Pattern,
        ] {
            assert!(kinds.contains(&kind), "the fixture exposes {kind}");
        }
    }

    #[test]
    fn an_extent_indexes_only_its_own_fragment() {
        let fixture = Fixture::new("struct A { x: i32 }");
        let tree = fixture.tree();
        let length = tree.tokens().len() as u32;
        for id in nodes(&tree) {
            assert!(tree.range(id).expect("a range").hi() <= length);
        }
    }
}

mod tree {
    use super::*;

    #[test]
    fn the_tree_is_lossless_for_every_fixture() {
        let fixture = Fixture::new("struct A { /* kept */ x: i32 }");
        let tree = fixture.tree();
        let printed = fixture.print(&tree, tree.roots()[0]);
        assert_eq!(printed, fixture.source);
    }

    #[test]
    fn a_generated_tree_prints_canonically() {
        let fixture = Fixture::new("struct A { x: i32 }");
        let tokens = fixture.generated();
        let tree = Tree::build(FragmentKind::Item, &tokens, &fixture.interner)
            .expect("the generated text is one item");
        let root = tree.roots()[0];
        let printed = fixture.print(&tree, root);
        assert_eq!(printed, "struct A { x: i32 }");
    }

    #[test]
    fn a_node_reports_its_parent() {
        let fixture = Fixture::new("struct A { x: i32 }");
        let tree = fixture.tree();
        let root = tree.roots()[0];
        for child in tree.children(root) {
            assert_eq!(tree.node(*child).expect("a child").parent, Some(root));
        }
    }

    #[test]
    fn a_node_kind_tag_is_stable_and_additive() {
        assert_eq!(NodeKind::Struct.tag(), 1);
        assert_eq!(NodeKind::Error.tag(), 35);
        let other = NodeKind::Other(fixture_symbol());
        assert!(other.tag() > NodeKind::Error.tag());
    }

    fn fixture_symbol() -> seal_symbol::Symbol {
        Interner::new().intern("future")
    }

    #[test]
    fn a_declaration_root_is_the_first_root() {
        let fixture = Fixture::new("public struct A { x: i32 }");
        let tree = fixture.tree();
        assert_eq!(tree.kind(tree.roots()[0]), Some(NodeKind::Struct));
    }
}

mod members {
    use super::*;

    fn root_kind(source: &str, kind: FragmentKind) -> NodeKind {
        let fixture = Fixture::new(source);
        let tree = Tree::build(kind, &fixture.tokens, &fixture.interner)
            .expect("the member fragment parses");
        tree.kind(tree.roots()[0]).expect("the tree has a root")
    }

    #[test]
    fn a_member_fragment_root_is_the_member_node() {
        for (source, kind, expected) in [
            ("x: i32", FragmentKind::Field, NodeKind::Field),
            ("i32", FragmentKind::Field, NodeKind::TupleField),
            ("Variant", FragmentKind::Variant, NodeKind::Variant),
            ("value: i32", FragmentKind::Param, NodeKind::Param),
            (
                "T: Copy",
                FragmentKind::GenericParam,
                NodeKind::GenericParam,
            ),
            (
                "where T: Copy",
                FragmentKind::WhereClause,
                NodeKind::WhereClause,
            ),
            ("@deprecated", FragmentKind::Attribute, NodeKind::Attribute),
        ] {
            assert_eq!(
                root_kind(source, kind),
                expected,
                "{source:?} has a {expected} root"
            );
        }
    }
}

mod parser {
    use super::*;

    #[test]
    fn trivia_is_recovered_for_a_fragment() {
        let fixture = Fixture::new("struct A { /* comment */ x: i32 }");
        let tree = fixture.tree();
        let printed = fixture.print(&tree, tree.roots()[0]);
        assert!(printed.contains("/* comment */"), "{printed}");
    }

    #[test]
    fn a_fragment_without_source_text_has_no_trivia() {
        let fixture = Fixture::new("struct A { x: i32 }");
        let tokens = fixture.generated();
        let tree = Tree::build(FragmentKind::Item, &tokens, &fixture.interner)
            .expect("the generated text is one item");
        let printed = fixture.print(&tree, tree.roots()[0]);
        assert!(!printed.contains("/*"), "{printed}");
    }

    #[test]
    fn a_strict_item_rejects_a_trailing_token() {
        let fixture = Fixture::new("struct A {} struct B {}");
        let result = Tree::build(FragmentKind::Item, &fixture.tokens, &fixture.interner);
        assert!(result.is_err());
    }
}

mod syntax {
    use super::*;

    #[test]
    fn a_decl_parses_into_a_tree() {
        let fixture = Fixture::new("func f() {}");
        let tree = fixture.tree();
        assert_eq!(tree.kind(tree.roots()[0]), Some(NodeKind::Func));
        assert!(!tree.is_empty());
    }

    #[test]
    fn a_failed_decl_is_an_error_node() {
        let fixture = Fixture::new("struct");
        let tree = Tree::build_lossy(FragmentKind::Item, &fixture.tokens, &fixture.interner);
        assert_eq!(tree.kind(tree.roots()[0]), Some(NodeKind::Error));
        assert!(tree.error().is_some());
    }

    #[test]
    fn a_tree_holds_its_tokens() {
        let fixture = Fixture::new("const A: i32 = 1;");
        let tree = fixture.tree();
        assert_eq!(tree.tokens().len(), fixture.tokens.len());
        assert_eq!(
            tree.tokens_of(tree.roots()[0]).expect("root tokens").len(),
            tree.tokens().len()
        );
    }

    #[test]
    fn children_are_reachable_by_index() {
        let fixture = Fixture::new("struct A { x: i32 }");
        let tree = fixture.tree();
        let root = tree.roots()[0];
        for (index, child) in tree.children(root).iter().enumerate() {
            assert_eq!(tree.children(root)[index], *child);
        }
    }

    #[test]
    fn a_region_parameter_is_a_generic_parameter_node() {
        let fixture = Fixture::new("struct Held<'a, T> { value: *'a T }");
        let tree = fixture.tree();
        let root = tree.roots()[0];
        let generics = tree
            .children(root)
            .iter()
            .copied()
            .find(|id| tree.kind(*id) == Some(NodeKind::Generics))
            .expect("the declaration has a parameter list");
        let params: Vec<_> = tree
            .children(generics)
            .iter()
            .copied()
            .filter(|id| tree.kind(*id) == Some(NodeKind::GenericParam))
            .collect();
        assert_eq!(params.len(), 2, "the region and the type parameter");
        assert_eq!(fixture.print(&tree, params[0]), "'a");
        assert_eq!(fixture.print(&tree, params[1]), "T");
    }

    #[test]
    fn a_where_clause_with_only_outlives_is_a_node() {
        let fixture = Fixture::new("func f<'a, 'b>() where 'a: 'b {}");
        let tree = fixture.tree();
        let root = tree.roots()[0];
        let clause = tree
            .children(root)
            .iter()
            .copied()
            .find(|id| tree.kind(*id) == Some(NodeKind::WhereClause))
            .expect("the function has a where clause");
        assert_eq!(fixture.print(&tree, clause), "where 'a: 'b");
    }

    #[test]
    fn const_parameters_and_arguments_are_walked_and_printed() {
        let fixture = Fixture::new("struct Buffer<const N: usize> { data: [u8; N] }");
        let tree = fixture.tree();
        let root = tree.roots()[0];
        let generics = tree
            .children(root)
            .iter()
            .copied()
            .find(|id| tree.kind(*id) == Some(NodeKind::Generics))
            .expect("the declaration has a parameter list");
        let params: Vec<_> = tree
            .children(generics)
            .iter()
            .copied()
            .filter(|id| tree.kind(*id) == Some(NodeKind::GenericParam))
            .collect();
        assert_eq!(params.len(), 1);
        assert_eq!(fixture.print(&tree, params[0]), "const N: usize");
        assert!(
            tree.children(params[0])
                .iter()
                .any(|id| tree.kind(*id) == Some(NodeKind::Type)),
            "the declared scalar type is walked"
        );

        let fixture = Fixture::new("func take(value: Buffer<4>) {}");
        let tree = fixture.tree();
        let printed: Vec<String> = nodes(&tree)
            .into_iter()
            .filter(|id| tree.kind(*id) == Some(NodeKind::Type))
            .map(|id| fixture.print(&tree, id))
            .collect();
        assert!(
            printed.iter().any(|text| text == "Buffer<4>"),
            "the const argument is part of the type extent: {printed:?}"
        );
    }

    #[test]
    fn a_deep_tree_does_not_overflow_the_printer() {
        let source = format!("const A: i32 = {}1{};", "(".repeat(64), ")".repeat(64));
        let fixture = Fixture::new(&source);
        let tree = fixture.tree();
        let printed = fixture.print(&tree, tree.roots()[0]);
        assert!(printed.starts_with("const A"));
    }
}
