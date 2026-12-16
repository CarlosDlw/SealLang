//! Fixtures and structural helpers for MIR tests.

use std::io;
use std::sync::{Arc, Mutex};

use seal_ast::Ast;
use seal_def::DefKind;
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_hir::Hir;
use seal_span::{FileId, FileName, SourceFile, SourceMap};
use seal_symbol::{Interner, Symbol};
use seal_ty::TyId;

use crate::body::Body;
use crate::id::LocalId;
use crate::mir::Mir;
use crate::place::Place;
use crate::rvalue::Rvalue;
use crate::statement::Statement;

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

impl Recording {
    fn diagnostics(&self) -> Vec<Diagnostic> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

pub(crate) struct Fixture {
    #[allow(dead_code)]
    map: Arc<SourceMap>,
    dcx: DiagCtxt,
    interner: Interner,
    file: Arc<SourceFile>,
    file_id: FileId,
    recording: Recording,
}

impl Fixture {
    pub(crate) fn new(source: &str) -> Self {
        let map = Arc::new(SourceMap::new());
        let id = map
            .add_file(FileName::virtual_name("test.sl"), source.to_owned())
            .expect("test source registers");
        let file = map.file(id).expect("registered file exists");
        let recording = Recording::default();
        let dcx = DiagCtxt::new(Box::new(recording.clone()), Arc::clone(&map));
        Self {
            map,
            dcx,
            interner: Interner::new(),
            file,
            file_id: id,
            recording,
        }
    }

    fn parse(&self) -> Ast {
        let lexed = seal_lexer::lex(&self.file, &self.dcx, &self.interner);
        seal_parser::parse(&lexed, &self.dcx, &self.interner)
    }

    /// Lowers the file as `package`, marking `core` as the standard library.
    ///
    /// The driver marks the standard-library packages in the plan, and `core`
    /// is one of them; a fixture that leaves the flag off would reject the
    /// inherent impls the real plan accepts.
    fn lower_in_package(&self, package: &str) -> (Hir, Mir) {
        self.lower_in_package_flagged(package, package == "core")
    }

    /// Lowers the file as a standard-library package, which is the only place a
    /// `@host` declaration is accepted.
    fn lower_in_stdlib(&self, package: &str) -> (Hir, Mir) {
        self.lower_in_package_flagged(package, true)
    }

    fn lower_in_package_flagged(&self, package: &str, stdlib: bool) -> (Hir, Mir) {
        let ast = self.parse();
        let mut plan = seal_hir::PackagePlan::single(self.interner.intern(package), self.file_id);
        for entry in &mut plan.packages {
            entry.stdlib = stdlib;
        }
        let hir = seal_hir::lower_package(
            &plan,
            &[(self.file_id, ast)],
            &self.dcx,
            &self.interner,
            seal_ty::CAbiProperties::default(),
        );
        let results = seal_typeck::check(&hir, &self.dcx, &self.interner, 64);
        let mir = crate::lower(&hir, &results);
        (hir, mir)
    }

    /// Lowers `source`, registering a destructor for each named aggregate.
    ///
    /// `impl Drop` is not part of the surface yet, so a test that needs a type
    /// with a destructor registers one before MIR lowering, which is exactly
    /// where HIR lowering will record it once the syntax exists. Every
    /// destructor points at the first function of the source; these tests only
    /// need the registry to answer that the type is droppable.
    pub(crate) fn lower_with_destructors(&self, names: &[&str]) -> (Hir, Mir) {
        let ast = self.parse();
        let hir = seal_hir::lower(&ast, &self.dcx, &self.interner);
        for name in names {
            let definition = hir
                .definitions()
                .iter_enumerated()
                .find(|(_, data)| {
                    matches!(data.kind, DefKind::Struct | DefKind::Enum | DefKind::Union)
                        && self.symbol(data.name) == *name
                })
                .map(|(id, _)| id)
                .unwrap_or_else(|| panic!("no aggregate named `{name}`"));
            let adt = hir
                .adt(definition)
                .expect("an aggregate definition has an aggregate id");
            let method = hir
                .definitions()
                .iter_enumerated()
                .find(|(_, data)| data.kind == DefKind::Function)
                .map(|(id, _)| id)
                .expect("the source declares a function to stand in for the destructor");
            assert_eq!(
                hir.ty_ctxt().set_drop_method(adt, method),
                None,
                "the aggregate starts without a destructor"
            );
        }
        let results = seal_typeck::check(&hir, &self.dcx, &self.interner, 64);
        let mir = crate::lower(&hir, &results);
        (hir, mir)
    }

    pub(crate) fn symbol(&self, symbol: Symbol) -> String {
        self.interner.resolve(symbol).to_owned()
    }

    /// Interns a name with the fixture's interner.
    pub(crate) fn intern(&self, name: &str) -> Symbol {
        self.interner.intern(name)
    }

    /// Displays `ty` with the test interner, so parameters show their names.
    pub(crate) fn ty_text(&self, hir: &Hir, ty: TyId) -> String {
        hir.ty_ctxt().display_with(ty, &self.interner).to_string()
    }

    /// Displays one generic argument with the test interner.
    pub(crate) fn arg_text(&self, hir: &Hir, argument: seal_ty::GenericArg) -> String {
        hir.ty_ctxt()
            .display_generic_arg_with(argument, &self.interner)
    }

    pub(crate) fn diagnostics(&self) -> Vec<Diagnostic> {
        self.recording.diagnostics()
    }

    pub(crate) fn assert_clean(&self) {
        let diagnostics = self.diagnostics();
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code(), diagnostic.message()))
                .collect::<Vec<_>>()
        );
    }
}

/// Lowers `source` end to end, requiring a clean check and a valid MIR tree.
pub(crate) fn lower_clean(source: &str) -> (Fixture, Hir, Mir) {
    lower_clean_in_package("test", source)
}

/// Lowers one source file as the reserved `core` package.
pub(crate) fn lower_clean_in_core(source: &str) -> (Fixture, Hir, Mir) {
    lower_clean_in_package("core", source)
}

/// Lowers one source file as a standard-library package.
///
/// A `@host` declaration is accepted only there, and its calling body has to be
/// a macro, so a test of the boundary needs a package that may declare host
/// operations.
pub(crate) fn lower_clean_in_stdlib(source: &str) -> (Fixture, Hir, Mir) {
    lower_in_stdlib_with(source, true)
}

/// Lowers one source file as a standard-library package without requiring a
/// clean check, for tests about the diagnostics a body can produce.
pub(crate) fn lower_in_stdlib(source: &str) -> (Fixture, Hir, Mir) {
    lower_in_stdlib_with(source, false)
}

fn lower_in_stdlib_with(source: &str, require_clean: bool) -> (Fixture, Hir, Mir) {
    let fixture = Fixture::new(source);
    let (hir, mir) = fixture.lower_in_stdlib("core");
    if require_clean {
        fixture.assert_clean();
    }
    (fixture, hir, mir)
}

fn lower_clean_in_package(package: &str, source: &str) -> (Fixture, Hir, Mir) {
    lower_in_package_with(package, source, true)
}

fn lower_in_package_with(package: &str, source: &str, require_clean: bool) -> (Fixture, Hir, Mir) {
    let fixture = Fixture::new(source);
    let (hir, mir) = fixture.lower_in_package(package);
    if require_clean {
        fixture.assert_clean();
    }
    mir.validate_with(&hir)
        .expect("MIR lowering maintains its invariants");
    assert_eq!(
        mir.bodies().len(),
        hir.bodies().len(),
        "every HIR body must lower to exactly one MIR body"
    );
    for body in hir.bodies().iter() {
        let lowered = mir
            .body_of(body.owner)
            .unwrap_or_else(|| panic!("body for {:?} is missing", body.owner));
        assert_eq!(lowered.owner, body.owner);
        let expected = match lowered.kind {
            crate::BodyKind::Closure => body.params.len() + 1,
            _ => body.params.len(),
        };
        assert_eq!(lowered.arg_count, expected);
    }
    (fixture, hir, mir)
}

/// Returns the definition of the `kind` item named `name`.
pub(crate) fn definition(
    fixture: &Fixture,
    hir: &Hir,
    kind: seal_def::DefKind,
    name: &str,
) -> seal_def::DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == kind && fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no {kind:?} named `{name}`"))
}

/// Returns the lowered body of the function named `name`.
pub(crate) fn function<'a>(fixture: &Fixture, hir: &Hir, mir: &'a Mir, name: &str) -> &'a Body {
    let owner = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Function && fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no function named `{name}`"));
    mir.body_of(owner)
        .unwrap_or_else(|| panic!("function `{name}` has no MIR body"))
}

/// Returns the local declared with `name`.
pub(crate) fn local_named(fixture: &Fixture, body: &Body, name: &str) -> LocalId {
    body.locals
        .iter_enumerated()
        .find(|(_, declaration)| {
            declaration
                .name
                .is_some_and(|symbol| fixture.symbol(symbol) == name)
        })
        .map(|(local, _)| local)
        .unwrap_or_else(|| panic!("no local named `{name}`"))
}

/// Returns every assignment of `body` as a place and rvalue pair.
///
/// A body also holds drop statements, which carry no rvalue, so scanning for a
/// value must skip them instead of assuming every statement assigns.
pub(crate) fn assignments(body: &Body) -> Vec<(&Place, &Rvalue)> {
    body.blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| match &statement.kind {
            crate::statement::StatementKind::Assign { place, rvalue } => Some((place, rvalue)),
            _ => None,
        })
        .collect()
}

/// Returns the place and rvalue of an assignment statement.
///
/// # Panics
///
/// Panics when the statement is not an assignment, so a structural test fails
/// with the statement it actually found instead of silently checking nothing.
pub(crate) fn assignment(statement: &Statement) -> (&Place, &Rvalue) {
    match &statement.kind {
        crate::statement::StatementKind::Assign { place, rvalue } => (place, rvalue),
        other => panic!("expected an assignment, found {other:?}"),
    }
}

/// Returns the display form of a type.
pub(crate) fn ty_text(hir: &Hir, ty: TyId) -> String {
    hir.ty_ctxt().display(ty).to_string()
}
