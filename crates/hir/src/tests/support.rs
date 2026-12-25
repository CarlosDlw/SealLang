//! Fixtures and structural checks for HIR tests.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use crate::{
    Body, BodyId, BodyKind, ExprKind, Hir, HirBlockId, HirExprId, HirPatternId, HirStmtId,
    ModuleId, ModulePath, PackagePlan, PackagePlanDependency, PackagePlanEntry, PackagePlanFile,
    PatternKind, PreludeSource, Res, StmtKind,
};
use seal_ast::Ast;
use seal_def::{DefId, DefKind, PackageId, PackageInstanceId};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_index::Idx;
use seal_span::{FileName, SourceFile, SourceMap, Span};
use seal_symbol::{Interner, Symbol};
use seal_ty::TyId;
use seal_version::Edition;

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
    map: Arc<SourceMap>,
    pub(crate) dcx: DiagCtxt,
    pub(crate) interner: Arc<Interner>,
    pub(crate) file: Arc<SourceFile>,
    files: Vec<seal_span::FileId>,
    package_files: Vec<Vec<seal_span::FileId>>,
    packages: Vec<PlannedPackage>,
    editions: Vec<Edition>,
    /// The package indexes that are part of the standard library.
    ///
    /// Only a standard-library package may declare host operations, so the fact
    /// has to reach the plan. A test opts in per package instead of every
    /// package spec carrying a field it does not care about.
    stdlib_packages: Vec<usize>,
    recording: Recording,
}

/// One package in a multi-package HIR fixture.
#[derive(Clone, Copy)]
pub(crate) struct PackageSpec<'a> {
    /// The package name exposed to symbols and importer aliases.
    pub(crate) name: &'a str,
    /// The package files, in order; the first file is the entry file.
    pub(crate) files: &'a [(&'a str, &'a str)],
    /// Modules exposed by the package API. Empty exposes the root.
    pub(crate) exposed: &'a [&'a str],
    /// Dependency aliases and the package index each names.
    pub(crate) dependencies: &'a [(&'a str, usize)],
}

/// What a multi-package fixture remembers about one package.
///
/// The spec borrows its text, so the fixture copies what the plan needs instead
/// of demanding that every test source live for the whole program.
struct PlannedPackage {
    name: String,
    exposed: Vec<String>,
    dependencies: Vec<(String, usize)>,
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
            file,
            files: vec![id],
            package_files: Vec::new(),
            packages: Vec::new(),
            editions: Vec::new(),
            stdlib_packages: Vec::new(),
            recording,
        }
    }

    /// Creates a fixture whose files are compiled as one package.
    ///
    /// Each entry is `(file name, source)`. The first file is the package
    /// entry point; module membership comes from each file's `module`
    /// declaration.
    pub(crate) fn package(files: &[(&str, &str)]) -> Self {
        assert!(!files.is_empty(), "a package needs at least one file");
        let map = Arc::new(SourceMap::new());
        let mut ids = Vec::with_capacity(files.len());
        for (name, source) in files {
            let id = map
                .add_file(FileName::virtual_name(*name), (*source).to_owned())
                .unwrap_or_else(|_| panic!("test source `{name}` registers"));
            ids.push(id);
        }
        let file = map.file(ids[0]).expect("registered file exists");
        let recording = Recording::default();
        let dcx = DiagCtxt::new(Box::new(recording.clone()), Arc::clone(&map));
        Self {
            map,
            dcx,
            interner: Arc::new(Interner::new()),
            file,
            files: ids.clone(),
            package_files: vec![ids],
            packages: Vec::new(),
            editions: Vec::new(),
            stdlib_packages: Vec::new(),
            recording,
        }
    }

    /// Creates a fixture whose packages are compiled together in plan order.
    ///
    /// A package may depend only on a package that appears before it. The last
    /// package is the primary package, mirroring a dependency list compiled for
    /// its final consumer.
    pub(crate) fn from_packages(specs: &[PackageSpec]) -> Self {
        assert!(!specs.is_empty(), "a plan needs at least one package");
        let map = Arc::new(SourceMap::new());
        let mut package_files = Vec::with_capacity(specs.len());
        for spec in specs {
            assert!(
                !spec.files.is_empty(),
                "package `{}` needs at least one file",
                spec.name
            );
            let mut ids = Vec::with_capacity(spec.files.len());
            for (name, source) in spec.files {
                let id = map
                    .add_file(FileName::virtual_name(*name), (*source).to_owned())
                    .unwrap_or_else(|_| panic!("test source `{name}` registers"));
                ids.push(id);
            }
            package_files.push(ids);
        }
        let files: Vec<seal_span::FileId> = package_files.iter().flatten().copied().collect();
        let file = map.file(files[0]).expect("registered file exists");
        let recording = Recording::default();
        let dcx = DiagCtxt::new(Box::new(recording.clone()), Arc::clone(&map));
        Self {
            map,
            dcx,
            interner: Arc::new(Interner::new()),
            file,
            files,
            package_files,
            packages: specs
                .iter()
                .map(|spec| PlannedPackage {
                    name: spec.name.to_owned(),
                    exposed: spec.exposed.iter().map(|path| (*path).to_owned()).collect(),
                    dependencies: spec
                        .dependencies
                        .iter()
                        .map(|(alias, package)| ((*alias).to_owned(), *package))
                        .collect(),
                })
                .collect(),
            editions: Vec::new(),
            stdlib_packages: Vec::new(),
            recording,
        }
    }

    /// Marks one package of the plan as part of the standard library.
    pub(crate) fn stdlib(mut self, index: usize) -> Self {
        self.stdlib_packages.push(index);
        self
    }

    /// Creates a multi-package fixture with one edition per package.
    pub(crate) fn from_packages_with_editions(specs: &[PackageSpec], editions: &[Edition]) -> Self {
        assert_eq!(
            specs.len(),
            editions.len(),
            "every package needs one edition"
        );
        let mut fixture = Self::from_packages(specs);
        fixture.editions = editions.to_vec();
        fixture
    }

    fn parse(&self) -> Ast {
        let lexed = seal_lexer::lex(&self.file, &self.dcx, &self.interner);
        seal_parser::parse(&lexed, &self.dcx, &self.interner)
    }

    pub(crate) fn lower(&self) -> Hir {
        let ast = self.parse();
        crate::lower(&ast, &self.dcx, &self.interner)
    }

    pub(crate) fn lower_with_c_abi(&self, c_abi: seal_ty::CAbiProperties) -> Hir {
        let ast = self.parse();
        crate::lower_with_c_abi(&ast, &self.dcx, &self.interner, c_abi)
    }

    /// Lowers every file in the fixture as one package.
    pub(crate) fn lower_package(&self) -> Hir {
        self.lower_package_exposing(&[])
    }

    /// Lowers the package with the given module paths in its public API.
    ///
    /// An empty list exposes the package root.
    pub(crate) fn lower_package_exposing(&self, exposed: &[&str]) -> Hir {
        self.lower_package_exposing_with_cfg(exposed, crate::CfgEnvironment::default())
    }

    /// Lowers every file in the fixture with explicit configuration facts.
    pub(crate) fn lower_package_with_cfg(&self, cfg: crate::CfgEnvironment) -> Hir {
        self.lower_package_exposing_with_cfg(&[], cfg)
    }

    fn lower_package_exposing_with_cfg(&self, exposed: &[&str], cfg: crate::CfgEnvironment) -> Hir {
        let (mut plan, asts) = self.package_plan(exposed);
        plan.packages[0].cfg = cfg;
        crate::lower_package(
            &plan,
            &asts,
            &self.dcx,
            &self.interner,
            seal_ty::CAbiProperties::default(),
        )
    }

    /// Builds the fixture's single-package plan and parses every file.
    ///
    /// The header facade borrows both, so a test that lowers bodies one at a
    /// time keeps them alive instead of letting the fixture lower every body.
    /// Returns the diagnostic context the fixture records into.
    pub(crate) fn dcx(&self) -> &DiagCtxt {
        &self.dcx
    }

    /// Returns the interners the fixture's sources are lowered against.
    pub(crate) fn interner(&self) -> &Interner {
        &self.interner
    }

    /// Returns the shared symbol table for snapshot-based lowering.
    pub(crate) fn shared_interner(&self) -> Arc<Interner> {
        Arc::clone(&self.interner)
    }

    /// Returns a shared diagnostic context over the fixture's source map and
    /// the same recording sink the fixture reads.
    pub(crate) fn snapshot_dcx(&self) -> Arc<DiagCtxt> {
        Arc::new(DiagCtxt::new(
            Box::new(self.recording.clone()),
            Arc::clone(&self.map),
        ))
    }

    pub(crate) fn package_plan(
        &self,
        exposed: &[&str],
    ) -> (crate::PackagePlan, Vec<(seal_span::FileId, Ast)>) {
        let mut asts = Vec::with_capacity(self.files.len());
        for id in &self.files {
            let file = self.map.file(*id).expect("registered file exists");
            let lexed = seal_lexer::lex(&file, &self.dcx, &self.interner);
            asts.push((*id, seal_parser::parse(&lexed, &self.dcx, &self.interner)));
        }
        let mut plan = crate::PackagePlan::single(self.interner.intern("test"), self.files[0]);
        // The single-package path builds its plan directly, so the standard-library
        // fact has to be carried over here as well: otherwise a fixture that marks
        // its package would still be compiled as an ordinary one.
        plan.packages[0].stdlib = self.stdlib_packages.contains(&0);
        if !exposed.is_empty() {
            plan.packages[0].exposed = exposed
                .iter()
                .map(|path| module_path(&self.interner, path))
                .collect();
        }
        plan.packages[0].files = self
            .files
            .iter()
            .enumerate()
            .map(|(index, file)| crate::PackagePlanFile {
                file: *file,
                primary: index == 0,
            })
            .collect();
        (plan, asts)
    }

    /// Lowers every package in plan order.
    pub(crate) fn lower_packages(&self) -> Hir {
        self.lower_packages_with(&[], &[])
    }

    /// Lowers every package with a prelude on `package` read from
    /// `source_package::module`.
    pub(crate) fn lower_packages_with_prelude(
        &self,
        package: usize,
        source_package: usize,
        module: &str,
    ) -> Hir {
        self.lower_packages_with_preludes_and_cfgs(
            &[(
                package,
                PreludeSource {
                    package: PackageId::from_usize(source_package),
                    module: module_path(&self.interner, module),
                },
            )],
            &[],
        )
    }

    /// Lowers every package with explicit preludes, keyed by package index.
    pub(crate) fn lower_packages_with_preludes(&self, preludes: &[(usize, PreludeSource)]) -> Hir {
        self.lower_packages_with_preludes_and_cfgs(preludes, &[])
    }

    /// Lowers every package with explicit preludes and `cfg` overrides.
    pub(crate) fn lower_packages_with_preludes_and_cfgs(
        &self,
        preludes: &[(usize, PreludeSource)],
        cfgs: &[(usize, crate::CfgEnvironment)],
    ) -> Hir {
        self.lower_packages_with(preludes, cfgs)
    }

    fn lower_packages_with(
        &self,
        preludes: &[(usize, PreludeSource)],
        cfgs: &[(usize, crate::CfgEnvironment)],
    ) -> Hir {
        let mut asts = Vec::with_capacity(self.files.len());
        for id in &self.files {
            let file = self.map.file(*id).expect("registered file exists");
            let lexed = seal_lexer::lex(&file, &self.dcx, &self.interner);
            asts.push((*id, seal_parser::parse(&lexed, &self.dcx, &self.interner)));
        }

        let mut packages = Vec::with_capacity(self.packages.len());
        for (index, spec) in self.packages.iter().enumerate() {
            let files = self.package_files[index]
                .iter()
                .enumerate()
                .map(|(position, file)| PackagePlanFile {
                    file: *file,
                    primary: position == 0,
                })
                .collect();
            let exposed = if spec.exposed.is_empty() {
                vec![ModulePath::root()]
            } else {
                spec.exposed
                    .iter()
                    .map(|path| module_path(&self.interner, path))
                    .collect()
            };
            let dependencies = spec
                .dependencies
                .iter()
                .map(|(alias, package)| PackagePlanDependency {
                    alias: self.interner.intern(alias),
                    package: PackageId::from_usize(*package),
                })
                .collect();
            packages.push(PackagePlanEntry {
                name: self.interner.intern(&spec.name),
                edition: self
                    .editions
                    .get(index)
                    .copied()
                    .unwrap_or(Edition::CURRENT),
                instance: PackageInstanceId::from_usize(index),
                files,
                exposed,
                dependencies,
                cfg: cfgs
                    .iter()
                    .find(|(target, _)| *target == index)
                    .map_or_else(crate::CfgEnvironment::default, |(_, cfg)| cfg.clone()),
                prelude: preludes
                    .iter()
                    .find(|(target, _)| *target == index)
                    .map(|(_, source)| source.clone()),
                stdlib: self.stdlib_packages.contains(&index),
                harness: None,
            });
        }

        let primary = PackageId::from_usize(packages.len() - 1);
        let plan = PackagePlan { packages, primary };
        crate::lower_package(
            &plan,
            &asts,
            &self.dcx,
            &self.interner,
            seal_ty::CAbiProperties::default(),
        )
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

    pub(crate) fn symbol(&self, symbol: Symbol) -> String {
        self.interner.resolve(symbol).to_owned()
    }

    /// Returns the entry file's id, for tests that inspect file-scoped tables.
    pub(crate) fn file_id(&self) -> seal_span::FileId {
        self.files[0]
    }
}

/// Parses a module path written with `::`, or `root`.
fn module_path(interner: &Interner, path: &str) -> ModulePath {
    if path == "root" {
        return ModulePath::root();
    }
    ModulePath::new(
        path.split("::")
            .map(|segment| interner.intern(segment))
            .collect(),
    )
}

/// Returns the primary package's root module.
pub(crate) fn root_module(hir: &Hir) -> ModuleId {
    hir.package(hir.primary_package()).root
}

/// Returns the child module `name` of `parent`.
pub(crate) fn child_module(hir: &Hir, fixture: &Fixture, parent: ModuleId, name: &str) -> ModuleId {
    let symbol = fixture.interner.intern(name);
    hir.child_module(parent, symbol)
        .unwrap_or_else(|| panic!("no submodule named `{name}`"))
}

/// Returns the item of `kind` named `name` declared directly in `module`.
pub(crate) fn item_in_module(
    hir: &Hir,
    fixture: &Fixture,
    module: ModuleId,
    kind: DefKind,
    name: &str,
) -> DefId {
    hir.items_in_module(module)
        .into_iter()
        .find(|def| {
            hir.definitions().kind(*def) == kind
                && fixture.symbol(hir.definitions().name(*def)) == name
        })
        .unwrap_or_else(|| panic!("no {kind:?} named `{name}` in the module"))
}

pub(crate) fn lower_clean(source: &str) -> (Fixture, Hir) {
    let fixture = Fixture::new(source);
    let hir = fixture.lower();
    fixture.assert_clean();
    (fixture, hir)
}

/// Lowers a multi-file package and asserts that no diagnostic was reported.
pub(crate) fn lower_package_clean(files: &[(&str, &str)]) -> (Fixture, Hir) {
    let fixture = Fixture::package(files);
    let hir = fixture.lower_package();
    fixture.assert_clean();
    (fixture, hir)
}

/// Returns the function named `name` and its body.
pub(crate) fn function<'a>(fixture: &Fixture, hir: &'a Hir, name: &str) -> (DefId, &'a Body) {
    let definition = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| {
            data.kind == DefKind::Function
                && data.parent.is_none()
                && fixture.symbol(data.name) == name
        })
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no function named `{name}`"));
    let body = hir
        .body_of(definition)
        .unwrap_or_else(|| panic!("function `{name}` has no body"));
    (definition, body)
}

pub(crate) fn tail(body: &Body) -> HirExprId {
    body.block(body.root)
        .tail
        .expect("block has a tail expression")
}

pub(crate) fn path_res(body: &Body, expr: HirExprId) -> Res {
    match body.expr(expr).kind.clone() {
        ExprKind::Path { res, .. } => res,
        other => panic!("expected a path, got {other:?}"),
    }
}

pub(crate) fn expr_statement(body: &Body, statement: HirStmtId) -> HirExprId {
    match body.stmt(statement).kind.clone() {
        StmtKind::Expr(expr) => expr,
        other => panic!("expected an expression statement, got {other:?}"),
    }
}

pub(crate) fn let_binding(body: &Body, statement: HirStmtId) -> DefId {
    match body.stmt(statement).kind.clone() {
        StmtKind::Let { pattern, .. } => match &body.pattern(pattern).kind {
            crate::pattern::PatternKind::Binding { def, .. } => *def,
            other => panic!("expected a simple let binding, got {other:?}"),
        },
        other => panic!("expected a let, got {other:?}"),
    }
}

/// Verifies that every ID resolves, every node span is inside the file, every
/// definition of a parameter or binding is owned by its function, and every
/// arena node is reachable from a body.
pub(crate) fn assert_invariants(fixture: &Fixture, hir: &Hir) {
    let mut reachability = Reachability {
        fixture,
        hir,
        body: None,
        owner: None,
        bodies: BTreeSet::new(),
        blocks: BTreeSet::new(),
        stmts: BTreeSet::new(),
        exprs: BTreeSet::new(),
    };
    reachability.run();
}

struct Reachability<'a> {
    fixture: &'a Fixture,
    hir: &'a Hir,
    /// The body whose nodes are being walked.
    body: Option<&'a Body>,
    owner: Option<DefId>,
    bodies: BTreeSet<BodyId>,
    blocks: BTreeSet<HirBlockId>,
    stmts: BTreeSet<HirStmtId>,
    exprs: BTreeSet<HirExprId>,
}

impl Reachability<'_> {
    fn run(&mut self) {
        for (body_id, body) in self.hir.bodies().iter_enumerated() {
            assert!(
                self.bodies.insert(body_id),
                "body {body_id:?} visited twice"
            );
            let owner = self.hir.definitions().get(body.owner);
            match body.kind {
                BodyKind::Function => assert!(
                    matches!(owner.kind, DefKind::Function | DefKind::TraitMethod),
                    "a function body must be owned by a function or a trait method"
                ),
                BodyKind::Const => {
                    assert!(
                        matches!(owner.kind, DefKind::Const | DefKind::AssocConst),
                        "a const body owns a constant or an associated constant"
                    );
                    assert!(body.params.is_empty(), "a const body has no parameters");
                }
                BodyKind::Static { mutable } => {
                    assert_eq!(owner.kind, DefKind::Static, "a static body owns a static");
                    assert_eq!(owner.mutable, mutable, "the body records static mutability");
                    assert!(body.params.is_empty(), "a static body has no parameters");
                }
                BodyKind::ConstExpr => {
                    assert_eq!(
                        owner.kind,
                        DefKind::ConstExpr,
                        "a const expression body owns a const expression"
                    );
                    assert!(
                        body.params.is_empty(),
                        "a const expression body has no parameters"
                    );
                }
                BodyKind::Closure => assert_eq!(
                    owner.kind,
                    DefKind::Closure,
                    "a closure body is owned by its closure"
                ),
            }
            assert_eq!(
                self.hir.body_id_of(body.owner),
                Some(body_id),
                "body_of must agree with the arena"
            );
            self.owner = Some(body.owner);
            self.body = Some(body);
            self.assert_span(owner.span);
            self.assert_span(owner.name_span);
            if let Some(ret) = body.ret {
                self.check_type(ret);
            }
            for param in &body.params {
                let data = self.hir.definitions().get(param.def);
                assert_eq!(data.kind, DefKind::Param);
                assert_eq!(data.parent, Some(body.owner));
                self.assert_span(data.span);
                self.assert_span(data.name_span);
                self.check_type(param.ty);
                match param.pattern {
                    Some(pattern) => {
                        assert!(
                            self.hir.is_synthetic_param(param.def),
                            "a structural parameter uses a synthetic parameter definition"
                        );
                        assert!(!data.mutable, "a synthetic parameter is immutable");
                        self.check_pattern(pattern);
                    }
                    None => {
                        assert!(
                            !self.hir.is_synthetic_param(param.def),
                            "a plain parameter is not synthetic"
                        );
                    }
                }
            }
            // Blocks and statements are numbered per body, so the reachable
            // sets restart with each body and are compared against that body's
            // arenas.
            self.blocks.clear();
            self.stmts.clear();
            self.exprs.clear();
            self.check_block(body.root);
            assert_eq!(
                self.blocks.len(),
                body.blocks().len(),
                "every block of body {body_id:?} is reached"
            );
            assert_eq!(
                self.stmts.len(),
                body.stmts().len(),
                "every statement of body {body_id:?} is reached"
            );
            assert_eq!(
                self.exprs.len(),
                body.exprs().len(),
                "every expression of body {body_id:?} is reached"
            );
        }

        assert_eq!(self.bodies.len(), self.hir.bodies().len());
    }

    fn assert_span(&self, span: Span) {
        assert!(
            self.fixture.file.contains_span(span),
            "span {span:?} is outside the file"
        );
    }

    fn check_type(&mut self, ty: TyId) {
        // Resolving the kind panics on an ID from another type context, which is
        // the invariant this check protects.
        match self.hir.ty_ctxt().kind(ty) {
            seal_ty::TyKind::Param(param) => {
                let data = self.hir.ty_ctxt().param_data(param);
                assert_eq!(
                    self.hir.definitions().get(data.def).kind,
                    DefKind::GenericParam,
                    "a type parameter must name a declaration"
                );
            }
            seal_ty::TyKind::Adt { args, .. } => self.check_substs(args),
            seal_ty::TyKind::Array { element, length } => {
                self.check_type(element);
                self.check_const(length);
            }
            seal_ty::TyKind::Slice { element } => self.check_type(element),
            seal_ty::TyKind::Tuple(tuple) => {
                for element in self.hir.ty_ctxt().tuple_elements(tuple) {
                    self.check_type(element);
                }
            }
            seal_ty::TyKind::Ref { pointee, .. } => self.check_type(pointee),
            _ => {}
        }
    }

    fn check_substs(&mut self, substs: seal_ty::SubstsId) {
        for argument in self.hir.ty_ctxt().substs_args(substs) {
            match argument {
                seal_ty::GenericArg::Type(ty) => self.check_type(ty),
                seal_ty::GenericArg::Const(value) => self.check_const(value),
            }
        }
    }

    fn check_const(&mut self, argument: seal_ty::ConstArg) {
        match argument {
            seal_ty::ConstArg::Param(param) => {
                let data = self.hir.ty_ctxt().const_param_data(param);
                assert_eq!(
                    self.hir.definitions().get(data.def).kind,
                    DefKind::GenericParam,
                    "a const parameter must name a declaration"
                );
            }
            seal_ty::ConstArg::Value { ty, .. } => self.check_type(ty),
            seal_ty::ConstArg::Unevaluated { def, args } => {
                assert_eq!(
                    self.hir.definitions().get(def).kind,
                    DefKind::ConstExpr,
                    "an unevaluated const argument must name a const expression body"
                );
                self.check_substs(args);
            }
            seal_ty::ConstArg::Hole { ty } => self.check_type(ty),
            seal_ty::ConstArg::Infer(_) | seal_ty::ConstArg::Error => {}
        }
    }

    fn check_optional_substs(&mut self, substs: Option<seal_ty::SubstsId>) {
        if let Some(substs) = substs {
            self.check_substs(substs);
        }
    }

    fn check_method_generic_args(&mut self, args: Option<&crate::MethodGenericArgs>) {
        let Some(args) = args else {
            return;
        };
        for argument in &args.args {
            match argument {
                crate::MethodGenericArg::Type { ty, .. } => self.check_type(*ty),
                crate::MethodGenericArg::ConstPath {
                    param: Some(param), ..
                } => self.check_const(seal_ty::ConstArg::Param(*param)),
                crate::MethodGenericArg::ConstPath { param: None, .. } => {}
                crate::MethodGenericArg::ConstExpr { def, args, .. } => {
                    assert_eq!(
                        self.hir.definitions().get(*def).kind,
                        DefKind::ConstExpr,
                        "a deferred const argument must name a const expression body"
                    );
                    self.check_substs(*args);
                }
            }
        }
    }

    fn check_optional_regions(&mut self, regions: Option<seal_ty::RegionList>) {
        let Some(regions) = regions else {
            return;
        };
        let tcx = self.hir.ty_ctxt();
        for region in tcx.region_list_items(regions) {
            let seal_ty::RegionKind::Param(param) = region else {
                continue;
            };
            let data = self.hir.definitions().get(param.def);
            assert!(
                !data.kind.is_local(),
                "a region argument names a declaration, not a local"
            );
            let declared = tcx
                .generics(param.def)
                .map_or(0, |generics| generics.regions.len());
            assert!(
                (param.index as usize) < declared,
                "the region argument belongs to its owner's parameter list"
            );
        }
    }

    fn check_block(&mut self, id: HirBlockId) {
        if !self.blocks.insert(id) {
            return;
        }
        let (span, statement_count, tail) = {
            let block = self
                .body
                .expect("blocks are reached from their body")
                .block(id);
            (block.span, block.statements.len(), block.tail)
        };
        self.assert_span(span);
        for index in 0..statement_count {
            let statement = self
                .body
                .expect("blocks are reached from their body")
                .block(id)
                .statements[index];
            self.check_stmt(statement);
        }
        if let Some(tail) = tail {
            self.check_expr(tail);
        }
    }

    fn check_stmt(&mut self, id: HirStmtId) {
        if !self.stmts.insert(id) {
            return;
        }
        let (span, kind) = {
            let statement = self
                .body
                .expect("statements are reached from their body")
                .stmt(id);
            (statement.span, statement.kind.clone())
        };
        self.assert_span(span);
        match kind {
            StmtKind::Const { def } | StmtKind::Static { def } => {
                let data = self.hir.definitions().get(def);
                assert!(
                    matches!(data.kind, DefKind::Const | DefKind::Static),
                    "a declaration statement names a constant or static"
                );
                assert_eq!(
                    data.parent, self.owner,
                    "a local value belongs to its function"
                );
                assert!(
                    self.hir.body_of(def).is_some(),
                    "a local value owns its initializer body"
                );
                self.assert_span(data.name_span);
                self.assert_span(data.span);
            }
            StmtKind::Let {
                pattern,
                ty,
                init,
                else_block,
            } => {
                self.check_pattern(pattern);
                if let Some(ty) = ty {
                    self.check_type(ty);
                }
                if let Some(init) = init {
                    self.check_expr(init);
                }
                if let Some(else_block) = else_block {
                    self.check_block(else_block);
                }
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.check_expr(value);
                }
            }
            StmtKind::While { condition, body } => {
                self.check_expr(condition);
                self.check_block(body);
            }
            StmtKind::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                self.check_pattern(pattern);
                self.check_expr(scrutinee);
                self.check_block(body);
            }
            StmtKind::For {
                pattern,
                source,
                body,
            } => {
                self.check_pattern(pattern);
                match source {
                    crate::ForSource::Range { start, end, .. } => {
                        self.check_expr(start);
                        self.check_expr(end);
                    }
                    crate::ForSource::Expr(expr) => self.check_expr(expr),
                }
                self.check_block(body);
            }
            StmtKind::Expr(expr) => self.check_expr(expr),
            StmtKind::Break | StmtKind::Continue | StmtKind::Error => {}
        }
    }

    fn check_expr(&mut self, id: HirExprId) {
        if !self.exprs.insert(id) {
            return;
        }
        let (span, kind) = {
            let expr = self
                .body
                .expect("expressions are reached from their body")
                .expr(id);
            (expr.span, expr.kind.clone())
        };
        self.assert_span(span);

        // A local name inside a closure body must belong to that closure. An
        // outer local that leaked through resolution would be an orphan path
        // instead of an `ExprKind::Capture`.
        if let ExprKind::Path {
            res: Res::Local(def),
            ..
        } = &kind
            && let Some(owner) = self.owner
            && self.hir.is_closure(owner)
        {
            assert_eq!(
                self.hir.definitions().get(*def).parent,
                Some(owner),
                "a closure body cannot name an outer local directly"
            );
        }

        if let Some(place) = self.hir.place(
            self.body.expect("expressions are reached from their body"),
            id,
        ) {
            let data = self.hir.definitions().get(place.local_def());
            match data.kind {
                DefKind::Binding | DefKind::Param => assert_eq!(data.parent, self.owner),
                DefKind::Capture => {
                    assert_eq!(data.parent, self.owner, "a capture belongs to its closure")
                }
                DefKind::Const | DefKind::Static => assert!(
                    data.parent.is_none() || data.parent == self.owner,
                    "a value root belongs to file scope or to this body's owner"
                ),
                other => {
                    panic!("a place must name a local, a constant, or a static, got {other:?}")
                }
            }
        }

        match kind {
            ExprKind::Unary { operand, .. }
            | ExprKind::Borrow { operand, .. }
            | ExprKind::Deref { operand } => self.check_expr(operand),
            ExprKind::Try {
                operand,
                question_span,
            } => {
                self.assert_span(question_span);
                self.check_expr(operand);
            }
            ExprKind::OwnedView { owner, source } => {
                self.check_expr(owner);
                self.check_expr(source);
            }
            ExprKind::RawView { source } => self.check_expr(source),
            ExprKind::Field { base, .. } | ExprKind::TupleField { base, .. } => {
                self.check_expr(base)
            }
            ExprKind::Tuple { elements } => {
                for element in elements {
                    self.check_expr(element);
                }
            }
            ExprKind::Array { elements } => {
                for element in elements {
                    self.check_expr(element);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => self.check_expr(value),
            ExprKind::Index { base, index } => {
                self.check_expr(base);
                self.check_expr(index);
            }
            ExprKind::Slice { base, start, end } => {
                self.check_expr(base);
                if let Some(start) = start {
                    self.check_expr(start);
                }
                if let Some(end) = end {
                    self.check_expr(end);
                }
            }
            ExprKind::SliceRef {
                base, start, end, ..
            } => {
                self.check_expr(base);
                if let Some(start) = start {
                    self.check_expr(start);
                }
                if let Some(end) = end {
                    self.check_expr(end);
                }
            }
            ExprKind::Len { operand }
            | ExprKind::Drop { operand }
            | ExprKind::Forget { operand }
            | ExprKind::DropInPlace { pointer: operand } => self.check_expr(operand),
            ExprKind::Struct {
                adt,
                args,
                regions,
                fields,
            } => {
                let data = self.hir.definitions().get(adt);
                assert!(matches!(data.kind, DefKind::Struct | DefKind::Union));
                self.assert_span(data.span);
                self.check_optional_substs(args);
                self.check_optional_regions(regions);
                for (field, value) in fields {
                    let field_data = self.hir.definitions().get(field);
                    assert_eq!(field_data.kind, DefKind::Field);
                    assert_eq!(field_data.parent, Some(adt));
                    self.check_expr(value);
                }
            }
            ExprKind::Variant {
                adt,
                variant,
                args,
                regions,
                fields,
            } => {
                let data = self.hir.definitions().get(adt);
                assert_eq!(data.kind, DefKind::Enum);
                self.check_optional_substs(args);
                self.check_optional_regions(regions);
                let aggregate = self.hir.adt(adt).expect("an enum reserves an aggregate");
                let variant_def = self
                    .hir
                    .ty_ctxt()
                    .variant(aggregate, variant)
                    .expect("the variant index is registered")
                    .def;
                let variant_data = self.hir.definitions().get(variant_def);
                assert_eq!(variant_data.kind, DefKind::Variant);
                assert_eq!(variant_data.parent, Some(adt));
                for (field, value) in fields {
                    let field_data = self.hir.definitions().get(field);
                    assert_eq!(field_data.kind, DefKind::Field);
                    assert_eq!(field_data.parent, Some(variant_def));
                    self.check_expr(value);
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.check_expr(lhs);
                self.check_expr(rhs);
            }
            ExprKind::Cast {
                operand,
                as_span,
                target_span,
                ..
            } => {
                self.assert_span(as_span);
                self.assert_span(target_span);
                self.check_expr(operand);
            }
            ExprKind::Assign { target, value, .. } => {
                self.check_expr(target);
                self.check_expr(value);
            }
            ExprKind::Update { target, .. } => self.check_expr(target),
            ExprKind::Call { callee, args } => {
                self.check_expr(callee);
                for arg in args {
                    self.check_expr(arg);
                }
            }
            ExprKind::MethodCall {
                receiver,
                name_span,
                generic_args,
                args,
                ..
            } => {
                self.assert_span(name_span);
                self.check_method_generic_args(generic_args.as_ref());
                self.check_expr(receiver);
                for arg in args {
                    self.check_expr(arg);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_expr(scrutinee);
                for arm in arms {
                    self.check_pattern(arm.pattern);
                    if let Some(guard) = arm.guard {
                        self.check_expr(guard);
                    }
                    self.check_expr(arm.body);
                }
            }
            ExprKind::Block(block) | ExprKind::Unsafe { block } => self.check_block(block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.check_expr(condition);
                self.check_block(then_branch);
                if let Some(else_branch) = else_branch {
                    self.check_block(else_branch);
                }
            }
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.check_pattern(pattern);
                self.check_expr(scrutinee);
                self.check_block(then_branch);
                if let Some(else_branch) = else_branch {
                    self.check_block(else_branch);
                }
            }
            ExprKind::Closure { closure, captures } => {
                let data = self.hir.definitions().get(closure);
                assert_eq!(data.kind, DefKind::Closure);
                let definition = self
                    .hir
                    .closure(closure)
                    .expect("a closure expression has closure data");
                assert_eq!(definition.captures, captures);
                assert!(self.hir.is_closure(closure));
                let adt = self
                    .hir
                    .adt(closure)
                    .expect("a closure reserves an aggregate");
                assert_eq!(definition.adt, adt);
                assert_eq!(self.hir.closure_for_adt(adt), Some(closure));
                let aggregate = self.hir.ty_ctxt().adt(adt);
                assert!(aggregate.is_closure());
                assert_eq!(aggregate.fields.len(), captures.len());
                assert_eq!(
                    aggregate.generic_count as usize,
                    self.hir.flattened_generics(closure).len(),
                    "the environment is generic over the enclosing parameters"
                );
                let body = self.hir.body_of(closure).expect("a closure owns a body");
                assert_eq!(body.kind, BodyKind::Closure);
                for (index, capture) in captures.iter().enumerate() {
                    let field = self.hir.definitions().get(capture.field);
                    assert_eq!(field.kind, DefKind::Field);
                    assert_eq!(field.parent, Some(closure));
                    let binding = self.hir.definitions().get(capture.binding);
                    assert_eq!(binding.kind, DefKind::Capture);
                    assert_eq!(binding.parent, Some(closure));
                    assert_eq!(aggregate.fields[index].def, capture.field);
                    match capture.source {
                        crate::CaptureSource::Local(origin) => {
                            assert_eq!(origin, capture.origin)
                        }
                        crate::CaptureSource::Outer(slot) => {
                            let parent = self
                                .hir
                                .definitions()
                                .get(closure)
                                .parent
                                .and_then(|parent| self.hir.closure(parent))
                                .expect("an outer capture comes from an enclosing closure");
                            assert_eq!(
                                parent.captures[slot as usize].origin, capture.origin,
                                "an outer slot holds the same origin"
                            );
                        }
                    }
                }
            }
            ExprKind::Capture { closure, index } => {
                assert_eq!(
                    self.owner,
                    Some(closure),
                    "a capture is used in its closure"
                );
                let definition = self
                    .hir
                    .closure(closure)
                    .expect("a capture names an existing closure");
                let capture = definition
                    .captures
                    .get(index as usize)
                    .expect("a capture index is in range");
                assert_eq!(
                    self.hir
                        .place(
                            self.body.expect("expressions are reached from their body"),
                            id
                        )
                        .map(|place| place.local_def()),
                    Some(capture.binding),
                    "a capture is a place rooted at its binding"
                );
            }
            ExprKind::Assert { condition, .. } => self.check_expr(condition),
            ExprKind::AssertEq { lhs, rhs, .. } => {
                self.check_expr(lhs);
                self.check_expr(rhs);
            }
            ExprKind::Panic { message } => self.check_expr(message),
            ExprKind::Exit { code } => self.check_expr(code),
            ExprKind::TypeOf { operand }
            | ExprKind::SizeOfVal { operand }
            | ExprKind::AlignOfVal { operand } => self.check_expr(operand),
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.check_expr(value);
                }
            }
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::TypeName { .. }
            | ExprKind::CallerLocation { .. }
            | ExprKind::ModulePath { .. }
            | ExprKind::SizeOf { .. }
            | ExprKind::AlignOf { .. }
            | ExprKind::NeedsDrop { .. }
            | ExprKind::OffsetOf { .. } => {}
            ExprKind::Path {
                args,
                function_args,
                ..
            } => {
                self.check_optional_substs(args);
                self.check_optional_substs(function_args);
            }
            ExprKind::Lit(_) | ExprKind::Error => {}
        }
    }

    fn check_pattern(&mut self, id: HirPatternId) {
        let (span, kind) = {
            let pattern = self
                .body
                .expect("patterns are reached from their body")
                .pattern(id);
            (pattern.span, pattern.kind.clone())
        };
        self.assert_span(span);
        match kind {
            PatternKind::Binding { def, pattern, .. } => {
                let data = self.hir.definitions().get(def);
                assert!(data.kind.is_local(), "a pattern binding names a local");
                assert_eq!(data.parent, self.owner);
                if let Some(pattern) = pattern {
                    self.check_pattern(pattern);
                }
            }
            PatternKind::Reference { pattern, .. } => self.check_pattern(pattern),
            PatternKind::Variant { fields, .. } => {
                for (_, field) in fields {
                    self.check_pattern(field);
                }
            }
            PatternKind::Struct { adt, fields } => {
                let data = self.hir.definitions().get(adt);
                assert_eq!(data.kind, DefKind::Struct);
                for (field, pattern) in fields {
                    let field_data = self.hir.definitions().get(field);
                    assert_eq!(field_data.kind, DefKind::Field);
                    assert_eq!(field_data.parent, Some(adt));
                    self.check_pattern(pattern);
                }
            }
            PatternKind::Tuple(elements) => {
                for element in elements {
                    self.check_pattern(element);
                }
            }
            PatternKind::Array { prefix, suffix, .. } => {
                for element in prefix.iter().chain(suffix.iter()) {
                    self.check_pattern(*element);
                }
            }
            PatternKind::Or(alternatives) => {
                for alternative in alternatives {
                    self.check_pattern(alternative);
                }
            }
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::Error => {}
        }
    }
}
