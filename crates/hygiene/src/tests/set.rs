//! Set algebra: lattice laws, representation, and ordering.

use crate::ScopeId;
use crate::set::{SMALL_LIMIT, ScopeSet};

use super::{Lcg, set_of};

fn ids(set: &ScopeSet) -> Vec<u32> {
    set.iter().map(|scope| scope.as_u32()).collect()
}

#[test]
fn empty_is_a_subset_of_every_set() {
    let empty = ScopeSet::new();
    for set in [
        set_of(&[]),
        set_of(&[1]),
        set_of(&(0..200).collect::<Vec<_>>()),
    ] {
        assert!(empty.is_subset(&set));
        assert!(!set.is_subset(&empty) || set.is_empty());
    }
}

#[test]
fn a_set_is_a_subset_of_itself() {
    for size in [0, 1, 4, 63, 64, 65, 300] {
        let set = set_of(&(0..size as u32).collect::<Vec<_>>());
        assert!(set.is_subset(&set));
        assert!(set.is_superset(&set));
    }
}

#[test]
fn subset_is_antisymmetric() {
    let mut rng = Lcg::new(0x51ce);
    for _ in 0..200 {
        let left = random_set(&mut rng, 80);
        let right = random_set(&mut rng, 80);
        if left.is_subset(&right) && right.is_subset(&left) {
            assert_eq!(left, right);
        }
    }
}

#[test]
fn subset_is_transitive() {
    let a = set_of(&[1, 2]);
    let b = set_of(&[1, 2, 3]);
    let c = set_of(&[1, 2, 3, 4]);
    assert!(a.is_subset(&b) && b.is_subset(&c));
    assert!(a.is_subset(&c));
}

#[test]
fn union_is_commutative_and_idempotent() {
    let mut rng = Lcg::new(0xabc);
    for _ in 0..100 {
        let left = random_set(&mut rng, 90);
        let right = random_set(&mut rng, 90);
        assert_eq!(left.union(&right), right.union(&left));
        assert_eq!(left.union(&left), left);
    }
}

#[test]
fn intersection_is_commutative_and_idempotent() {
    let mut rng = Lcg::new(0xdef);
    for _ in 0..100 {
        let left = random_set(&mut rng, 90);
        let right = random_set(&mut rng, 90);
        assert_eq!(left.intersection(&right), right.intersection(&left));
        assert_eq!(left.intersection(&left), left);
    }
}

#[test]
fn union_then_subset_holds() {
    let mut rng = Lcg::new(0x1234);
    for _ in 0..100 {
        let left = random_set(&mut rng, 70);
        let right = random_set(&mut rng, 70);
        let union = left.union(&right);
        assert!(left.is_subset(&union));
        assert!(right.is_subset(&union));
        let common = left.intersection(&right);
        assert!(common.is_subset(&left));
        assert!(common.is_subset(&right));
    }
}

#[test]
fn insert_keeps_order() {
    let mut set = ScopeSet::new();
    for scope in [9, 1, 7, 3, 5] {
        set.insert(ScopeId::from_index(scope));
    }
    assert_eq!(ids(&set), [1, 3, 5, 7, 9]);
    assert_eq!(set.as_small_slice().map(|scopes| scopes.len()), Some(5));
}

#[test]
fn remove_absent_is_a_no_op() {
    let mut set = set_of(&[2, 4]);
    set.remove(ScopeId::from_index(3));
    assert_eq!(ids(&set), [2, 4]);
    set.remove(ScopeId::from_index(2));
    assert_eq!(ids(&set), [4]);
}

#[test]
fn comparison_is_total() {
    let mut rng = Lcg::new(0x77);
    for _ in 0..200 {
        let left = random_set(&mut rng, 60);
        let right = random_set(&mut rng, 60);
        let ordering = left.cmp(&right);
        assert_eq!(
            ordering.reverse(),
            right.cmp(&left),
            "comparison must be antisymmetric"
        );
        assert_eq!(ordering.is_eq(), left == right);
    }
}

#[test]
fn the_bitset_and_vector_agree() {
    let mut rng = Lcg::new(0x9999);
    for _ in 0..50 {
        let mut scopes = (0..rng.below(140) as u32).collect::<Vec<u32>>();
        scopes.sort_unstable();
        scopes.dedup();
        let built = scopes.iter().fold(ScopeSet::new(), |mut set, scope| {
            set.insert(ScopeId::from_index(*scope as usize));
            set
        });
        let collected = set_of(&scopes);
        assert_eq!(built, collected);
        assert_eq!(built.len(), scopes.len());
        assert_eq!(ids(&built), scopes);
    }
}

#[test]
fn sixty_four_scopes_switch_representation() {
    let mut set = ScopeSet::new();
    for scope in 0..(SMALL_LIMIT as u32 - 1) {
        set.insert(ScopeId::from_index(scope as usize));
    }
    assert!(!set.is_large(), "63 scopes stay in the small form");
    assert!(set.as_small_slice().is_some());
    set.insert(ScopeId::from_index(SMALL_LIMIT - 1));
    assert!(set.is_large(), "the 64th scope switches to the bitset");
    assert!(set.as_small_slice().is_none());
    assert_eq!(set.len(), SMALL_LIMIT);
}

#[test]
fn sixty_five_scopes_still_answer_subset() {
    let large = set_of(&(0..65).collect::<Vec<_>>());
    let inner = set_of(&(20..50).collect::<Vec<_>>());
    assert!(large.is_large());
    assert!(inner.is_subset(&large));
    assert!(!large.is_subset(&inner));
    let outside = set_of(&[64, 1000]);
    assert!(!outside.is_subset(&large), "scope 1000 is not in the set");
}

#[test]
fn random_sets_obey_the_lattice_laws() {
    let mut rng = Lcg::new(0xfeed);
    for _ in 0..60 {
        let a = random_set(&mut rng, 120);
        let b = random_set(&mut rng, 120);
        let c = random_set(&mut rng, 120);
        assert_eq!(a.union(&b).union(&c), a.union(&b.union(&c)));
        assert_eq!(
            a.intersection(&b).intersection(&c),
            a.intersection(&b.intersection(&c))
        );
        // Absorption.
        assert_eq!(a.union(&a.intersection(&b)), a);
        assert_eq!(a.intersection(&a.union(&b)), a);
    }
}

#[test]
fn debug_output_is_sorted() {
    let set = set_of(&[30, 2, 1000, 64]);
    assert_eq!(format!("{set:?}"), "{2, 30, 64, 1000}");
    let mut large = ScopeSet::new();
    for scope in [100, 1, 65, 3] {
        large.insert(ScopeId::from_index(scope));
    }
    assert_eq!(format!("{large:?}"), "{1, 3, 65, 100}");
}

#[test]
fn clone_and_eq_agree() {
    let mut rng = Lcg::new(0x2222);
    for _ in 0..50 {
        let set = random_set(&mut rng, 100);
        let clone = set.clone();
        assert_eq!(set, clone);
        assert_eq!(format!("{set:?}"), format!("{clone:?}"));
    }
}

#[test]
fn a_large_set_grows_without_changing_representation() {
    // Renamed from the plan's `a_large_set_is_not_rehashed`: the set has no
    // hash table to rehash, so the property to assert is that growth stays in the
    // bitset form and adds words only as the highest scope requires.
    let mut set = ScopeSet::new();
    for step in 0..64 {
        set.insert(ScopeId::from_index(step * 64));
    }
    assert!(set.is_large());
    let words = set.words();
    assert_eq!(words, 64, "scope 63 * 64 needs 64 words");
    for step in 64..80 {
        set.insert(ScopeId::from_index(step * 64));
    }
    assert_eq!(set.len(), 80);
    assert!(set.is_large());
    assert_eq!(set.words(), 80);
    for step in 0..80 {
        assert!(set.contains(ScopeId::from_index(step * 64)));
    }
}

#[test]
fn scopes_are_never_reused_after_reset() {
    let mut contexts = crate::Contexts::new();
    let old_session = contexts.session();
    let old_scope = contexts.definition(crate::DefSiteId::from_u32(1));
    contexts.reset();
    assert_ne!(contexts.session(), old_session);
    // The new table's scope 0 is the root of the new session, so the old
    // identifier names nothing: the session guard rejects it.
    assert!(contexts.scope_kind(old_scope).is_err());
}

/// Builds a random set whose size and scope numbers vary across both forms.
fn random_set(rng: &mut Lcg, max_scope: u64) -> ScopeSet {
    let size = rng.below(130);
    let mut scopes = (0..size)
        .map(|_| rng.below(max_scope) as u32)
        .collect::<Vec<_>>();
    scopes.sort_unstable();
    scopes.dedup();
    set_of(&scopes)
}
