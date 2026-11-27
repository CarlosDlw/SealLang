//! Lowering of custom `Deref` and `DerefMut` calls.
//!
//! Type checking records the protocol call. Lowering must emit exactly one
//! reference-producing call, store its result in a temporary, and continue from
//! the dereference of that temporary.

use crate::body::Body;
use crate::place::{Place, Projection};
use crate::rvalue::{CallTarget, Rvalue};

use super::support::{assignment, function, lower_clean};

const WRAPPER_MUT: &str = "\
struct Wrapper { value: i32 } \
impl Deref for Wrapper { \
    type Target = i32; \
    func deref(self: *Wrapper) -> *i32 { &(*self).value } \
} \
impl DerefMut for Wrapper { \
    func deref_mut(self: *mut Wrapper) -> *mut i32 { &mut (*self).value } \
}";

fn assignments(body: &Body) -> Vec<(&Place, &Rvalue)> {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .map(assignment)
        .collect()
}

fn is_call(
    fixture: &super::support::Fixture,
    hir: &seal_hir::Hir,
    rvalue: &Rvalue,
    name: &str,
) -> bool {
    let Rvalue::Call { target, .. } = rvalue else {
        return false;
    };
    let CallTarget::Direct { instance, .. } = target else {
        return false;
    };
    fixture.symbol(hir.definitions().name(instance.def)) == name
}

#[test]
fn a_custom_dereference_read_calls_deref_once_and_reads_its_reference() {
    let source = format!(
        "{WRAPPER_MUT} func main() -> i32 {{ let value = Wrapper {{ value: 7 }}; *value }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    let (call_place, _) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
        .copied()
        .expect("the read calls Deref::deref");
    assert_eq!(
        values
            .iter()
            .filter(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref"))
            .count(),
        1,
        "the protocol call runs exactly once"
    );

    let (target, rvalue) = values
        .iter()
        .find(|(place, _)| place.expect_local() == Body::return_local())
        .expect("the return place is written");
    assert!(target.is_whole());
    let Rvalue::Use(crate::operand::Operand::Copy(place)) = rvalue else {
        panic!("the read copies the dereferenced place");
    };
    assert_eq!(place.expect_local(), call_place.expect_local());
    assert_eq!(place.projections(), [Projection::Deref]);
}

#[test]
fn a_custom_dereference_write_calls_deref_mut_and_writes_through_its_reference() {
    let source = format!(
        "{WRAPPER_MUT} func main() {{ let mut value = Wrapper {{ value: 1 }}; *value = 2; }}"
    );
    let (fixture, hir, mir) = lower_clean(&source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    let (call_place, _) = values
        .iter()
        .find(|(_, rvalue)| is_call(&fixture, &hir, rvalue, "deref_mut"))
        .copied()
        .expect("the write calls DerefMut::deref_mut");
    let deref = Place::with_projections(call_place.expect_local(), vec![Projection::Deref]);
    assert!(
        values.iter().any(|(place, rvalue)| {
            *place == &deref
                && matches!(
                    rvalue,
                    Rvalue::Use(crate::operand::Operand::Constant(
                        crate::operand::Constant::Int { value: 2, .. }
                    ))
                )
        }),
        "the assignment writes through the returned pointer"
    );
    assert!(
        values
            .iter()
            .all(|(_, rvalue)| !is_call(&fixture, &hir, rvalue, "deref")),
        "an exclusive write does not call Deref::deref"
    );
}

#[test]
fn plain_reference_and_raw_dereferences_emit_no_protocol_call() {
    let source = "\
        func main() -> i32 { \
            let value = 42; \
            let reference: *i32 = &value; \
            let raw: *raw i32 = reference as *raw i32; \
            *reference + unsafe { *raw } \
        }";
    let (fixture, hir, mir) = lower_clean(source);
    let body = function(&fixture, &hir, &mir, "main");
    let values = assignments(body);
    assert!(
        values.iter().all(|(_, rvalue)| {
            !matches!(rvalue, Rvalue::Call { .. })
                || (!is_call(&fixture, &hir, rvalue, "deref")
                    && !is_call(&fixture, &hir, rvalue, "deref_mut"))
        }),
        "built-in dereferences must not lower to protocol calls"
    );
}
