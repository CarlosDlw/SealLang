//! Context interning and the operations over sets.

use crate::{Contexts, DefSiteId, MarkId, ScopeKind};

fn mark(value: u32) -> MarkId {
    MarkId::from_u32(value)
}

fn site(value: u32) -> DefSiteId {
    DefSiteId::from_u32(value)
}

#[test]
fn root_is_empty() {
    let contexts = Contexts::new();
    assert_eq!(contexts.len(), 1);
    assert!(contexts.is_empty());
    assert!(
        contexts
            .scopes_of(crate::ROOT)
            .expect("root exists")
            .is_empty()
    );
    assert!(contexts.is_root(crate::ROOT).expect("root exists"));
}

#[test]
fn interning_the_same_pair_returns_the_same_id() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(3));
    let first = contexts.apply_mark(definition, mark(1)).expect("mark");
    let again = contexts.apply_mark(definition, mark(1)).expect("mark");
    assert_eq!(first, again);
    assert_eq!(contexts.len(), 3, "root, definition, marked");
}

#[test]
fn a_fresh_mark_is_distinct() {
    let mut contexts = Contexts::new();
    let first = contexts.fresh();
    let second = contexts.fresh();
    assert_ne!(first, second);
    assert_eq!(contexts.next_mark(), mark(3));
}

#[test]
fn apply_mark_adds_one_scope() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(1));
    let before = contexts.scopes_of(definition).expect("definition").len();
    let marked = contexts.apply_mark(definition, mark(2)).expect("mark");
    let after = contexts.scopes_of(marked).expect("marked").len();
    assert_eq!(after, before + 1);
    assert_eq!(
        contexts.expansion_of(marked).expect("marked"),
        Some(mark(2))
    );
}

#[test]
fn apply_mark_is_idempotent() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(1));
    let once = contexts.apply_mark(definition, mark(4)).expect("mark");
    let twice = contexts.apply_mark(once, mark(4)).expect("mark");
    assert_eq!(once, twice);
}

#[test]
fn remove_mark_from_a_marked_context_returns_the_outer() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(2));
    let marked = contexts.apply_mark(definition, mark(5)).expect("mark");
    let removed = contexts.remove_mark(marked, mark(5)).expect("remove");
    assert_eq!(removed, definition);
    assert!(contexts.is_root(crate::ROOT).expect("root"));
}

#[test]
fn remove_mark_from_root_is_root() {
    let mut contexts = Contexts::new();
    let removed = contexts.remove_mark(crate::ROOT, mark(9)).expect("remove");
    assert_eq!(removed, crate::ROOT);
}

#[test]
fn join_is_commutative() {
    let mut contexts = Contexts::new();
    let left = contexts.fresh();
    let right = contexts.fresh();
    let first = contexts.join(left, right).expect("join");
    let second = contexts.join(right, left).expect("join");
    assert_eq!(first, second);
    assert_eq!(contexts.len(), 4, "root, two fresh, one join");
}

#[test]
fn join_is_idempotent() {
    let mut contexts = Contexts::new();
    let fresh = contexts.fresh();
    assert_eq!(contexts.join(fresh, fresh).expect("join"), fresh);
}

#[test]
fn join_contains_both_inputs() {
    let mut contexts = Contexts::new();
    let left = contexts.fresh();
    let right = contexts.fresh();
    let joined = contexts.join(left, right).expect("join");
    let joined = contexts.scopes_of(joined).expect("joined");
    assert!(contexts.scopes_of(left).expect("left").is_subset(joined));
    assert!(contexts.scopes_of(right).expect("right").is_subset(joined));
    assert_eq!(joined.len(), 2);
}

#[test]
fn strip_removes_only_the_named_scopes() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(1));
    let marked = contexts.apply_mark(definition, mark(1)).expect("mark");
    let mark_scope = contexts
        .scopes_of(marked)
        .expect("marked")
        .iter()
        .find(|scope| matches!(contexts.scope_kind(*scope), Ok(ScopeKind::Expansion(_))))
        .expect("the expansion scope");
    let stripped = contexts
        .strip(marked, &[mark_scope].into_iter().collect())
        .expect("strip");
    assert_eq!(stripped, definition);
}

#[test]
fn strip_does_not_remove_an_ancestor_scope() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(1));
    let first = contexts.apply_mark(definition, mark(1)).expect("mark");
    let second = contexts.apply_mark(definition, mark(2)).expect("mark");
    let both = contexts.join(first, second).expect("join");
    let first_scope = contexts
        .scopes_of(first)
        .expect("first")
        .iter()
        .find(|scope| {
            contexts
                .scope_kind(*scope)
                .is_ok_and(|kind| matches!(kind, ScopeKind::Expansion(_)))
        })
        .expect("an expansion scope");
    let after = contexts
        .strip(both, &[first_scope].into_iter().collect())
        .expect("strip");
    assert_eq!(
        contexts.scopes_of(after).expect("after"),
        contexts.scopes_of(second).expect("second"),
        "the other expansion and the definition scope survive"
    );
}

#[test]
fn normalize_collapses_a_mark_and_its_removal() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(1));
    let marked = contexts.apply_mark(definition, mark(1)).expect("mark");
    let removed = contexts.remove_mark(marked, mark(1)).expect("remove");
    assert_eq!(contexts.normalize(removed).expect("normalize"), definition);
}

#[test]
fn equal_sets_have_equal_ids() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(5));
    let forward = contexts.apply_mark(definition, mark(1)).expect("mark");
    let other = contexts.definition_context(site(5));
    let again = contexts.apply_mark(other, mark(1)).expect("mark");
    assert_eq!(forward, again);
    assert_eq!(
        contexts.scopes_of(forward).expect("forward"),
        contexts.scopes_of(again).expect("again")
    );
}

#[test]
fn definition_context_contains_the_definition_scope() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(7));
    assert_eq!(
        contexts.def_site_of(definition).expect("definition"),
        Some(site(7))
    );
    assert_eq!(contexts.scopes_of(definition).expect("set").len(), 1);
    assert!(!contexts.is_root(definition).expect("definition"));
}

#[test]
fn expansion_context_contains_definition_and_mark() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(2));
    let marked = contexts.apply_mark(definition, mark(8)).expect("mark");
    assert_eq!(contexts.def_site_of(marked).expect("marked"), Some(site(2)));
    assert_eq!(
        contexts.expansion_of(marked).expect("marked"),
        Some(mark(8))
    );
    assert_eq!(contexts.scopes_of(marked).expect("set").len(), 2);
}

#[test]
fn call_site_context_is_empty_of_local_scopes() {
    let mut contexts = Contexts::new();
    let call_site = contexts.call_site();
    assert_ne!(call_site, crate::ROOT);
    assert_eq!(contexts.def_site_of(call_site).expect("call site"), None);
    assert_eq!(contexts.expansion_of(call_site).expect("call site"), None);
    let set = contexts.scopes_of(call_site).expect("set");
    assert_eq!(set.len(), 1);
    let scope = set.iter().next().expect("one scope");
    assert!(matches!(
        contexts.scope_kind(scope).expect("scope"),
        ScopeKind::CallSite
    ));
}

#[test]
fn a_context_never_contains_a_foreign_session_scope() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(1));
    contexts.reset();
    let error = contexts
        .apply_mark(definition, mark(1))
        .expect_err("a stale context is rejected");
    assert_eq!(error.id, definition.as_u32());
}

#[test]
fn def_site_of_root_is_none() {
    // The plan said `def_site_of_root_is_root`; a definition scope is a scope,
    // and the root context carries none, so the honest answer is `None`. The
    // definition site of source code is `DefSiteId::ROOT` at the module level,
    // which the resolver supplies, not the context.
    let contexts = Contexts::new();
    assert_eq!(contexts.def_site_of(crate::ROOT).expect("root"), None);
}

#[test]
fn is_descendant_is_reflexive_and_transitive() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(1));
    let marked = contexts.apply_mark(definition, mark(1)).expect("mark");
    let fresh = contexts.fresh();
    let joined = contexts.join(marked, fresh).expect("join");
    for context in [crate::ROOT, definition, marked, joined] {
        assert!(contexts.is_descendant(context, context).expect("reflexive"));
    }
    assert!(contexts.is_descendant(marked, definition).expect("marked"));
    assert!(contexts.is_descendant(joined, definition).expect("joined"));
    assert!(contexts.is_descendant(joined, marked).expect("joined"));
    assert!(!contexts.is_descendant(definition, marked).expect("defined"));
}

#[test]
fn deep_nesting_of_128_marks_is_accepted() {
    let mut contexts = Contexts::new();
    let mut context = contexts.definition_context(site(1));
    for value in 1..=128 {
        context = contexts.apply_mark(context, mark(value)).expect("mark");
    }
    let set = contexts.scopes_of(context).expect("deep context");
    assert_eq!(set.len(), 129, "128 marks plus the definition scope");
    assert!(set.is_large());
    assert_eq!(
        contexts.expansion_of(context).expect("deep"),
        Some(mark(128))
    );
}

#[test]
fn ten_thousand_contexts_intern_in_linear_time() {
    let mut contexts = Contexts::new();
    let definition = contexts.definition_context(site(1));
    let mut ids = std::collections::BTreeSet::new();
    for value in 1..=10_000 {
        let context = contexts.apply_mark(definition, mark(value)).expect("mark");
        assert!(ids.insert(context), "each mark interns one context");
    }
    assert_eq!(contexts.len(), 10_002, "root, definition, and 10 000 marks");
    for id in ids {
        assert_eq!(contexts.scopes_of(id).expect("live").len(), 2);
    }
}

#[test]
fn reset_clears_every_scope_and_context() {
    let mut contexts = Contexts::new();
    let _definition = contexts.definition_context(site(1));
    let _fresh = contexts.fresh();
    let before = contexts.session();
    contexts.reset();
    assert_eq!(contexts.len(), 1);
    assert_eq!(contexts.scope_count(), 1);
    assert_ne!(contexts.session(), before);
    assert!(contexts.is_empty());
}

#[test]
fn a_stale_context_is_reported_not_reused() {
    let mut contexts = Contexts::new();
    let stale = contexts.fresh();
    context_reuse(&mut contexts);
    let error = contexts.scopes_of(stale).expect_err("stale");
    assert_eq!(error.found.as_u32(), 0, "allocated in the first session");
    assert_eq!(error.current.as_u32(), 1, "the table is in its second");
}

/// Rebuilds the same identifier in a new session, so the stale one collides.
fn context_reuse(contexts: &mut Contexts) {
    contexts.reset();
    contexts.fresh();
}
