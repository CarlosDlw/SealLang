//! Retained-memory policy: weights, LRU eviction, and invisible recomputation.
//!
//! A weighted record declares the bytes its value keeps alive. Under pressure the
//! table drops the least-recently-used weighted record, never the key being
//! inserted and never an unweighted one. Eviction is a size decision, not a
//! semantic one: the value is pure, so a later request recomputes the same value
//! and the same fingerprint.

use seal_hash::{Fingerprint, StableHasher};
use seal_query::{Dependency, QueryDb, QueryKey, QueryKind, QueryOutput};

/// Returns the fingerprint of `text`, standing in for a semantic result.
fn fingerprint(text: &str) -> Fingerprint {
    let mut hasher = StableHasher::new();
    hasher.write_str(text);
    hasher.finish()
}

/// Runs one weighted query, inserting `text` when it is not resident.
fn retained(db: &QueryDb, name: &str, text: &str, weight: u64) -> seal_query::QueryOutcome<String> {
    db.query_with_retained(
        QueryKey::new(QueryKind::MacroExpansion, name),
        std::iter::empty::<Dependency>(),
        |_| weight,
        || Ok(QueryOutput::new(text.to_owned(), fingerprint(text))),
    )
    .expect("the query succeeds")
}

/// Runs one unweighted query, inserting `text` when it is not resident.
fn unweighted(db: &QueryDb, name: &str, text: &str) -> seal_query::QueryOutcome<String> {
    db.query(
        QueryKey::new(QueryKind::MacroExpansion, name),
        std::iter::empty::<Dependency>(),
        || Ok(QueryOutput::new(text.to_owned(), fingerprint(text))),
    )
    .expect("the query succeeds")
}

#[test]
fn an_expansion_is_evicted_under_pressure() {
    let db = QueryDb::new();
    db.set_retained_budget(15);
    retained(&db, "first", "a", 10);
    assert_eq!(db.resident_bytes(), 10);
    assert_eq!(db.len(), 1);

    retained(&db, "second", "b", 10);

    assert_eq!(
        db.resident_bytes(),
        10,
        "the oldest weighted record made room for the new one"
    );
    assert_eq!(db.len(), 1, "one weighted record fits the budget");
    assert_eq!(db.stats().evicted, 1);
}

#[test]
fn recomputation_after_eviction_is_byte_identical() {
    let db = QueryDb::new();
    let before = retained(&db, "call", "tokens", 8);
    db.evict_one();

    let after = retained(&db, "call", "tokens", 8);

    assert!(after.executed(), "the evicted value was recomputed");
    assert_eq!(&***before.value(), &***after.value());
    assert_eq!(
        before.fingerprint(),
        after.fingerprint(),
        "the recomputation produces the same semantic result"
    );
}

#[test]
fn an_evicted_fingerprint_is_recomputed_unchanged() {
    let db = QueryDb::new();
    let before = retained(&db, "call", "tokens", 8);
    db.evict_one();

    let after = retained(&db, "call", "tokens", 8);

    assert_eq!(
        before.fingerprint(),
        after.fingerprint(),
        "eviction cannot change what the program means"
    );
    assert!(
        !after.backdated(),
        "a record with no predecessor is not a backdating"
    );
}

#[test]
fn the_key_being_inserted_is_not_evicted() {
    let db = QueryDb::new();
    db.set_retained_budget(10);
    retained(&db, "first", "a", 10);

    // The budget is full; inserting `second` evicts `first`, not the value the
    // caller just asked for.
    retained(&db, "second", "b", 10);

    let second = db
        .query_with_retained::<String, _, _>(
            QueryKey::new(QueryKind::MacroExpansion, "second"),
            std::iter::empty::<Dependency>(),
            |_| 10,
            || unreachable!("the inserted key is resident"),
        )
        .expect("the query succeeds");
    assert!(!second.executed(), "the inserted key survived");
    let first = db
        .query_with_retained::<String, _, _>(
            QueryKey::new(QueryKind::MacroExpansion, "first"),
            std::iter::empty::<Dependency>(),
            |_| 10,
            || Ok(QueryOutput::new("a".to_owned(), fingerprint("a"))),
        )
        .expect("the query succeeds");
    assert!(first.executed(), "the older record was the victim");
}

#[test]
fn an_unweighted_record_is_never_evicted() {
    let db = QueryDb::new();
    db.set_retained_budget(10);
    unweighted(&db, "unweighted", "kept");
    assert_eq!(
        db.resident_bytes(),
        0,
        "an unweighted value retains nothing the policy counts"
    );

    for (name, text) in [("first", "a"), ("second", "b"), ("third", "c")] {
        retained(&db, name, text, 10);
        assert_eq!(db.len(), 2, "the unweighted record survives pressure");
    }

    let kept = db
        .query::<String, _>(
            QueryKey::new(QueryKind::MacroExpansion, "unweighted"),
            std::iter::empty::<Dependency>(),
            || unreachable!("the unweighted record is resident"),
        )
        .expect("the query succeeds");
    assert!(!kept.executed(), "the unweighted record was not a victim");
    assert_eq!(&***kept.value(), "kept");
}

#[test]
fn eviction_keeps_resident_bytes_under_the_budget() {
    let db = QueryDb::new();
    db.set_retained_budget(25);

    for (name, weight) in [("a", 9), ("b", 9), ("c", 9), ("d", 9), ("e", 4)] {
        retained(&db, name, name, weight);
        assert!(
            db.resident_bytes() <= 25,
            "{} bytes resident after {name}",
            db.resident_bytes()
        );
    }
    assert!(db.stats().evicted > 0, "the budget forced evictions");
}

#[test]
fn the_victim_is_the_least_recently_used() {
    let db = QueryDb::new();
    db.set_retained_budget(20);
    retained(&db, "first", "a", 10);
    retained(&db, "second", "b", 10);

    retained(&db, "third", "c", 10);

    // Reading a dependency does not touch the record, so the probe cannot
    // change what it observes.
    assert!(db.query_dependency(&call("first")).is_err(), "the victim");
    assert!(db.query_dependency(&call("second")).is_ok());
    assert!(db.query_dependency(&call("third")).is_ok());
}

#[test]
fn a_hit_updates_recency() {
    let db = QueryDb::new();
    db.set_retained_budget(20);
    retained(&db, "first", "a", 10);
    retained(&db, "second", "b", 10);
    // Using the older record makes it the more recently used one.
    retained(&db, "first", "a", 10);

    retained(&db, "third", "c", 10);

    assert!(
        db.query_dependency(&call("first")).is_ok(),
        "the hit moved the first record out of the eviction order"
    );
    assert!(
        db.query_dependency(&call("second")).is_err(),
        "the untouched record was the victim"
    );
}

/// Returns the key the helpers use for `name`.
fn call(name: &str) -> QueryKey {
    QueryKey::new(QueryKind::MacroExpansion, name)
}

#[test]
fn a_dependent_of_an_evicted_key_recomputes() {
    let db = QueryDb::new();
    let value = retained(&db, "call", "tokens", 8);
    let call = QueryKey::new(QueryKind::MacroExpansion, "call");
    let dependency = db.query_dependency(&call).expect("the call is resident");
    let dependent = QueryKey::new(QueryKind::TypeckBody, "body");
    let text = format!("checked:{}", value.value());
    let first = db
        .query(dependent.clone(), [dependency.clone()], || {
            Ok(QueryOutput::new(text.clone(), fingerprint(&text)))
        })
        .expect("the dependent query succeeds");
    assert!(first.executed());

    db.evict_one();

    let second = db
        .query(dependent, [dependency], || {
            Ok(QueryOutput::new(text.clone(), fingerprint(&text)))
        })
        .expect("the dependent query succeeds");
    assert!(
        second.executed(),
        "a missing dependency cannot be validated"
    );
    assert_eq!(first.fingerprint(), second.fingerprint());
}

#[test]
fn a_record_larger_than_the_budget_is_kept_alone() {
    let db = QueryDb::new();
    db.set_retained_budget(4);
    retained(&db, "huge", "a", 10);

    assert_eq!(
        db.resident_bytes(),
        10,
        "the only record is kept even though it is over budget"
    );
    assert_eq!(db.stats().evicted, 0, "there was nothing else to evict");

    retained(&db, "next", "b", 10);
    assert_eq!(db.len(), 1, "the next insert evicts the oversized record");
    assert_eq!(db.resident_bytes(), 10);
    assert_eq!(db.stats().evicted, 1);
}

#[test]
fn the_budget_is_not_part_of_the_key() {
    let db = QueryDb::new();
    db.set_retained_budget(100);
    retained(&db, "call", "tokens", 10);

    db.set_retained_budget(10);
    let again = retained(&db, "call", "tokens", 10);

    assert!(
        !again.executed(),
        "changing the policy does not change the answer"
    );
    assert_eq!(db.stats().hits, 1);
}

#[test]
fn lowering_the_budget_evicts_to_fit() {
    let db = QueryDb::new();
    db.set_retained_budget(100);
    retained(&db, "first", "a", 10);
    retained(&db, "second", "b", 10);
    retained(&db, "third", "c", 10);

    db.set_retained_budget(10);

    assert_eq!(db.resident_bytes(), 10);
    assert_eq!(db.len(), 1, "only the most recent record fits");
    assert_eq!(db.stats().evicted, 2);
}

#[test]
fn clearing_forgets_the_retained_bytes() {
    let db = QueryDb::new();
    retained(&db, "call", "tokens", 10);

    db.clear();

    assert_eq!(db.resident_bytes(), 0);
    assert!(db.is_empty());
}

#[test]
fn evicting_without_weighted_records_reports_nothing() {
    let db = QueryDb::new();
    unweighted(&db, "plain", "value");

    assert!(db.evict_one().is_none());
    assert_eq!(db.stats().evicted, 0);
    assert_eq!(db.len(), 1, "the unweighted record stays");
}
