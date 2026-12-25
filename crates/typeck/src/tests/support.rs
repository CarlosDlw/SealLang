//! Fixtures and structural checks for type-checking tests.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use seal_ast::Ast;
use seal_def::{DefId, DefKind, PackageId};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_hir::{
    Body, Expr, ExprKind, Hir, HirExprId, HirPatternId, HirStmtId, MatchArm, PackagePlanFile,
    PatternKind, Res, StmtKind,
};
use seal_index::Idx;
use seal_span::{FileId, FileName, SourceFile, SourceMap};
use seal_symbol::{Interner, Symbol};
use seal_ty::TyId;

use crate::TypeckResults;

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
    interner: Arc<Interner>,
    file_id: FileId,
    files: Vec<(FileId, Arc<SourceFile>)>,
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
            interner: Arc::new(Interner::new()),
            file_id: id,
            files: vec![(id, file)],
            recording,
        }
    }

    /// Creates a fixture whose files are compiled as one package.
    ///
    /// The first file is the package entry point; module membership comes from
    /// each file's `module` declaration.
    pub(crate) fn package(files: &[(&str, &str)]) -> Self {
        assert!(!files.is_empty(), "a package needs at least one file");
        let map = Arc::new(SourceMap::new());
        let mut registered = Vec::with_capacity(files.len());
        for (name, source) in files {
            let id = map
                .add_file(FileName::virtual_name(*name), (*source).to_owned())
                .unwrap_or_else(|_| panic!("test source `{name}` registers"));
            registered.push((id, map.file(id).expect("registered file exists")));
        }
        let recording = Recording::default();
        let dcx = DiagCtxt::new(Box::new(recording.clone()), Arc::clone(&map));
        Self {
            map,
            dcx,
            interner: Arc::new(Interner::new()),
            file_id: registered[0].0,
            files: registered,
            recording,
        }
    }

    fn parse_file(&self, file: &SourceFile) -> Ast {
        let lexed = seal_lexer::lex(file, &self.dcx, &self.interner);
        seal_parser::parse(&lexed, &self.dcx, &self.interner)
    }

    fn parse_all(&self) -> Vec<(FileId, Ast)> {
        self.files
            .iter()
            .map(|(id, file)| (*id, self.parse_file(file)))
            .collect()
    }

    pub(crate) fn check(&self, pointer_width: u8) -> (Hir, TypeckResults) {
        self.check_in_package("test", pointer_width)
    }

    /// Checks a single-file package with an explicit configuration.
    pub(crate) fn check_with_cfg(
        &self,
        cfg: seal_hir::CfgEnvironment,
        pointer_width: u8,
    ) -> (Hir, TypeckResults) {
        self.check_in_package_with_cfg("test", cfg, pointer_width)
    }

    /// Checks a single-file package with an explicit package name.
    ///
    /// `str` methods are owned by the reserved `core` package, so testing them
    /// needs a fixture whose package identity is `core` instead of `test`.
    pub(crate) fn check_in_package(
        &self,
        package: &str,
        pointer_width: u8,
    ) -> (Hir, TypeckResults) {
        self.check_in_package_with_cfg(package, seal_hir::CfgEnvironment::default(), pointer_width)
    }

    /// Checks a single-file package with an explicit name and configuration.
    pub(crate) fn check_in_package_with_cfg(
        &self,
        package: &str,
        cfg: seal_hir::CfgEnvironment,
        pointer_width: u8,
    ) -> (Hir, TypeckResults) {
        let asts = self.parse_all();
        let mut plan = seal_hir::PackagePlan::single(self.interner.intern(package), self.file_id);
        plan.packages[0].cfg = cfg;
        // The driver marks the packages the plan calls the standard library; a
        // fixture that compiles `core` models the same plan fact.
        plan.packages[0].stdlib = package == "core";
        plan.packages[0].files = self
            .files
            .iter()
            .enumerate()
            .map(|(index, (file, _))| PackagePlanFile {
                file: *file,
                primary: index == 0,
            })
            .collect();
        let hir = seal_hir::lower_package_with_pointer_width(
            &plan,
            &asts,
            &self.dcx,
            &self.interner,
            seal_ty::CAbiProperties::default(),
            pointer_width,
        );
        let results = crate::check(&hir, &self.dcx, &self.interner, pointer_width);
        (hir, results)
    }

    /// Checks every file in the fixture as one package whose prelude is the
    /// module named `prelude` in that package.
    pub(crate) fn check_with_prelude(
        &self,
        prelude: &str,
        pointer_width: u8,
    ) -> (Hir, TypeckResults) {
        let asts = self.parse_all();
        let mut plan = seal_hir::PackagePlan::single(self.interner.intern("test"), self.file_id);
        let module = self.interner.intern(prelude);
        plan.packages[0].files = self
            .files
            .iter()
            .enumerate()
            .map(|(index, (file, _))| PackagePlanFile {
                file: *file,
                primary: index == 0,
            })
            .collect();
        plan.packages[0].prelude = Some(seal_hir::PreludeSource {
            package: PackageId::from_usize(0),
            module: seal_hir::ModulePath::root().child(module),
        });
        plan.packages[0]
            .exposed
            .push(seal_hir::ModulePath::root().child(module));
        let hir = seal_hir::lower_package_with_pointer_width(
            &plan,
            &asts,
            &self.dcx,
            &self.interner,
            seal_ty::CAbiProperties::default(),
            pointer_width,
        );
        let results = crate::check(&hir, &self.dcx, &self.interner, pointer_width);
        (hir, results)
    }

    pub(crate) fn diagnostics(&self) -> Vec<Diagnostic> {
        self.recording.diagnostics()
    }

    pub(crate) fn codes(&self) -> Vec<String> {
        self.diagnostics()
            .iter()
            .map(|diagnostic| {
                diagnostic
                    .code()
                    .map_or_else(|| "<none>".to_owned(), |code| code.as_str().to_owned())
            })
            .collect()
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

    pub(crate) fn expect(&self, code: &str, message_fragment: &str) {
        let diagnostics = self.diagnostics();
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code().map(|code| code.as_str()) == Some(code)
                    && diagnostic.message().contains(message_fragment)
            }),
            "expected {code} containing {message_fragment:?}, got {:?}",
            diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code(), diagnostic.message()))
                .collect::<Vec<_>>()
        );
    }

    /// Asserts that a diagnostic carries a label containing `fragment`.
    pub(crate) fn expect_label(&self, code: &str, fragment: &str) {
        let diagnostics = self.diagnostics();
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code().map(|code| code.as_str()) == Some(code)
                    && diagnostic
                        .labels()
                        .iter()
                        .any(|label| label.message.contains(fragment))
            }),
            "expected {code} with a label containing {fragment:?}, got {:?}",
            diagnostics
                .iter()
                .map(|diagnostic| (
                    diagnostic.code(),
                    diagnostic
                        .labels()
                        .iter()
                        .map(|label| label.message.clone())
                        .collect::<Vec<_>>()
                ))
                .collect::<Vec<_>>()
        );
    }

    pub(crate) fn expect_help(&self, code: &str, message_fragment: &str) {
        let diagnostics = self.diagnostics();
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code().map(|code| code.as_str()) == Some(code)
                    && diagnostic
                        .helps()
                        .iter()
                        .any(|help| help.contains(message_fragment))
            }),
            "expected {code} with help containing {message_fragment:?}, got {:?}",
            diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code(), diagnostic.helps()))
                .collect::<Vec<_>>()
        );
    }

    pub(crate) fn symbol(&self, symbol: Symbol) -> String {
        self.interner.resolve(symbol).to_owned()
    }

    pub(crate) fn interner(&self) -> &Interner {
        self.interner.as_ref()
    }

    /// Returns the diagnostic context, for queries run after `check`.
    pub(crate) fn dcx(&self) -> &DiagCtxt {
        &self.dcx
    }

    /// Returns a shared diagnostic context over the fixture's recording sink.
    pub(crate) fn snapshot_dcx(&self) -> Arc<DiagCtxt> {
        Arc::new(DiagCtxt::new(
            Box::new(self.recording.clone()),
            Arc::clone(&self.map),
        ))
    }

    /// Returns the symbol table behind an `Arc` for a frozen snapshot pass.
    pub(crate) fn shared_interner(&self) -> Arc<Interner> {
        Arc::clone(&self.interner)
    }

    /// Returns the package plan and parsed trees behind shared `Arc`s.
    pub(crate) fn shared_package_plan(
        &self,
        package: &str,
    ) -> (seal_hir::PackagePlan, Vec<(FileId, Arc<Ast>)>) {
        let asts: Vec<_> = self
            .files
            .iter()
            .map(|(id, file)| {
                let lexed = seal_lexer::lex(file, &self.dcx, &self.interner);
                (
                    *id,
                    Arc::new(seal_parser::parse(&lexed, &self.dcx, &self.interner)),
                )
            })
            .collect();
        let mut plan = seal_hir::PackagePlan::single(self.interner.intern(package), self.file_id);
        plan.packages[0].stdlib = package == "core";
        plan.packages[0].files = self
            .files
            .iter()
            .enumerate()
            .map(|(index, (file, _))| PackagePlanFile {
                file: *file,
                primary: index == 0,
            })
            .collect();
        (plan, asts)
    }
}

pub(crate) fn check_clean(source: &str) -> (Fixture, Hir, TypeckResults) {
    let fixture = Fixture::new(source);
    let (hir, results) = fixture.check(64);
    fixture.assert_clean();
    assert_invariants(&fixture, &hir, &results);
    (fixture, hir, results)
}

/// Checks a multi-file package and asserts that no diagnostic was reported.
pub(crate) fn check_package_clean(files: &[(&str, &str)]) -> (Fixture, Hir, TypeckResults) {
    let fixture = Fixture::package(files);
    let (hir, results) = fixture.check(64);
    fixture.assert_clean();
    assert_invariants(&fixture, &hir, &results);
    (fixture, hir, results)
}

/// Checks one package with a prelude module named `prelude`.
pub(crate) fn check_with_prelude_clean(files: &[(&str, &str)]) -> (Fixture, Hir, TypeckResults) {
    let fixture = Fixture::package(files);
    let (hir, results) = fixture.check_with_prelude("prelude", 64);
    fixture.assert_clean();
    assert_invariants(&fixture, &hir, &results);
    (fixture, hir, results)
}

/// Checks one source file as the reserved `core` package.
pub(crate) fn check_core_clean(source: &str) -> (Fixture, Hir, TypeckResults) {
    let fixture = Fixture::new(source);
    let (hir, results) = fixture.check_in_package("core", 64);
    fixture.assert_clean();
    assert_invariants(&fixture, &hir, &results);
    (fixture, hir, results)
}

pub(crate) fn check_with_width(source: &str, pointer_width: u8) -> (Fixture, Hir, TypeckResults) {
    let fixture = Fixture::new(source);
    let (hir, results) = fixture.check(pointer_width);
    assert_invariants(&fixture, &hir, &results);
    (fixture, hir, results)
}

pub(crate) fn check_errors(source: &str) -> (Fixture, Hir, TypeckResults) {
    check_errors_with_width(source, 64)
}

pub(crate) fn check_errors_with_width(
    source: &str,
    pointer_width: u8,
) -> (Fixture, Hir, TypeckResults) {
    let fixture = Fixture::new(source);
    let (hir, results) = fixture.check(pointer_width);
    assert_invariants(&fixture, &hir, &results);
    (fixture, hir, results)
}

/// Returns the function named `name` and its body.
pub(crate) fn function<'a>(fixture: &Fixture, hir: &'a Hir, name: &str) -> (DefId, &'a Body) {
    let definition = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Function && fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no function named `{name}`"));
    let body = hir
        .body_of(definition)
        .unwrap_or_else(|| panic!("function `{name}` has no body"));
    (definition, body)
}

/// Returns every expression of every body, with the body that owns it.
pub(crate) fn exprs(hir: &Hir) -> impl Iterator<Item = (&Body, HirExprId, &Expr)> {
    hir.bodies()
        .iter()
        .filter(|body| !hir.is_builtin_def(body.owner))
        .flat_map(|body| {
            body.exprs()
                .iter_enumerated()
                .map(move |(id, expr)| (body, id, expr))
        })
}

pub(crate) fn statements(body: &Body) -> &[HirStmtId] {
    &body.block(body.root).statements
}

pub(crate) fn tail(body: &Body) -> HirExprId {
    body.block(body.root)
        .tail
        .expect("block has a tail expression")
}

pub(crate) fn expr_statement(body: &Body, statement: HirStmtId) -> HirExprId {
    match body.stmt(statement).kind.clone() {
        StmtKind::Expr(expr) => expr,
        other => panic!("expected an expression statement, got {other:?}"),
    }
}

pub(crate) fn let_binding(body: &Body, statement: HirStmtId) -> DefId {
    match body.stmt(statement).kind.clone() {
        StmtKind::Let { pattern, .. } => {
            first_binding(body, pattern).expect("expected a let binding pattern with a name")
        }
        other => panic!("expected a let, got {other:?}"),
    }
}

/// Returns the arms of the `match` expression in a function's tail position.
pub(crate) fn match_arms(body: &Body) -> &[MatchArm] {
    let expression = tail(body);
    match &body.expr(expression).kind {
        ExprKind::Match { arms, .. } => arms,
        other => panic!("expected a match expression, got {other:?}"),
    }
}

/// Returns the first binding definition in a pattern, in source order.
pub(crate) fn first_binding(body: &Body, pattern: HirPatternId) -> Option<DefId> {
    match &body.pattern(pattern).kind {
        PatternKind::Binding { def, .. } => Some(*def),
        PatternKind::Variant { fields, .. } | PatternKind::Struct { fields, .. } => fields
            .iter()
            .find_map(|(_, pattern)| first_binding(body, *pattern)),
        PatternKind::Tuple(elements) => elements
            .iter()
            .find_map(|pattern| first_binding(body, *pattern)),
        PatternKind::Array { prefix, suffix, .. } => prefix
            .iter()
            .chain(suffix.iter())
            .find_map(|pattern| first_binding(body, *pattern)),
        PatternKind::Or(alternatives) => alternatives
            .iter()
            .find_map(|pattern| first_binding(body, *pattern)),
        PatternKind::Reference { pattern, .. } => first_binding(body, *pattern),
        PatternKind::Wildcard
        | PatternKind::Literal(_)
        | PatternKind::Range { .. }
        | PatternKind::Error => None,
    }
}

pub(crate) fn expr_ty(results: &TypeckResults, body: &Body, expr: HirExprId) -> TyId {
    results
        .expr_ty(body, expr)
        .unwrap_or_else(|| panic!("expression {expr:?} has no type"))
}

pub(crate) fn local_ty(results: &TypeckResults, local: DefId) -> TyId {
    results
        .local_ty(local)
        .unwrap_or_else(|| panic!("local {local:?} has no type"))
}

pub(crate) fn ty_text(hir: &Hir, ty: TyId) -> String {
    hir.ty_ctxt().display(ty).to_string()
}

/// Renders a type with struct names resolved through the fixture interner.
pub(crate) fn ty_text_with(fixture: &Fixture, hir: &Hir, ty: TyId) -> String {
    hir.ty_ctxt()
        .display_with(ty, fixture.interner())
        .to_string()
}

pub(crate) fn expect_ty(hir: &Hir, ty: TyId, expected: &str) {
    assert_eq!(
        ty_text(hir, ty),
        expected,
        "expected type `{expected}`, found `{}`",
        ty_text(hir, ty)
    );
}

/// Checks that the checker produced a type for every value expression and every
/// local, and a signature for every function.
pub(crate) fn assert_invariants(fixture: &Fixture, hir: &Hir, results: &TypeckResults) {
    let mut callees = BTreeSet::new();
    let mut function_items = BTreeSet::new();
    for body in hir.bodies().iter() {
        for expr in body.exprs().iter() {
            if let ExprKind::Cast { operand, .. } = &expr.kind
                && matches!(
                    &body.expr(*operand).kind,
                    ExprKind::Path {
                        res: Res::Function(_)
                            | Res::TraitFunction { .. }
                            | Res::InferredTraitFunction { .. },
                        ..
                    }
                )
            {
                // A function item has no value type. Its address cast either
                // records the instantiation for code generation or reports a
                // diagnostic, so the operand is intentionally untyped in both
                // cases.
                function_items.insert((body.id(), *operand));
            }
        }
        for expr in body.exprs().iter() {
            if let ExprKind::Call { callee, .. } = &expr.kind
                && matches!(
                    &body.expr(*callee).kind,
                    ExprKind::Path {
                        res: Res::Function(_)
                            | Res::TraitFunction { .. }
                            | Res::InferredTraitFunction { .. },
                        ..
                    }
                )
            {
                callees.insert((body.id(), *callee));
            }
        }
        for (id, _) in body.exprs().iter_enumerated() {
            let key = (body.id(), id);
            if !callees.contains(&key) && !function_items.contains(&key) {
                assert!(
                    results.expr_ty(body, id).is_some(),
                    "expression {id:?} of body {:?} has no type",
                    body.id()
                );
            }
        }
    }

    for (id, data) in hir.definitions().iter_enumerated() {
        if data.kind.is_local() {
            assert!(
                results.local_ty(id).is_some(),
                "{} `{}` has no type",
                data.kind.description(),
                fixture.symbol(data.name)
            );
        }
    }

    for body in hir.bodies().iter() {
        let signature = results.signature(body.owner).unwrap_or_else(|| {
            panic!(
                "function `{}` has no signature",
                fixture.symbol(hir.definitions().name(body.owner))
            )
        });
        assert_eq!(
            signature.params.len(),
            body.params.len(),
            "signature and body disagree on parameters"
        );
        let _ = hir.ty_ctxt().kind(signature.ret);
        for ty in &signature.params {
            let _ = hir.ty_ctxt().kind(*ty);
        }
    }
}
