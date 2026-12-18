//! Types computed by the checker.

use seal_def::DefId;
use seal_hash::{Fingerprint, FxHashMap, StableHasher};
use seal_hir::{Body, BodyId, HirExprId, ReceiverKind};
use seal_layout::VtableSlot;
use seal_methods::MethodId;
use seal_ty::{
    AdtId, CastKind, ClosureKind, ConstArg, ConstParamId, ConstRef, GenericArg, GenericParamDef,
    Instance, PathElem, RawPtrKind, RefKind, SubstsId, TraitRef, TyId,
};

/// One step from a place to a sub-place, with the field resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceProjection {
    /// Reads through a shared reference.
    Deref,
    /// Reads through a raw pointer.
    RawDeref,
    /// Selects a struct field by its definition.
    Field(DefId),
    /// Selects one field of a union.
    ///
    /// Every union field lives at offset zero, so the projection changes the
    /// type without moving the base address. It stays distinct from [`Field`]
    /// because only a union has an active field, and the access rules differ.
    ///
    /// [`Field`]: PlaceProjection::Field
    UnionField(DefId),
    /// Selects a tuple element by its zero-based position.
    TupleField(u32),
    /// Selects an array or slice element.
    Index {
        /// The index expression, evaluated by MIR lowering.
        index: HirExprId,
        /// The constant value when the index is a literal in range.
        constant: Option<u64>,
        /// The array length, symbolic when it names a const parameter.
        length: ConstArg,
        /// Whether the length comes from a slice reference at run time.
        dynamic_length: bool,
    },
    /// Selects an element through a custom `Index` or `IndexMut` call.
    CustomIndex {
        /// The complete index expression whose protocol call is recorded.
        expr: HirExprId,
        /// The index expression, evaluated once by MIR lowering.
        index: HirExprId,
        /// Whether the selected protocol is `IndexMut` rather than `Index`.
        mutable: bool,
    },
    /// Selects the target of one recorded `Deref` or `DerefMut` call.
    ProtocolDeref {
        /// The dereference expression whose protocol chain is recorded.
        expr: HirExprId,
        /// The zero-based step in that chain.
        step: usize,
    },
}

/// How a pattern binding receives the value it matches.
///
/// A binding normally owns or copies the matched payload. When the pattern
/// reaches a non-`Copy` payload through a reference, the binding instead holds
/// a reference to that payload, so matching never moves borrowed storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingMode {
    /// The binding owns a moved payload or copies a `Copy` payload.
    Value,
    /// The binding holds a reference to the payload.
    Ref(RefKind),
}

impl BindingMode {
    /// Returns the mode after matching through one more reference layer.
    ///
    /// A shared layer makes the whole path shared: a `*mut T` reached through
    /// a `*T` may be read, not written. Two exclusive layers keep exclusive
    /// access.
    pub const fn through(self, kind: RefKind) -> Self {
        match (self, kind) {
            (Self::Ref(RefKind::Shared), _) | (_, RefKind::Shared) => Self::Ref(RefKind::Shared),
            (Self::Value, RefKind::Exclusive) | (Self::Ref(RefKind::Exclusive), _) => {
                Self::Ref(RefKind::Exclusive)
            }
        }
    }
}

/// The storage a place starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceRoot {
    /// A binding or parameter owned by the body being checked.
    Local(DefId),
    /// A constant item. It is a value, not storage: reads produce it afresh.
    Const(DefId),
    /// A const generic parameter. It is a value, not storage.
    ConstParam {
        /// The parameter identity.
        param: ConstParamId,
        /// The parameter's declaration.
        def: DefId,
    },
    /// A static item, whose single allocation has program lifetime.
    Static(DefId),
    /// A value captured by the closure whose body is being checked.
    Capture {
        /// The closure whose environment stores the value.
        closure: DefId,
        /// The environment slot.
        index: u32,
        /// The synthetic definition that names the capture in the body.
        binding: DefId,
    },
}

impl PlaceRoot {
    /// Returns the definition that roots the place.
    pub const fn def(self) -> DefId {
        match self {
            Self::Local(def)
            | Self::Const(def)
            | Self::ConstParam { def, .. }
            | Self::Static(def) => def,
            Self::Capture { binding, .. } => binding,
        }
    }

    /// Returns `true` when the root is a binding or parameter of the body.
    ///
    /// A capture is storage owned by the closure environment, not by the body
    /// being checked, so it is not a local for initialization purposes.
    pub const fn is_local(self) -> bool {
        matches!(self, Self::Local(_))
    }
}

/// A place resolved by type checking.
///
/// HIR keeps field names symbolic because resolving them needs the base type.
/// The checker records the resolved form once, and later phases (MIR lowering,
/// move analysis) consume it instead of resolving again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPlace {
    /// The storage class and definition the place starts from.
    pub root: PlaceRoot,
    /// The declared type of that local.
    pub root_ty: TyId,
    /// The projections in application order.
    pub projections: Vec<PlaceProjection>,
    /// The type of the selected place.
    pub ty: TyId,
    /// The kind of the last dereference among the projections, or `None` when
    /// no projection reads through a reference.
    ///
    /// Writing a place through a dereference is allowed only for
    /// [`RefKind::Exclusive`]; the last dereference decides, because it is the
    /// reference that reaches the selected storage.
    pub deref: Option<RefKind>,
    /// The kind of the last raw-pointer dereference, or `None` when the last
    /// dereference reads through a reference.
    ///
    /// Writing through `*raw mut T` is allowed; `*raw T` is read-only.
    pub raw_deref: Option<RawPtrKind>,
    /// Whether every dereference projection grants exclusive access.
    ///
    /// A place with no dereference is exclusive. A shared reference,
    /// read-only raw pointer, `Index`, or shared protocol dereference anywhere
    /// in the projections makes the whole path shared.
    pub exclusive_deref: bool,
}

impl ResolvedPlace {
    /// Returns the definition that roots the place.
    pub const fn root_def(&self) -> DefId {
        self.root.def()
    }

    /// Returns `true` if any projection reads through a reference.
    ///
    /// A custom index also dereferences the reference returned by the protocol
    /// method, so it counts as a dereference for move and borrow checks.
    pub fn contains_deref(&self) -> bool {
        self.projections.iter().any(|projection| {
            matches!(
                projection,
                PlaceProjection::Deref
                    | PlaceProjection::RawDeref
                    | PlaceProjection::CustomIndex { .. }
                    | PlaceProjection::ProtocolDeref { .. }
            )
        })
    }

    /// Returns `true` if any projection reads through a raw pointer.
    pub fn contains_raw_deref(&self) -> bool {
        self.projections.contains(&PlaceProjection::RawDeref)
    }

    /// Returns `true` if the place crosses a custom indexing protocol.
    pub fn contains_custom_index(&self) -> bool {
        self.projections
            .iter()
            .any(|projection| matches!(projection, PlaceProjection::CustomIndex { .. }))
    }

    /// Returns `true` if the place crosses a custom dereference protocol.
    pub fn contains_protocol_deref(&self) -> bool {
        self.projections
            .iter()
            .any(|projection| matches!(projection, PlaceProjection::ProtocolDeref { .. }))
    }

    /// Returns `true` if the place names the whole local.
    pub fn is_whole(&self) -> bool {
        self.projections.is_empty()
    }

    /// Returns the move path selected by the place.
    ///
    /// Dereferences do not contribute: initialization is only tracked inside one
    /// frame's storage. A dynamic index stops the path at the array it selects,
    /// because its element is not known at compile time; the whole array then
    /// covers the access conservatively.
    pub fn path(&self) -> Vec<PathElem> {
        let mut path = Vec::new();
        for projection in &self.projections {
            match projection {
                PlaceProjection::Deref
                | PlaceProjection::RawDeref
                | PlaceProjection::ProtocolDeref { .. } => break,
                PlaceProjection::Field(field) => path.push(PathElem::Field(*field)),
                PlaceProjection::UnionField(field) => path.push(PathElem::UnionField(*field)),
                PlaceProjection::TupleField(index) => path.push(PathElem::TupleField(*index)),
                PlaceProjection::Index {
                    constant: Some(index),
                    ..
                } => path.push(PathElem::Index(*index)),
                PlaceProjection::Index { constant: None, .. }
                | PlaceProjection::CustomIndex { .. } => break,
            }
        }
        path
    }

    /// Returns `true` when the place indexes an array with a runtime value.
    pub fn has_dynamic_index(&self) -> bool {
        self.projections
            .iter()
            .any(|projection| matches!(projection, PlaceProjection::Index { constant: None, .. }))
    }
}

/// One implicit conversion selected by type checking.
///
/// A coercion is recorded on the expression that produces the converted value;
/// later phases lower it explicitly instead of re-inferring why the source and
/// target types differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coercion {
    /// A thin pointer to a concrete value becomes a fat trait-object pointer.
    TraitObject {
        /// The pointer type before the coercion.
        source: TyId,
        /// The trait-object pointer type after the coercion.
        target: TyId,
    },
    /// A pointer to a sized value becomes a pointer to a custom DST.
    Unsized {
        /// The pointer type before the coercion.
        source: TyId,
        /// The pointer type after the coercion.
        target: TyId,
    },
    /// A sized owning wrapper is rebuilt with an unsized pointer field.
    CoerceUnsized {
        /// The source wrapper type.
        source: TyId,
        /// The target wrapper type.
        target: TyId,
    },
    /// A closure without captures becomes a function pointer.
    ClosureToFnPtr {
        /// The closure whose body provides the function.
        closure: DefId,
        /// The function pointer type after the coercion.
        target: TyId,
    },
}

/// One reference-to-reference conversion performed through `Deref`.
///
/// The chain starts at the pointee of `source` and produces, step by step, the
/// reference `intermediate`. Every produced reference has the target's kind, so
/// a shared source never becomes `*mut`. `unsize` is the optional final
/// trait-object or custom-DST conversion applied to `intermediate`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerefCoercion {
    /// The source reference type.
    pub source: TyId,
    /// The reference type produced by the chain, before any final unsize.
    pub intermediate: TyId,
    /// The expected reference type.
    pub target: TyId,
    /// The ordered reference peels and protocol calls.
    pub steps: Vec<DerefStep>,
    /// The final unsizing conversion, when the chain's pointee is not the
    /// expected pointee.
    pub unsize: Option<Coercion>,
}

/// How a closure environment stores one captured value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureStorage {
    /// The environment owns the value, because the closure is `move`.
    Value,
    /// The environment stores `*T`, captured by shared borrow.
    Shared,
    /// The environment stores `*mut T`, captured by exclusive borrow.
    Exclusive,
}

/// Type-checking facts about one captured value.
///
/// The usage flags are collected while the body is checked and decide the
/// storage and the closure kind once the whole body has been seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureInfo {
    /// The type of the captured value before any borrow is taken.
    pub value_ty: TyId,
    /// How the environment stores the value.
    pub storage: CaptureStorage,
    /// Whether the body reads the value without writing it.
    pub shared: bool,
    /// Whether the body writes or exclusively borrows the value.
    pub exclusive: bool,
    /// Whether the body moves the value out of the environment.
    pub moved: bool,
    /// Whether the move out of a reference was already reported, so one
    /// diagnostic covers every read of the same capture.
    pub move_reported: bool,
}

/// The checked signature and environment of one closure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosureInfo {
    /// The callable signature callers use.
    pub signature: Signature,
    /// The strongest way the closure may be called.
    pub kind: ClosureKind,
    /// Whether the source wrote `move` before the parameter list.
    pub is_move: bool,
    /// Facts about each capture, in environment order.
    pub captures: Vec<CaptureInfo>,
}

/// The callable signature an expected type supplies to a closure literal.
///
/// Phase 5 extends this with the signature of an instantiated `Fn` bound; a
/// function pointer already fixes both lists, so it is the only source in
/// phase 4.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClosureHint {
    /// Parameter types the closure must accept.
    pub(crate) params: Vec<TyId>,
    /// The result type the closure must produce.
    pub(crate) ret: TyId,
}

/// The callable a call expression reaches through a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedCall {
    /// A call of a concrete closure value.
    Closure {
        /// The closure being called.
        closure: DefId,
        /// The closure kind, which decides the receiver adjustment.
        kind: ClosureKind,
    },
    /// A call through a parameter declared with a function-trait bound.
    FnTrait {
        /// The bound that supplies the signature and receiver adjustment.
        trait_ref: TraitRef,
        /// The chosen callable kind, the strongest bound in use.
        kind: ClosureKind,
        /// The bound's parameter types, in declaration order.
        parameters: SubstsId,
    },
}

/// How a method receives its receiver at the MIR level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiverForm {
    /// The receiver is storage addressed by a place, with `derefs` explicit
    /// dereferences applied before the method runs.
    Place,
    /// The receiver is a slice fat pointer, represented by its value; the
    /// pointee is unsized, so it has no place of its own.
    Value,
}

/// What defines a resolved method call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    /// A method from the compiler-owned intrinsic catalog.
    Intrinsic(MethodId),
    /// A user-defined instance method from an inherent impl block.
    User {
        /// The impl function to call.
        function: DefId,
        /// How the method declares its receiver.
        receiver: ReceiverKind,
    },
    /// An instance method declared by a trait the receiver's type implements.
    ///
    /// Dispatch is still static: the call lowers to the concrete function of
    /// the implementation, exactly like an inherent method.
    Trait {
        /// The impl function to call.
        function: DefId,
        /// How the method declares its receiver.
        receiver: ReceiverKind,
        /// The trait that declares the method.
        trait_def: DefId,
    },
    /// A method reached through a bound on a type parameter.
    ///
    /// The implementation is unknown until monomorphization, so no concrete
    /// function exists yet. MIR records the symbolic target instead.
    TraitBound {
        /// The trait that declares the method.
        trait_def: DefId,
        /// The trait method declaration.
        method: DefId,
        /// How the trait method declares its receiver.
        receiver: ReceiverKind,
    },
    /// A method dispatched through a trait-object vtable.
    ///
    /// `object_trait_ref` is the receiver's principal trait, not the trait that
    /// declares the method. It validates the receiver and selects the slot from
    /// that principal vtable; the vtable pointer travels inside the receiver.
    Dynamic {
        /// The receiver's principal trait reference.
        object_trait_ref: TraitRef,
        /// The trait method declaration.
        method: DefId,
        /// The method's slot in the principal vtable.
        slot: VtableSlot,
        /// How the trait method declares its receiver.
        receiver: ReceiverKind,
    },
}

/// How MIR must adjust the receiver expression before a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiverAdjust {
    /// Pass the receiver as written.
    None,
    /// Borrow the receiver as `*T` for a shared user method.
    SharedBorrow,
    /// Borrow the receiver as `*mut T` for an exclusive user method.
    ExclusiveBorrow,
    /// Reborrow a `*mut T` receiver as `*T` for a method that only reads.
    ///
    /// The reference is dereferenced first, so the loan covers the pointee the
    /// original reference already reaches instead of the pointer variable.
    SharedReborrow,
}

/// One step used to reach a method receiver.
///
/// Checked-reference layers are ordinary language dereferences; a protocol
/// step is a recorded `Deref`/`DerefMut` call. Keeping the order of both in one
/// list lets MIR rebuild the exact receiver place without re-running lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DerefStep {
    /// Peels one checked-reference layer.
    Ref {
        /// The reference kind peeled by this step.
        kind: RefKind,
    },
    /// Calls `Deref` or `DerefMut` and dereferences its returned reference.
    Protocol(ProtocolCall),
}

/// A method call resolved by type checking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedMethod {
    /// Whether the call reaches an intrinsic or an impl function.
    pub kind: MethodKind,
    /// How the receiver expression must be adjusted before the call.
    pub receiver_adjust: ReceiverAdjust,
    /// The receiver type after any reference dereferences, capped at the owned
    /// family: scalar, array, the slice reference itself, or the user struct.
    pub receiver_ty: TyId,
    /// How the receiver reaches MIR.
    pub receiver_form: ReceiverForm,
    /// Ordered reference and protocol steps inserted to reach the receiver.
    ///
    /// Empty for a direct call. When non-empty, `receiver_derefs` is zero and
    /// MIR applies these steps before the ordinary receiver adjustment.
    pub receiver_chain: Vec<DerefStep>,
    /// Number of dereferences between the source receiver and `receiver_ty`.
    pub receiver_derefs: usize,
    /// Whether an array receiver is viewed as a slice for this call.
    pub array_to_slice: bool,
    /// Argument types after the receiver.
    pub arg_tys: Vec<TyId>,
    /// The result type, or the unit type.
    pub ret_ty: TyId,
}

/// One call to a compiler-provided protocol method.
///
/// Protocol calls use the same static or symbolic dispatch recorded for any
/// other method call. Keeping the complete call here lets later phases lower
/// the operator without repeating trait lookup or inference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolCall {
    /// The resolved method, including its dispatch kind and signature.
    pub method: ResolvedMethod,
    /// The concrete instantiation, or `None` for a symbolic bound or dynamic
    /// dispatch.
    pub instance: Option<Instance>,
    /// The instantiation MIR lowering uses for this call.
    ///
    /// A concrete impl and a symbolic trait bound are both lowered as calls to
    /// a function, so both carry an instance for monomorphization. Dynamic
    /// dispatch has none because the vtable selects the implementation.
    pub lowering_instance: Option<Instance>,
}

/// One `==` or `!=` expression lowered through `PartialEq`.
///
/// The operator borrows both operands and calls the implementation, so the
/// record carries the complete call plus the one decision MIR cannot repeat:
/// whether the result still has to be negated because the implementation
/// inherits `ne` from the trait instead of writing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EqualityCall {
    /// The call to `eq` or `ne`, with both operands already adjusted to the
    /// shared references the methods take.
    pub call: ProtocolCall,
    /// Whether MIR must negate the call's result.
    pub negate: bool,
}

/// One call recorded for a `?` expression.
///
/// `branch` consumes the carrier and returns the control-flow value.
/// `from_residual` converts the failure payload into the destination carrier.
/// `instance` is `Some` for a concrete impl and `None` for a symbolic bound;
/// `symbolic` always names the trait reference the call was selected from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TryCall {
    /// The concrete impl function, or `None` for a symbolic bound call.
    pub instance: Option<DefId>,
    /// The trait reference that supplies the method.
    pub symbolic: Option<TraitRef>,
    /// The complete flattened generic arguments for the call.
    pub parameters: Vec<GenericArg>,
    /// The result type of the call.
    pub ret_ty: TyId,
}

/// The protocol selection for one `?` expression.
///
/// The record carries everything later phases need to lower propagation without
/// repeating trait lookup: both calls, all protocol types, and the
/// `ControlFlow` variants and fields that the lowering must project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TryExpression {
    /// The `Try::branch` call on the carrier.
    pub branch: TryCall,
    /// The `FromResidual::from_residual` call on the destination.
    pub from_residual: TryCall,
    /// The carrier type, before `branch` consumes it.
    pub carrier_ty: TyId,
    /// The successful payload type, which is the type of the `?` expression.
    pub output_ty: TyId,
    /// The failure payload type carried in `ControlFlow::Break`.
    pub residual_ty: TyId,
    /// The complete `ControlFlow<Residual, Output>` type.
    pub control_flow_ty: TyId,
    /// The zero-based `Break` variant index.
    pub break_variant: usize,
    /// The zero-based `Continue` variant index.
    pub continue_variant: usize,
    /// The zero-based residual field index inside `Break`.
    pub break_field: usize,
    /// The zero-based output field index inside `Continue`.
    pub continue_field: usize,
}

/// The protocol calls selected for one custom `for` source.
///
/// Built-in ranges, arrays, and slices leave no entry in [`TypeckResults`];
/// their loop form is already known from the source type. This record contains
/// everything MIR needs to build the protocol loop without repeating lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IterationProtocol {
    /// The type bound by the loop pattern.
    pub item_ty: TyId,
    /// The type stored in the iterator temporary.
    pub iterator_ty: TyId,
    /// The `IntoIterator::iter` call, or `None` for the direct-`Iterator` form.
    pub iter: Option<ProtocolCall>,
    /// The `Iterator::has_next` call.
    pub has_next: ProtocolCall,
    /// The `Iterator::next` call.
    pub next: ProtocolCall,
    /// Whether the source itself is the iterator.
    pub direct_iterator: bool,
}

/// The protocol selected for one index expression.
///
/// Built-in arrays and slices leave no entry in [`TypeckResults`]; their
/// resolved place already describes the access. Only custom implementations
/// are recorded, so their lower phases never repeat protocol lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexProtocol {
    /// Compiler-owned array or slice indexing.
    Builtin,
    /// A user implementation of `Index` or `IndexMut`.
    Custom {
        /// Whether the selected protocol is `IndexMut` rather than `Index`.
        mutable: bool,
        /// The element type produced by the selected implementation.
        element_ty: TyId,
        /// The protocol method call.
        call: ProtocolCall,
    },
}

/// A function signature as seen by callers.
///
/// Parameters whose declared type is unsized are normalized to the error type,
/// because such a declaration already produced `E3010`. The return type is the
/// unit type when the declaration omits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    /// Parameter types in source order.
    pub params: Vec<TyId>,
    /// The return type.
    pub ret: TyId,
    /// Whether calling the function requires an `unsafe` block.
    pub is_unsafe: bool,
    /// Every generic parameter visible in the signature, outermost first.
    pub generics: Vec<GenericParamDef>,
}

/// How an entry point's return value becomes the process exit status.
///
/// The compiler resolves this contract once, after declarations and body
/// checking and before MIR lowering, so code generation never solves a trait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryReturn {
    /// The entry returns `()`; the process exits with status `0`.
    Unit,
    /// The entry returns `i32`; the process exits with that value.
    I32,
    /// The entry returns a value converted by this `EntryReturn` instance.
    ///
    /// The instance names the concrete `into_exit_code` method collected by
    /// monomorphization.
    Convert(Instance),
}

/// Identifies an expression together with the body that owns it.
///
/// An expression id is an index into its own body's arena, so a table that
/// covers more than one body must carry the body as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ExprKey {
    body: BodyId,
    expr: HirExprId,
}

impl ExprKey {
    fn new(body: BodyId, expr: HirExprId) -> Self {
        Self { body, expr }
    }
}

/// Type information for one file.
///
/// Maps are keyed by the owning body and the HIR ID, so no lookup re-resolves a
/// name or re-reads the source, and two bodies that number their expressions
/// alike never collide. The callee of a direct call has no entry: it is
/// resolved to its function definition. A function item used as a value records
/// its complete instance as a function address, so MIR emits the address of
/// exactly that function.
#[derive(Clone, Debug)]
pub struct TypeckResults {
    expr_ty: FxHashMap<ExprKey, TyId>,
    local_ty: FxHashMap<DefId, TyId>,
    binding_modes: FxHashMap<DefId, BindingMode>,
    signatures: FxHashMap<DefId, Signature>,
    places: FxHashMap<ExprKey, ResolvedPlace>,
    deref_chains: FxHashMap<ExprKey, Vec<ProtocolCall>>,
    methods: FxHashMap<ExprKey, ResolvedMethod>,
    index_protocols: FxHashMap<ExprKey, IndexProtocol>,
    try_expressions: FxHashMap<ExprKey, TryExpression>,
    equalities: FxHashMap<ExprKey, EqualityCall>,
    iterations: FxHashMap<ExprKey, IterationProtocol>,
    instantiations: FxHashMap<ExprKey, Instance>,
    function_addresses: FxHashMap<ExprKey, Instance>,
    assoc_consts: FxHashMap<ExprKey, ConstRef>,
    coercions: FxHashMap<ExprKey, Coercion>,
    deref_coercions: FxHashMap<ExprKey, DerefCoercion>,
    casts: FxHashMap<ExprKey, CastKind>,
    offset_paths: FxHashMap<ExprKey, Vec<usize>>,
    /// The type of every node an invocation produced.
    ///
    /// A separate table, not another entry in `expr_ty`: that one records where a
    /// coercion settled a type, and consumers read its absence as "no coercion",
    /// so a produced node joining it would change their decisions. This table
    /// exists to be asked about: a call answers "what did I evaluate to" through
    /// the node its expansion became.
    produced_ty: FxHashMap<ExprKey, TyId>,
    closure_info: FxHashMap<DefId, ClosureInfo>,
    closure_adt_owner: FxHashMap<AdtId, DefId>,
    calls: FxHashMap<ExprKey, ResolvedCall>,
}

impl TypeckResults {
    /// Returns the type of `expr` in `body`, if it is a value expression.
    pub fn expr_ty(&self, body: &Body, expr: HirExprId) -> Option<TyId> {
        self.expr_ty.get(&ExprKey::new(body.id(), expr)).copied()
    }

    /// Returns the type checking recorded for a node a macro produced.
    ///
    /// The node carries the expansion's spans instead of the call's, so this is
    /// the only way to answer what the call evaluates to: the entry is written
    /// where the node was inferred, whatever the macro was and however deeply
    /// the expansion nested.
    pub fn produced_ty(&self, body: &Body, expr: HirExprId) -> Option<TyId> {
        self.produced_ty
            .get(&ExprKey::new(body.id(), expr))
            .copied()
    }

    /// Returns the type of a parameter or binding.
    pub fn local_ty(&self, local: DefId) -> Option<TyId> {
        self.local_ty.get(&local).copied()
    }

    /// Returns how a pattern binding receives its payload.
    ///
    /// `None` means the definition is not a pattern binding. A pattern binding
    /// without an entry is treated as by-value by its consumers.
    pub fn binding_mode(&self, binding: DefId) -> Option<BindingMode> {
        self.binding_modes.get(&binding).copied()
    }

    /// Returns the signature of a function.
    pub fn signature(&self, function: DefId) -> Option<&Signature> {
        self.signatures.get(&function)
    }

    /// Returns the resolved place denoted by `expr` in `body`, if it denotes
    /// storage.
    pub fn place(&self, body: &Body, expr: HirExprId) -> Option<&ResolvedPlace> {
        self.places.get(&ExprKey::new(body.id(), expr))
    }

    /// Returns the method resolved for a method-call expression.
    pub fn method(&self, body: &Body, expr: HirExprId) -> Option<&ResolvedMethod> {
        self.methods.get(&ExprKey::new(body.id(), expr))
    }

    /// Returns the protocol selected for an index expression.
    ///
    /// `None` means the expression uses built-in array or slice indexing.
    pub fn index_protocol(&self, body: &Body, expr: HirExprId) -> Option<&IndexProtocol> {
        self.index_protocols.get(&ExprKey::new(body.id(), expr))
    }

    /// Returns the ordered `Deref`/`DerefMut` calls recorded for `expr`.
    ///
    /// `None` means the expression does not use a custom dereference protocol.
    pub fn deref_chain(&self, body: &Body, expr: HirExprId) -> Option<&[ProtocolCall]> {
        self.deref_chains
            .get(&ExprKey::new(body.id(), expr))
            .map(Vec::as_slice)
    }

    /// Returns the protocol selected for a `?` expression.
    pub fn try_expression(&self, body: &Body, expr: HirExprId) -> Option<&TryExpression> {
        self.try_expressions.get(&ExprKey::new(body.id(), expr))
    }

    /// Returns the `PartialEq` call recorded for an equality operator.
    ///
    /// `None` means the operator compares the two operands structurally.
    pub fn equality(&self, body: &Body, expr: HirExprId) -> Option<&EqualityCall> {
        self.equalities.get(&ExprKey::new(body.id(), expr))
    }

    /// Returns the custom iteration protocol selected for a `for` source.
    ///
    /// `None` means the source uses a built-in range, array, or slice loop.
    pub fn iteration(&self, body: &Body, source: HirExprId) -> Option<&IterationProtocol> {
        self.iterations.get(&ExprKey::new(body.id(), source))
    }

    /// Returns the complete instantiation of a call, literal, or method call.
    pub fn instantiation(&self, body: &Body, expr: HirExprId) -> Option<Instance> {
        self.instantiations
            .get(&ExprKey::new(body.id(), expr))
            .copied()
    }

    /// Returns the function instance whose address `expr` produces.
    ///
    /// Only a cast of a function item to a raw C function pointer records an
    /// entry. The instance is fully instantiated, so code generation can emit a
    /// C-ABI trampoline for exactly that function.
    pub fn function_address(&self, body: &Body, expr: HirExprId) -> Option<Instance> {
        self.function_addresses
            .get(&ExprKey::new(body.id(), expr))
            .copied()
    }

    /// Returns the constant a path expression reads.
    ///
    /// The reference names the declaration or the implementation definition and
    /// the arguments that select it, so the value can be evaluated once those are
    /// known. `None` means the expression does not read a constant.
    pub fn assoc_const(&self, body: &Body, expr: HirExprId) -> Option<ConstRef> {
        self.assoc_consts
            .get(&ExprKey::new(body.id(), expr))
            .copied()
    }

    /// Returns the implicit conversion applied to `expr`, if any.
    pub fn coercion(&self, body: &Body, expr: HirExprId) -> Option<Coercion> {
        self.coercions.get(&ExprKey::new(body.id(), expr)).copied()
    }

    /// Returns the deref coercion applied to `expr`, if any.
    pub fn deref_coercion(&self, body: &Body, expr: HirExprId) -> Option<&DerefCoercion> {
        self.deref_coercions.get(&ExprKey::new(body.id(), expr))
    }

    /// Returns the conversion selected for a cast expression.
    pub fn cast_kind(&self, body: &Body, expr: HirExprId) -> Option<CastKind> {
        self.casts.get(&ExprKey::new(body.id(), expr)).copied()
    }

    /// Returns the resolved field path of an `offset_of` expression.
    ///
    /// The path contains declaration-order field indices. Layout is applied
    /// later, after monomorphization, so a generic query reports the offset of
    /// each concrete instantiation.
    pub fn offset_path(&self, body: &Body, expr: HirExprId) -> Option<&[usize]> {
        self.offset_paths
            .get(&ExprKey::new(body.id(), expr))
            .map(Vec::as_slice)
    }

    /// Returns the checked signature and environment of a closure.
    pub fn closure_info(&self, closure: DefId) -> Option<&ClosureInfo> {
        self.closure_info.get(&closure)
    }

    /// Returns the closure whose environment is the aggregate `adt`.
    pub fn closure_adt_owner(&self, adt: AdtId) -> Option<DefId> {
        self.closure_adt_owner.get(&adt).copied()
    }

    /// Returns the callable reached by a call expression, if it is not a
    /// direct function call.
    pub fn call(&self, body: &Body, expr: HirExprId) -> Option<ResolvedCall> {
        self.calls.get(&ExprKey::new(body.id(), expr)).copied()
    }

    /// Returns the number of expressions that received a type.
    pub fn typed_expr_count(&self) -> usize {
        self.expr_ty.len()
    }

    /// Returns every expression this table knows the type of, in body order.
    pub fn typed_exprs(&self) -> Vec<(BodyId, HirExprId)> {
        let mut typed: Vec<_> = self
            .expr_ty
            .keys()
            .map(|key| (key.body, key.expr))
            .collect();
        typed.sort_unstable_by_key(|(body, expr)| (body.index(), expr.index()));
        typed
    }

    /// Merges the body-local results of another check into this table.
    ///
    /// Declaration results (signatures, extern declarations, and bound
    /// validation) are computed once and shared by every body. A body check
    /// records only its own expressions, locals, places, and closure data, so
    /// merging two body results never overwrites a declaration.
    pub fn merge(&mut self, other: Self) {
        self.expr_ty.extend(other.expr_ty);
        self.local_ty.extend(other.local_ty);
        self.binding_modes.extend(other.binding_modes);
        self.signatures.extend(other.signatures);
        self.places.extend(other.places);
        self.deref_chains.extend(other.deref_chains);
        self.methods.extend(other.methods);
        self.index_protocols.extend(other.index_protocols);
        self.try_expressions.extend(other.try_expressions);
        self.equalities.extend(other.equalities);
        self.iterations.extend(other.iterations);
        self.instantiations.extend(other.instantiations);
        self.function_addresses.extend(other.function_addresses);
        self.assoc_consts.extend(other.assoc_consts);
        self.coercions.extend(other.coercions);
        self.deref_coercions.extend(other.deref_coercions);
        self.casts.extend(other.casts);
        self.offset_paths.extend(other.offset_paths);
        self.produced_ty.extend(other.produced_ty);
        self.closure_info.extend(other.closure_info);
        self.closure_adt_owner.extend(other.closure_adt_owner);
        self.calls.extend(other.calls);
    }

    /// Returns a stable fingerprint of every declaration signature.
    ///
    /// Bodies are deliberately excluded: their results are keyed independently,
    /// so changing one body must not invalidate another body's checked tree.
    pub fn declarations_fingerprint(&self) -> Fingerprint {
        let mut signatures: Vec<_> = self.signatures.iter().collect();
        signatures.sort_by_key(|(definition, _)| definition.index());
        let mut hasher = StableHasher::new();
        hasher.write_usize(signatures.len());
        for (definition, signature) in signatures {
            hasher.write_u32(definition.index());
            hasher.write_str(&format!("{signature:?}"));
        }
        hasher.finish()
    }

    pub(crate) fn new() -> Self {
        Self {
            expr_ty: FxHashMap::default(),
            local_ty: FxHashMap::default(),
            binding_modes: FxHashMap::default(),
            signatures: FxHashMap::default(),
            places: FxHashMap::default(),
            deref_chains: FxHashMap::default(),
            methods: FxHashMap::default(),
            index_protocols: FxHashMap::default(),
            try_expressions: FxHashMap::default(),
            equalities: FxHashMap::default(),
            iterations: FxHashMap::default(),
            instantiations: FxHashMap::default(),
            function_addresses: FxHashMap::default(),
            assoc_consts: FxHashMap::default(),
            coercions: FxHashMap::default(),
            deref_coercions: FxHashMap::default(),
            casts: FxHashMap::default(),
            offset_paths: FxHashMap::default(),
            produced_ty: FxHashMap::default(),
            closure_info: FxHashMap::default(),
            closure_adt_owner: FxHashMap::default(),
            calls: FxHashMap::default(),
        }
    }

    pub(crate) fn record_expr(&mut self, body: BodyId, expr: HirExprId, ty: TyId) {
        self.expr_ty.insert(ExprKey::new(body, expr), ty);
    }

    pub(crate) fn record_produced(&mut self, body: BodyId, expr: HirExprId, ty: TyId) {
        self.produced_ty.insert(ExprKey::new(body, expr), ty);
    }

    pub(crate) fn record_local(&mut self, local: DefId, ty: TyId) {
        self.local_ty.insert(local, ty);
    }

    pub(crate) fn record_binding_mode(&mut self, binding: DefId, mode: BindingMode) {
        self.binding_modes.insert(binding, mode);
    }

    pub(crate) fn record_place(&mut self, body: BodyId, expr: HirExprId, place: ResolvedPlace) {
        self.places.insert(ExprKey::new(body, expr), place);
    }

    pub(crate) fn record_deref_chain(
        &mut self,
        body: BodyId,
        expr: HirExprId,
        chain: Vec<ProtocolCall>,
    ) {
        self.deref_chains.insert(ExprKey::new(body, expr), chain);
    }

    pub(crate) fn insert_signature(&mut self, function: DefId, signature: Signature) {
        self.signatures.insert(function, signature);
    }

    pub(crate) fn record_method(&mut self, body: BodyId, expr: HirExprId, method: ResolvedMethod) {
        self.methods.insert(ExprKey::new(body, expr), method);
    }

    pub(crate) fn record_index_protocol(
        &mut self,
        body: BodyId,
        expr: HirExprId,
        protocol: IndexProtocol,
    ) {
        self.index_protocols
            .insert(ExprKey::new(body, expr), protocol);
    }

    pub(crate) fn record_equality(&mut self, body: BodyId, expr: HirExprId, call: EqualityCall) {
        self.equalities.insert(ExprKey::new(body, expr), call);
    }

    pub(crate) fn record_try_expression(
        &mut self,
        body: BodyId,
        expr: HirExprId,
        protocol: TryExpression,
    ) {
        self.try_expressions
            .insert(ExprKey::new(body, expr), protocol);
    }

    pub(crate) fn record_iteration(
        &mut self,
        body: BodyId,
        source: HirExprId,
        protocol: IterationProtocol,
    ) {
        self.iterations.insert(ExprKey::new(body, source), protocol);
    }

    pub(crate) fn record_instantiation(
        &mut self,
        body: BodyId,
        expr: HirExprId,
        instance: Instance,
    ) {
        self.instantiations
            .insert(ExprKey::new(body, expr), instance);
    }

    pub(crate) fn record_function_address(
        &mut self,
        body: BodyId,
        expr: HirExprId,
        instance: Instance,
    ) {
        self.function_addresses
            .insert(ExprKey::new(body, expr), instance);
    }

    pub(crate) fn record_assoc_const(
        &mut self,
        body: BodyId,
        expr: HirExprId,
        reference: ConstRef,
    ) {
        self.assoc_consts
            .insert(ExprKey::new(body, expr), reference);
    }

    pub(crate) fn record_coercion(&mut self, body: BodyId, expr: HirExprId, coercion: Coercion) {
        self.coercions.insert(ExprKey::new(body, expr), coercion);
    }

    pub(crate) fn record_deref_coercion(
        &mut self,
        body: BodyId,
        expr: HirExprId,
        coercion: DerefCoercion,
    ) {
        self.deref_coercions
            .insert(ExprKey::new(body, expr), coercion);
    }

    pub(crate) fn record_cast(&mut self, body: BodyId, expr: HirExprId, kind: CastKind) {
        self.casts.insert(ExprKey::new(body, expr), kind);
    }

    pub(crate) fn record_offset_path(&mut self, body: BodyId, expr: HirExprId, path: Vec<usize>) {
        self.offset_paths.insert(ExprKey::new(body, expr), path);
    }

    pub(crate) fn record_closure(&mut self, closure: DefId, adt: AdtId, info: ClosureInfo) {
        self.closure_adt_owner.insert(adt, closure);
        self.closure_info.insert(closure, info);
    }

    /// Returns the closure info of `closure`, mutably, for usage collection.
    pub(crate) fn closure_info_mut(&mut self, closure: DefId) -> Option<&mut ClosureInfo> {
        self.closure_info.get_mut(&closure)
    }

    pub(crate) fn record_call(&mut self, body: BodyId, expr: HirExprId, call: ResolvedCall) {
        self.calls.insert(ExprKey::new(body, expr), call);
    }
}
