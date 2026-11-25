//! Default type arguments end to end: every spelling reaches one instance.

use seal_def::DefKind;

use crate::tests::support::collect_clean;

#[test]
fn partial_full_and_inferred_turbofish_reuse_one_instance() {
    let source = "\
struct Pair<T, U = i32> { first: T, second: U } \
impl<T, U> Pair<T, U> { \
    func new(first: T, second: U) -> Pair<T, U> { Pair { first: first, second: second } } \
} \
func partial() -> Pair<bool> { Pair::<bool>::new(true, 1) } \
func full() -> Pair<bool> { Pair::<bool, i32>::new(true, 2) } \
func inferred() -> Pair<bool> { Pair::new(true, 3) } \
func main() -> i32 { \
    let a = partial(); let b = full(); let c = inferred(); \
    a.second + b.second + c.second \
}";
    let (fixture, hir, _mir, program) = collect_clean(source);
    let new = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Function && fixture.symbol(data.name) == "new")
        .map(|(id, _)| id)
        .expect("the associated function is declared");

    let instances: Vec<_> = program
        .instances()
        .iter()
        .filter(|instance| instance.instance.def == new)
        .collect();
    assert_eq!(
        instances.len(),
        1,
        "one complete argument list, one instance: {:?}",
        crate::tests::support::names(&fixture, &hir, &program)
    );
    assert_eq!(
        hir.ty_ctxt().substs_args(instances[0].instance.args).len(),
        2,
        "the instance stores the complete argument list"
    );
}
