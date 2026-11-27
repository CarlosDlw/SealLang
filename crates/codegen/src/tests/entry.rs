//! Entry-point validation and the resolved exit contract.
//!
//! These tests call the validator directly, so they can hand it a descriptor
//! that disagrees with the program. Every disagreement must be an internal
//! error: a wrong descriptor can never become a process status.

use seal_def::DefId;
use seal_hir::Protocol;
use seal_ty::Instance;

use crate::entry::{self, EntryExit};
use crate::error::{CodegenError, EntryPointError};
use crate::tests::support::{front_end, function_ir, lowered_entry_module_ir};

const CUSTOM: &str = "\
enum Outcome { Failure } \
impl EntryReturn for Outcome { \
    func into_exit_code(self: Outcome) -> i32 { 3 } \
} \
func main() -> Outcome { Outcome::Failure }";

/// A conversion plus a scalar entry, so both are present in one program.
const SCALAR: &str = "\
enum Outcome { Failure } \
impl EntryReturn for Outcome { \
    func into_exit_code(self: Outcome) -> i32 { 3 } \
} \
func main() -> i32 { 7 }";

/// A generic conversion: only the specialization a body calls is collected.
const GENERIC: &str = "\
struct Wrapper<T> { value: T } \
impl<T> EntryReturn for Wrapper<T> { \
    func into_exit_code(self: Wrapper<T>) -> i32 { 3 } \
} \
func main() -> Wrapper<i32> { Wrapper { value: 0 } }";

/// Returns the conversion implementation the fixture declares.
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

fn internal(error: CodegenError, fragment: &str) {
    match error {
        CodegenError::Internal(message) => assert!(
            message.contains(fragment),
            "expected an internal error containing {fragment:?}, got {message:?}"
        ),
        other => panic!("expected an internal error containing {fragment:?}, got {other:?}"),
    }
}

#[test]
fn the_legacy_path_accepts_the_two_scalar_forms() {
    let compiled = front_end("func main() -> i32 { 7 }");
    let entry = entry::validate(&compiled.hir, &compiled.mono, None)
        .expect("`i32` needs no resolved contract");
    assert_eq!(entry.exit, EntryExit::I32);

    let compiled = front_end("func main() { }");
    let entry = entry::validate(&compiled.hir, &compiled.mono, None)
        .expect("unit needs no resolved contract");
    assert_eq!(entry.exit, EntryExit::Unit);
}

#[test]
fn the_legacy_path_rejects_every_other_return_type() {
    for source in [
        "func main() -> i64 { 1 as i64 }",
        "func main() -> bool { true }",
        "struct Plain { value: i32 } func main() -> Plain { Plain { value: 1 } }",
        CUSTOM,
    ] {
        let compiled = front_end(source);
        let error = entry::validate(&compiled.hir, &compiled.mono, None)
            .expect_err("only `i32` and `()` need no resolved contract");
        assert!(
            matches!(
                error,
                CodegenError::EntryPoint(EntryPointError::ReturnType(_))
            ),
            "expected a return-type rejection for {source}, got {error:?}"
        );
    }
}

#[test]
fn the_wrapper_calls_the_conversion_once_and_allocates_nothing() {
    let compiled = front_end(CUSTOM);
    let conversion = Instance::new(
        conversion(&compiled.hir),
        compiled.hir.ty_ctxt().empty_substs(),
    );
    let ir = lowered_entry_module_ir(&compiled, EntryExit::Convert(conversion));
    let wrapper = function_ir(&ir, "main");
    assert_eq!(
        wrapper.matches("call i32 @").count(),
        1,
        "the wrapper makes exactly one call:\n{wrapper}"
    );
    assert!(
        wrapper.contains("seal.Outcome.into_exit_code"),
        "the wrapper calls the resolved conversion:\n{wrapper}"
    );
    assert!(
        !wrapper.contains("malloc") && !wrapper.contains("@seal_rt"),
        "the conversion path allocates nothing and calls no runtime helper:\n{wrapper}"
    );
    assert!(
        wrapper.contains("ret i32 %"),
        "the wrapper returns the converted status:\n{wrapper}"
    );
}

#[test]
fn a_unit_descriptor_for_an_i32_entry_is_internal() {
    let compiled = front_end("func main() -> i32 { 7 }");
    let error = entry::validate(&compiled.hir, &compiled.mono, Some(EntryExit::Unit))
        .expect_err("the descriptor disagrees with the body");
    internal(error, "the entry exit descriptor says `()`");
}

#[test]
fn an_i32_descriptor_for_a_unit_entry_is_internal() {
    let compiled = front_end("func main() { }");
    let error = entry::validate(&compiled.hir, &compiled.mono, Some(EntryExit::I32))
        .expect_err("the descriptor disagrees with the body");
    internal(error, "the entry exit descriptor says `i32`");
}

#[test]
fn a_conversion_descriptor_for_a_scalar_entry_is_internal() {
    let compiled = front_end(SCALAR);
    let conversion = Instance::new(
        conversion(&compiled.hir),
        compiled.hir.ty_ctxt().empty_substs(),
    );
    assert!(
        compiled.mono.id_of(conversion).is_some(),
        "the concrete conversion is collected"
    );
    let error = entry::validate(
        &compiled.hir,
        &compiled.mono,
        Some(EntryExit::Convert(conversion)),
    )
    .expect_err("a scalar entry needs no conversion");
    internal(error, "names a scalar entry return");
}

#[test]
fn a_conversion_missing_from_the_program_is_internal() {
    let compiled = front_end(GENERIC);
    // The collected instance carries the arguments the entry needs; the impl's
    // own, unsubstituted arguments never match it.
    let conversion = Instance::new(
        conversion(&compiled.hir),
        compiled.hir.ty_ctxt().empty_substs(),
    );
    assert_eq!(compiled.mono.id_of(conversion), None);
    let error = entry::validate(
        &compiled.hir,
        &compiled.mono,
        Some(EntryExit::Convert(conversion)),
    )
    .expect_err("the conversion is absent from the program");
    internal(error, "missing from the monomorphized program");
}
