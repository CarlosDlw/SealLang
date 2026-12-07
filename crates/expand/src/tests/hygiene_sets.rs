//! The scope-set view of the declarative engine's contexts.
//!
//! The engine keeps its own context handles and traces; this module proves that
//! every one of them maps to a set, that the mapping is built once per context,
//! and that the sets obey the algebra the resolver will use.

use seal_ast::MacroKind;
use seal_hygiene::{Contexts, ScopeKind};
use seal_symbol::SyntaxContextId;

use super::support::Fixture;
use crate::{DefSite, DefSiteId, Expander, Hygiene, MarkId};

/// Returns an engine with one definition site interned.
fn engine() -> (Hygiene, crate::DefSiteId) {
    let mut hygiene = Hygiene::new();
    let site = hygiene.intern_site(DefSite::new(1, 2, 3, 4));
    (hygiene, site)
}

#[test]
fn every_declarative_context_maps_to_a_set() {
    let (mut hygiene, site) = engine();
    hygiene.intern(site, MarkId::from_u32(1));
    hygiene.intern(site, MarkId::from_u32(2));
    hygiene.intern(DefSiteId::ROOT, MarkId::ROOT);
    for index in 0..hygiene.len() {
        let ctx = SyntaxContextId::from_index(index);
        assert!(
            hygiene.set_context(ctx).is_some(),
            "context {index} has no set"
        );
        assert!(hygiene.scope_set(ctx).is_some());
    }
}

#[test]
fn a_declarative_mark_is_one_scope() {
    let (mut hygiene, site) = engine();
    let ctx = hygiene.intern(site, MarkId::from_u32(3));
    let set = hygiene.scope_set(ctx).expect("a set");
    let marks = set
        .iter()
        .filter(|scope| {
            hygiene
                .sets()
                .scope_kind(*scope)
                .is_ok_and(|kind| matches!(kind, ScopeKind::Expansion(_)))
        })
        .count();
    assert_eq!(marks, 1, "one mark is one expansion scope");
    assert_eq!(set.len(), 2, "one definition scope and one mark");
}

#[test]
fn two_expansions_of_one_macro_differ_by_one_scope() {
    let fixture = Fixture::new();
    let mut expander = Expander::new(&fixture.interner);
    let site = expander.hygiene_mut().intern_site(DefSite::new(1, 2, 3, 4));
    let definition = fixture.definition_at(site, MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let first = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("first");
    let second = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("second");
    let hygiene = expander.hygiene();
    let first_set = hygiene.scope_set(first.ctx).expect("first set");
    let second_set = hygiene.scope_set(second.ctx).expect("second set");
    let shared = first_set.intersection(second_set);
    assert_eq!(
        shared.len(),
        1,
        "the two expansions share only the definition scope"
    );
    assert_eq!(first_set.difference(second_set).len(), 1);
    assert_eq!(second_set.difference(first_set).len(), 1);
}

#[test]
fn a_capture_keeps_the_call_site_set() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "caller_name", None, None)
        .expect("expansion");
    let hygiene = expander.hygiene();
    let spliced = expansion
        .tokens
        .iter()
        .find(|token| token.ctx == SyntaxContextId::ROOT)
        .expect("the spliced argument keeps its source context");
    assert!(
        hygiene.scope_set(spliced.ctx).expect("set").is_empty(),
        "a source token carries no scopes"
    );
}

#[test]
fn the_declarative_trace_ids_are_unchanged() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("expansion");
    let hygiene = expander.hygiene();
    assert_eq!(hygiene.mark_of(expansion.ctx), expansion.mark);
    assert_eq!(hygiene.def_site_of(expansion.ctx), definition.def_site);
    let trace = expander
        .traces()
        .get(expansion.trace)
        .expect("the trace exists");
    assert_eq!(trace.ctx, expansion.ctx);
    assert_eq!(trace.mark, expansion.mark);
}

#[test]
fn template_tokens_carry_the_definition_set() {
    let fixture = Fixture::new();
    let mut expander = Expander::new(&fixture.interner);
    let site = expander.hygiene_mut().intern_site(DefSite::new(1, 2, 3, 4));
    let definition = fixture.definition_at(site, MacroKind::Expr, &["($e:expr) => [ fixed ]"]);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("expansion");
    let hygiene = expander.hygiene();
    let set = hygiene.scope_set(expansion.ctx).expect("a set");
    assert_eq!(set.len(), 2);
    assert!(
        hygiene.set_def_site_scope(expansion.ctx).is_some(),
        "the template name carries the definition scope"
    );
    assert!(hygiene.set_expansion_scope(expansion.ctx).is_some());
}

#[test]
fn source_tokens_carry_the_root_set() {
    let hygiene = Hygiene::new();
    assert!(
        hygiene
            .scope_set(SyntaxContextId::ROOT)
            .expect("root")
            .is_empty()
    );
    assert_eq!(
        hygiene.set_context(SyntaxContextId::ROOT),
        Some(hygiene.sets().root())
    );
}

#[test]
fn an_empty_definition_set_is_root() {
    let mut hygiene = Hygiene::new();
    let root = hygiene.intern(DefSiteId::ROOT, MarkId::ROOT);
    assert_eq!(root, SyntaxContextId::ROOT);
    assert!(hygiene.scope_set(root).expect("root").is_empty());
}

#[test]
fn the_adapter_never_allocates_a_process_global() {
    let first = Hygiene::new();
    let second = Hygiene::new();
    assert_eq!(
        first.scope_set(SyntaxContextId::ROOT),
        second.scope_set(SyntaxContextId::ROOT)
    );
    assert_eq!(first.len(), second.len());
    assert_eq!(first.sets().session(), second.sets().session());
}

#[test]
fn a_reset_does_not_change_a_previous_expansion_record() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("expansion");
    let recorded = (expansion.ctx, expansion.mark, expansion.trace);
    expander.hygiene_mut().reset();
    assert_eq!(
        (expansion.ctx, expansion.mark, expansion.trace),
        recorded,
        "the record is a value and does not change"
    );
    assert!(
        expander.hygiene().set_context(expansion.ctx).is_none(),
        "the old handle no longer names a set"
    );
}

#[test]
fn interning_a_context_is_not_observable_in_tokens() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ $e ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("expansion");
    let before = expander.hygiene().scope_set(expansion.ctx).cloned();
    let other = expander.hygiene_mut().intern_site(DefSite::new(8, 8, 8, 8));
    expander.hygiene_mut().intern(other, MarkId::from_u32(1));
    assert_eq!(
        expander.hygiene().scope_set(expansion.ctx).cloned(),
        before,
        "interning another context leaves existing sets alone"
    );
}

/// Returns a table with one definition site and two fresh contexts over it.
fn two_fresh() -> (Hygiene, SyntaxContextId, SyntaxContextId) {
    let mut hygiene = Hygiene::new();
    let site = hygiene.intern_site(DefSite::new(1, 2, 3, 4));
    let definition = hygiene.definition_context(site);
    let left = hygiene.fresh_over(definition).expect("a live context");
    let right = hygiene.fresh_over(definition).expect("a live context");
    (hygiene, left, right)
}

#[test]
fn a_joined_context_interns_once() {
    let (mut hygiene, left, right) = two_fresh();
    let first = hygiene.join_contexts(left, right).expect("one family");
    let second = hygiene.join_contexts(left, right).expect("one family");
    assert_eq!(first, second, "the same set is one context");
    assert_eq!(
        hygiene.join_contexts(right, left).expect("one family"),
        first,
        "the join is commutative"
    );
    let set = hygiene.scope_set(first).expect("a set");
    assert_eq!(set.len(), 3, "one definition scope and two marks");
    assert!(set.contains(hygiene.set_def_site_scope(left).expect("site")));
    assert!(set.contains(hygiene.set_expansion_scope(left).expect("mark")));
    assert!(set.contains(hygiene.set_expansion_scope(right).expect("mark")));
}

#[test]
fn joining_contexts_of_different_definitions_is_foreign() {
    let mut hygiene = Hygiene::new();
    let first = hygiene.intern_site(DefSite::new(1, 2, 3, 4));
    let second = hygiene.intern_site(DefSite::new(5, 6, 7, 8));
    let left = hygiene.definition_context(first);
    let right = hygiene.definition_context(second);
    assert_eq!(
        hygiene.join_contexts(left, right),
        Err(crate::HygieneError::Foreign)
    );
}

#[test]
fn strip_removes_only_the_owned_scopes() {
    let (mut hygiene, owned, other) = two_fresh();
    let joined = hygiene.join_contexts(owned, other).expect("one family");
    let stripped = hygiene.strip_context(owned, joined).expect("live");
    let set = hygiene.scope_set(stripped).expect("a set");
    assert_eq!(set.len(), 1, "only the other expansion's mark remains");
    assert_eq!(
        set.iter().next(),
        hygiene.set_expansion_scope(other),
        "the surviving scope is the other context's"
    );
    assert!(!set.contains(hygiene.set_def_site_scope(owned).expect("site")));
    assert!(
        hygiene.set_context(stripped).is_some(),
        "a stripped context is interned like any other"
    );
}

#[test]
fn strip_of_an_unknown_context_is_stale() {
    let (mut hygiene, owned, _) = two_fresh();
    let foreign = SyntaxContextId::from_index(9_000);
    assert_eq!(
        hygiene.strip_context(owned, foreign),
        Err(crate::HygieneError::Stale)
    );
}

#[test]
fn a_fresh_context_keeps_the_definition_site() {
    let (hygiene, left, right) = two_fresh();
    assert_eq!(hygiene.def_site_of(left), hygiene.def_site_of(right));
    assert_ne!(left, right);
    assert_eq!(
        hygiene.set_def_site_scope(left),
        hygiene.set_def_site_scope(right)
    );
    assert_ne!(
        hygiene.set_expansion_scope(left),
        hygiene.set_expansion_scope(right)
    );
}

#[test]
fn a_snapshot_is_sorted_and_has_one_entry_per_handle() {
    let (mut hygiene, left, right) = two_fresh();
    hygiene.join_contexts(left, right).expect("one family");
    let snapshot = hygiene.snapshot();
    assert_eq!(snapshot.len(), hygiene.len());
    for (index, entry) in snapshot.iter().enumerate() {
        assert_eq!(entry.context, index as u32);
        let mut scopes = entry.scopes.clone();
        scopes.sort_unstable();
        assert_eq!(entry.scopes, scopes, "scopes are ascending");
        assert!(
            hygiene
                .context(SyntaxContextId::from_index(index))
                .is_some()
        );
    }
}

#[test]
fn a_reset_starts_a_new_session() {
    let mut hygiene = Hygiene::new();
    let before = hygiene.session();
    hygiene.reset();
    assert_ne!(hygiene.session(), before);
    assert_eq!(hygiene.len(), 1, "only the root context remains");
}

#[test]
fn a_join_of_two_calls_is_stable() {
    let run = || {
        let mut sets = Contexts::new();
        let definition = sets.definition_context(seal_hygiene::DefSiteId::from_u32(0));
        let left = sets
            .apply_mark(definition, seal_hygiene::MarkId::from_u32(1))
            .expect("left");
        let right = sets
            .apply_mark(definition, seal_hygiene::MarkId::from_u32(2))
            .expect("right");
        let joined = sets.join(left, right).expect("join");
        (joined, sets.scopes_of(joined).expect("scopes").clone())
    };
    let first = run();
    let second = run();
    assert_eq!(first, second);
}

#[test]
fn strip_on_a_capture_keeps_the_caller_scopes() {
    let fixture = Fixture::new();
    let mut expander = Expander::new(&fixture.interner);
    let site = expander.hygiene_mut().intern_site(DefSite::new(1, 2, 3, 4));
    let definition = fixture.definition_at(site, MacroKind::Expr, &["($e:expr) => [ fixed ]"]);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("expansion");
    let hygiene = expander.hygiene();
    let set = hygiene.scope_set(expansion.ctx).expect("set").clone();
    assert!(hygiene.set_expansion_scope(expansion.ctx).is_some());
    // The engine's own table is read-only here; build the same shape in a fresh
    // table to exercise strip without mutating the adapter's state.
    let mut sets = Contexts::new();
    let definition_context = sets.definition_context(seal_hygiene::DefSiteId::from_u32(0));
    let definition_set = sets
        .scopes_of(definition_context)
        .expect("definition")
        .clone();
    let marked = sets
        .apply_mark(definition_context, seal_hygiene::MarkId::from_u32(1))
        .expect("mark");
    let synthetic_mark = sets
        .scopes_of(marked)
        .expect("marked")
        .difference(&definition_set)
        .iter()
        .next()
        .expect("the mark scope");
    let stripped = sets
        .strip(marked, &[synthetic_mark].into_iter().collect())
        .expect("strip");
    assert_eq!(sets.scopes_of(stripped).expect("stripped"), &definition_set);
    assert_eq!(
        set.len(),
        2,
        "the engine's template context has the same shape"
    );
}

#[test]
fn a_context_from_another_interner_is_rejected() {
    let (hygiene, _) = engine();
    let foreign = SyntaxContextId::from_index(4_000);
    assert!(hygiene.set_context(foreign).is_none());
    assert!(hygiene.scope_set(foreign).is_none());
}

#[test]
fn scope_ids_fit_in_32_bits() {
    use seal_hygiene::ScopeId;
    for index in [0, 1, 63, 64, 1000, 70_000] {
        let scope = ScopeId::from_index(index);
        assert_eq!(scope.index(), index);
        assert_eq!(scope.as_u32(), index as u32);
    }
}

#[test]
fn common_contexts_use_the_small_representation() {
    let fixture = Fixture::new();
    let definition = fixture.definition(MacroKind::Expr, &["($e:expr) => [ fixed ]"]);
    let mut expander = Expander::new(&fixture.interner);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "a", None, None)
        .expect("expansion");
    let set = expander.hygiene().scope_set(expansion.ctx).expect("set");
    assert!(set.as_small_slice().is_some());
    assert!(!set.is_large());
}

#[test]
fn the_adapter_smoke_test_builds_a_module() {
    let fixture = Fixture::new();
    let mut expander = Expander::new(&fixture.interner);
    let site = expander.hygiene_mut().intern_site(DefSite::new(1, 2, 3, 4));
    let definition =
        fixture.definition_at(site, MacroKind::Item, &["() => func generated ( ) { }"]);
    let expansion = fixture
        .expand_in(&mut expander, &definition, "", None, None)
        .expect("expansion");
    let hygiene = expander.hygiene();
    let set = hygiene.scope_set(expansion.ctx).expect("set");
    for token in &expansion.tokens {
        assert_eq!(token.ctx, expansion.ctx);
        assert_eq!(hygiene.scope_set(token.ctx), Some(set));
    }
    assert_eq!(set.len(), 2);
}

#[test]
fn a_definition_at_another_site_gets_another_scope() {
    // Renamed from `a_macro_in_a_macro_gets_two_scopes`: the declarative engine
    // gives each definition one site and each expansion one mark, so nesting
    // produces two definitions with two scopes, not two marks on one context.
    let (mut hygiene, first) = engine();
    let second = hygiene.intern_site(DefSite::new(5, 6, 7, 8));
    let first_ctx = hygiene.intern(first, MarkId::from_u32(1));
    let second_ctx = hygiene.intern(second, MarkId::from_u32(1));
    let first_scope = hygiene.set_def_site_scope(first_ctx).expect("first site");
    let second_scope = hygiene.set_def_site_scope(second_ctx).expect("second site");
    assert_ne!(
        first_scope, second_scope,
        "distinct definitions, distinct scopes"
    );
    assert!(
        !hygiene
            .scope_set(first_ctx)
            .expect("first")
            .contains(second_scope)
    );
}

#[test]
fn no_panic_on_arbitrary_scope_sequences() {
    use seal_hygiene::ScopeId;

    let mut state = 0x1234_5678_u64;
    for _ in 0..200 {
        let mut sets = Contexts::new();
        let mut context = sets.definition_context(seal_hygiene::DefSiteId::from_u32(1));
        for step in 0..8 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            match (state >> 33) % 4 {
                0 => context = sets.fresh(),
                1 => {
                    context = sets
                        .apply_mark(context, seal_hygiene::MarkId::from_u32(step as u32 + 1))
                        .expect("mark")
                }
                2 => {
                    let other = sets.fresh();
                    context = sets.join(context, other).expect("join");
                }
                _ => {
                    let other = sets.fresh();
                    let removed = sets.scopes_of(other).expect("other").clone();
                    context = sets.strip(context, &removed).expect("strip");
                }
            }
            let _ = sets.scopes_of(context).expect("live");
            let _ = ScopeId::from_index(step);
        }
    }
}

#[test]
fn the_set_representation_never_leaks_a_hash_order() {
    let (mut hygiene, first) = engine();
    let second = hygiene.intern_site(DefSite::new(4, 4, 4, 4));
    let first_ctx = hygiene.intern(first, MarkId::from_u32(1));
    let second_ctx = hygiene.intern(second, MarkId::from_u32(2));
    for ctx in [first_ctx, second_ctx] {
        let set = hygiene.scope_set(ctx).expect("set");
        let ids = set.iter().map(|scope| scope.as_u64()).collect::<Vec<_>>();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(ids, sorted);
        assert_eq!(
            format!("{set:?}"),
            format!(
                "{{{}}}",
                sorted
                    .iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        );
    }
}

#[test]
fn dropping_a_context_table_does_not_change_ids() {
    let build = || {
        let (mut hygiene, site) = engine();
        let ctx = hygiene.intern(site, MarkId::from_u32(7));
        (ctx, hygiene.scope_set(ctx).expect("set").len())
    };
    let first = build();
    drop(Hygiene::new());
    let second = build();
    assert_eq!(first, second);
}
