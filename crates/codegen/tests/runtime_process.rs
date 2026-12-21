//! Runs the process ABI contract tests against the embedded runtime archive.
//!
//! The harness is C because the ABI is a C boundary. It is compiled with the
//! host C toolchain, linked against the exact archive bytes embedded in the
//! compiler, and executed as a real process. The harness re-executes itself to
//! test spawn, stdio, signals, process trees, and cleanup without a shell.

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

mod support;

use support::cc::{Compiler, TempDirectory, run};

#[test]
fn the_process_abi_satisfies_its_contract() {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let temp = TempDirectory::new("process");
    let compiler = Compiler::discover();
    let msvc = compiler.is_msvc();
    let archive = temp
        .path()
        .join(if msvc { "seal_rt.lib" } else { "seal_rt.a" });
    fs::write(&archive, seal_codegen::runtime_archive()).expect("the runtime archive is written");

    let source = Path::new(manifest).join("tests/runtime/process.c");
    let include = Path::new(manifest).join("runtime/include");
    let object = temp
        .path()
        .join(if msvc { "process.obj" } else { "process.o" });
    compiler.compile_object(&source, Some(&include), &object);

    let executable = temp.path().join(if cfg!(windows) {
        "process_test.exe"
    } else {
        "process_test"
    });
    let system_libraries: &[&str] = if cfg!(windows) { &["shell32"] } else { &[] };
    compiler.link_with_system_libraries(&[&object], &[&archive], system_libraries, &executable);

    run(&mut Command::new(&executable));
}
