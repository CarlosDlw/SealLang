//! Sharing one body between the unit that lowered it and the table that runs it.
//!
//! A compiled definition keeps its bodies and the interpreter's table refers to
//! the same allocations, so a table built before a definition compiled grows by an
//! append instead of lowering everything again. These tests check both halves of
//! that contract: an appended body is the same allocation, and an edit through the
//! table never writes into another owner's copy.

use std::sync::Arc;

use seal_def::DefId;

use super::support::{function, lower_clean_in_core};
use crate::body::Body;
use crate::id::BodyId;
use crate::mir::Mir;

#[test]
fn an_appended_body_is_the_allocation_that_was_pushed() {
    let (fixture, hir, mir) = lower_clean_in_core("func add(a: i32, b: i32) -> i32 { a + b }");
    let shared = Arc::new(function(&fixture, &hir, &mir, "add").clone());

    let mut table = Mir::new();
    let id = table.push_shared(Arc::clone(&shared));
    assert_eq!(
        id,
        BodyId::from_u32(0).expect("the first body is index zero")
    );
    assert!(
        Arc::ptr_eq(&shared, &table.bodies[id]),
        "the table refers to the body the caller lowered"
    );
    let found = table.body_of(shared.owner).expect("the owner is indexed");
    assert!(
        std::ptr::eq(found, shared.as_ref()),
        "a lookup answers the same allocation, not a copy"
    );
}

#[test]
fn a_hundred_shared_bodies_stay_one_allocation_each() {
    // The reason a table of definitions is linear: appending copies a pointer, and
    // a lookup by owner is a hash read. Nothing here grows with the table's size.
    let (fixture, hir, mir) = lower_clean_in_core("func f() -> i32 { 1 }");
    let template = function(&fixture, &hir, &mir, "f").clone();
    let base = template.owner;

    let mut table = Mir::new();
    let mut kept: Vec<Arc<Body>> = Vec::new();
    for index in 0..100u32 {
        let shared = Arc::new(Body {
            owner: offset(base, index),
            ..template.clone()
        });
        table.push_shared(Arc::clone(&shared));
        kept.push(shared);
    }
    assert_eq!(table.bodies().len(), 100);
    for shared in &kept {
        let found = table.body_of(shared.owner).expect("every owner is indexed");
        assert!(
            std::ptr::eq(found, shared.as_ref()),
            "the table copied a body instead of sharing it"
        );
    }
}

#[test]
fn editing_a_shared_body_copies_it() {
    let (fixture, hir, mir) = lower_clean_in_core("func f(n: i32) -> i32 { n + 1 }");
    let shared = Arc::new(function(&fixture, &hir, &mir, "f").clone());
    let mut table = Mir::new();
    table.push_shared(Arc::clone(&shared));

    let edited = table
        .body_mut(shared.owner)
        .expect("the table holds the body");
    edited.blocks.clear();
    assert!(
        !shared.blocks.is_empty(),
        "the unit that lowered the body still has it whole"
    );
    assert!(
        table
            .body_of(shared.owner)
            .expect("the table still holds it")
            .blocks
            .is_empty(),
        "the table's copy is the edited one"
    );
}

/// Returns the definition handle `index` after `base`.
///
/// A body is keyed by the definition that owns it, so a generated table needs
/// distinct owners; the index is only an identity here and names no declaration.
fn offset(base: DefId, index: u32) -> DefId {
    DefId::from_u32(base.index() + index).expect("a representable definition index")
}
