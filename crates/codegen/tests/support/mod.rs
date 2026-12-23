//! Shared harness for code generation integration tests.
//!
//! Every test runs the real front end (lex, parse, HIR, type checking, MIR,
//! borrow checking, and monomorphization) before lowering, so a code generation
//! result that depends on an earlier invariant cannot be tested in isolation.
//!
//! Not every test binary uses every helper, hence the module-wide allowance.

#![allow(dead_code)]

pub(crate) mod cc;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use seal_codegen::{CodegenError, CodegenInput, CodegenOptions, Emit, EntryExit, HarnessKind};
use seal_def::{PackageId, PackageInstanceId};
use seal_hir::{
    CfgEnvironment, MainDefinition, ModulePath, PackagePlan, PackagePlanDependency,
    PackagePlanEntry, PackagePlanFile,
};
use seal_index::Idx;
use seal_session::{OptLevel, Options, Session};
use seal_span::{FileId, FileName};
use seal_version::Edition;

static NEXT_OUTPUT: AtomicU32 = AtomicU32::new(0);

/// A unique temporary artifact path removed on drop.
pub(crate) struct TempOutput(PathBuf);

impl TempOutput {
    /// Reserves a unique path with `suffix` for this process.
    pub(crate) fn new(suffix: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "seal-codegen-test-{}-{}-{suffix}",
            std::process::id(),
            NEXT_OUTPUT.fetch_add(1, Ordering::Relaxed)
        ));
        Self(path)
    }

    /// Returns the reserved path.
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempOutput {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Native libraries and linker arguments for one code generation request.
#[derive(Clone, Debug, Default)]
pub(crate) struct LinkOptions {
    pub(crate) libraries: Vec<String>,
    pub(crate) search_paths: Vec<PathBuf>,
    pub(crate) link_args: Vec<OsString>,
}

/// One code generation request for the test harness.
struct CompileRequest<'a> {
    source: &'a str,
    core: Option<(&'a str, &'a str)>,
    output: &'a Path,
    emit: Emit,
    opt_level: OptLevel,
    debug_info: bool,
    target: seal_target::TargetTriple,
    runtime_archive: Option<PathBuf>,
    links: LinkOptions,
    harness: Option<HarnessKind>,
    cfg: CfgEnvironment,
    /// Whether to resolve the entry exit contract before monomorphization.
    ///
    /// The legacy helpers leave this off, so they keep exercising the
    /// historical `i32`/`()` acceptance path.
    resolve_entry_return: bool,
}

/// The minimal `core::ptr` module that exports `drop_in_place`.
const CORE_PTR_SOURCE: &str = "\
module ptr;

public unsafe func drop_in_place<T: ?Sized>(pointer: *mut T) {
  unsafe { __drop_in_place(pointer); }
}
";

/// The minimal `core::mem` module that exports `forget`.
const CORE_MEM_SOURCE: &str = "\
module mem;

public func forget<T>(value: T) {
  __forget(value);
}
";

/// Compiles `source` for the host target with native link inputs.
pub(crate) fn compile_with_links(
    source: &str,
    output: &Path,
    emit: Emit,
    opt_level: OptLevel,
    debug_info: bool,
    links: LinkOptions,
) -> Result<(), CodegenError> {
    compile_for_target_with_runtime_and_links(CompileRequest {
        source,
        core: None,
        output,
        emit,
        opt_level,
        debug_info,
        target: seal_target::host_triple(),
        runtime_archive: None,
        links,
        harness: None,
        cfg: CfgEnvironment::default(),
        resolve_entry_return: false,
    })
}

/// Compiles `source` after resolving the entry point's exit contract.
///
/// This is the path a real build takes: type checking resolves the contract,
/// the conversion becomes a monomorphization root, and code generation receives
/// the resolved descriptor instead of deciding from the return type alone.
pub(crate) fn compile_with_entry_return(
    source: &str,
    output: &Path,
    emit: Emit,
    opt_level: OptLevel,
    debug_info: bool,
) -> Result<(), CodegenError> {
    compile_for_target_with_runtime_and_links(CompileRequest {
        source,
        core: None,
        output,
        emit,
        opt_level,
        debug_info,
        target: seal_target::host_triple(),
        runtime_archive: None,
        links: LinkOptions::default(),
        harness: None,
        cfg: CfgEnvironment::default(),
        resolve_entry_return: true,
    })
}

/// Compiles `source` against a minimal `core` package that exposes
/// `core::ptr::drop_in_place`.
pub(crate) fn compile_with_core(
    source: &str,
    output: &Path,
    emit: Emit,
    opt_level: OptLevel,
    debug_info: bool,
) -> Result<(), CodegenError> {
    compile_for_target_with_runtime_and_links(CompileRequest {
        source,
        core: Some((CORE_PTR_SOURCE, CORE_MEM_SOURCE)),
        output,
        emit,
        opt_level,
        debug_info,
        target: seal_target::host_triple(),
        runtime_archive: None,
        links: LinkOptions::default(),
        harness: None,
        cfg: CfgEnvironment::default(),
        resolve_entry_return: false,
    })
}

/// Compiles `source` into a test or benchmark harness.
pub(crate) fn compile_harness(
    source: &str,
    output: &Path,
    opt_level: OptLevel,
    harness: HarnessKind,
) -> Result<(), CodegenError> {
    compile_for_target_with_runtime_and_links(CompileRequest {
        source,
        core: None,
        output,
        emit: Emit::Executable,
        opt_level,
        debug_info: false,
        target: seal_target::host_triple(),
        runtime_archive: None,
        links: LinkOptions::default(),
        harness: Some(harness),
        cfg: CfgEnvironment {
            test: matches!(harness, HarnessKind::Test),
            bench: matches!(harness, HarnessKind::Bench),
            ..CfgEnvironment::default()
        },
        resolve_entry_return: false,
    })
}

/// Compiles `source` for the host target.
pub(crate) fn compile(
    source: &str,
    output: &Path,
    emit: Emit,
    opt_level: OptLevel,
    debug_info: bool,
) -> Result<(), CodegenError> {
    compile_for_target(
        source,
        output,
        emit,
        opt_level,
        debug_info,
        seal_target::host_triple(),
    )
}

/// Compiles `source` for `target`.
pub(crate) fn compile_for_target(
    source: &str,
    output: &Path,
    emit: Emit,
    opt_level: OptLevel,
    debug_info: bool,
    target: seal_target::TargetTriple,
) -> Result<(), CodegenError> {
    compile_for_target_with_runtime(source, output, emit, opt_level, debug_info, target, None)
}

/// Compiles `source` for `target`, using `runtime_archive` when linking.
pub(crate) fn compile_for_target_with_runtime(
    source: &str,
    output: &Path,
    emit: Emit,
    opt_level: OptLevel,
    debug_info: bool,
    target: seal_target::TargetTriple,
    runtime_archive: Option<PathBuf>,
) -> Result<(), CodegenError> {
    compile_for_target_with_runtime_and_links(CompileRequest {
        source,
        core: None,
        output,
        emit,
        opt_level,
        debug_info,
        target,
        runtime_archive,
        links: LinkOptions::default(),
        harness: None,
        cfg: CfgEnvironment::default(),
        resolve_entry_return: false,
    })
}

fn compile_for_target_with_runtime_and_links(
    request: CompileRequest<'_>,
) -> Result<(), CodegenError> {
    let CompileRequest {
        source,
        core,
        output,
        emit,
        opt_level,
        debug_info,
        target,
        runtime_archive,
        links,
        harness,
        cfg,
        resolve_entry_return,
    } = request;
    let session = Session::new(Options {
        target,
        ..Options::default()
    })
    .expect("session starts");
    let file = session
        .add_file(FileName::virtual_name("test.sl"), source.to_owned())
        .unwrap_or_else(|_| panic!("source registers"));
    let (hir, file) = match core {
        None => {
            let source_file = session
                .source_map()
                .file(file)
                .expect("registered source exists");
            let tokens = seal_lexer::lex(&source_file, session.diag(), session.interner());
            let ast = seal_parser::parse(&tokens, session.diag(), session.interner());
            if harness.is_some() {
                let mut plan = PackagePlan::single(session.interner().intern("app"), file);
                plan.packages[0].cfg = cfg.clone();
                (
                    seal_hir::lower_package_with_pointer_width(
                        &plan,
                        &[(file, ast)],
                        session.diag(),
                        session.interner(),
                        session.target().c_abi(),
                        session.target().pointer_width(),
                    ),
                    file,
                )
            } else {
                let plan = PackagePlan::single(session.interner().intern("main"), file);
                (
                    seal_hir::lower_package_with_pointer_width(
                        &plan,
                        &[(file, ast)],
                        session.diag(),
                        session.interner(),
                        session.target().c_abi(),
                        session.target().pointer_width(),
                    ),
                    file,
                )
            }
        }
        Some((core_ptr, core_mem)) => {
            let core_ptr_file = session
                .add_file(FileName::virtual_name("core_ptr.sl"), core_ptr.to_owned())
                .unwrap_or_else(|_| panic!("core ptr registers"));
            let core_mem_file = session
                .add_file(FileName::virtual_name("core_mem.sl"), core_mem.to_owned())
                .unwrap_or_else(|_| panic!("core mem registers"));
            let mut asts = Vec::new();
            for id in [core_ptr_file, core_mem_file, file] {
                let source_file = session
                    .source_map()
                    .file(id)
                    .expect("registered source exists");
                let tokens = seal_lexer::lex(&source_file, session.diag(), session.interner());
                let ast = seal_parser::parse(&tokens, session.diag(), session.interner());
                asts.push((id, ast));
            }
            let plan = package_plan(session.interner(), &[core_ptr_file, core_mem_file], file);
            (
                seal_hir::lower_package_with_pointer_width(
                    &plan,
                    &asts,
                    session.diag(),
                    session.interner(),
                    session.target().c_abi(),
                    session.target().pointer_width(),
                ),
                file,
            )
        }
    };
    assert!(
        !session.diag().has_errors(),
        "lexing, parsing, or HIR failed"
    );

    let width = session.target().pointer_width();
    let silent = seal_diagnostics::DiagCtxt::new(
        Box::new(seal_diagnostics::SilentEmitter::new()),
        session.source_map().clone(),
    );
    let structural =
        seal_typeck::check_declarations_structural(&hir, &silent, session.interner(), width);
    let const_query = seal_const_query::ConstQuery::new(
        &hir,
        session.diag(),
        session.interner(),
        width,
        &structural,
    );
    let typeck = seal_typeck::check_with_evaluator(
        &hir,
        session.diag(),
        session.interner(),
        width,
        &const_query,
    );
    assert!(!session.diag().has_errors(), "type checking failed");

    let entry_exit = if resolve_entry_return {
        let definition = match hir.main_definition() {
            MainDefinition::Found(definition)
                if hir.flattened_generics(definition).is_empty()
                    && hir
                        .body_of(definition)
                        .is_some_and(|body| body.params.is_empty()) =>
            {
                Some(definition)
            }
            _ => None,
        };
        let resolved = definition.and_then(|definition| {
            seal_typeck::check_entry_return(
                &hir,
                session.diag(),
                session.interner(),
                session.target().pointer_width(),
                &typeck,
                definition,
            )
        });
        assert!(
            !session.diag().has_errors(),
            "entry return resolution failed"
        );
        resolved.map(|entry_return| match entry_return {
            seal_typeck::EntryReturn::Unit => EntryExit::Unit,
            seal_typeck::EntryReturn::I32 => EntryExit::I32,
            seal_typeck::EntryReturn::Convert(instance) => EntryExit::Convert(instance),
        })
    } else {
        None
    };
    let extra_roots: Vec<seal_ty::Instance> = match entry_exit {
        Some(EntryExit::Convert(instance)) => vec![instance],
        _ => Vec::new(),
    };

    let mut mir = seal_mir::lower(&hir, &typeck);
    mir.validate()
        .expect("MIR lowering preserves its invariants");
    seal_mir::elaborate_drops(&hir, &mut mir).expect("drop elaboration preserves its invariants");
    mir.validate_with(&hir)
        .expect("drop elaboration preserves the MIR invariants");
    let mut constants = seal_const_eval::evaluate_with_evaluator(
        &hir,
        &mir,
        session.diag(),
        session.interner(),
        session.target().pointer_width(),
        Some(&const_query),
    );
    let aliasing = seal_borrowck::check(
        &hir,
        &mir,
        Some(&constants),
        session.diag(),
        session.interner(),
    );
    assert!(!session.diag().has_errors(), "borrow checking failed");

    // Monomorphization diagnostics are not asserted here: a generic `main` is
    // reported by collection and then surfaces through entry-point validation,
    // which is exactly what the entry-point test exercises. Every successful
    // test still asserts the code generation result below.
    let mono = seal_mono::collect_evaluating_instances_with_evaluator(
        &hir,
        &mir,
        session.diag(),
        session.interner(),
        session.target().pointer_width(),
        &mut constants,
        Some(&const_query),
        |constants| {
            seal_mono::collect_with_specializer_and_roots(
                seal_mono::MonoInputs {
                    hir: &hir,
                    mir: &mir,
                    constants,
                    dcx: session.diag(),
                    interner: session.interner(),
                    pointer_width: session.target().pointer_width(),
                    roots: &extra_roots,
                },
                |instance, _owner, body| {
                    seal_mono::specialize_with_evaluator(
                        &hir,
                        session.diag(),
                        session.interner(),
                        body,
                        instance,
                        Some(&const_query),
                    )
                },
            )
        },
    );
    if !session.diag().has_errors() {
        mono.validate(&hir)
            .expect("monomorphization preserves its invariants");
        mono.validate_globals(&constants)
            .expect("monomorphization preserves its global invariants");
    }

    seal_codegen::emit(
        CodegenInput {
            mono: &mono,
            constants: &constants,
            hir: &hir,
            source_map: session.source_map(),
            interner: session.interner(),
            target: session.target(),
            file,
            noalias_functions: aliasing.noalias_functions(),
            entry_exit,
        },
        &CodegenOptions {
            emit,
            output: output.to_path_buf(),
            runtime: seal_target::RuntimePolicy::Default,
            panic: seal_target::PanicStrategy::Abort,
            linker: None,
            linker_script: None,
            sysroot: None,
            source_date_epoch: 0,
            reproducible: true,
            target_triple: Some(session.target().triple().as_str().to_owned()),
            opt_level,
            debug_info,
            crate_name: Some("test".to_owned()),
            runtime_archive,
            libraries: links.libraries,
            search_paths: links.search_paths,
            link_args: links.link_args,
            entry: None,
            harness,
            cgu_count: 1,
        },
    )
    .map(|_| ())
}

/// Builds the `core` plus primary package plan used by [`compile_with_core`].
fn package_plan(
    interner: &seal_symbol::Interner,
    core_files: &[FileId],
    primary: FileId,
) -> PackagePlan {
    let core_name = interner.intern("core");
    let primary_name = interner.intern("app");
    PackagePlan {
        packages: vec![
            PackagePlanEntry {
                name: core_name,
                edition: Edition::CURRENT,
                instance: PackageInstanceId::from_usize(0),
                files: core_files
                    .iter()
                    .enumerate()
                    .map(|(index, file)| PackagePlanFile {
                        file: *file,
                        primary: index == 0,
                    })
                    .collect(),
                exposed: vec![
                    ModulePath::new(vec![interner.intern("ptr")]),
                    ModulePath::new(vec![interner.intern("mem")]),
                ],
                dependencies: Vec::new(),
                cfg: CfgEnvironment::default(),
                prelude: None,
                stdlib: false,
                harness: None,
            },
            PackagePlanEntry {
                name: primary_name,
                edition: Edition::CURRENT,
                instance: PackageInstanceId::from_usize(1),
                files: vec![PackagePlanFile {
                    file: primary,
                    primary: true,
                }],
                exposed: vec![ModulePath::root()],
                dependencies: vec![PackagePlanDependency {
                    alias: core_name,
                    package: PackageId::from_usize(0),
                }],
                cfg: CfgEnvironment::default(),
                prelude: None,
                stdlib: false,
                harness: None,
            },
        ],
        primary: PackageId::from_usize(1),
    }
}

/// Runs an executable and returns its exit status.
pub(crate) fn run(path: &Path) -> std::process::ExitStatus {
    Command::new(path).status().expect("artifact runs")
}

/// Runs an executable and captures its output.
pub(crate) fn run_captured(path: &Path) -> std::process::Output {
    Command::new(path).output().expect("artifact runs")
}

/// Returns `true` when `haystack` contains `needle`.
pub(crate) fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Returns the section directive in effect at `symbol`'s label.
pub(crate) fn section_of(assembly: &str, symbol: &str) -> Option<String> {
    let mut section: Option<String> = None;
    for line in assembly.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix(".section") {
            let name = rest.split(',').next().unwrap_or_default().trim();
            section = Some(name.to_owned());
        } else if matches!(line, ".data" | ".text" | ".bss") {
            section = Some(line.to_owned());
        } else if line.trim_end_matches(':') == symbol {
            return section;
        }
    }
    None
}

/// Returns `true` for a section that is never written after loading.
pub(crate) fn is_read_only(section: &str) -> bool {
    section.contains("rodata")
        || section.contains("data.rel.ro")
        || section.contains("__const")
        || section.contains("__DATA_CONST")
}

/// Asserts that `assembly` has no thread-local storage and no constructors.
pub(crate) fn assert_no_thread_locals_or_constructors(assembly: &str) {
    assert!(
        !assembly.contains(".tdata") && !assembly.contains(".tbss"),
        "a global must not become thread-local:\n{assembly}"
    );
    assert!(
        !assembly.contains("llvm.global_ctors"),
        "globals must be initialized without a constructor:\n{assembly}"
    );
}
