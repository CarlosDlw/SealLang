//! Fixtures for VM tests: real source, lowered by the real pipeline.

#![allow(dead_code)]

use std::io;
use std::sync::{Arc, Mutex};

use seal_def::DefId;
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_hir::Hir;
use seal_interp::ConstValue;
use seal_mir::Mir;
use seal_span::{FileName, SourceFile, SourceMap};
use seal_supermacro::{BudgetHandle, BudgetLimits, ChainBudget};
use seal_symbol::{Interner, Symbol};
use seal_ty::{TyId, TyKind};

use crate::{Limits, Outcome, Vm, VmError};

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

/// A compiled program ready to run.
pub(crate) struct Fixture {
    #[allow(dead_code)]
    map: Arc<SourceMap>,
    #[allow(dead_code)]
    file: Arc<SourceFile>,
    /// The table that resolves the program's strings.
    ///
    /// Shared, because a frozen view needs the same table as the fixture that
    /// built it: a symbol interned on one side must resolve on the other.
    pub(crate) interner: Arc<Interner>,
    recording: Recording,
    pub(crate) hir: Hir,
    pub(crate) mir: Mir,
}

/// One argument a test passes to the entry function.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Arg {
    /// An integer, truncated to the parameter's width.
    Int(u128),
    /// A boolean.
    Bool(bool),
    /// A character.
    Char(char),
    /// A floating-point number of the parameter's width.
    Float(f64),
    /// The unit value.
    Unit,
}

impl Fixture {
    /// Compiles `source` without checking for front-end errors.
    pub(crate) fn compile(source: &str) -> Self {
        Self::compile_edited(source, |_, _| {})
    }

    /// Compiles `source` and asserts the front end reported no error.
    pub(crate) fn clean(source: &str) -> Self {
        let fixture = Self::compile(source);
        let errors: Vec<_> = fixture
            .diagnostics()
            .into_iter()
            .filter(|diagnostic| diagnostic.level() == seal_diagnostics::Level::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "unexpected errors: {:?}",
            errors
                .iter()
                .map(|diagnostic| (diagnostic.code(), diagnostic.message()))
                .collect::<Vec<_>>()
        );
        fixture
    }

    /// Compiles `source`, lets `edit` rewrite the MIR, and returns the program.
    pub(crate) fn compile_edited(source: &str, edit: impl FnOnce(&Hir, &mut Mir)) -> Self {
        let map = Arc::new(SourceMap::new());
        let id = map
            .add_file(FileName::virtual_name("test.sl"), source.to_owned())
            .expect("test source registers");
        let file = map.file(id).expect("registered file exists");
        let recording = Recording::default();
        let dcx = DiagCtxt::new(Box::new(recording.clone()), Arc::clone(&map));
        let interner = Arc::new(Interner::new());
        let lexed = seal_lexer::lex(&file, &dcx, &interner);
        let ast = seal_parser::parse(&lexed, &dcx, &interner);
        let hir = seal_hir::lower(&ast, &dcx, &interner);
        let typeck = seal_typeck::check(&hir, &dcx, &interner, 64);
        let mut mir = seal_mir::lower(&hir, &typeck);
        // The driver elaborates drops before any interpreter runs, and so does
        // this fixture: a drop of a moved-from local must be gone before the VM
        // reads it.
        seal_mir::elaborate_drops(&hir, &mut mir)
            .expect("drop elaboration preserves its invariants");
        edit(&hir, &mut mir);
        Self {
            map,
            file,
            interner,
            recording,
            hir,
            mir,
        }
    }

    /// Evaluates the `const` item named `name` with constant evaluation.
    ///
    /// The differential tests use this to check that the VM and constant
    /// evaluation agree on one expression.
    pub(crate) fn const_value(&self, name: &str) -> ConstValue {
        let def = self.definition(name);
        let dcx = DiagCtxt::new(Box::new(self.recording.clone()), Arc::clone(&self.map));
        let program =
            seal_const_eval::evaluate_def(&self.hir, &self.mir, &dcx, &self.interner, 64, def);
        program
            .value(def)
            .unwrap_or_else(|| panic!("constant evaluation produced no value for `{name}`"))
            .clone()
    }

    /// Returns the diagnostics the front end reported.
    pub(crate) fn diagnostics(&self) -> Vec<Diagnostic> {
        self.recording
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Returns the diagnostics' codes.
    pub(crate) fn codes(&self) -> Vec<String> {
        self.diagnostics()
            .into_iter()
            .filter_map(|diagnostic| diagnostic.code().map(|code| code.as_str().to_owned()))
            .collect()
    }

    /// Returns the definition named `name`.
    pub(crate) fn definition(&self, name: &str) -> DefId {
        self.hir
            .definitions()
            .iter_enumerated()
            .find(|(_, data)| self.symbol(data.name) == name)
            .map(|(def, _)| def)
            .unwrap_or_else(|| panic!("no definition named `{name}`"))
    }

    /// Resolves a symbol.
    pub(crate) fn symbol(&self, symbol: Symbol) -> String {
        self.interner.resolve(symbol).to_owned()
    }

    /// Returns the shared table that resolves this program's strings.
    pub(crate) fn shared_interner(&self) -> Arc<Interner> {
        Arc::clone(&self.interner)
    }

    /// Creates an interpreter over this program.
    pub(crate) fn vm(&self) -> Vm<'_> {
        Vm::new(&self.hir, &self.mir, &self.interner, 64)
    }

    /// Returns the type of `name`'s `index`-th parameter.
    pub(crate) fn parameter_ty(&self, name: &str, index: usize) -> TyId {
        self.mir
            .body_of(self.definition(name))
            .expect("the function has a body")
            .locals
            .iter()
            .nth(index + 1)
            .expect("the parameter exists")
            .ty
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
                self.value(ty, *argument)
            })
            .collect()
    }

    /// Converts one test argument to a value of the parameter's type.
    pub(crate) fn value(&self, ty: TyId, argument: Arg) -> ConstValue {
        value_of(&self.hir, ty, argument)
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
        self.call_with_budget(name, args, &budget(), limits)
    }

    /// Calls `name` with `args` under explicit limits, charging `budget`.
    pub(crate) fn call_with_budget(
        &self,
        name: &str,
        args: &[Arg],
        budget: &BudgetHandle,
        limits: Limits,
    ) -> Result<Outcome, VmError> {
        let def = self.definition(name);
        let values = self.values(name, args);
        self.vm().run_with(def, &values, budget, limits)
    }

    /// Calls `name` and returns the error, failing when the call succeeds.
    pub(crate) fn expect_error(&self, name: &str, args: &[Arg]) -> VmError {
        match self.call(name, args) {
            Ok(value) => panic!("`{name}` succeeded with {value:?}"),
            Err(error) => error,
        }
    }

    /// Calls `name` and asserts the failure carries `code`.
    /// Returns the layout context the interpreter uses for this program.
    ///
    /// A test that checks byte offsets compares the interpreter's answer with the
    /// one the compiler's own layout crate gives, which is what code generation
    /// uses as well.
    pub(crate) fn layouts(&self) -> seal_layout::LayoutCtxt<'_> {
        seal_layout::LayoutCtxt::new(self.hir.ty_ctxt(), 64)
    }

    /// Returns the type context the interpreter uses.
    pub(crate) fn tcx(&self) -> &seal_ty::TyCtxt {
        self.hir.ty_ctxt()
    }

    /// Returns the aggregate declared as `name`: its definition, id, and type.
    pub(crate) fn aggregate(&self, name: &str) -> (DefId, seal_ty::AdtId, TyId) {
        let def = self.definition(name);
        let adt = self
            .hir
            .adt(def)
            .unwrap_or_else(|| panic!("`{name}` declares no aggregate"));
        (def, adt, self.hir.ty_ctxt().adt_ty(adt))
    }

    /// Returns the declared return type of `name`.
    pub(crate) fn return_ty(&self, name: &str) -> TyId {
        self.mir
            .body_of(self.definition(name))
            .expect("the function has a body")
            .locals
            .iter()
            .next()
            .map(|local| local.ty)
            .unwrap_or_else(|| self.hir.ty_ctxt().unit_ty())
    }

    pub(crate) fn expect_code(&self, name: &str, args: &[Arg], code: &str) -> VmError {
        let error = self.expect_error(name, args);
        assert_eq!(
            error.code().code(),
            code,
            "expected {code}, got {:?}: {error}",
            error
        );
        error
    }
}

/// Returns a fresh budget with the language's default bounds.
pub(crate) fn budget() -> BudgetHandle {
    ChainBudget::new(BudgetLimits::default()).shared()
}

/// Returns a fresh budget that allows only `steps` steps.
pub(crate) fn budget_with_steps(steps: u64) -> BudgetHandle {
    ChainBudget::new(BudgetLimits {
        steps,
        ..BudgetLimits::default()
    })
    .shared()
}

/// Returns a fresh budget that allows only `host_calls` host operations.
pub(crate) fn budget_with_host_calls(host_calls: u64) -> BudgetHandle {
    ChainBudget::new(BudgetLimits {
        host_calls,
        ..BudgetLimits::default()
    })
    .shared()
}

/// Converts one test argument to a value of `ty`.
pub(crate) fn value_of(hir: &Hir, ty: TyId, argument: Arg) -> ConstValue {
    let kind = hir.ty_ctxt().kind(ty);
    match argument {
        Arg::Int(bits) => {
            let width = match kind {
                TyKind::Int(int) => int.bits().map_or(64, u32::from),
                TyKind::Uint(uint) => uint.bits().map_or(64, u32::from),
                other => panic!("`{other:?}` is not an integer type"),
            };
            ConstValue::Int {
                bits: truncate(bits, width),
                ty,
            }
        }
        Arg::Float(value) => ConstValue::Float {
            bits: match kind {
                TyKind::Float(seal_ty::FloatTy::F32) => f64::from(value as f32).to_bits(),
                _ => value.to_bits(),
            },
            ty,
        },
        Arg::Bool(value) => ConstValue::Bool(value),
        Arg::Char(value) => ConstValue::Char(value),
        Arg::Unit => ConstValue::Unit,
    }
}

fn truncate(bits: u128, width: u32) -> u128 {
    if width >= 128 {
        bits
    } else {
        bits & ((1u128 << width) - 1)
    }
}

/// Returns a panic's message, without the diagnostic wrapper.
pub(crate) fn panic_message(error: &VmError) -> &str {
    match error {
        VmError::Panic(report) => &report.message,
        other => panic!("expected a panic, found {other:?}"),
    }
}

/// Returns a floating-point value.
pub(crate) fn float(value: &ConstValue) -> f64 {
    match value {
        ConstValue::Float { bits, .. } => f64::from_bits(*bits),
        other => panic!("expected a float, found {other:?}"),
    }
}

/// Returns an integer value's bits.
pub(crate) fn int(value: &ConstValue) -> u128 {
    match value {
        ConstValue::Int { bits, .. } => *bits,
        other => panic!("expected an integer, found {other:?}"),
    }
}

/// Returns a boolean value.
pub(crate) fn boolean(value: &ConstValue) -> bool {
    match value {
        ConstValue::Bool(value) => *value,
        other => panic!("expected a boolean, found {other:?}"),
    }
}
