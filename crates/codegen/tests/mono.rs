//! Debug metadata survives the `.sealmono` round trip.

mod support;

use inkwell::context::Context;
use seal_codegen::{Emit, emit_object_from_bitcode};
use seal_session::OptLevel;

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn optimized_units_keep_dwarf_in_the_object() {
    let output = support::TempOutput::new("debug-O2.sealmono");
    support::compile(
        "func main() -> i32 { 0 }\n",
        output.path(),
        Emit::Mono,
        OptLevel::O2,
        true,
    )
    .expect("the frontend archive is written");
    let archive = seal_metadata::read_archive_file(output.path()).expect("valid archive");
    let object = support::TempOutput::new("debug-O2.o");
    let triple = seal_target::host_triple();
    emit_object_from_bitcode(
        archive.module(0).expect("one CGU"),
        object.path(),
        triple.as_str(),
        2,
    )
    .expect("the optimized unit generates an object");

    let bytes = std::fs::read(object.path()).expect("the object is readable");
    for section in [
        b".debug_info".as_slice(),
        b".debug_abbrev".as_slice(),
        b".debug_line".as_slice(),
        b".debug_str".as_slice(),
    ] {
        assert!(
            contains(&bytes, section),
            "the optimized object is missing {}",
            String::from_utf8_lossy(section)
        );
    }
}

#[test]
fn debug_info_round_trips_through_the_frontend_archive() {
    let output = support::TempOutput::new("debug.sealmono");
    support::compile(
        "func main() -> i32 { 0 }\n",
        output.path(),
        Emit::Mono,
        OptLevel::O0,
        true,
    )
    .expect("the frontend archive is written");
    let archive = seal_metadata::read_archive_file(output.path()).expect("valid archive");
    let context = Context::create();
    let module = seal_llvm_ffi::parse_bitcode(&context, archive.module(0).expect("one CGU"))
        .expect("the unit parses");
    assert!(
        module.get_flag("Debug Info Version").is_some(),
        "LLVM strips all debug metadata when the module flag is absent"
    );
    assert!(module.get_flag("Dwarf Version").is_some());
}
