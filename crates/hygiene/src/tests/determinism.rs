//! Identifiers follow call order and nothing depends on hash iteration.

use crate::{ContextId, Contexts, DefSiteId, MarkId};

/// Runs a small script over a table and returns what it allocated.
fn script() -> (Vec<u64>, Vec<u64>, Vec<String>) {
    let mut contexts = Contexts::new();
    let site = contexts.definition_context(DefSiteId::from_u32(3));
    let mut contexts_seen: Vec<ContextId> = vec![contexts.root(), site];
    let mut scope_ids = Vec::new();
    for value in 1..=5 {
        let marked = contexts
            .apply_mark(site, MarkId::from_u32(value))
            .expect("mark");
        contexts_seen.push(marked);
        scope_ids.extend(
            contexts
                .scopes_of(marked)
                .expect("scopes")
                .iter()
                .map(|scope| scope.as_u64()),
        );
    }
    let joined = contexts
        .join(contexts_seen[2], contexts_seen[3])
        .expect("join");
    contexts_seen.push(joined);
    let debug = contexts_seen
        .iter()
        .map(|id| format!("{:?}", contexts.data(*id).expect("live")))
        .collect();
    let ids = contexts_seen.iter().map(|id| id.as_u64()).collect();
    (ids, scope_ids, debug)
}

#[test]
fn two_runs_allocate_the_same_ids() {
    let first = script();
    let second = script();
    assert_eq!(first.0, second.0);
    assert_eq!(first.1, second.1);
    assert_eq!(first.2, second.2);
}

#[test]
fn allocation_order_follows_source_order() {
    let mut contexts = Contexts::new();
    let site = contexts.definition_context(DefSiteId::from_u32(1));
    assert_eq!(site.as_u64(), 1, "root is 0, the definition is 1");
    let marked = contexts
        .apply_mark(site, MarkId::from_u32(1))
        .expect("mark");
    assert_eq!(marked.as_u64(), 2);
    let other = contexts.fresh();
    assert_eq!(other.as_u64(), 3);
}

#[test]
fn no_hash_iteration_affects_a_set() {
    use crate::ScopeId;
    use crate::set::ScopeSet;

    let mut forward = ScopeSet::new();
    let mut backward = ScopeSet::new();
    for scope in 0..10 {
        forward.insert(ScopeId::from_index(scope));
    }
    for scope in (0..10).rev() {
        backward.insert(ScopeId::from_index(scope));
    }
    assert_eq!(forward, backward);
    assert_eq!(format!("{forward:?}"), format!("{backward:?}"));
    assert_eq!(
        forward.union(&backward),
        backward.union(&forward),
        "the union of a set with itself is independent of insertion order"
    );
}

#[test]
fn debug_output_is_stable_across_runs() {
    assert_eq!(format!("{:?}", script().2), format!("{:?}", script().2));
}
