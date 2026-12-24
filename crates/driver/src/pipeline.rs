//! Driving every compiler phase for each requested input.
//!
//! Each phase runs only when the previous one reported no errors: later phases
//! assume the invariants their predecessors establish. The control flow is
//! written as early returns so the order of those checks stays obvious.
//!
//! The request type makes the difference between building and checking
//! structural: only a build carries an artifact to write, so no command can
//! accidentally produce files or silently skip code generation.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::Arc;

use seal_codegen::{CodegenInput, CodegenOptions, Emit, EntryExit};
use seal_def::{DefId, DefKind, PackageId, PackageInstanceId};
use seal_index::Idx;
use seal_metadata::read_archive_file;
use seal_plan::CompilePlan;
use seal_session::Session;
use seal_target::host_triple;

use crate::body_cache;
use crate::cli::plan::resolve_entry;
use crate::frontend::Lowered;
use crate::{SessionPolicy, api};

use crate::cli::{
    BuildArgs, CheckArgs, CompileArgs, EmitArg, ExpandArgs, LinkArgs, OutputArgs, RunArgs,
};
use crate::options::{session_options, validate_lints};
use crate::output::artifact_path;
use crate::report;
use crate::streams::RunStreams;
use crate::temp::TemporaryDirectory;

/// What the selected command asks the pipeline to do.
#[derive(Clone)]
enum Request<'a> {
    /// Run analysis through monomorphization and write nothing.
    Check {
        /// Whether to emit code into a temporary object first.
        check_codegen: bool,
    },
    /// Run the whole pipeline and write an artifact.
    Build {
        emit: Emit,
        output: &'a OutputArgs,
        runtime_archive: Option<&'a Path>,
        link: &'a LinkArgs,
        planned_output: Option<PathBuf>,
        link_metadata: Option<&'a Path>,
        cgu_count: Option<u32>,
    },
    /// Write a JSON API snapshot after analysis.
    Api { path: PathBuf },
    /// Print the expansion records and stop before type checking.
    Expand {
        /// Print the `expand.v1` document instead of text.
        json: bool,
        /// Print the chain identifiers with the text records.
        trace: bool,
    },
}

/// Project-level settings that accompany a lowered HIR body.
struct HirRequest<'a> {
    /// The primary source input.
    input: &'a Path,
    /// The selected entry definition, when the plan names one.
    entry: Option<DefId>,
    /// The plan profile, when compiling a project target.
    profile: Option<&'a seal_plan::PlanProfile>,
    /// The complete plan, when compiling a project target.
    plan: Option<&'a CompilePlan>,
}

/// Whether compilation completed without errors.
enum Outcome {
    /// All inputs compiled successfully.
    Success,
    /// Compilation reported errors and produced no usable artifact.
    Failed(u8),
}

impl Outcome {
    /// Returns the process status a build or check should report.
    fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Failed(code) => code,
        }
    }
}

impl Request<'_> {
    /// Replaces the artifact path with the one named by a compile plan.
    fn with_planned_output(mut self, path: Option<PathBuf>) -> Self {
        if let Self::Build { planned_output, .. } = &mut self {
            *planned_output = path;
        }
        self
    }

    /// Returns the output options that affect session configuration, if any.
    fn output(&self) -> Option<&OutputArgs> {
        match self {
            Self::Check { .. } | Self::Api { .. } | Self::Expand { .. } => None,
            Self::Build { output, .. } => Some(output),
        }
    }

    /// Returns the verb that describes this request in the failure summary.
    fn action(&self) -> &'static str {
        match self {
            Self::Check { .. } => "check",
            Self::Expand { .. } => "expand",
            Self::Build { .. } => "compile",
            Self::Api { .. } => "snapshot",
        }
    }
}

/// Compiles every input and writes the requested artifacts.
pub(crate) fn build(
    args: &BuildArgs,
    policy: SessionPolicy,
    streams: &RunStreams,
) -> Result<u8, String> {
    let request = if args.output.is_api() {
        Request::Api {
            path: args
                .output
                .path
                .clone()
                .unwrap_or_else(|| PathBuf::from("api.json")),
        }
    } else {
        Request::Build {
            emit: args.output.artifact(),
            output: &args.output,
            runtime_archive: args.runtime_archive.as_deref(),
            link: &args.link,
            planned_output: None,
            link_metadata: args.link_metadata.as_deref(),
            cgu_count: args.cgu,
        }
    };
    compile(&args.compile, request, policy, streams).map(Outcome::code)
}

/// Builds one input into a temporary executable and runs it.
///
/// The executable is removed when this function returns, whether compilation
/// or execution succeeds or fails. Standard streams are inherited so the
/// program behaves as it would when launched from a shell.
pub(crate) fn run(
    args: &RunArgs,
    policy: SessionPolicy,
    streams: &RunStreams,
) -> Result<u8, String> {
    ensure_host_target(args)?;
    let temporary = TemporaryDirectory::new()?;
    let executable = temporary.executable();
    let output = OutputArgs {
        emit: EmitArg::Exe,
        path: Some(executable.clone()),
        optimization: args.optimization.clone(),
    };
    let compile_arguments = CompileArgs {
        inputs: vec![args.input.clone()],
        target: args.target.clone(),
        diagnostics: args.diagnostics.clone(),
        resources: args.resources.clone(),
        plan: false,
        plan_file: None,
        expose: Vec::new(),
        core_only: false,
        no_stdlib: false,
        no_prelude: false,
    };
    let request = Request::Build {
        emit: Emit::Executable,
        output: &output,
        runtime_archive: args.runtime_archive.as_deref(),
        link: &args.link,
        planned_output: None,
        link_metadata: None,
        cgu_count: None,
    };

    match compile(&compile_arguments, request, policy, streams)? {
        Outcome::Failed(code) => Ok(code),
        Outcome::Success => execute(&executable, &args.program_args),
    }
}

/// Rejects execution of a binary built for a different architecture or OS.
fn ensure_host_target(args: &RunArgs) -> Result<(), String> {
    let Some(target) = &args.target.target else {
        return Ok(());
    };
    let host = host_triple();
    if target.arch() == host.arch() && target.os() == host.os() {
        return Ok(());
    }
    Err(format!(
        "`run` can only execute host programs; build for `{}` with `sealc build` and run the executable separately",
        target
    ))
}

/// Executes the built program and maps its termination status to `sealc`'s.
fn execute(executable: &Path, arguments: &[OsString]) -> Result<u8, String> {
    let status = Command::new(executable)
        .args(arguments)
        .status()
        .map_err(|error| format!("cannot execute `{}`: {error}", executable.display()))?;
    program_exit_code(status)
}

/// Converts the child status into the status `sealc` returns to its caller.
#[cfg(unix)]
fn program_exit_code(status: ExitStatus) -> Result<u8, String> {
    use std::os::unix::process::ExitStatusExt;

    if let Some(code) = status.code() {
        return Ok(code as u8);
    }
    if let Some(signal) = status.signal() {
        // Shells report a signal-terminated child as 128 + the signal number.
        return Ok((128 + signal) as u8);
    }
    Err("the program terminated without an exit status".to_owned())
}

/// Converts the child status into the status `sealc` returns to its caller.
#[cfg(not(unix))]
fn program_exit_code(status: ExitStatus) -> Result<u8, String> {
    status
        .code()
        .map(|code| code as u8)
        .ok_or_else(|| "the program terminated without an exit status".to_owned())
}

/// Generates one object from a `.sealmono` unit without lowering again.
pub(crate) fn codegen(args: &crate::cli::CodegenArgs, streams: &RunStreams) -> Result<u8, String> {
    let archive = match read_archive_file(&args.mono) {
        Ok(archive) => archive,
        Err(error) => {
            streams.err_line(format_args!("error: {error}"));
            return Ok(1);
        }
    };
    let manifest = archive.manifest();
    let Some(bitcode) = archive.module(args.cgu) else {
        streams.err_line(format_args!(
            "error: E8070: `{}` has no code generation unit {}; it declares {}",
            args.mono.display(),
            args.cgu,
            manifest.cgu_count()
        ));
        return Ok(1);
    };
    let output = args
        .output
        .clone()
        .unwrap_or_else(|| args.mono.with_extension(format!("{}.o", args.cgu)));
    if let Err(error) = seal_codegen::emit_object_from_bitcode(
        bitcode,
        &output,
        &manifest.target,
        manifest.profile.opt_level,
    ) {
        streams.err_line(format_args!("error: {error}"));
        return Ok(1);
    }
    Ok(0)
}

/// Analyzes every input without writing anything.
pub(crate) fn check(
    args: &CheckArgs,
    policy: SessionPolicy,
    streams: &RunStreams,
) -> Result<u8, String> {
    compile(
        &args.compile,
        Request::Check {
            check_codegen: args.check_codegen,
        },
        policy,
        streams,
    )
    .map(Outcome::code)
}

/// Prints the expansion records of every input without writing anything.
pub(crate) fn expand(
    args: &ExpandArgs,
    policy: SessionPolicy,
    streams: &RunStreams,
) -> Result<u8, String> {
    compile(
        &args.compile,
        Request::Expand {
            json: args.json,
            trace: args.trace,
        },
        policy,
        streams,
    )
    .map(Outcome::code)
}

/// Returns a stable identity for the unit a compilation request owns.
///
/// The identity names the planned package graph (or the input set) without
/// volatile output paths, so a watch loop reusing one session for the same
/// unit keeps its queries while a different unit never aliases it.
pub(crate) fn compile_unit_key(arguments: &CompileArgs, plan: Option<&CompilePlan>) -> String {
    if let Some(plan) = plan {
        let mut normalized = plan.clone();
        normalized.output = None;
        let bytes = serde_json::to_vec(&normalized).unwrap_or_default();
        format!(
            "plan:{:032x}:{}",
            seal_hash::stable_hash_of(&bytes).as_u128(),
            plan.entry.as_deref().unwrap_or("")
        )
    } else {
        let inputs: Vec<String> = arguments
            .inputs
            .iter()
            .map(|input| input.display().to_string())
            .collect();
        format!(
            "inputs:{}:{}:{}:{}:{}",
            inputs.join(","),
            arguments.plan,
            arguments.no_stdlib,
            arguments.core_only,
            arguments.no_prelude
        )
    }
}

/// Creates or acquires the session, compiles each input, and reports the final status.
fn compile(
    arguments: &CompileArgs,
    request: Request<'_>,
    policy: SessionPolicy,
    streams: &RunStreams,
) -> Result<Outcome, String> {
    validate_lints(arguments)?;
    let plan = match &arguments.plan_file {
        Some(path) => match CompilePlan::load(path) {
            Ok(plan) => Some(plan),
            Err(error) => {
                streams.err_line(format_args!("error: {error}"));
                return Ok(Outcome::Failed(1));
            }
        },
        None => None,
    };
    let mut options = session_options(arguments, request.output())?;
    if let Some(plan) = &plan {
        options.target =
            seal_target::TargetTriple::parse(&plan.target).map_err(|error| error.to_string())?;
        if let Some(target) = &plan.target_spec {
            let spec = target
                .to_spec()
                .map_err(|error| format!("invalid target specification: {error}"))?;
            options.target_spec = Some(spec);
        }
    }
    let unit = compile_unit_key(arguments, plan.as_ref());
    let owned = match policy {
        SessionPolicy::Ephemeral => {
            Some(Session::new(options.clone()).map_err(|error| error.to_string())?)
        }
        SessionPolicy::Persistent => None,
    };
    let shared = if owned.is_none() {
        Some(crate::session_cache::acquire(&options, &unit)?)
    } else {
        None
    };
    let guard = shared.as_ref().map(|session| {
        session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    });
    let session: &Session = match (&owned, guard.as_ref()) {
        (Some(session), _) => session,
        (None, Some(guard)) => guard,
        (None, None) => unreachable!("a compilation session is either owned or shared"),
    };
    session.reset_for_request();
    session.set_emitter(streams.emitter(&options));
    // The guard belongs to the whole compilation, not to one input: a watchdog
    // that stopped the first file must also stop the second. It is dropped before
    // the report below, so the timer thread is joined and cannot emit anything
    // while the summary is written.
    let watchdog = crate::watchdog::Watchdog::start(session, options.macro_watchdog_secs)
        .map_err(|error| error.to_string())?;
    // One sink for the whole request: every input, package, and plan file of this
    // invocation adds to the same numbers, which is what a build report is about.
    let timings = crate::timings::MacroTimings::new(options.macro_timings);
    if let Some(plan) = plan {
        if !compile_plan_file(
            session,
            request.clone(),
            plan,
            arguments.no_prelude,
            &timings,
            streams,
        ) {
            return Ok(Outcome::Failed(1));
        }
    } else if arguments.plan {
        compile_package(session, request.clone(), arguments, &timings, streams);
    } else {
        for input in &arguments.inputs {
            compile_input(
                session,
                request.clone(),
                input,
                arguments,
                &timings,
                streams,
            );
        }
    }
    drop(watchdog);
    if policy == SessionPolicy::Persistent
        && session.source_generations() > crate::session_cache::MAX_SOURCE_GENERATIONS
    {
        crate::session_cache::release(&options, &unit);
    }

    if let Some(error) = session.diag().emitter_error() {
        return Err(format!("failed to write diagnostics: {error}"));
    }
    if arguments.diagnostics.time_passes {
        streams.err(format_args!("{}", session.profiler().report()));
    }
    if timings.is_enabled() {
        streams.err(format_args!("{}", timings.snapshot().report()));
    }
    if session.abort_if_errors().is_err() {
        let files = if arguments.plan_file.is_some() {
            1
        } else {
            arguments.inputs.len()
        };
        let errors = session.diag().error_count();
        streams.err_line(format_args!(
            "error: could not {} {} input {} due to {} previous {}",
            request.action(),
            files,
            plural(files, "file", "files"),
            errors,
            plural(errors, "error", "errors"),
        ));
        return Ok(Outcome::Failed(1));
    }
    if arguments.diagnostics.deny_warnings {
        let warnings = session.diag().warning_count();
        if warnings > 0 {
            streams.err_line(format_args!(
                "error: {} {} denied by `--deny-warnings`",
                warnings,
                plural(warnings, "warning", "warnings")
            ));
            return Ok(Outcome::Failed(1));
        }
    }
    Ok(Outcome::Success)
}

/// Selects the singular or plural spelling of a counted noun.
const fn plural(count: usize, singular: &'static str, plural: &'static str) -> &'static str {
    if count == 1 { singular } else { plural }
}

/// Runs the whole pipeline for one input file.
fn compile_input(
    session: &Session,
    request: Request<'_>,
    input: &Path,
    arguments: &CompileArgs,
    timings: &crate::timings::MacroTimings,
    streams: &RunStreams,
) {
    let identity = input.display().to_string();
    let Ok(file_id) = session.load_file_persistent(input, &identity) else {
        return;
    };
    let Some(file) = session.source_map().file(file_id) else {
        return;
    };
    let errors = session.diag().error_count();

    let Some(tokens) = session
        .profiler()
        .time("lex", || crate::frontend::lex(session, file_id, &file))
    else {
        return;
    };
    // A lexical error leaves `Error` tokens behind, and parsing them only adds
    // secondary syntax errors; the parser runs on a clean token stream.
    if session.diag().error_count() != errors {
        return;
    }

    let Some(ast) = session.profiler().time("parse", || {
        crate::frontend::parse(session, file_id, &file, &tokens)
    }) else {
        return;
    };
    // Lowering assumes a syntactically valid tree. A parse error already leaves
    // `Error` nodes behind, so the pipeline stops after `parse`.
    if session.diag().error_count() != errors {
        return;
    }
    let dependency = match crate::frontend::ast_dependency(session, file_id, &file) {
        Ok(dependency) => dependency,
        Err(error) => {
            session
                .diag()
                .bug(format!("the parse dependency is missing: {error}"));
        }
    };

    let injection = match inject_single(session, stdlib_mode(arguments), arguments.no_prelude) {
        Ok(injection) => injection,
        Err(message) => {
            streams.err_line(format_args!("error: {message}"));
            return;
        }
    };
    let user = seal_hir::PackagePlanEntry {
        name: session.interner().intern("main"),
        edition: session.edition(),
        instance: PackageInstanceId::from_usize(0),
        files: vec![seal_hir::PackagePlanFile {
            file: file_id,
            primary: true,
        }],
        exposed: vec![seal_hir::ModulePath::root()],
        dependencies: injection.package_dependencies,
        cfg: seal_hir::CfgEnvironment::default(),
        prelude: injection.prelude,
        stdlib: false,
        harness: None,
    };
    let mut packages = injection.entries;
    packages.push(user);
    let primary = PackageId::from_usize(packages.len() - 1);
    let plan = seal_hir::PackagePlan { packages, primary };
    let mut loaded = injection.loaded;
    loaded.push((file_id, Arc::unwrap_or_clone(ast)));
    let mut dependencies = injection.parse_dependencies;
    dependencies.push(dependency);

    let unit_key = format!(
        "{}:{}:{:032x}:{:?}:{}:{}",
        input.display(),
        session.target().triple(),
        session.options().target_fingerprint().as_u128(),
        stdlib_mode(arguments),
        arguments.no_prelude,
        crate::frontend::package_plan_key(session, &plan)
    );
    // The document reports what this input added, so the counters are captured
    // before its lowering and not after the previous input's.
    let expansion = matches!(&request, Request::Expand { .. })
        .then(|| crate::expand_json::Baseline::capture(session));
    let Some(lowered) = session.profiler().time("hir", || {
        crate::frontend::lower_package(session, &unit_key, &plan, &loaded, dependencies, timings)
    }) else {
        return;
    };
    if session.diag().error_count() != errors {
        return;
    }
    let Lowered {
        hir,
        dependency,
        macro_defs,
    } = lowered;
    let hir = hir
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    compile_hir(
        session,
        request,
        &hir,
        &macro_defs,
        dependency,
        &unit_key,
        file_id,
        HirRequest {
            input,
            entry: None,
            profile: None,
            plan: None,
        },
        expansion,
        timings,
        streams,
    );
}

/// Compiles every input as one package with a module graph.
fn compile_package(
    session: &Session,
    request: Request<'_>,
    arguments: &CompileArgs,
    timings: &crate::timings::MacroTimings,
    streams: &RunStreams,
) {
    let errors = session.diag().error_count();
    let mut loaded: Vec<(seal_span::FileId, seal_ast::Ast)> =
        Vec::with_capacity(arguments.inputs.len());
    let mut dependencies = Vec::with_capacity(arguments.inputs.len());
    for input in &arguments.inputs {
        let identity = input.display().to_string();
        let Ok(file_id) = session.load_file_persistent(input, &identity) else {
            return;
        };
        let Some(file) = session.source_map().file(file_id) else {
            return;
        };
        let Some(tokens) = session
            .profiler()
            .time("lex", || crate::frontend::lex(session, file_id, &file))
        else {
            return;
        };
        if session.diag().error_count() != errors {
            return;
        }
        let Some(ast) = session.profiler().time("parse", || {
            crate::frontend::parse(session, file_id, &file, &tokens)
        }) else {
            return;
        };
        if session.diag().error_count() != errors {
            return;
        }
        let dependency = match crate::frontend::ast_dependency(session, file_id, &file) {
            Ok(dependency) => dependency,
            Err(error) => {
                session
                    .diag()
                    .bug(format!("the parse dependency is missing: {error}"));
            }
        };
        dependencies.push(dependency);
        loaded.push((file_id, Arc::unwrap_or_clone(ast)));
    }
    let Some(&(primary_file, _)) = loaded.first() else {
        session
            .diag()
            .bug("a package plan needs at least one source file");
    };

    let name = session.interner().intern("main");
    let mut packages = seal_hir::PackagePlan::single(name, primary_file).packages;
    let entry = &mut packages[0];
    entry.files = loaded
        .iter()
        .enumerate()
        .map(|(index, (file, _))| seal_hir::PackagePlanFile {
            file: *file,
            primary: index == 0,
        })
        .collect();
    entry.exposed = expose_paths(session, &arguments.expose);

    let injection = match inject_single(session, stdlib_mode(arguments), arguments.no_prelude) {
        Ok(injection) => injection,
        Err(message) => {
            streams.err_line(format_args!("error: {message}"));
            return;
        }
    };
    entry.dependencies = injection.package_dependencies;
    entry.prelude = injection.prelude;
    let mut all_packages = injection.entries;
    all_packages.append(&mut packages);
    let primary = PackageId::from_usize(all_packages.len() - 1);
    let plan = seal_hir::PackagePlan {
        packages: all_packages,
        primary,
    };
    let mut all_loaded = injection.loaded;
    all_loaded.append(&mut loaded);
    let mut all_dependencies = injection.parse_dependencies;
    all_dependencies.append(&mut dependencies);

    let unit_key = format!(
        "{}:{}:{:032x}:{:?}:{}:{}",
        arguments
            .inputs
            .iter()
            .map(|input| input.display().to_string())
            .collect::<Vec<_>>()
            .join(","),
        session.target().triple(),
        session.options().target_fingerprint().as_u128(),
        stdlib_mode(arguments),
        arguments.no_prelude,
        crate::frontend::package_plan_key(session, &plan)
    );
    let expansion = matches!(&request, Request::Expand { .. })
        .then(|| crate::expand_json::Baseline::capture(session));
    let Some(lowered) = session.profiler().time("hir", || {
        crate::frontend::lower_package(
            session,
            &unit_key,
            &plan,
            &all_loaded,
            all_dependencies,
            timings,
        )
    }) else {
        return;
    };
    if session.diag().error_count() != errors {
        return;
    }
    let Lowered {
        hir,
        dependency,
        macro_defs,
    } = lowered;
    let hir = hir
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    compile_hir(
        session,
        request,
        &hir,
        &macro_defs,
        dependency,
        &unit_key,
        primary_file,
        HirRequest {
            input: &arguments.inputs[0],
            entry: None,
            profile: None,
            plan: None,
        },
        expansion,
        timings,
        streams,
    );
}

/// The standard-library contribution to one single-package compilation.
pub(crate) struct Injection {
    pub(crate) entries: Vec<seal_hir::PackagePlanEntry>,
    pub(crate) loaded: Vec<(seal_span::FileId, seal_ast::Ast)>,
    pub(crate) parse_dependencies: Vec<seal_query::Dependency>,
    pub(crate) package_dependencies: Vec<seal_hir::PackagePlanDependency>,
    pub(crate) prelude: Option<seal_hir::PreludeSource>,
}

/// Selects the standard-library mode requested on the `sealc` command line.
fn stdlib_mode(arguments: &CompileArgs) -> seal_plan::PlanStdlibMode {
    if arguments.no_stdlib {
        seal_plan::PlanStdlibMode::None
    } else if arguments.core_only {
        seal_plan::PlanStdlibMode::Core
    } else {
        seal_plan::PlanStdlibMode::Std
    }
}

/// Loads the standard-library packages and prelude for one user package.
pub(crate) fn inject_single(
    session: &Session,
    mode: seal_plan::PlanStdlibMode,
    no_prelude: bool,
) -> Result<Injection, String> {
    if mode == seal_plan::PlanStdlibMode::None {
        return Ok(Injection {
            entries: Vec::new(),
            loaded: Vec::new(),
            parse_dependencies: Vec::new(),
            package_dependencies: Vec::new(),
            prelude: None,
        });
    }
    let stdlib = seal_stdlib::Stdlib::load().map_err(|error| error.to_string())?;
    let needed = crate::stdlib::needed_for_mode(mode);
    let injected = crate::stdlib::load(session, &stdlib, &needed, crate::stdlib::cfg(session), 1)?;
    let core = crate::stdlib::package_id(&injected, "core")?;
    let mut package_dependencies = vec![seal_hir::PackagePlanDependency {
        alias: session.interner().intern("core"),
        package: core,
    }];
    if mode == seal_plan::PlanStdlibMode::Std {
        let std = crate::stdlib::package_id(&injected, "std")?;
        package_dependencies.push(seal_hir::PackagePlanDependency {
            alias: session.interner().intern("std"),
            package: std,
        });
    }
    let prelude = if no_prelude {
        None
    } else {
        let package = match mode {
            seal_plan::PlanStdlibMode::Std => "std",
            seal_plan::PlanStdlibMode::Core => "core",
            seal_plan::PlanStdlibMode::None => unreachable!("handled above"),
        };
        let path = stdlib.prelude_for(package).ok_or_else(|| {
            format!("E2100: the standard library declares no prelude for `{package}`")
        })?;
        let (source, module) = path.split_once("::").ok_or_else(|| {
            format!("E2100: the standard-library prelude `{path}` is not a `package::module` path")
        })?;
        let module = module_path(session, module)
            .ok_or_else(|| format!("E2100: the standard-library prelude `{path}` is empty"))?;
        Some(seal_hir::PreludeSource {
            package: crate::stdlib::package_id(&injected, source)?,
            module,
        })
    };
    Ok(Injection {
        entries: injected.entries,
        loaded: injected.loaded,
        parse_dependencies: injected.dependencies,
        package_dependencies,
        prelude,
    })
}

/// Compiles one package graph from a versioned plan file.
fn compile_plan_file(
    session: &Session,
    request: Request<'_>,
    plan: CompilePlan,
    no_prelude: bool,
    timings: &crate::timings::MacroTimings,
    streams: &RunStreams,
) -> bool {
    let errors = session.diag().error_count();
    let mut needed = std::collections::BTreeSet::new();
    for package in &plan.packages {
        needed.extend(crate::stdlib::needed_for_mode(package.stdlib));
        if let Some(prelude) = &package.prelude
            && let Some(name) = &prelude.stdlib
        {
            needed.insert(name.clone());
        }
    }
    let injected = if needed.is_empty() {
        None
    } else {
        let Some(info) = &plan.stdlib else {
            streams.err_line(format_args!(
                "error: E8141: the plan requires standard-library packages but names no standard-library identity"
            ));
            return false;
        };
        let stdlib = match seal_stdlib::Stdlib::load() {
            Ok(stdlib) => stdlib,
            Err(error) => {
                streams.err_line(format_args!("error: {error}"));
                return false;
            }
        };
        if stdlib.language() != info.language
            || stdlib.version() != info.version
            || stdlib.digest() != info.digest
        {
            streams.err_line(format_args!(
                "error: E8141: the plan requires standard library {} {}, digest {}, but the installed standard library is {} {}, digest {}",
                info.language,
                info.version,
                info.digest,
                stdlib.language(),
                stdlib.version(),
                stdlib.digest()
            ));
            return false;
        }
        let cfg = stdlib_cfg(&plan.packages[plan.primary]);
        match crate::stdlib::load(session, &stdlib, &needed, cfg, plan.packages.len()) {
            Ok(injected) => Some(injected),
            Err(message) => {
                streams.err_line(format_args!("error: {message}"));
                return false;
            }
        }
    };
    let (mut package_entries, mut loaded, mut dependencies, indexes) = match injected {
        Some(injected) => (
            injected.entries,
            injected.loaded,
            injected.dependencies,
            injected.indexes,
        ),
        None => (
            Vec::new(),
            Vec::new(),
            Vec::new(),
            std::collections::BTreeMap::new(),
        ),
    };
    let injected_count = package_entries.len();
    let mut file_ids = std::collections::BTreeMap::new();
    let mut primary: Option<(seal_span::FileId, PathBuf)> = None;
    for (index, package) in plan.packages.iter().enumerate() {
        for (file_index, file) in package.files.iter().enumerate() {
            let identity = format!("{}#{index}#{file_index}", file.path.display());
            let Ok(file_id) = session.load_file_persistent(&file.path, &identity) else {
                return false;
            };
            let Some(source) = session.source_map().file(file_id) else {
                return false;
            };
            let Some(tokens) = session
                .profiler()
                .time("lex", || crate::frontend::lex(session, file_id, &source))
            else {
                return false;
            };
            if session.diag().error_count() != errors {
                return false;
            }
            let Some(ast) = session.profiler().time("parse", || {
                crate::frontend::parse(session, file_id, &source, &tokens)
            }) else {
                return false;
            };
            if session.diag().error_count() != errors {
                return false;
            }
            let dependency = match crate::frontend::ast_dependency(session, file_id, &source) {
                Ok(dependency) => dependency,
                Err(error) => {
                    session
                        .diag()
                        .bug(format!("the parse dependency is missing: {error}"));
                }
            };
            dependencies.push(dependency);
            if index == plan.primary && file.primary {
                primary = Some((file_id, file.path.clone()));
            }
            file_ids.insert((index, file.path.clone()), file_id);
            loaded.push((file_id, Arc::unwrap_or_clone(ast)));
        }
    }
    let Some((primary_file, primary_input)) = primary else {
        streams.err_line(format_args!(
            "error: the compile plan has no primary source file"
        ));
        return false;
    };

    let mut package_plan = seal_hir::PackagePlan {
        packages: std::mem::take(&mut package_entries),
        primary: PackageId::from_usize(injected_count + plan.primary),
    };
    for (index, package) in plan.packages.iter().enumerate() {
        let name = session.interner().intern(&package.name);
        let mut files = Vec::with_capacity(package.files.len());
        for file in &package.files {
            let Some(id) = file_ids.get(&(index, file.path.clone())) else {
                streams.err_line(format_args!(
                    "error: the compile plan names the unloaded file `{}`",
                    file.path.display()
                ));
                return false;
            };
            files.push(seal_hir::PackagePlanFile {
                file: *id,
                primary: file.primary,
            });
        }
        let mut exposed = Vec::with_capacity(package.exposed.len());
        for value in &package.exposed {
            let Some(module) = module_path(session, value) else {
                streams.err_line(format_args!(
                    "error: the package `{}` exposes the empty module path `{value}`",
                    package.name
                ));
                return false;
            };
            exposed.push(module);
        }
        let mut aliases = std::collections::BTreeSet::new();
        let mut hir_dependencies = Vec::with_capacity(package.dependencies.len() + 2);
        for dependency in &package.dependencies {
            aliases.insert(dependency.alias.clone());
            hir_dependencies.push(seal_hir::PackagePlanDependency {
                alias: session.interner().intern(&dependency.alias),
                package: PackageId::from_usize(injected_count + dependency.package),
            });
        }
        for &(alias, name) in implicit_stdlib_dependencies(package.stdlib) {
            if !aliases.insert(alias.to_owned()) {
                streams.err_line(format_args!(
                    "error: E8136: the package `{}` already uses the reserved dependency alias `{alias}`",
                    package.name
                ));
                return false;
            }
            let Some(id) = indexes.get(name) else {
                streams.err_line(format_args!(
                    "error: E8141: the plan selects the `{name}` standard library, which is not injected"
                ));
                return false;
            };
            hir_dependencies.push(seal_hir::PackagePlanDependency {
                alias: session.interner().intern(alias),
                package: PackageId::from_usize(*id),
            });
        }
        let cfg = seal_hir::CfgEnvironment {
            features: package.cfg.features.iter().cloned().collect(),
            target_os: package.cfg.target_os.clone(),
            target_arch: package.cfg.target_arch.clone(),
            target_env: package.cfg.target_env.clone(),
            pointer_width: package.cfg.pointer_width,
            debug_assertions: package.cfg.debug_assertions,
            test: package.cfg.test,
            bench: package.cfg.bench,
            env: package
                .cfg
                .env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        };
        let prelude = if no_prelude {
            None
        } else if let Some(source) = &package.prelude {
            let Some(module) = module_path(session, &source.module) else {
                streams.err_line(format_args!(
                    "error: the prelude of package `{}` has an empty module path",
                    package.name
                ));
                return false;
            };
            let package_id = match (&source.package, &source.stdlib) {
                (Some(index), None) => PackageId::from_usize(index + injected_count),
                (None, Some(name)) => match indexes.get(name) {
                    Some(index) => PackageId::from_usize(*index),
                    None => {
                        streams.err_line(format_args!(
                            "error: E8141: the prelude of package `{}` names the standard-library package `{name}`, which is not injected",
                            package.name
                        ));
                        return false;
                    }
                },
                _ => {
                    streams.err_line(format_args!(
                        "error: E8141: the prelude of package `{}` must name exactly one package",
                        package.name
                    ));
                    return false;
                }
            };
            Some(seal_hir::PreludeSource {
                package: package_id,
                module,
            })
        } else {
            None
        };
        package_plan.packages.push(seal_hir::PackagePlanEntry {
            name,
            edition: package.edition(),
            instance: PackageInstanceId::from_usize(index),
            files,
            exposed,
            dependencies: hir_dependencies,
            cfg,
            prelude,
            stdlib: false,
            harness: package
                .harness
                .as_deref()
                .map(|label| session.interner().intern(label)),
        });
    }
    let stdlib_key = plan
        .stdlib
        .as_ref()
        .map_or("none", |stdlib| stdlib.digest.as_str());
    let entry_key = plan.entry.as_deref().unwrap_or("");
    let unit_key = format!(
        "plan:{}:{:032x}:{entry_key}:{stdlib_key}:{}",
        plan.target,
        session.options().target_fingerprint().as_u128(),
        crate::frontend::package_plan_key(session, &package_plan)
    );
    let expansion = matches!(&request, Request::Expand { .. })
        .then(|| crate::expand_json::Baseline::capture(session));
    let Some(lowered) = session.profiler().time("hir", || {
        crate::frontend::lower_package(
            session,
            &unit_key,
            &package_plan,
            &loaded,
            dependencies,
            timings,
        )
    }) else {
        return false;
    };
    if session.diag().error_count() != errors {
        return false;
    }
    let Lowered {
        hir,
        dependency,
        macro_defs,
    } = lowered;
    let hir = hir
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = match &plan.entry {
        Some(value) => match resolve_entry(session, &hir, value) {
            Some(definition) => Some(definition),
            None => return false,
        },
        None => None,
    };
    let request = request.with_planned_output(plan.output.clone());
    compile_hir(
        session,
        request,
        &hir,
        &macro_defs,
        dependency,
        &unit_key,
        primary_file,
        HirRequest {
            input: &primary_input,
            entry,
            profile: Some(&plan.profile),
            plan: Some(&plan),
        },
        expansion,
        timings,
        streams,
    );
    true
}

/// Returns the implicit dependency aliases one mode adds to a user package.
fn implicit_stdlib_dependencies(
    mode: seal_plan::PlanStdlibMode,
) -> &'static [(&'static str, &'static str)] {
    match mode {
        seal_plan::PlanStdlibMode::None => &[],
        seal_plan::PlanStdlibMode::Core => &[("core", "core")],
        seal_plan::PlanStdlibMode::Std => &[("core", "core"), ("std", "std")],
    }
}

/// Derives the target configuration for a standard-library package.
fn stdlib_cfg(package: &seal_plan::PlanPackage) -> seal_hir::CfgEnvironment {
    seal_hir::CfgEnvironment {
        features: std::collections::BTreeSet::new(),
        target_os: package.cfg.target_os.clone(),
        target_arch: package.cfg.target_arch.clone(),
        target_env: package.cfg.target_env.clone(),
        pointer_width: package.cfg.pointer_width,
        debug_assertions: package.cfg.debug_assertions,
        test: false,
        bench: false,
        env: std::collections::BTreeMap::new(),
    }
}

pub(crate) fn module_path(session: &Session, value: &str) -> Option<seal_hir::ModulePath> {
    if value == "root" {
        return Some(seal_hir::ModulePath::root());
    }
    let segments: Vec<_> = value
        .split("::")
        .filter(|segment| !segment.is_empty())
        .map(|segment| session.interner().intern(segment))
        .collect();
    (!segments.is_empty()).then(|| seal_hir::ModulePath::new(segments))
}

/// Parses the `--expose` values into module paths.
fn expose_paths(session: &Session, values: &[String]) -> Vec<seal_hir::ModulePath> {
    if values.is_empty() {
        return vec![seal_hir::ModulePath::root()];
    }
    let mut paths = Vec::with_capacity(values.len());
    for value in values {
        if value == "root" {
            paths.push(seal_hir::ModulePath::root());
            continue;
        }
        let segments: Vec<seal_symbol::Symbol> = value
            .split("::")
            .filter(|segment| !segment.is_empty())
            .map(|segment| session.interner().intern(segment))
            .collect();
        if segments.is_empty() {
            session
                .diag()
                .error(format!("the exposed module path `{value}` is empty"))
                .code(seal_error_codes::E2081.diag_code())
                .help("write a path such as `a::b`, or `root`")
                .emit();
            continue;
        }
        paths.push(seal_hir::ModulePath::new(segments));
    }
    paths
}

/// Stores the type arena of a unit when compilation leaves `compile_hir`.
///
/// Typed query results are cached across edits, and every one of them holds
/// `TyId`s from the arena that was current when it was produced. The snapshot
/// must therefore be taken on successful and failed exits alike: a body that
/// was checked before a later diagnostic still stays cached, and the next edit
/// must be able to reuse its IDs.
struct ArenaSnapshot<'a> {
    session: &'a Session,
    unit_key: &'a str,
    hir: &'a seal_hir::Hir,
}

impl Drop for ArenaSnapshot<'_> {
    fn drop(&mut self) {
        self.session
            .store_type_arena(self.unit_key, self.hir.ty_ctxt());
    }
}

/// Renders a MIR validation failure with the definition it belongs to.
///
/// The phase reports this as an internal error, and a reader needs to know which
/// body broke the invariant and where it is written, not only which rule it
/// broke.
fn describe_body_error(
    session: &Session,
    hir: &seal_hir::Hir,
    error: &seal_mir::BodyValidationError,
) -> String {
    let name = session
        .interner()
        .resolve(hir.definitions().name(error.owner))
        .to_owned();
    let location = session
        .source_map()
        .span_to_string(hir.definitions().get(error.owner).name_span)
        .unwrap_or_else(|| "<unknown>".to_owned());
    format!(
        "the body of `{name}` at {location} breaks a MIR invariant: {}",
        error.error
    )
}

/// Runs every phase after lowering for one complete program.
/// Prints one block per expansion, in the order the expansions ran.
///
/// The header names the call, the rule it matched, and the mark the body
/// carries. Each capture line shows the extent the call supplied and the tokens
/// it matched, the printed line shows what the template produced, and a nested
/// call names the record that contains it.
fn print_expansions(
    session: &Session,
    hir: &seal_hir::Hir,
    macro_defs: &seal_supermacro::MacroTable,
    trace: bool,
    target: &crate::expand_json::Target,
    streams: &RunStreams,
) {
    use std::fmt::Write as _;

    let interner = session.interner();
    let map = session.source_map();
    let mut output = String::new();
    // A compiled definition is part of what the compiler saw: it has no
    // invocation line, but the command lists it with the form and mode it serves,
    // so an expansion can be traced back to the declaration that produced it.
    for (definition, id) in hir.supermacro_defs() {
        if !target.contains(hir, hir.definitions().get(definition).name_span) {
            continue;
        }
        let Some(compiled) = macro_defs.get(seal_supermacro::MacroDefId::new(id.index())) else {
            continue;
        };
        let name = interner.resolve(hir.definitions().name(definition));
        let location = map
            .span_to_string(hir.definitions().get(definition).name_span)
            .unwrap_or_else(|| "<unknown>".to_owned());
        let _ = writeln!(
            output,
            "{location}: @supermacro {name} (form {}, mode {})",
            compiled.form.name(),
            compiled.mode.name()
        );
    }
    // Supermacros run code, so their record is the invocation, its cost, and the
    // tokens it produced. The lines come after the declarative records so the
    // declarative output of a file is byte-identical whether or not a supermacro
    // ran.
    for record in hir.supermacro_expansions() {
        if !target.contains(hir, record.call_span) {
            continue;
        }
        let name = interner.resolve(hir.definitions().name(record.definition));
        let location = map
            .span_to_string(record.call_span)
            .unwrap_or_else(|| "<unknown>".to_owned());
        let invocation = match record.form {
            seal_hir::ExpansionForm::Attribute => format!("@{name}"),
            seal_hir::ExpansionForm::Derive => format!("@derive({name})"),
            seal_hir::ExpansionForm::Bang => format!("{name}!"),
        };
        let _ = writeln!(
            output,
            "{location}: {invocation} (supermacro, form {}, mode {})",
            record.form.name(),
            record.mode.name()
        );
        let _ = writeln!(output, "  position: {}", record.position.name());
        let _ = writeln!(output, "  target: {}", record.target);
        let grants = if record.grants.is_empty() {
            "none".to_owned()
        } else {
            record.grants.join(", ")
        };
        let _ = writeln!(output, "  grants: {grants}");
        if trace {
            // A supermacro record has no declarative trace id; saying so keeps
            // the flag's output complete instead of silently omitting the line.
            let _ = writeln!(output, "  trace: none");
        }
        let printed = record.printed(interner);
        if !printed.trim().is_empty() {
            let _ = writeln!(output, "  printed: {}", one_line(&printed));
        }
        let _ = writeln!(
            output,
            "  cost: {} steps, {} tokens, {} host calls",
            record.cost.steps, record.cost.tokens, record.cost.host_calls
        );
        let _ = writeln!(output, "  output: {}", record.output);
        if record.failed {
            let _ = writeln!(output, "  failed: the invocation reported a diagnostic");
        }
    }
    for record in hir.expansions() {
        // A call whose template printed nothing contributes no line: the
        // command reports tokens, and there are none to show.
        if record.printed.trim().is_empty() || !target.contains(hir, record.call_span) {
            continue;
        }
        let name = interner.resolve(hir.definitions().name(record.definition));
        let location = map
            .span_to_string(record.call_span)
            .unwrap_or_else(|| "<unknown>".to_owned());
        let _ = writeln!(
            output,
            "{location}: {name}! (rule {}, mark {})",
            record.rule_index,
            record.mark.as_u32()
        );
        if trace {
            let _ = writeln!(output, "  trace: {}", record.trace.as_u32());
            if let Some(parent) = record.parent {
                let _ = writeln!(output, "  parent trace: {parent}");
            }
        }
        for capture in &record.captures {
            let extent = map
                .span_to_string(capture.extent)
                .unwrap_or_else(|| "<unknown>".to_owned());
            let _ = writeln!(
                output,
                "  ${} ({}) at {extent}: {}",
                interner.resolve(capture.name),
                capture.kind,
                one_line(&capture.tokens)
            );
        }
        let _ = writeln!(output, "  printed: {}", one_line(&record.printed));
        if let Some(parent) = record.parent
            && let Some(parent) = hir
                .expansions()
                .iter()
                .find(|candidate| candidate.trace.as_u32() == parent)
        {
            let location = map
                .span_to_string(parent.call_span)
                .unwrap_or_else(|| "<unknown>".to_owned());
            let name = interner.resolve(hir.definitions().name(parent.definition));
            let _ = writeln!(output, "  parent: {location}: {name}!");
        }
    }
    streams.out(format_args!("{output}"));
}

/// Collapses the printer's layout into one line, keeping token separation.
fn one_line(tokens: &str) -> String {
    tokens.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[allow(clippy::too_many_arguments)]
fn compile_hir(
    session: &Session,
    request: Request<'_>,
    hir: &seal_hir::Hir,
    macro_defs: &seal_supermacro::MacroTable,
    hir_dependency: seal_query::Dependency,
    unit_key: &str,
    file_id: seal_span::FileId,
    planned: HirRequest<'_>,
    expansion: Option<crate::expand_json::Baseline>,
    timings: &crate::timings::MacroTimings,
    streams: &RunStreams,
) {
    let HirRequest {
        input,
        entry,
        profile,
        plan,
    } = planned;
    // Expansion ends the request: the records are what the user asked for, and
    // type checking would only add diagnostics the command does not report.
    if let Request::Expand { json, trace } = &request {
        if *json {
            // The baseline is captured before this program lowers, so the
            // absence of one here is a pipeline bug, not a missing report.
            let Some(baseline) = expansion.as_ref() else {
                session
                    .diag()
                    .bug("the expansion report has no counter baseline");
            };
            let target = crate::expand_json::Target::of(hir);
            // The timings object appears only when the build asked for it: a
            // golden written without the flag stays byte-identical, and a
            // document that carries clock readings is never a cache input.
            let timings = timings.is_enabled().then(|| timings.snapshot());
            streams.out(format_args!(
                "{}",
                crate::expand_json::expand_json(session, hir, baseline, &target, timings)
            ));
        } else {
            let target = crate::expand_json::Target::of(hir);
            print_expansions(session, hir, macro_defs, *trace, &target, streams);
        }
        return;
    }
    let errors = session.diag().error_count();
    let _arena = ArenaSnapshot {
        session,
        unit_key,
        hir,
    };

    // Declarations and every body are separate queries. The final table is the
    // merge of the declarations pass and each body-local result, preserving the
    // same lookup semantics as a whole-file check.
    let Some(declarations) = session.profiler().time("typeck", || {
        body_cache::declarations(session, unit_key, hir, hir_dependency.clone())
    }) else {
        return;
    };
    if session.diag().error_count() != errors {
        return;
    }
    let body_unit = body_cache::BodyUnit {
        session,
        unit_key,
        hir,
        hir_dependency: hir_dependency.clone(),
        declarations: &declarations,
    };
    let const_query = seal_const_query::ConstQuery::new(
        hir,
        session.diag(),
        session.interner(),
        session.target().pointer_width(),
        &declarations.results,
    );
    let mut typeck = declarations.results.as_ref().clone();
    let mut body_dependencies = Vec::with_capacity(hir.bodies().len());
    for (index, body) in hir.bodies().iter().enumerate() {
        let body_id = seal_hir::BodyId::from_usize(index);
        if body.kind == seal_hir::BodyKind::Closure {
            body_dependencies.push(None);
            continue;
        }
        let Some((checked, dependency)) = session.profiler().time("typeck-body", || {
            body_cache::typeck_body(&body_unit, body_id, &const_query)
        }) else {
            return;
        };
        if session.diag().error_count() != errors {
            return;
        }
        typeck.merge(checked);
        body_dependencies.push(Some(dependency));
    }

    // The entry's exit contract is resolved once, here: monomorphization needs
    // the conversion as an explicit root no body mentions, and code generation
    // must never solve a trait. A definition that is not a plain function is
    // left to the code generator's entry validation, so its diagnostic is not
    // masked by a return-type error.
    let plan_kind = plan.map(|plan| plan.metadata.kind.as_str());
    let harness = matches!(plan_kind, Some("test" | "bench"));
    // The backend validates the entry whenever it emits the process wrapper: an
    // executable, a mono artifact, or an object requested with an explicit
    // entry. A codegen check emits such an object into a temporary directory,
    // so it validates the entry too even though it writes no artifact.
    let backend_emits = match &request {
        Request::Build { .. } => true,
        Request::Check { check_codegen } => *check_codegen,
        _ => false,
    };
    let emits_entry = backend_emits
        && (entry.is_some()
            || matches!(
                &request,
                Request::Build { emit, .. } if matches!(emit, Emit::Executable | Emit::Mono)
            ));
    // Only output with a process entry point resolves the contract: only then
    // is a wrapper emitted, the conversion needed as a root, and the entry
    // validated. Skipping it where the backend validates would make the legacy
    // `i32`/`()` fallback reject an entry the build accepts.
    let needs_entry = !harness && emits_entry;
    let entry_exit = if needs_entry {
        let resolved = resolve_entry_exit(session, hir, &typeck, entry);
        if session.diag().error_count() != errors {
            return;
        }
        resolved
    } else {
        None
    };
    let extra_roots: Vec<seal_ty::Instance> = match entry_exit {
        Some(EntryExit::Convert(instance)) => vec![instance],
        _ => Vec::new(),
    };

    let mut mir_dependencies = Vec::with_capacity(hir.bodies().len());
    let mut mir = session.profiler().time("mir", || {
        let mut mir = seal_mir::Mir::new();
        for (index, body) in hir.bodies().iter().enumerate() {
            let body_id = seal_hir::BodyId::from_usize(index);
            match &body_dependencies[index] {
                Some(dependency) if body.kind != seal_hir::BodyKind::Closure => {
                    let Some((lowered, mir_dependency)) =
                        body_cache::mir_body(&body_unit, body_id, &typeck, dependency.clone())
                    else {
                        return mir;
                    };
                    mir_dependencies.push(Some(mir_dependency));
                    mir.push_body(lowered);
                }
                _ => {
                    mir_dependencies.push(None);
                    mir.push_body(seal_mir::lower_body(hir, &typeck, body));
                }
            }
        }
        mir
    });
    if session.diag().error_count() != errors {
        return;
    }
    if let Err(error) = mir.validate_with(hir) {
        session.diag().bug(format!(
            "MIR lowering produced an invalid body: {}",
            describe_body_error(session, hir, &error)
        ));
    }
    // Drop elaboration runs before constant evaluation: it removes the sites
    // whose value is already gone, so a constant is not rejected for a
    // destructor it never runs. Borrow checking then sees the guards and the
    // replacement drops the program actually executes.
    let elaborated = session.profiler().time("elaborate-drops", || {
        seal_mir::elaborate_drops(hir, &mut mir)
    });
    if let Err(error) = elaborated {
        session
            .diag()
            .bug(format!("drop elaboration failed: {error}"));
    }
    if let Err(error) = mir.validate_with(hir) {
        session.diag().bug(format!(
            "drop elaboration produced an invalid body: {}",
            describe_body_error(session, hir, &error)
        ));
    }
    // Constant evaluation runs before borrow checking: a constant that cannot
    // be evaluated is an error in the initializer, not an ownership question.
    // Later phases read the resulting program instead of evaluating again.
    let mut program = session.profiler().time("const-eval", || {
        seal_const_eval::evaluate_with_evaluator(
            hir,
            &mir,
            session.diag(),
            session.interner(),
            session.target().pointer_width(),
            Some(&const_query),
        )
    });
    if session.diag().error_count() != errors {
        return;
    }
    let aliasing = session.profiler().time("borrowck", || {
        let options = seal_borrowck::CheckOptions {
            workers: session.options().borrowck_jobs,
            cancel: None,
        };
        seal_borrowck::check_with(
            hir,
            &mir,
            Some(&program),
            session.diag(),
            session.interner(),
            &options,
            session.profiler(),
        )
        .into_facts()
    });
    if session.diag().error_count() != errors {
        return;
    }

    // Collection runs even for `check`: it resolves symbolic trait calls and
    // proves the program has a finite, fully concrete instance set.
    let mono_context = crate::mono_cache::MonoContext {
        session,
        unit_key,
        hir,
        hir_dependency: hir_dependency.clone(),
        declarations_dependency: declarations.dependency.clone(),
    };
    // Associated constants are evaluated per instance, and a value can name
    // further items: a function address, an allocation, another constant.
    // Collection and evaluation therefore run against each other until a pass
    // discovers nothing new.
    let mono = session.profiler().time("mono", || {
        seal_mono::collect_evaluating_instances_with_evaluator(
            hir,
            &mir,
            session.diag(),
            session.interner(),
            session.target().pointer_width(),
            &mut program,
            Some(&const_query),
            |constants| {
                seal_mono::collect_with_specializer_and_roots(
                    seal_mono::MonoInputs {
                        hir,
                        mir: &mir,
                        constants,
                        dcx: session.diag(),
                        interner: session.interner(),
                        pointer_width: session.target().pointer_width(),
                        roots: &extra_roots,
                    },
                    |instance, owner, body| {
                        let mir_dependency = hir
                            .body_id_of(owner)
                            .and_then(|id| mir_dependencies[id.index() as usize].clone());
                        crate::mono_cache::specialize(
                            &mono_context,
                            mir_dependency,
                            instance,
                            owner,
                            body,
                            Some(&const_query),
                        )
                    },
                )
            },
        )
    });
    if session.diag().error_count() != errors {
        return;
    }
    if let Err(error) = mono.validate(hir) {
        session.diag().bug(format!(
            "monomorphization produced an invalid instance: {error}"
        ));
    }
    if let Err(error) = mono.validate_globals(&program) {
        session.diag().bug(format!(
            "monomorphization produced an invalid global item: {error}"
        ));
    }

    // A codegen check emits into a temporary object and drops the guard before
    // returning. It never links and never creates a path in the project.
    if let Request::Check {
        check_codegen: true,
    } = &request
    {
        let temporary = match TemporaryDirectory::new() {
            Ok(temporary) => temporary,
            Err(error) => session.diag().bug(error),
        };
        let output_path = temporary.path().join("check.o");
        let target_spec = plan
            .and_then(|plan| plan.target_spec.as_ref())
            .and_then(|target| target.to_spec().ok());
        let opt_level = profile.map_or(seal_session::OptLevel::O0, |profile| {
            match profile.opt_level {
                0 => seal_session::OptLevel::O0,
                1 => seal_session::OptLevel::O1,
                2 => seal_session::OptLevel::O2,
                _ => seal_session::OptLevel::O3,
            }
        });
        let options = CodegenOptions {
            emit: Emit::Object,
            output: output_path,
            runtime: target_spec
                .as_ref()
                .map_or(seal_target::RuntimePolicy::Default, |spec| spec.runtime()),
            panic: target_spec
                .as_ref()
                .map_or(seal_target::PanicStrategy::Abort, |spec| spec.panic()),
            linker: target_spec
                .as_ref()
                .and_then(|spec| spec.linker().map(ToOwned::to_owned)),
            linker_script: target_spec
                .as_ref()
                .and_then(|spec| spec.linker_script().map(Path::to_path_buf)),
            sysroot: target_spec
                .as_ref()
                .and_then(|spec| spec.sysroot().map(Path::to_path_buf)),
            source_date_epoch: plan
                .and_then(|plan| plan.target_spec.as_ref())
                .map_or(0, |target| target.source_date_epoch),
            reproducible: plan
                .and_then(|plan| plan.target_spec.as_ref())
                .is_none_or(|target| target.reproducible),
            target_triple: plan.map(|plan| plan.target.clone()),
            opt_level,
            debug_info: profile.is_some_and(|profile| profile.debug),
            crate_name: input
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned()),
            runtime_archive: None,
            libraries: Vec::new(),
            search_paths: Vec::new(),
            link_args: Vec::new(),
            entry,
            harness: harness_kind(plan_kind),
            cgu_count: profile.map_or(1, |profile| profile.codegen_units),
        };
        let codegen_input = CodegenInput {
            mono: &mono,
            constants: &program,
            hir,
            source_map: session.source_map(),
            interner: session.interner(),
            target: session.target(),
            file: file_id,
            noalias_functions: aliasing.noalias_functions(),
            entry_exit,
        };
        let result = session
            .profiler()
            .time("codegen", || seal_codegen::emit(codegen_input, &options));
        if let Err(error) = result {
            report::codegen_error(session, &error);
        }
        return;
    }

    let Request::Build {
        emit,
        output,
        runtime_archive,
        link,
        planned_output,
        link_metadata,
        cgu_count,
    } = &request
    else {
        if let Request::Api { path } = &request {
            let package_version = plan
                .and_then(|plan| plan.packages.get(plan.primary))
                .map(|package| package.version.as_str())
                .unwrap_or("0.0.0");
            if let Err(error) = api::write(session, hir, package_version, path) {
                session.diag().bug(error);
            }
        }
        return;
    };
    let output_path = planned_output
        .clone()
        .unwrap_or_else(|| artifact_path(output, input, *emit));
    if let Some(parent) = output_path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            session.diag().bug(format!(
                "cannot create the artifact directory `{}`: {error}",
                parent.display()
            ));
        }
    }
    let opt_level = profile.map_or(output.optimization.opt_level, |profile| {
        match profile.opt_level {
            0 => seal_session::OptLevel::O0,
            1 => seal_session::OptLevel::O1,
            2 => seal_session::OptLevel::O2,
            _ => seal_session::OptLevel::O3,
        }
    });
    let target_spec = plan
        .and_then(|plan| plan.target_spec.as_ref())
        .and_then(|target| target.to_spec().ok());
    let mut link_args = link.link_args.clone();
    if let Some(target) = plan.and_then(|plan| plan.target_spec.as_ref()) {
        link_args.extend(target.link_args.iter().map(OsString::from));
    }
    let options = CodegenOptions {
        emit: *emit,
        output: output_path,
        runtime: target_spec
            .as_ref()
            .map_or(seal_target::RuntimePolicy::Default, |spec| spec.runtime()),
        panic: target_spec
            .as_ref()
            .map_or(seal_target::PanicStrategy::Abort, |spec| spec.panic()),
        linker: target_spec
            .as_ref()
            .and_then(|spec| spec.linker().map(ToOwned::to_owned)),
        linker_script: target_spec
            .as_ref()
            .and_then(|spec| spec.linker_script().map(Path::to_path_buf)),
        sysroot: target_spec
            .as_ref()
            .and_then(|spec| spec.sysroot().map(Path::to_path_buf)),
        source_date_epoch: plan
            .and_then(|plan| plan.target_spec.as_ref())
            .map_or(0, |target| target.source_date_epoch),
        reproducible: plan
            .and_then(|plan| plan.target_spec.as_ref())
            .is_none_or(|target| target.reproducible),
        target_triple: plan.map(|plan| plan.target.clone()),
        opt_level,
        debug_info: profile.map_or(output.optimization.debug_info, |profile| profile.debug),
        crate_name: input
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned()),
        runtime_archive: runtime_archive.map(Path::to_path_buf),
        libraries: link.libraries.clone(),
        search_paths: link.search_paths.clone(),
        link_args,
        entry,
        harness: match plan_kind {
            Some("test") => Some(seal_codegen::HarnessKind::Test),
            Some("bench") => Some(seal_codegen::HarnessKind::Bench),
            _ => None,
        },
        cgu_count: cgu_count
            .as_ref()
            .copied()
            .unwrap_or_else(|| profile.map_or(1, |profile| profile.codegen_units)),
    };
    let codegen_input = CodegenInput {
        mono: &mono,
        constants: &program,
        hir,
        source_map: session.source_map(),
        interner: session.interner(),
        target: session.target(),
        file: file_id,
        noalias_functions: aliasing.noalias_functions(),
        entry_exit,
    };
    let result = session
        .profiler()
        .time("codegen", || seal_codegen::emit(codegen_input, &options));
    if let Err(error) = result {
        report::codegen_error(session, &error);
        return;
    }
    if let Some(path) = link_metadata
        && let Err(error) = write_link_metadata(session, hir, path, harness_kind(plan_kind))
    {
        session.diag().bug(error);
    }
}

/// Resolves the entry point's exit contract.
///
/// `E6001` is reported at the entry definition when its return type has no
/// usable conversion; the caller decides whether that ends the pipeline.
fn resolve_entry_exit(
    session: &Session,
    hir: &seal_hir::Hir,
    typeck: &seal_typeck::TypeckResults,
    entry: Option<DefId>,
) -> Option<EntryExit> {
    let definition = match entry {
        Some(definition) => Some(definition),
        None => match hir.main_definition() {
            seal_hir::MainDefinition::Found(definition) => Some(definition),
            seal_hir::MainDefinition::Missing | seal_hir::MainDefinition::Multiple(_) => None,
        },
    };
    let entry_return = session.profiler().time("entry-return", || {
        definition
            .filter(|definition| entry_is_resolvable(hir, *definition))
            .and_then(|definition| {
                seal_typeck::check_entry_return(
                    hir,
                    session.diag(),
                    session.interner(),
                    session.target().pointer_width(),
                    typeck,
                    definition,
                )
            })
    });
    entry_return.map(|entry_return| match entry_return {
        seal_typeck::EntryReturn::Unit => EntryExit::Unit,
        seal_typeck::EntryReturn::I32 => EntryExit::I32,
        seal_typeck::EntryReturn::Convert(instance) => EntryExit::Convert(instance),
    })
}

/// Returns whether an entry definition's return contract can be resolved.
///
/// A definition that is not a function, declares generic parameters, or takes
/// parameters is reported by the code generator's entry validation. Resolving
/// its return type first would mask that diagnostic with a cascading one.
fn entry_is_resolvable(hir: &seal_hir::Hir, definition: DefId) -> bool {
    hir.definitions().get(definition).kind == DefKind::Function
        && hir.flattened_generics(definition).is_empty()
        && hir
            .body_of(definition)
            .is_some_and(|body| body.params.is_empty())
}

/// Returns the harness kind named by a plan target kind, when it is one.
fn harness_kind(plan_kind: Option<&str>) -> Option<seal_codegen::HarnessKind> {
    match plan_kind {
        Some("test") => Some(seal_codegen::HarnessKind::Test),
        Some("bench") => Some(seal_codegen::HarnessKind::Bench),
        _ => None,
    }
}

/// The harness entry list written into link metadata.
#[derive(serde::Serialize)]
struct HarnessMetadata {
    kind: String,
    entries: Vec<String>,
}

/// Writes the libraries named by `link` directives and the harness entries
/// for a later link action.
#[derive(serde::Serialize)]
struct LinkMetadata {
    version: u32,
    libraries: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    harness: Option<HarnessMetadata>,
}

fn write_link_metadata(
    session: &Session,
    hir: &seal_hir::Hir,
    path: &Path,
    harness: Option<seal_codegen::HarnessKind>,
) -> Result<(), String> {
    let harness = match harness {
        Some(kind) => {
            let kind_name = match kind {
                seal_codegen::HarnessKind::Test => "test",
                seal_codegen::HarnessKind::Bench => "bench",
            };
            let entries = seal_codegen::harness_entry_names(hir, session.interner(), kind)
                .map_err(|error| format!("cannot collect harness metadata: {error}"))?;
            Some(HarnessMetadata {
                kind: kind_name.to_owned(),
                entries,
            })
        }
        None => None,
    };
    let metadata = LinkMetadata {
        version: 2,
        libraries: hir
            .link_directives()
            .iter()
            .map(|directive| session.interner().resolve(directive.name).to_owned())
            .collect(),
        harness,
    };
    let text = serde_json::to_string_pretty(&metadata)
        .map_err(|error| format!("cannot serialize link metadata: {error}"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "cannot create the link metadata directory `{}`: {error}",
                parent.display()
            )
        })?;
    }
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&temporary, text)
        .map_err(|error| format!("cannot write `{}`: {error}", temporary.display()))?;
    std::fs::rename(&temporary, path)
        .map_err(|error| format!("cannot replace `{}`: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use seal_query::{QueryKind, QueryStats};

    use super::*;
    use crate::cli::Cli;

    struct TempFile(PathBuf);

    impl TempFile {
        fn new(name: &str, source: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("seal-incremental-{}-{name}.sl", std::process::id()));
            std::fs::write(&path, source).expect("the test source is writable");
            Self(path)
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn serialize_sessions() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn persistent_session(arguments: &crate::cli::CompileArgs) -> Arc<std::sync::Mutex<Session>> {
        let options = session_options(arguments, None).expect("the options resolve");
        let unit = compile_unit_key(arguments, None);
        crate::session_cache::acquire(&options, &unit).expect("the session exists")
    }

    fn check(path: &Path, tag: &str) -> (crate::cli::CompileArgs, Outcome) {
        let cli = Cli::parse_from([
            "sealc".to_owned(),
            "check".to_owned(),
            path.display().to_string(),
            "--remap-path-prefix".to_owned(),
            format!("/seal-test-{tag}-never-present={tag}"),
        ])
        .expect("valid check arguments");
        let crate::cli::CliCommand::Check(args) = cli.command else {
            unreachable!("the command is check");
        };
        let outcome = compile(
            &args.compile,
            Request::Check {
                check_codegen: false,
            },
            SessionPolicy::Persistent,
            &RunStreams::process(),
        )
        .expect("the check runs");
        (args.compile, outcome)
    }

    #[test]
    fn ephemeral_compiles_do_not_populate_the_persistent_cache() {
        let _sessions = serialize_sessions();
        let file = TempFile::new("ephemeral", "func main() -> i32 { 0 }\n");
        let cli = Cli::parse_from([
            "sealc".to_owned(),
            "check".to_owned(),
            file.0.display().to_string(),
            "--remap-path-prefix".to_owned(),
            "/seal-test-ephemeral-never-present=ephemeral".to_owned(),
        ])
        .expect("valid check arguments");
        let crate::cli::CliCommand::Check(args) = cli.command else {
            unreachable!("the command is check");
        };
        crate::session_cache::clear();
        let outcome = compile(
            &args.compile,
            Request::Check {
                check_codegen: false,
            },
            SessionPolicy::Ephemeral,
            &RunStreams::process(),
        )
        .expect("the check runs");
        assert!(matches!(outcome, Outcome::Success));
        assert_eq!(
            crate::session_cache::stats().entries,
            0,
            "a one-shot compilation owns its session and drops it"
        );
    }

    #[test]
    fn editing_one_body_reuses_the_other_bodies() {
        let _sessions = serialize_sessions();
        let file = TempFile::new(
            "body-edit",
            "func first() -> i32 { 1 }\nfunc second() -> i32 { 2 }\n",
        );
        let (arguments, outcome) = check(&file.0, "body");
        assert!(matches!(outcome, Outcome::Success));
        let session = persistent_session(&arguments);
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        session.queries().reset_stats();
        drop(session);

        std::fs::write(
            &file.0,
            "func first() -> i32 { 1 }\nfunc second() -> i32 { 3 }\n",
        )
        .expect("the edit is writable");
        let (_, outcome) = check(&file.0, "body");
        assert!(matches!(outcome, Outcome::Success));
        let session = persistent_session(&arguments);
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let after = session.queries().stats();
        let misses = |kind| after.by_kind.get(&kind).map_or(0, |stats| stats.misses);
        let hits = |kind| after.by_kind.get(&kind).map_or(0, |stats| stats.hits);

        assert_eq!(misses(QueryKind::Tokens), 1);
        assert_eq!(misses(QueryKind::Ast), 1);
        assert_eq!(misses(QueryKind::ModuleItems), 1);
        assert_eq!(misses(QueryKind::Signature), 0);
        assert_eq!(
            misses(QueryKind::TypeckBody),
            1,
            "only the edited body is checked"
        );
        assert_eq!(
            misses(QueryKind::MirBody),
            1,
            "only the edited body is lowered"
        );
        assert_eq!(misses(QueryKind::MonoInstance), 1);
        assert!(hits(QueryKind::TypeckBody) >= 1);
        assert!(hits(QueryKind::MirBody) >= 1);
        assert!(hits(QueryKind::MonoInstance) >= 1);
    }

    #[test]
    fn cached_body_diagnostics_are_replayed() {
        let _sessions = serialize_sessions();
        let file = TempFile::new(
            "diagnostic-replay",
            "func first() -> i32 { 1 }\nfunc second() -> i32 { true }\n",
        );
        let (arguments, outcome) = check(&file.0, "replay");
        assert!(matches!(outcome, Outcome::Failed(_)));
        let session = persistent_session(&arguments);
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(session.diag().error_count(), 1);
        drop(session);

        let (_, outcome) = check(&file.0, "replay");
        assert!(matches!(outcome, Outcome::Failed(_)));
        let session = persistent_session(&arguments);
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            session.diag().error_count(),
            1,
            "a cache hit must replay the body's diagnostic"
        );
    }

    #[test]
    fn editing_a_signature_invalidates_bodies_without_rechecking_the_file() {
        let _sessions = serialize_sessions();
        let file = TempFile::new(
            "signature-edit",
            "func first(value: i32) -> i32 { value }\nfunc second() -> i32 { 2 }\n",
        );
        let (arguments, outcome) = check(&file.0, "signature");
        assert!(matches!(outcome, Outcome::Success));
        let session = persistent_session(&arguments);
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        session.queries().reset_stats();
        drop(session);

        std::fs::write(
            &file.0,
            "func first(value: i64) -> i64 { value }\nfunc second() -> i32 { 2 }\n",
        )
        .expect("the edit is writable");
        let (_, outcome) = check(&file.0, "signature");
        assert!(matches!(outcome, Outcome::Success));
        let session = persistent_session(&arguments);
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let after = session.queries().stats();
        assert_eq!(after.by_kind[&QueryKind::Signature].misses, 1);
        assert_eq!(after.by_kind[&QueryKind::Tokens].misses, 1);
        assert!(after.by_kind[&QueryKind::TypeckBody].misses >= 2);
    }

    /// The result of one measured compile.
    struct Measurement {
        outcome: Outcome,
        errors: usize,
        stats: QueryStats,
    }

    impl Measurement {
        fn misses(&self, kind: QueryKind) -> u64 {
            self.stats
                .by_kind
                .get(&kind)
                .map_or(0, |stats| stats.misses)
        }

        fn hits(&self, kind: QueryKind) -> u64 {
            self.stats.by_kind.get(&kind).map_or(0, |stats| stats.hits)
        }

        /// Queries that ran and produced a changed result.
        ///
        /// Compiler-owned builtin bodies rerun with the unit but keep the same
        /// fingerprint, so they count as backdated misses rather than changed
        /// results.
        fn changed(&self, kind: QueryKind) -> u64 {
            self.stats
                .by_kind
                .get(&kind)
                .map_or(0, |stats| stats.misses.saturating_sub(stats.backdated))
        }
    }

    /// Compiles `before`, resets the statistics, compiles `after`, and returns
    /// both measurements. Macro fixtures use this to observe what an edit
    /// invalidates.
    fn measure_edit(name: &str, before: &str, after: &str) -> (Measurement, Measurement) {
        let file = TempFile::new(name, before);
        let (arguments, outcome) = check_bare(&file.0, name);
        let first = measurement(&arguments, outcome);

        std::fs::write(&file.0, after).expect("the edit is writable");
        let (_, outcome) = check_bare(&file.0, name);
        let second = measurement(&arguments, outcome);
        (first, second)
    }

    /// Checks one file without the standard library, so the statistics of a
    /// macro fixture are not dominated by the library's own inputs.
    fn check_bare(path: &Path, tag: &str) -> (crate::cli::CompileArgs, Outcome) {
        let cli = Cli::parse_from([
            "sealc".to_owned(),
            "check".to_owned(),
            path.display().to_string(),
            "--no-stdlib".to_owned(),
            "--remap-path-prefix".to_owned(),
            format!("/seal-test-{tag}-never-present={tag}"),
        ])
        .expect("valid check arguments");
        let crate::cli::CliCommand::Check(args) = cli.command else {
            unreachable!("the command is check");
        };
        let outcome = compile(
            &args.compile,
            Request::Check {
                check_codegen: false,
            },
            SessionPolicy::Persistent,
            &RunStreams::process(),
        )
        .expect("the check runs");
        (args.compile, outcome)
    }

    fn measurement(arguments: &crate::cli::CompileArgs, outcome: Outcome) -> Measurement {
        let session = persistent_session(arguments);
        let session = session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stats = session.queries().stats();
        let errors = session.diag().error_count();
        session.queries().reset_stats();
        Measurement {
            outcome,
            errors,
            stats,
        }
    }

    #[test]
    fn a_body_edit_keeps_macro_ids() {
        let _sessions = serialize_sessions();
        let before = "macro twice -> expr { ($value:expr) => $value + $value }\n\
                      func first() -> i32 { twice!(1) }\n\
                      func second() -> i32 { 2 }\n";
        let after = before.replace("second() -> i32 { 2 }", "second() -> i32 { 3 }");
        let (first, second) = measure_edit("macro-body-edit", before, &after);
        assert!(matches!(first.outcome, Outcome::Success), "first build");
        assert!(matches!(second.outcome, Outcome::Success), "second build");
        assert_eq!(second.errors, 0, "the macro call still resolves");
        assert_eq!(
            second.misses(QueryKind::TypeckBody),
            1,
            "only the edited body is checked"
        );
        assert_eq!(
            second.misses(QueryKind::MirBody),
            1,
            "only the edited body is lowered"
        );
    }

    #[test]
    fn a_definition_edit_invalidates_its_callers() {
        let _sessions = serialize_sessions();
        let before = "macro twice -> expr { ($value:expr) => $value + $value }\n\
                      func first() -> i32 { twice!(1) }\n\
                      func second() -> i32 { twice!(2) }\n";
        let after = before.replace("$value + $value", "$value * 3");
        let (first, second) = measure_edit("macro-definition-edit", before, &after);
        assert!(matches!(first.outcome, Outcome::Success));
        assert!(matches!(second.outcome, Outcome::Success));
        assert_eq!(second.errors, 0);
        assert!(
            second.misses(QueryKind::TypeckBody) >= 2,
            "both callers are checked again: {}",
            second.misses(QueryKind::TypeckBody)
        );
    }

    #[test]
    fn an_unused_definition_edit_reports_no_diagnostic() {
        let _sessions = serialize_sessions();
        let before = "macro unused -> expr { ($value:expr) => $value + $value }\n\
                      func first() -> i32 { 1 }\n\
                      func second() -> i32 { 2 }\n";
        let after = before.replace("$value + $value", "$value * 3");
        let (first, second) = measure_edit("macro-unused-edit", before, &after);
        assert!(matches!(first.outcome, Outcome::Success));
        assert!(matches!(second.outcome, Outcome::Success));
        assert_eq!(second.errors, 0);
        // A declaration edit changes the unit's declaration fingerprint, so
        // the unit's own bodies are lowered again; what it must not do is make
        // the edit look like an error.
        assert!(
            second.changed(QueryKind::TypeckBody) <= 3,
            "only the unit's own bodies are refreshed: {:?}",
            second.stats
        );
    }

    #[test]
    fn a_caller_edit_does_not_change_other_modules() {
        let _sessions = serialize_sessions();
        let before = "func first() -> i32 { 2 }\n\
                      func second() -> i32 { 3 }\n\
                      func untouched() -> i32 { 4 }\n";
        let after = before.replace("second() -> i32 { 3 }", "second() -> i32 { 3 + 1 }");
        let (first, second) = measure_edit("caller-edit", before, &after);
        assert!(matches!(first.outcome, Outcome::Success));
        assert!(matches!(second.outcome, Outcome::Success));
        assert_eq!(second.errors, 0);
        assert!(
            second.misses(QueryKind::TypeckBody) <= 2,
            "only the edited file's bodies are refreshed: {:?}",
            second.stats
        );
        assert!(
            second.hits(QueryKind::TypeckBody) >= 1,
            "the untouched body comes from the cache"
        );
    }

    #[test]
    fn a_cfg_flip_removes_and_adds_a_generated_item() {
        let _sessions = serialize_sessions();
        let enabled = "macro emit -> item {\n  () => {\n    public func `generated`() -> i32 { 1 }\n  }\n}\n\n\
                       cfg(true) emit!();\n\nfunc main() -> i32 { generated() }\n";
        let disabled = enabled.replace("cfg(true)", "cfg(false)");
        let (present, removed) = measure_edit("macro-cfg-off", enabled, &disabled);
        assert!(matches!(present.outcome, Outcome::Success));
        assert_eq!(present.errors, 0);
        assert!(matches!(removed.outcome, Outcome::Failed(_)));
        assert_eq!(removed.errors, 1, "the generated item is gone");

        let file = TempFile::new("macro-cfg-on", &disabled);
        let (arguments, outcome) = check(&file.0, "macro-cfg-on");
        assert!(matches!(outcome, Outcome::Failed(_)));
        let _ = measurement(&arguments, outcome);
        std::fs::write(&file.0, enabled).expect("the edit is writable");
        let (_, outcome) = check(&file.0, "macro-cfg-on");
        let restored = measurement(&arguments, outcome);
        assert!(matches!(restored.outcome, Outcome::Success));
        assert_eq!(restored.errors, 0, "the generated item is back");
    }

    #[test]
    fn a_generated_item_change_invalidates_its_module() {
        let _sessions = serialize_sessions();
        let before = "macro emit -> item {\n  () => {\n    public func `generated`() -> i32 { 1 }\n  }\n}\n\n\
                      emit!();\n\nfunc main() -> i32 { generated() }\n";
        let after = before.replace(
            "public func `generated`() -> i32 { 1 }",
            "public func `generated`() -> bool { true }",
        );
        let (first, second) = measure_edit("generated-item-change", before, &after);
        assert!(matches!(first.outcome, Outcome::Success));
        assert!(matches!(second.outcome, Outcome::Failed(_)));
        assert_eq!(
            second.errors, 1,
            "the caller sees the generated type change"
        );
        assert!(second.misses(QueryKind::TypeckBody) >= 1);
    }

    /// A package directory compiled through `--plan`.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("seal-incremental-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory is writable");
            Self(path)
        }

        fn write(&self, name: &str, source: &str) {
            std::fs::write(self.0.join(name), source).expect("the test source is writable");
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_macro_import_edit_invalidates_the_file() {
        let _sessions = serialize_sessions();
        let directory = TempDir::new("macro-import");
        directory.write(
            "util.sl",
            "module app::util;\n\ninternal macro emit -> item {\n  () => {\n    \
             internal func `generated`() -> i32 { 1 }\n  }\n}\n",
        );
        directory.write(
            "main.sl",
            "use app::util::emit;\n\nemit!();\n\nfunc main() -> i32 { generated() }\n",
        );
        let compile = |tag: &str| {
            let cli = Cli::parse_from([
                "sealc".to_owned(),
                "check".to_owned(),
                directory.0.join("main.sl").display().to_string(),
                directory.0.join("util.sl").display().to_string(),
                "--plan".to_owned(),
                "--no-stdlib".to_owned(),
                "--remap-path-prefix".to_owned(),
                format!("/seal-test-{tag}-never-present={tag}"),
            ])
            .expect("valid check arguments");
            let crate::cli::CliCommand::Check(args) = cli.command else {
                unreachable!("the command is check");
            };
            let outcome = compile(
                &args.compile,
                Request::Check {
                    check_codegen: false,
                },
                SessionPolicy::Persistent,
                &RunStreams::process(),
            )
            .expect("the check runs");
            (args.compile, outcome)
        };

        let (arguments, outcome) = compile("macro-import");
        assert!(
            matches!(outcome, Outcome::Success),
            "the original import resolves"
        );
        let _ = measurement(&arguments, outcome);

        directory.write(
            "main.sl",
            "use app::util::missing;\n\nfunc main() -> i32 { 0 }\n",
        );
        let (_, outcome) = compile("macro-import");
        let after = measurement(&arguments, outcome);
        assert!(matches!(after.outcome, Outcome::Failed(_)));
        assert_eq!(after.errors, 1, "the edited import no longer resolves");
        assert_eq!(
            after.misses(QueryKind::ModuleItems),
            1,
            "the edited file is lowered again"
        );
    }

    #[test]
    fn the_query_stamp_changes_exactly_once() {
        let _sessions = serialize_sessions();
        let file = TempFile::new(
            "macro-stamp",
            "macro twice -> expr { ($value:expr) => $value + $value }\n\n\
             func main() -> i32 { twice!(1) }\n",
        );
        let (arguments, outcome) = check_bare(&file.0, "macro-stamp");
        assert!(matches!(outcome, Outcome::Success));
        let _ = measurement(&arguments, outcome);

        let (_, outcome) = check_bare(&file.0, "macro-stamp");
        let unchanged = measurement(&arguments, outcome);
        assert_eq!(
            unchanged.misses(QueryKind::ModuleItems),
            0,
            "an unchanged file reuses its module items"
        );
        assert!(unchanged.hits(QueryKind::ModuleItems) >= 1);

        std::fs::write(
            &file.0,
            "macro twice -> expr { ($value:expr) => $value + $value }\n\n\
             func main() -> i32 { twice!(2) }\n",
        )
        .expect("the edit is writable");
        let (_, outcome) = check_bare(&file.0, "macro-stamp");
        let edited = measurement(&arguments, outcome);
        assert_eq!(
            edited.misses(QueryKind::ModuleItems),
            1,
            "the real change computes the module items once"
        );

        let (_, outcome) = check_bare(&file.0, "macro-stamp");
        let settled = measurement(&arguments, outcome);
        assert_eq!(
            settled.misses(QueryKind::ModuleItems),
            0,
            "the stamp does not change again without an edit"
        );
    }

    #[test]
    fn a_macro_call_edit_invalidates_the_file() {
        let _sessions = serialize_sessions();
        let before = "macro twice -> expr { ($value:expr) => $value + $value }\n\n\
                      func main() -> i32 { twice!(1) }\n";
        let after = before.replace("twice!(1)", "twice!(true)");
        let (first, second) = measure_edit("macro-call-edit", before, &after);
        assert!(matches!(first.outcome, Outcome::Success));
        assert!(matches!(second.outcome, Outcome::Failed(_)));
        assert_eq!(second.errors, 1, "the new argument is rejected");
        assert_eq!(second.misses(QueryKind::Tokens), 1);
    }
}
