//! Programs compiled against the real standard library.
//!
//! A `Fixture` lowers one file, which is all an interpreter test needs when the
//! program only uses the language. The owning types of the standard library are
//! different: `Box`, `Vec`, and `String` live in `<stdlib>/std`, so a test that
//! runs them has to build the same package plan the driver builds. This module
//! does that once per program and nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use seal_def::{DefId, PackageId, PackageInstanceId};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter, Level};
use seal_hir::{
    CfgEnvironment, Hir, ModulePath, PackagePlan, PackagePlanDependency, PackagePlanEntry,
    PackagePlanFile, PreludeSource,
};
use seal_index::Idx;
use seal_interp::ConstValue;
use seal_span::{FileName, SourceMap};
use seal_symbol::{Interner, Symbol};

use super::support::{Arg, budget, value_of};
use crate::{Limits, Outcome, Vm, VmError};

/// The packages every program needs: the language core and the standard library.
const PACKAGES: [&str; 2] = ["core", "std"];

/// A program compiled with the standard library available.
pub(crate) struct StdFixture {
    pub(crate) hir: Hir,
    pub(crate) mir: seal_mir::Mir,
    pub(crate) interner: Interner,
    /// The session's source map, which a host kernel lexes into.
    pub(crate) map: Arc<SourceMap>,
    recording: Recording,
    package: PackageId,
}

#[derive(Clone, Default)]
struct Recording(Arc<Mutex<Vec<Diagnostic>>>);

impl Emitter for Recording {
    fn emit(&mut self, diagnostic: &Diagnostic, _source_map: &SourceMap) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(diagnostic.clone());
        Ok(())
    }
}

impl StdFixture {
    /// Compiles `source` with `core` and `std`, asserting the front end is clean.
    pub(crate) fn clean(source: &str) -> Self {
        let fixture = Self::compile(source);
        let errors: Vec<_> = fixture
            .diagnostics()
            .into_iter()
            .filter(|diagnostic| diagnostic.level() == Level::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "unexpected errors: {:#?}",
            errors
                .iter()
                .map(|diagnostic| (diagnostic.code(), diagnostic.message(), diagnostic.labels()))
                .collect::<Vec<_>>()
        );
        fixture
    }

    /// Compiles `source` without checking for front-end errors.
    pub(crate) fn compile(source: &str) -> Self {
        let stdlib = seal_stdlib::Stdlib::load().expect("the standard library is installed");
        let map = Arc::new(SourceMap::new());
        let recording = Recording::default();
        let dcx = DiagCtxt::new(Box::new(recording.clone()), Arc::clone(&map));
        let interner = Interner::new();

        let mut entries = Vec::new();
        let mut loaded = Vec::new();
        let mut user_edition = None;
        for (position, name) in PACKAGES.iter().enumerate() {
            let package = stdlib
                .package(name)
                .unwrap_or_else(|| panic!("the standard library has no package `{name}`"));
            user_edition.get_or_insert(package.edition);
            let mut files = Vec::new();
            for file in &package.files {
                let identity = identity(stdlib.root(), file);
                let text = std::fs::read_to_string(file)
                    .unwrap_or_else(|error| panic!("cannot read `{identity}`: {error}"));
                let file_id = map
                    .add_file(FileName::virtual_name(identity), text)
                    .expect("the standard-library source registers");
                let registered = map.file(file_id).expect("the registered file exists");
                let lexed = seal_lexer::lex(&registered, &dcx, &interner);
                let ast = seal_parser::parse(&lexed, &dcx, &interner);
                loaded.push((file_id, ast));
                files.push(PackagePlanFile {
                    file: file_id,
                    primary: file.ends_with(Path::new("src").join("lib.sl")),
                });
            }
            let mut exposed = Vec::with_capacity(package.exposed.len());
            for path in &package.exposed {
                exposed.push(module_path(&interner, path));
            }
            let mut dependencies = Vec::with_capacity(package.dependencies.len());
            for dependency in &package.dependencies {
                dependencies.push(PackagePlanDependency {
                    alias: interner.intern(&dependency.alias),
                    package: package_id(&dependency.package),
                });
            }
            entries.push(PackagePlanEntry {
                name: interner.intern(&package.name),
                edition: package.edition,
                instance: PackageInstanceId::from_usize(position + 1),
                files,
                exposed,
                dependencies,
                cfg: cfg(),
                prelude: None,
                // The fixture's `core` and `std` are the standard library the
                // test runs, which is what lets them declare host operations.
                stdlib: true,
                harness: None,
            });
        }

        let file_id = map
            .add_file(FileName::virtual_name("test.sl"), source.to_owned())
            .expect("the test source registers");
        let registered = map.file(file_id).expect("the registered file exists");
        let lexed = seal_lexer::lex(&registered, &dcx, &interner);
        let ast = seal_parser::parse(&lexed, &dcx, &interner);
        loaded.push((file_id, ast));
        let prelude = stdlib.prelude_for("std").map(|path| PreludeSource {
            package: package_id("std"),
            module: module_path(
                &interner,
                path.split_once("::").map_or("", |(_, module)| module),
            ),
        });
        let primary = PackageId::from_usize(entries.len());
        entries.push(PackagePlanEntry {
            name: interner.intern("main"),
            stdlib: false,
            edition: user_edition.expect("at least one standard-library package exists"),
            instance: PackageInstanceId::from_usize(0),
            files: vec![PackagePlanFile {
                file: file_id,
                primary: true,
            }],
            exposed: vec![ModulePath::root()],
            dependencies: vec![
                PackagePlanDependency {
                    alias: interner.intern("core"),
                    package: package_id("core"),
                },
                PackagePlanDependency {
                    alias: interner.intern("std"),
                    package: package_id("std"),
                },
            ],
            cfg: CfgEnvironment::default(),
            prelude,
            harness: None,
        });

        let plan = PackagePlan {
            packages: entries,
            primary,
        };
        let host = target();
        let hir = seal_hir::lower_package_with_pointer_width(
            &plan,
            &loaded,
            &dcx,
            &interner,
            host.c_abi(),
            host.pointer_width(),
        );
        let typeck = seal_typeck::check(&hir, &dcx, &interner, host.pointer_width());
        let mut mir = seal_mir::lower(&hir, &typeck);
        seal_mir::elaborate_drops(&hir, &mut mir)
            .expect("drop elaboration preserves its invariants");
        Self {
            hir,
            mir,
            interner,
            map,
            recording,
            package: primary,
        }
    }

    /// Returns the diagnostics the front end reported.
    pub(crate) fn diagnostics(&self) -> Vec<Diagnostic> {
        self.recording
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Returns the definition named `name` in the test package.
    pub(crate) fn definition(&self, name: &str) -> DefId {
        self.hir
            .definitions()
            .iter_enumerated()
            .find(|(def, data)| {
                self.hir.definitions().package(*def) == self.package
                    && self.symbol(data.name) == name
            })
            .map(|(def, _)| def)
            .unwrap_or_else(|| panic!("no definition named `{name}` in the test package"))
    }

    /// Resolves a symbol.
    pub(crate) fn symbol(&self, symbol: Symbol) -> String {
        self.interner.resolve(symbol).to_owned()
    }

    /// Creates an interpreter over this program.
    pub(crate) fn vm(&self) -> Vm<'_> {
        Vm::new(&self.hir, &self.mir, &self.interner, 64)
    }

    /// Calls `name` with `args` under the default limits.
    pub(crate) fn call(&self, name: &str, args: &[Arg]) -> Result<ConstValue, VmError> {
        let def = self.definition(name);
        let values = self.values(name, args);
        self.vm().run(def, &values)
    }

    /// Calls `name` with `args` under explicit limits and a fresh budget.
    pub(crate) fn call_with(
        &self,
        name: &str,
        args: &[Arg],
        limits: Limits,
    ) -> Result<Outcome, VmError> {
        let def = self.definition(name);
        let values = self.values(name, args);
        self.vm().run_with(def, &values, &budget(), limits)
    }

    /// Builds the argument values for `name` from `args`.
    pub(crate) fn values(&self, name: &str, args: &[Arg]) -> Vec<ConstValue> {
        let def = self.definition(name);
        let body = self.mir.body_of(def).expect("the function has a body");
        assert_eq!(
            body.arg_count,
            args.len(),
            "`{name}` takes {} arguments",
            body.arg_count
        );
        args.iter()
            .enumerate()
            .map(|(index, argument)| {
                let ty = body
                    .locals
                    .iter()
                    .nth(index + 1)
                    .expect("the parameter exists")
                    .ty;
                value_of(&self.hir, ty, *argument)
            })
            .collect()
    }
}

/// Returns the plan identity of a standard-library package name.
fn package_id(name: &str) -> PackageId {
    let index = PACKAGES
        .iter()
        .position(|candidate| *candidate == name)
        .unwrap_or_else(|| panic!("`{name}` is not a planned package"));
    PackageId::from_usize(index)
}

/// Returns the virtual identity of a standard-library file.
fn identity(root: &Path, file: &Path) -> String {
    let relative = file
        .strip_prefix(root)
        .unwrap_or_else(|_| panic!("`{}` is outside `{}`", file.display(), root.display()))
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    format!("<stdlib>/{relative}")
}

/// Builds a module path from an `a::b` spelling.
fn module_path(interner: &Interner, value: &str) -> ModulePath {
    if value == "root" {
        return ModulePath::root();
    }
    let segments: Vec<Symbol> = value
        .split("::")
        .filter(|segment| !segment.is_empty())
        .map(|segment| interner.intern(segment))
        .collect();
    if segments.is_empty() {
        ModulePath::root()
    } else {
        ModulePath::new(segments)
    }
}

/// Returns the specification of the host target.
fn target() -> seal_target::TargetSpec {
    seal_target::host_triple().spec()
}

/// Returns the `cfg` environment the host target uses.
fn cfg() -> CfgEnvironment {
    let target = target();
    CfgEnvironment {
        features: BTreeSet::new(),
        target_os: target.triple().os().as_str().to_owned(),
        target_arch: target.triple().arch().as_str().to_owned(),
        target_env: String::new(),
        pointer_width: target.pointer_width(),
        debug_assertions: true,
        test: false,
        bench: false,
        env: BTreeMap::new(),
    }
}
