//! Explicit monomorphization roots.
//!
//! The driver names the entry conversion explicitly, because no body mentions
//! it: the wrapper calls it after the entry point returns. Without a root the
//! instance would be missing from the program, and code generation would fail
//! on a symbol it could not declare.

use seal_def::DefId;
use seal_hir::Protocol;
use seal_ty::{Instance, IntTy};

use crate::tests::support::Fixture;
use crate::{MonoItem, instance_name};

/// A generic conversion whose payload has a destructor.
const GENERIC: &str = "\
struct Token { value: i32 } \
impl Drop for Token { \
  func drop(self: *mut Token) { let _ = self; } \
} \
struct Wrapper<T> { value: T } \
impl<T> EntryReturn for Wrapper<T> { \
  func into_exit_code(self: Wrapper<T>) -> i32 { let _ = Token { value: 1 }; 2 } \
} \
func main() -> Wrapper<Token> { Wrapper { value: Token { value: 1 } } }";

/// Returns the impl method the entry conversion would select.
///
/// The trait declaration is not enough: it has no body, so it cannot be a
/// monomorphization root. The implementation is the only callable definition.
fn conversion(hir: &seal_hir::Hir) -> DefId {
    let trait_def = hir.protocol_trait(Protocol::EntryReturn);
    let declaration = hir.protocol_defs().into_exit_code();
    hir.trait_impls()
        .iter()
        .filter(|implementation| implementation.trait_ref.trait_def == trait_def)
        .flat_map(|implementation| implementation.methods.iter())
        .find(|(name, _)| *name == hir.definitions().name(declaration))
        .map(|(_, definition)| *definition)
        .expect("the fixture implements the entry conversion")
}

#[test]
fn a_root_collects_an_instance_no_body_mentions() {
    let fixture = Fixture::new(GENERIC);
    let (hir, without, with) = fixture.collect_with_and_without_roots(|hir| {
        let argument = hir.ty_ctxt().int_ty(IntTy::I32);
        vec![Instance::new(
            conversion(hir),
            hir.ty_ctxt().substs(&[argument]),
        )]
    });
    let instance = Instance::new(
        conversion(&hir),
        hir.ty_ctxt().substs(&[hir.ty_ctxt().int_ty(IntTy::I32)]),
    );

    assert_eq!(
        without.id_of(instance),
        None,
        "the entry point body never calls the conversion"
    );
    let id = with
        .id_of(instance)
        .expect("the explicit root is collected");
    assert!(
        matches!(with.items()[id.index() as usize], MonoItem::Function(collected) if collected == instance)
    );
    let body = &with.instance(id).body;
    assert_eq!(body.arg_count, 1, "the conversion takes the entry value");
    assert_eq!(
        instance_name(&hir, fixture.interner(), instance),
        "into_exit_code<i32>"
    );

    assert_eq!(
        with.drop_glues().len(),
        without.drop_glues().len() + 1,
        "the destructor inside the conversion body is collected with the root"
    );
    fixture.assert_clean();
}

fn function_items(program: &crate::MonoProgram) -> usize {
    program
        .items()
        .iter()
        .filter(|item| matches!(item, MonoItem::Function(_)))
        .count()
}

#[test]
fn a_duplicate_root_is_idempotent() {
    let fixture = Fixture::new(GENERIC);
    let (hir, without, with) = fixture.collect_with_and_without_roots(|hir| {
        let instance = Instance::new(
            conversion(hir),
            hir.ty_ctxt().substs(&[hir.ty_ctxt().int_ty(IntTy::I32)]),
        );
        vec![instance, instance, instance]
    });
    assert_eq!(
        with.instances().len(),
        without.instances().len() + 1,
        "a repeated root adds one instance, not one per occurrence"
    );
    assert_eq!(
        function_items(&with),
        function_items(&without) + 1,
        "the duplicate root adds no second function item"
    );
    let _ = hir;
    fixture.assert_clean();
}
