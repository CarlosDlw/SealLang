//! Body checking against a frozen header snapshot.

use std::sync::Arc;

use seal_hir::{BodyKind, EmptyHost};
use seal_ty::{CAbiProperties, TyCtxt};

use crate::tests::support::Fixture;

#[test]
fn checking_bodies_against_a_snapshot_matches_the_whole_check() {
    let source = "\
        public func helper(value: i32) -> i32 { value + 1 }\n\
        public func broken() -> i32 { true }\n\
        public func with_closure(value: i32) -> i32 {\n\
            let add = |item: i32| item + 1;\n\
            add(value)\n\
        }\n\
        public trait Shape {\n\
            func area(self) -> i32;\n\
            func label(self) -> i32 { 7 }\n\
        }\n";
    let expected_fixture = Fixture::new(source);
    let (_hir, _results) = expected_fixture.check(64);
    let expected = expected_fixture.diagnostics();
    assert!(
        !expected.is_empty(),
        "the fixture reports the body's mismatch"
    );

    let fixture = Fixture::new(source);
    let (plan, asts) = fixture.shared_package_plan("test");
    let dcx = fixture.snapshot_dcx();
    let interner = fixture.shared_interner();
    let mut host = EmptyHost;
    let snapshot = seal_hir::lower_package_header_snapshot(
        &plan,
        &asts,
        Arc::clone(&dcx),
        Arc::clone(&interner),
        TyCtxt::with_c_abi(CAbiProperties::default()),
        &mut host,
    )
    .expect("the header freezes into a snapshot");
    let declarations = crate::check_declarations(snapshot.hir(), &dcx, interner.as_ref(), 64);
    let owners: Vec<_> = snapshot.body_owners().collect();
    assert!(!owners.is_empty());
    for owner in owners {
        let Some(lowered) = snapshot.lower_body_from_header(owner, &dcx, &mut host) else {
            continue;
        };
        if lowered.hir.body(lowered.body).kind == BodyKind::Closure {
            continue;
        }
        let _ = crate::check_body_against(
            &snapshot,
            &lowered.hir,
            &dcx,
            interner.as_ref(),
            64,
            &declarations,
            lowered.body,
        );
    }

    assert_eq!(fixture.diagnostics(), expected);
}
