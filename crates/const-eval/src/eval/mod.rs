//! The const interpreter.
//!
//! Evaluation runs over MIR. It executes only items whose bodies have no
//! parameters (`const` and `static` initializers); calls to `const func`
//! instances are added by the call phase. Every place is backed by an
//! allocation, so taking a reference is uniform and a final value never holds a
//! pointer into a dead frame.

use seal_def::{DefId, DefKind};
use seal_diagnostics::DiagCtxt;
use seal_hash::FxHashMap;
use seal_hir::Hir;
use seal_index::IndexVec;
use seal_layout::{Layout, LayoutCtxt};
use seal_mir::{
    AggregateKind, Body, BodyKind, Constant, Operand, Place, PlaceRoot, Projection, Rvalue,
    StatementKind, TerminatorKind, TypeInfoKind, UnOp,
};
use seal_span::Span;
use seal_symbol::Interner;
use seal_ty::{Instance, SubstsId, TraitRef, TyCtxt, TyId, TyKind, VariantIdx};

use seal_interp::{Arena, ArenaError, StepCounter};

use crate::error::{EvalError, EvalErrorKind};
use crate::limits::EvalLimits;
use crate::ops;
use crate::place::{self, PathStep, ResolvedPlace};
use crate::program::ConstProgram;
use crate::value::{
    AllocId, AllocSource, ConstAllocation, ConstValue, Dependency, DependencyKind, StaticData,
    TraitObjectKey,
};

mod arena;
mod call;
mod equality;
mod execution;
mod intrinsic;
mod memory;
mod rvalue;
mod str_view;

use arena::ConstArena;

pub(super) use memory::PlaceAccess;

/// Evaluates every `const` and `static` item of a file.
pub fn evaluate(
    hir: &Hir,
    mir: &seal_mir::Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
) -> ConstProgram {
    Interpreter::new(
        hir,
        mir,
        dcx,
        interner,
        pointer_width,
        EvalLimits::default(),
    )
    .run()
}

/// Evaluates every value item with an optional type-level const evaluator.
pub fn evaluate_with_evaluator(
    hir: &Hir,
    mir: &seal_mir::Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    evaluator: Option<&dyn seal_ty::ConstEvaluator>,
) -> ConstProgram {
    Interpreter::new_with_evaluator(
        hir,
        mir,
        dcx,
        interner,
        pointer_width,
        EvalLimits::default(),
        evaluator,
    )
    .run()
}

/// Evaluates every value item with explicit resource limits.
pub fn evaluate_with_limits(
    hir: &Hir,
    mir: &seal_mir::Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    limits: EvalLimits,
) -> ConstProgram {
    Interpreter::new(hir, mir, dcx, interner, pointer_width, limits).run()
}

/// Evaluates one `const` or `static` item.
///
/// Only `def` and the values it actually reads are evaluated. Later phases
/// that need one value (hover, for example) therefore do not pay for the rest
/// of the package. The returned program contains every value evaluated as a
/// dependency, so a caller can inspect them too.
pub fn evaluate_def(
    hir: &Hir,
    mir: &seal_mir::Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    def: DefId,
) -> ConstProgram {
    evaluate_def_with_limits(
        hir,
        mir,
        dcx,
        interner,
        pointer_width,
        def,
        EvalLimits::default(),
    )
}

/// Evaluates one value item with explicit resource limits.
pub fn evaluate_def_with_limits(
    hir: &Hir,
    mir: &seal_mir::Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    def: DefId,
    limits: EvalLimits,
) -> ConstProgram {
    Interpreter::new(hir, mir, dcx, interner, pointer_width, limits).run_def(def)
}

/// Evaluates one associated constant instance.
///
/// `program` carries every value the phases before this one produced; the
/// returned program extends it with the instance's value and every value the
/// instance reads. A projection is resolved here, because an implementation's
/// arguments are only known from the instance that reads it.
pub fn evaluate_instances(
    hir: &Hir,
    mir: &seal_mir::Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    program: ConstProgram,
    instances: &[Instance],
) -> ConstProgram {
    evaluate_instances_with_evaluator(
        hir,
        mir,
        dcx,
        interner,
        pointer_width,
        program,
        instances,
        None,
    )
}

/// Evaluates constant instances with an optional type-level const evaluator.
///
/// The evaluator resolves closed `Unevaluated` arguments while a body is
/// instantiated, so a value never carries a symbolic type-level expression.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_instances_with_evaluator(
    hir: &Hir,
    mir: &seal_mir::Mir,
    dcx: &DiagCtxt,
    interner: &Interner,
    pointer_width: u8,
    program: ConstProgram,
    instances: &[Instance],
    evaluator: Option<&dyn seal_ty::ConstEvaluator>,
) -> ConstProgram {
    Interpreter::resume_with_evaluator(hir, mir, dcx, interner, pointer_width, program, evaluator)
        .run_instances(instances)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EvalState {
    Visiting,
    Done,
    Failed,
}

/// The identity of one evaluated constant.
///
/// A module-scope constant is its definition. An associated constant is the
/// definition plus the arguments of the implementation that supplied it, since
/// `impl<T> Bits for T { const SIZE: usize = size_of::<T>(); }` has one value per
/// concrete `T`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    /// One module-scope constant or static.
    Def(DefId),
    /// One associated constant with the arguments of its owner.
    Instance(Instance),
}

impl Key {
    /// Returns the definition whose initializer this key evaluates.
    fn def(self) -> DefId {
        match self {
            Self::Def(def) => def,
            Self::Instance(instance) => instance.def,
        }
    }
}

struct Alloc {
    ty: TyId,
    value: Option<ConstValue>,
    mutable: bool,
    source: AllocSource,
    size: u64,
}

struct Frame {
    owner: DefId,
    locals: Vec<AllocId>,
}

struct Interpreter<'a> {
    hir: &'a Hir,
    mir: &'a seal_mir::Mir,
    tcx: &'a TyCtxt,
    dcx: &'a DiagCtxt,
    interner: &'a Interner,
    evaluator: Option<&'a dyn seal_ty::ConstEvaluator>,
    limits: EvalLimits,
    layout: LayoutCtxt<'a>,
    memory: IndexVec<AllocId, Alloc>,
    values: FxHashMap<Key, ConstValue>,
    static_allocs: FxHashMap<DefId, AllocId>,
    states: FxHashMap<Key, EvalState>,
    stack: Vec<Key>,
    dependencies: FxHashMap<Key, Vec<Dependency>>,
    promoted: FxHashMap<DefId, u32>,
    vtables: Vec<TraitObjectKey>,
    frames: Vec<Frame>,
    steps: StepCounter,
    arena: ConstArena,
}

impl<'a> Interpreter<'a> {
    fn new(
        hir: &'a Hir,
        mir: &'a seal_mir::Mir,
        dcx: &'a DiagCtxt,
        interner: &'a Interner,
        pointer_width: u8,
        limits: EvalLimits,
    ) -> Self {
        Self::new_with_evaluator(hir, mir, dcx, interner, pointer_width, limits, None)
    }

    fn new_with_evaluator(
        hir: &'a Hir,
        mir: &'a seal_mir::Mir,
        dcx: &'a DiagCtxt,
        interner: &'a Interner,
        pointer_width: u8,
        limits: EvalLimits,
        evaluator: Option<&'a dyn seal_ty::ConstEvaluator>,
    ) -> Self {
        let tcx = hir.ty_ctxt();
        Self {
            hir,
            mir,
            tcx,
            dcx,
            interner,
            evaluator,
            limits,
            layout: LayoutCtxt::new(tcx, pointer_width),
            memory: IndexVec::new(),
            values: FxHashMap::default(),
            static_allocs: FxHashMap::default(),
            states: FxHashMap::default(),
            stack: Vec::new(),
            dependencies: FxHashMap::default(),
            promoted: FxHashMap::default(),
            vtables: Vec::new(),
            frames: Vec::new(),
            steps: limits.step_counter(),
            arena: ConstArena::new(limits.allocations, limits.value_bytes),
        }
    }

    /// Builds an interpreter that continues from an already evaluated program.
    ///
    /// Every value, allocation, and dependency the previous pass produced is
    /// restored, so a later pass adds to the same program instead of starting a
    /// second one. Sizes are recomputed from the allocation's type, which is
    /// exact for the sized constants an initializer may hold.
    fn resume_with_evaluator(
        hir: &'a Hir,
        mir: &'a seal_mir::Mir,
        dcx: &'a DiagCtxt,
        interner: &'a Interner,
        pointer_width: u8,
        program: ConstProgram,
        evaluator: Option<&'a dyn seal_ty::ConstEvaluator>,
    ) -> Self {
        let mut this = Self::new_with_evaluator(
            hir,
            mir,
            dcx,
            interner,
            pointer_width,
            EvalLimits::default(),
            evaluator,
        );
        for (def, value) in program.values {
            this.values.insert(Key::Def(def), value);
            this.states.insert(Key::Def(def), EvalState::Done);
        }
        for (instance, value) in program.instance_values {
            this.values.insert(Key::Instance(instance), value);
            this.states.insert(Key::Instance(instance), EvalState::Done);
        }
        for data in &program.statics {
            this.static_allocs.insert(data.def, data.alloc);
        }
        for (key, dependencies) in program.dependencies {
            this.dependencies.insert(Key::Def(key), dependencies);
        }
        for (instance, dependencies) in program.instance_dependencies {
            this.dependencies
                .insert(Key::Instance(instance), dependencies);
        }
        this.vtables = program.vtables;
        for allocation in program.allocations.into_raw() {
            let size = this
                .layout
                .layout_of(allocation.ty)
                .map(Layout::size)
                .unwrap_or(0);
            this.arena.restore(size);
            if let AllocSource::Promoted { owner, index } = allocation.source {
                let next = index.saturating_add(1);
                let entry = this.promoted.entry(owner).or_insert(0);
                if next > *entry {
                    *entry = next;
                }
            }
            this.memory.push(Alloc {
                ty: allocation.ty,
                value: Some(allocation.value),
                mutable: allocation.mutable,
                source: allocation.source,
                size,
            });
        }
        this
    }

    fn run(mut self) -> ConstProgram {
        let items: Vec<DefId> = self
            .hir
            .definitions()
            .iter_enumerated()
            .filter(|(_, data)| matches!(data.kind, DefKind::Const | DefKind::Static))
            .map(|(def, _)| def)
            .collect();
        for def in items {
            if self.states.contains_key(&Key::Def(def)) {
                continue;
            }
            if let Err(error) = self.eval_key(Key::Def(def)) {
                self.report(def, &error);
            }
        }
        self.finish()
    }

    /// Evaluates every requested instance, reporting each failure once.
    ///
    /// Dependencies are evaluated on demand, so the requested list may name only
    /// the roots monomorphization collected; a constant that reads another one
    /// brings it in through the same cycle-safe path.
    fn run_instances(mut self, instances: &[Instance]) -> ConstProgram {
        for instance in instances {
            let key = Key::Instance(*instance);
            if self.states.contains_key(&key) {
                continue;
            }
            if let Err(error) = self.eval_key(key) {
                self.report(instance.def, &error);
            }
        }
        self.finish()
    }

    fn run_def(mut self, def: DefId) -> ConstProgram {
        let kind = self.hir.definitions().get(def).kind;
        if !matches!(kind, DefKind::Const | DefKind::ConstExpr | DefKind::Static) {
            let error = self.error(
                EvalErrorKind::Internal("selected definition is not a value item".into()),
                self.def_span(def),
            );
            self.report(def, &error);
            return self.finish();
        }
        if let Err(error) = self.eval_key(Key::Def(def)) {
            self.report(def, &error);
        }
        self.finish()
    }

    fn finish(self) -> ConstProgram {
        let mut program = ConstProgram::default();
        for (key, value) in self.values {
            if self.states.get(&key) != Some(&EvalState::Done) {
                continue;
            }
            match key {
                Key::Def(def) => {
                    program.values.insert(def, value);
                }
                Key::Instance(instance) => {
                    program.instance_values.insert(instance, value);
                }
            }
        }
        for (def, alloc) in &self.static_allocs {
            if self.states.get(&Key::Def(*def)) != Some(&EvalState::Done) {
                continue;
            }
            let data = &self.memory[*alloc];
            let index = program.statics.len();
            program.statics.push(StaticData {
                def: *def,
                ty: data.ty,
                mutable: data.mutable,
                alloc: *alloc,
            });
            program.static_by_def.insert(*def, index);
        }
        program.statics.sort_by_key(|data| data.def);
        for (index, data) in program.statics.iter().enumerate() {
            program.static_by_def.insert(data.def, index);
        }
        let mut allocations = IndexVec::new();
        for alloc in self.memory.into_raw() {
            allocations.push(ConstAllocation {
                ty: alloc.ty,
                value: alloc.value.unwrap_or(ConstValue::Unit),
                mutable: alloc.mutable,
                source: alloc.source,
            });
        }
        program.allocations = allocations;
        for (key, dependencies) in self.dependencies {
            match key {
                Key::Def(def) => {
                    program.dependencies.insert(def, dependencies);
                }
                Key::Instance(instance) => {
                    program.instance_dependencies.insert(instance, dependencies);
                }
            }
        }
        program.vtables = self.vtables;
        program
    }

    fn report(&self, def: DefId, error: &EvalError) {
        let name = self.def_name(def);
        let message = error.kind.message();
        let mut builder = self
            .dcx
            .error(message)
            .primary(error.span, "in this constant expression")
            .note(format!("while evaluating `{name}`"));
        if let Some(code) = error.kind.code() {
            builder = builder.code(code.diag_code());
        }
        if let Some(help) = error.kind.help() {
            builder = builder.help(help);
        }
        if !error.call_chain.is_empty() {
            let chain: Vec<String> = error
                .call_chain
                .iter()
                .map(|def| self.def_name(*def))
                .collect();
            builder = builder.note(format!("compile-time call chain: {}", chain.join(" -> ")));
        }
        builder.emit();
    }

    fn error(&self, kind: EvalErrorKind, span: Span) -> EvalError {
        EvalError {
            kind,
            span,
            call_chain: self.frames.iter().map(|frame| frame.owner).collect(),
        }
    }

    fn internal<T>(&self, message: impl Into<String>, span: Span) -> Result<T, EvalError> {
        Err(self.error(EvalErrorKind::Internal(message.into()), span))
    }

    /// Returns the key a constant reference evaluates.
    ///
    /// A projection names a declaration, so the implementation is selected
    /// first: a reading body only knows the arguments of its instance, and two
    /// instances of one generic implementation have different values.
    fn key_of(&self, reference: seal_ty::ConstRef, span: Span) -> Result<Key, EvalError> {
        let Some(instance) = self.hir.const_instance(reference) else {
            let name = match reference {
                seal_ty::ConstRef::Def { def, .. } => self.def_name(def),
                seal_ty::ConstRef::Projection { constant, .. } => self.def_name(constant),
            };
            return self.internal(
                format!("associated constant `{name}` has no selected implementation"),
                span,
            );
        };
        Ok(self.key_for(instance))
    }

    /// Returns the key an instance is filed under.
    ///
    /// A module-scope constant has no arguments: its definition is the whole
    /// identity, and every phase looks it up by definition. An associated
    /// constant keeps its instance, because the arguments of its owner choose the
    /// initializer that ran.
    fn key_for(&self, instance: Instance) -> Key {
        if self.tcx.substs_args(instance.args).is_empty()
            && !matches!(
                self.hir.definitions().get(instance.def).kind,
                DefKind::AssocConst
            )
        {
            return Key::Def(instance.def);
        }
        Key::Instance(instance)
    }

    fn eval_key(&mut self, key: Key) -> Result<ConstValue, EvalError> {
        let def = key.def();
        match self.states.get(&key) {
            Some(EvalState::Done) => {
                return self.values.get(&key).cloned().ok_or_else(|| {
                    self.error(
                        EvalErrorKind::Internal("missing value".into()),
                        self.def_span(def),
                    )
                });
            }
            Some(EvalState::Failed) => {
                return Err(self.error(
                    EvalErrorKind::Internal("dependency failed to evaluate".into()),
                    self.def_span(def),
                ));
            }
            Some(EvalState::Visiting) => return Err(self.cycle(key)),
            None => {}
        }
        if self.hir.body_of(def).is_none() {
            self.states.insert(key, EvalState::Failed);
            return self.internal("constant item has no HIR body", self.def_span(def));
        }
        let mir_body = match self.mir.body_of(def) {
            Some(body) => body.clone(),
            None => {
                self.states.insert(key, EvalState::Failed);
                return self.internal("constant item has no MIR body", self.def_span(def));
            }
        };
        let (mir_body, args) = match key {
            Key::Def(_) => (mir_body, self.tcx.empty_substs()),
            Key::Instance(instance) => (
                seal_mir::instantiate_body_with_evaluator(
                    self.hir.ty_ctxt(),
                    self.evaluator,
                    &mir_body,
                    instance,
                ),
                instance.args,
            ),
        };
        self.states.insert(key, EvalState::Visiting);
        self.stack.push(key);
        self.dependencies.entry(key).or_default();
        let result = self.eval_value_body(key, &mir_body, args);
        self.stack.pop();
        match result {
            Ok(value) => {
                self.values.insert(key, value.clone());
                self.states.insert(key, EvalState::Done);
                Ok(value)
            }
            Err(error) => {
                self.states.insert(key, EvalState::Failed);
                Err(error)
            }
        }
    }

    fn eval_value_body(
        &mut self,
        key: Key,
        mir_body: &Body,
        args: SubstsId,
    ) -> Result<ConstValue, EvalError> {
        let def = key.def();
        let ty = self.tcx.substitute(
            self.hir
                .body_ret(def)
                .unwrap_or_else(|| self.tcx.error_ty()),
            args,
        );
        let (mutable, source) = match mir_body.kind {
            BodyKind::Static { mutable } => (mutable, AllocSource::Static(def)),
            BodyKind::Const | BodyKind::ConstExpr => (false, AllocSource::Const(def)),
            BodyKind::Function => {
                return self.internal(
                    "const evaluation received a function body",
                    self.def_span(def),
                );
            }
            BodyKind::Closure => {
                return Err(self.error(EvalErrorKind::FunctionPointerCall, self.def_span(def)));
            }
        };
        if matches!(mir_body.kind, BodyKind::Static { .. }) {
            let size = self.layout.layout_of(ty).map(Layout::size).unwrap_or(0);
            let alloc = self.allocate(ty, None, mutable, source, size, self.def_span(def))?;
            self.static_allocs.insert(def, alloc);
        }
        let instance = Instance::new(def, args);
        let value = self.eval_body_frame(def, instance, mir_body, &[])?;
        if let Some(alloc) = self.static_allocs.get(&def).copied() {
            self.set_alloc(alloc, value.clone(), self.def_span(def))?;
        }
        Ok(value)
    }

    fn def_span(&self, def: DefId) -> Span {
        self.hir.definitions().get(def).span
    }

    /// Reports a dependency cycle that reaches `key`.
    ///
    /// A cycle among module-scope items keeps its existing code; one that names
    /// an associated constant instance reports itself with the instance in the
    /// chain, since the implementation's arguments are what make the constant
    /// distinct from the other instances of the same declaration.
    fn cycle(&self, key: Key) -> EvalError {
        let start = self.stack.iter().position(|item| *item == key).unwrap_or(0);
        let mut chain: Vec<String> = self.stack[start..]
            .iter()
            .map(|item| self.key_name(*item))
            .collect();
        chain.push(self.key_name(key));
        let kind = if self.stack[start..]
            .iter()
            .any(|item| matches!(item, Key::Instance(_)))
        {
            EvalErrorKind::InstanceCycle { chain }
        } else {
            EvalErrorKind::ValueCycle { chain }
        };
        self.error(kind, self.def_span(key.def()))
    }

    fn def_name(&self, def: DefId) -> String {
        self.interner
            .resolve(self.hir.definitions().name(def))
            .to_owned()
    }

    /// Renders one evaluated key for a diagnostic.
    fn key_name(&self, key: Key) -> String {
        let Key::Instance(instance) = key else {
            return self.def_name(key.def());
        };
        let arguments = self.tcx.substs_args(instance.args);
        if arguments.is_empty() {
            return self.def_name(instance.def);
        }
        let rendered: Vec<String> = arguments
            .iter()
            .map(|argument| self.tcx.display_generic_arg_with(*argument, self.interner))
            .collect();
        format!("{}<{}>", self.def_name(instance.def), rendered.join(", "))
    }

    fn allocate(
        &mut self,
        ty: TyId,
        value: Option<ConstValue>,
        mutable: bool,
        source: AllocSource,
        size: u64,
        span: Span,
    ) -> Result<AllocId, EvalError> {
        // Typed allocations have no byte geometry of their own: the arena charges
        // the size the layout reported, and alignment is a byte-access concern
        // that belongs to the VM heap.
        self.arena.allocate(size, 1).map_err(|error| match error {
            ArenaError::TooLarge => self.error(EvalErrorKind::ValueTooLarge, span),
            ArenaError::Exhausted
            | ArenaError::InvalidHandle
            | ArenaError::StaleHandle
            | ArenaError::NotReleasable
            | ArenaError::OutOfBounds
            | ArenaError::Misaligned => self.error(EvalErrorKind::ResourceLimit, span),
        })?;
        Ok(self.memory.push(Alloc {
            ty,
            value,
            mutable,
            source,
            size,
        }))
    }

    fn set_alloc(
        &mut self,
        alloc: AllocId,
        value: ConstValue,
        span: Span,
    ) -> Result<(), EvalError> {
        let Some(slot) = self.memory.get_mut(alloc) else {
            return self.internal("allocation is missing", span);
        };
        slot.value = Some(value);
        Ok(())
    }

    fn record_dependency(&mut self, target: DefId, kind: DependencyKind) {
        if let Some(owner) = self.stack.last().copied() {
            if owner.def() == target {
                return;
            }
            let entry = self.dependencies.entry(owner).or_default();
            if !entry.contains(&Dependency { target, kind }) {
                entry.push(Dependency { target, kind });
            }
        }
    }
}
