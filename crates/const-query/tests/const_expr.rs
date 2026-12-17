//! On-demand evaluation of type-level constant expressions.

use std::io;
use std::sync::{Arc, Mutex};

use seal_const_query::ConstQuery;
use seal_def::{DefId, DefKind};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter, SilentEmitter};
use seal_hir::{Hir, PackagePlan, PackagePlanFile};
use seal_span::{FileName, SourceMap};
use seal_symbol::Interner;
use seal_ty::{CAbiProperties, ConstArg, ConstEvalOutcome, ConstEvaluator, ConstScalar};
use seal_typeck::TypeckResults;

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

struct Fixture {
    dcx: DiagCtxt,
    recording: Recording,
    interner: Interner,
    hir: Hir,
    pointer_width: u8,
    declarations: TypeckResults,
}

impl Fixture {
    fn new(source: &str, pointer_width: u8) -> Self {
        let map = Arc::new(SourceMap::new());
        let file_id = map
            .add_file(FileName::virtual_name("const_expr.sl"), source.to_owned())
            .expect("source registers");
        let file = map.file(file_id).expect("source file");
        let recording = Recording::default();
        let dcx = DiagCtxt::new(Box::new(recording.clone()), Arc::clone(&map));
        let interner = Interner::new();
        let lexed = seal_lexer::lex(&file, &dcx, &interner);
        let ast = seal_parser::parse(&lexed, &dcx, &interner);
        let mut plan = PackagePlan::single(interner.intern("test"), file_id);
        plan.packages[0].files = vec![PackagePlanFile {
            file: file_id,
            primary: true,
        }];
        let hir = seal_hir::lower_package_with_pointer_width(
            &plan,
            &[(file_id, ast)],
            &dcx,
            &interner,
            CAbiProperties::default(),
            pointer_width,
        );
        let silent = DiagCtxt::new(Box::new(SilentEmitter::new()), Arc::clone(&map));
        let structural =
            seal_typeck::check_declarations_structural(&hir, &silent, &interner, pointer_width);
        let query = ConstQuery::new(&hir, &dcx, &interner, pointer_width, &structural);
        let declarations = seal_typeck::check_declarations_with_evaluator(
            &hir,
            &dcx,
            &interner,
            pointer_width,
            &query,
        );
        Self {
            dcx,
            recording,
            interner,
            hir,
            pointer_width,
            declarations,
        }
    }

    fn const_expr(&self) -> DefId {
        self.hir
            .definitions()
            .iter_enumerated()
            .find_map(|(def, data)| (data.kind == DefKind::ConstExpr).then_some(def))
            .expect("the source declares a type-level const expression")
    }

    fn query(&self) -> ConstQuery<'_> {
        ConstQuery::new(
            &self.hir,
            &self.dcx,
            &self.interner,
            self.pointer_width,
            &self.declarations,
        )
    }

    fn evaluate(&self) -> ConstEvalOutcome {
        let query = self.query();
        let def = self.const_expr();
        let args = self.hir.ty_ctxt().empty_substs();
        query.evaluate_const(def, args)
    }

    fn codes(&self) -> Vec<String> {
        self.recording
            .diagnostics()
            .iter()
            .map(|diagnostic| {
                diagnostic
                    .code()
                    .map_or_else(|| "<none>".to_owned(), |code| code.as_str().to_owned())
            })
            .collect()
    }
}

#[test]
fn closed_expressions_evaluate_to_typed_scalars() {
    let fixture = Fixture::new("func main() { let _x: [u8; { 2 + 3 * 4 }] = [0; 14]; }", 64);
    let outcome = fixture.evaluate();
    let ConstEvalOutcome::Value(ConstArg::Value { ty, value }) = outcome else {
        panic!("expected a concrete value, got {outcome:?}");
    };
    assert!(matches!(
        fixture.hir.ty_ctxt().kind(ty),
        seal_ty::TyKind::Uint(seal_ty::UintTy::Usize)
    ));
    assert_eq!(value, ConstScalar::Int(14));
    assert!(fixture.codes().is_empty(), "{:?}", fixture.codes());
}

#[test]
fn failed_evaluation_is_cached_and_reported_once() {
    let fixture = Fixture::new("func main() { let _x: [u8; { 1u32 }] = [0; 1]; }", 64);
    let query = fixture.query();
    let def = fixture.const_expr();
    let args = fixture.hir.ty_ctxt().empty_substs();
    let first = query.evaluate_const(def, args);
    assert!(matches!(first, ConstEvalOutcome::Error));
    let count = fixture.codes().len();
    assert!(
        count >= 1,
        "expected a diagnostic, got {:?}",
        fixture.codes()
    );
    let second = query.evaluate_const(def, args);
    assert!(matches!(second, ConstEvalOutcome::Error));
    assert_eq!(
        fixture.codes().len(),
        count,
        "a cached failure must not report its diagnostic again"
    );
}

#[test]
fn value_cycles_report_e4007() {
    let fixture = Fixture::new(
        "const A: usize = B; const B: usize = A; \
         func main() { let _x: [u8; { A }] = [0; 1]; }",
        64,
    );
    let outcome = fixture.evaluate();
    assert!(matches!(outcome, ConstEvalOutcome::Error));
    assert!(
        fixture.codes().iter().any(|code| code == "E4007"),
        "expected E4007, got {:?}",
        fixture.codes()
    );
}

#[test]
fn block_scope_constants_are_evaluated_in_type_level_expressions() {
    let fixture = Fixture::new(
        "func main() { const SIZE: usize = 30; \
         let _x: [i32; SIZE] = [0; SIZE]; \
         let _y: [i32; { SIZE + 2 }] = [0; 32]; }",
        64,
    );
    let outcome = fixture.evaluate();
    let ConstEvalOutcome::Value(ConstArg::Value { ty, value }) = outcome else {
        panic!("expected a concrete value, got {outcome:?}");
    };
    assert!(matches!(
        fixture.hir.ty_ctxt().kind(ty),
        seal_ty::TyKind::Uint(seal_ty::UintTy::Usize)
    ));
    assert_eq!(value, ConstScalar::Int(30));
    assert!(fixture.codes().is_empty(), "{:?}", fixture.codes());
}

#[test]
fn evaluation_uses_the_target_pointer_width() {
    let source = "func main() { let _x: [u8; { 3000000000 + 2000000000 }] = [0; 5]; }";
    let wide = Fixture::new(source, 64);
    let ConstEvalOutcome::Value(ConstArg::Value { value, .. }) = wide.evaluate() else {
        panic!("64-bit evaluation should succeed: {:?}", wide.codes());
    };
    assert_eq!(value, ConstScalar::Int(5_000_000_000));

    let narrow = Fixture::new(source, 32);
    let ConstEvalOutcome::Value(ConstArg::Value { value, .. }) = narrow.evaluate() else {
        panic!("32-bit evaluation should succeed: {:?}", narrow.codes());
    };
    assert_eq!(
        value,
        ConstScalar::Int(u128::from(5_000_000_000u64 % (1u64 << 32))),
        "32-bit arithmetic wraps to the target pointer width"
    );
}

#[test]
fn call_depth_limit_reports_e4009() {
    let fixture = Fixture::new(
        "const func loop() -> usize { loop() } \
         func main() { let _x: [u8; { loop() }] = [0; 1]; }",
        64,
    );
    let outcome = fixture.evaluate();
    assert!(matches!(outcome, ConstEvalOutcome::Error));
    assert!(
        fixture.codes().iter().any(|code| code == "E4009"),
        "expected E4009, got {:?}",
        fixture.codes()
    );
}
