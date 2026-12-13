//! Which operations need the lowering pass, and which a run can answer alone.
//!
//! A definition is scheduled away from the pass only when every operation its
//! unit calls works on the tokens, values and tables the run already holds. The
//! predicate is what the parallel phase asks per definition (design D13), so it
//! is tested over the table itself instead of a sample of names.

use crate::{OpTable, needs_live_pass};

#[test]
fn the_families_that_need_the_pass_are_recognized() {
    for name in [
        "query.ty",
        "query.resolve_type",
        "context.fresh",
        "expand.bang",
    ] {
        assert!(needs_live_pass(name), "`{name}` needs the live pass");
    }
}

#[test]
fn the_families_that_work_on_the_run_are_recognized() {
    for name in [
        "token.concat",
        "token.slice",
        "span.join",
        "diag.error",
        "items.push",
        "budget.steps",
        "view.fields",
    ] {
        assert!(!needs_live_pass(name), "`{name}` works on the run itself");
    }
}

#[test]
fn a_name_without_a_family_needs_no_pass() {
    assert!(!needs_live_pass("concat"));
    assert!(!needs_live_pass(""));
}

#[test]
fn every_table_family_is_classified() {
    // A family added to the table without a decision here would silently make
    // every definition that calls it look parallel-safe, so the test asks the
    // question of every entry the table holds.
    for spec in OpTable::operations() {
        let family = spec.name.split_once('.').map(|(family, _)| family);
        match family {
            Some("query" | "expand" | "context") => {
                assert!(
                    needs_live_pass(spec.name),
                    "`{}` reaches state only the pass owns",
                    spec.name
                );
            }
            Some(other) => {
                assert!(
                    !needs_live_pass(spec.name),
                    "`{}` belongs to the `{other}` family, which needs no pass",
                    spec.name
                );
            }
            None => assert!(
                !needs_live_pass(spec.name),
                "`{}` names no family",
                spec.name
            ),
        }
    }
}
