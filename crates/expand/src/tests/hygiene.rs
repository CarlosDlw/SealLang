//! Syntax contexts, marks, and definition sites.

use seal_ast::MacroKind;
use seal_symbol::SyntaxContextId;

use super::support::Fixture;
use crate::{DefSite, DefSiteId, Expander, Hygiene, MarkId};

#[test]
fn root_context_is_stable() {
    let hygiene = Hygiene::new();
    assert_eq!(SyntaxContextId::ROOT.index(), 0);
    assert!(SyntaxContextId::ROOT.is_root());
    assert_eq!(
        SyntaxContextId::from_index(0),
        SyntaxContextId::ROOT,
        "index zero is the root context"
    );
    assert_eq!(hygiene.mark_of(SyntaxContextId::ROOT), MarkId::ROOT);
    assert_eq!(hygiene.def_site_of(SyntaxContextId::ROOT), DefSiteId::ROOT);
    assert!(hygiene.context(SyntaxContextId::ROOT).is_some());
    assert!(hygiene.is_empty());
}

#[test]
fn two_expansions_get_distinct_marks() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let first = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("first expansion");
    let second = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("second expansion");
    assert_ne!(first.mark, second.mark);
    assert_ne!(first.ctx, second.ctx);
    assert_eq!(first.mark.as_u32() + 1, second.mark.as_u32());
}

#[test]
fn the_same_mark_is_reused_within_one_expansion() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ 1 , 2 ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("expansion");
    for token in &expansion.tokens {
        assert_eq!(
            token.ctx, expansion.ctx,
            "every body token shares one context"
        );
    }
    assert_eq!(
        expander.hygiene().mark_of(expansion.ctx),
        expansion.mark,
        "the context names the expansion's mark"
    );
}

#[test]
fn a_context_interns_by_def_site_and_mark() {
    let mut hygiene = Hygiene::new();
    let site = hygiene.intern_site(DefSite::new(1, 2, 3, 4));
    let other = hygiene.intern_site(DefSite::new(1, 2, 3, 5));
    assert_ne!(site, other);
    assert_eq!(hygiene.site(site), Some(DefSite::new(1, 2, 3, 4)));
    let first = hygiene.intern(site, MarkId::from_u32(7));
    let again = hygiene.intern(site, MarkId::from_u32(7));
    let different = hygiene.intern(other, MarkId::from_u32(7));
    assert_eq!(first, again, "the same pair names the same context");
    assert_ne!(
        first, different,
        "a different site names a different context"
    );
    assert_eq!(hygiene.mark_of(first), MarkId::from_u32(7));
    assert_eq!(hygiene.def_site_of(first), site);
    let info = hygiene.context(first).expect("the context is interned");
    assert_eq!(info.mark, MarkId::from_u32(7));
    assert_eq!(info.def_site, site);
}

#[test]
fn a_capture_keeps_its_context() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let original = fixture.tokens("value")[0];
    let expansion = fixture.call(&definition, "value").ok();
    let captured = expansion
        .tokens
        .iter()
        .find(|token| token.kind == original.kind)
        .expect("the capture is emitted");
    assert_eq!(captured.ctx, original.ctx);
    assert_eq!(captured.span, original.span);
}

#[test]
fn a_body_token_gets_the_expansion_context() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["() => [ 1 ]"]);
    let expansion = fixture.call(&definition, "").ok();
    let body = expansion
        .tokens
        .iter()
        .find(|token| matches!(token.kind, seal_lexer::TokenKind::Int { value: 1, .. }))
        .expect("the body token is emitted");
    assert_eq!(body.ctx, expansion.ctx);
    assert!(!body.ctx.is_root());
    assert_eq!(expansion.mark, MarkId::from_u32(1));
}

#[test]
fn a_hash_name_gets_the_caller_context() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["() => [ #value ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let (caller, _) = expander.hygiene_mut().fresh(DefSiteId::ROOT);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "", Some(caller), None)
        .expect("expansion");
    let name = expansion
        .tokens
        .iter()
        .find(|token| token.kind == seal_lexer::TokenKind::Ident(fixture.interner.intern("value")))
        .expect("the caller name is emitted");
    assert_eq!(name.ctx, caller, "`#name` resolves at the call site");
    assert_ne!(name.ctx, expansion.ctx);
}

#[test]
fn marks_are_allocated_in_source_order() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let mut marks = Vec::new();
    for _ in 0..4 {
        let expansion = fixture
            .expand_in(&mut expander, &definition, "a", None, None)
            .expect("expansion");
        marks.push(expansion.mark.as_u32());
    }
    assert_eq!(marks, vec![1, 2, 3, 4]);
}

#[test]
fn a_second_run_allocates_the_same_marks() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut first = Expander::new(&fixture.interner);
    let a = fixture
        .expand_in(&mut first, &definition, "a", None, None)
        .expect("first run");
    let b = fixture
        .expand_in(&mut first, &definition, "b", None, None)
        .expect("first run");
    let mut second = Expander::new(&fixture.interner);
    let c = fixture
        .expand_in(&mut second, &definition, "a", None, None)
        .expect("second run");
    let d = fixture
        .expand_in(&mut second, &definition, "b", None, None)
        .expect("second run");
    assert_eq!((a.mark, b.mark), (c.mark, d.mark));
    assert_eq!((a.ctx, b.ctx), (c.ctx, d.ctx));
}
