//! Validation of collected instances.

use std::fmt;

use seal_const_eval::{AllocId, AllocSource, ConstProgram, ConstValue};
use seal_def::DefId;
use seal_hash::FxHashSet;
use seal_hir::Hir;
use seal_layout::VtableLayout;
use seal_mir::{
    AggregateKind, Body, CallTarget, Constant, IntrinsicReceiver, Operand, Rvalue, StatementKind,
    TerminatorKind, ValidationError,
};
use seal_span::Span;
use seal_ty::{Instance, PointerMetadata, TyCtxt, TyId, TyKind};

use crate::vtable::{VtableKey, key_of, key_of_unsize};
use crate::{MonoProgram, MonoVTable, VtableId};

/// A broken only-monomorphic invariant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MonoValidationError {
    /// The structural or generic MIR rules rejected the body.
    Body(ValidationError),
    /// A type still contains a declared parameter.
    TypeParameter {
        /// The instance whose body contains it.
        instance: Instance,
    },
    /// A type still contains an inference variable.
    InferenceVariable {
        /// The instance whose body contains it.
        instance: Instance,
    },
    /// A constant read still names an associated constant that no
    /// implementation was selected for.
    ProjectionConst {
        /// The instance whose body contains the read.
        instance: Instance,
        /// The declaration the read names.
        constant: DefId,
    },
    /// A type still contains an associated-type projection.
    ProjectionType {
        /// The instance whose body contains it.
        instance: Instance,
        /// The type that names the projection.
        ty: TyId,
    },
    /// A type still carries a region contract.
    RegionType {
        /// The instance whose body contains it.
        instance: Instance,
        /// The type that names the region.
        ty: TyId,
    },
    /// A value local has a type with no compile-time size.
    UnsizedValue {
        /// The instance whose body contains it.
        instance: Instance,
        /// The unsized local type.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A pointer's metadata still depends on a relaxed parameter.
    DependentPointer {
        /// The instance whose body contains it.
        instance: Instance,
        /// The pointer type.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A safe reference points at an opaque type or C function signature.
    OpaqueReference {
        /// The instance whose body contains it.
        instance: Instance,
        /// The safe reference type.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A raw view's concrete pointee has no reference representation.
    UnsupportedRawViewPointee {
        /// The instance whose body contains it.
        instance: Instance,
        /// The raw view result type.
        ty: TyId,
        /// The view's span.
        span: Span,
    },
    /// An owned view's concrete pointee has no reference representation.
    UnsupportedOwnedViewPointee {
        /// The instance whose body contains it.
        instance: Instance,
        /// The owned view result type.
        ty: TyId,
        /// The view's span.
        span: Span,
    },
    /// A call target still names a trait method.
    SymbolicCall {
        /// The instance whose body contains it.
        instance: Instance,
        /// The call's span.
        span: Span,
    },
    /// A call names an instance the collector did not produce.
    UnknownInstance {
        /// The missing callee.
        instance: Instance,
    },
    /// A coercion has no vtable in the collected program.
    MissingVtable {
        /// The instance containing the coercion.
        instance: Instance,
        /// The coercion's span.
        span: Span,
    },
    /// A drop site or a vtable needs glue the collector did not produce.
    MissingDropGlue {
        /// The type that needs a destructor.
        ty: TyId,
    },
    /// A coercion does not have a concrete trait-object key.
    MalformedTraitObject {
        /// The instance containing the coercion.
        instance: Instance,
        /// The coercion's span.
        span: Span,
    },
    /// An owning unsizing conversion has no valid structural plan.
    MalformedCoerceUnsized {
        /// The instance containing the conversion.
        instance: Instance,
        /// The conversion's span.
        span: Span,
    },
    /// A vtable's concrete type or trait argument still has a parameter.
    VtableParameter {
        /// The broken vtable.
        vtable: VtableId,
    },
    /// A vtable's concrete type or trait argument has an inference variable.
    VtableInferenceVariable {
        /// The broken vtable.
        vtable: VtableId,
    },
    /// A vtable's concrete type is unsized or is itself a trait object.
    VtableConcreteNotSized {
        /// The broken vtable.
        vtable: VtableId,
    },
    /// A vtable's trait reference does not name its concrete type as `Self`.
    VtableSelfMismatch {
        /// The broken vtable.
        vtable: VtableId,
    },
    /// A vtable's layout could not be rebuilt.
    VtableLayout {
        /// The broken vtable.
        vtable: VtableId,
    },
    /// A vtable has the wrong number of method entries.
    VtableEntryCount {
        /// The broken vtable.
        vtable: VtableId,
        /// The layout's method count.
        expected: usize,
        /// The collected entry count.
        found: usize,
    },
    /// A collected static has no evaluated data.
    MissingStatic {
        /// The static definition.
        def: DefId,
    },
    /// A collected const allocation does not exist in the evaluated program.
    MissingConstAllocation {
        /// The missing allocation.
        alloc: AllocId,
    },
    /// A constant trait object names a pair without a collected vtable.
    MissingConstVtable {
        /// The concrete type the trait object erases.
        concrete: seal_ty::TyId,
        /// The principal trait reference.
        trait_ref: seal_ty::TraitRef,
    },
}

impl fmt::Display for MonoValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Body(error) => write!(f, "the specialized body is invalid: {error}"),
            Self::TypeParameter { instance } => write!(
                f,
                "instance {instance:?} still contains a declared type parameter"
            ),
            Self::InferenceVariable { instance } => write!(
                f,
                "instance {instance:?} still contains an inference variable"
            ),
            Self::ProjectionType { instance, ty } => write!(
                f,
                "instance {instance:?} still contains the unresolved associated type {ty:?}"
            ),
            Self::RegionType { instance, ty } => write!(
                f,
                "instance {instance:?} still carries a region contract in {ty:?}"
            ),
            Self::ProjectionConst { instance, constant } => write!(
                f,
                "instance {instance:?} still reads the unresolved associated constant {constant:?}"
            ),
            Self::UnsizedValue { instance, ty, span } => write!(
                f,
                "instance {instance:?} stores the unsized type {ty:?} at {span:?}"
            ),
            Self::DependentPointer { instance, ty, span } => write!(
                f,
                "instance {instance:?} has the dependent pointer {ty:?} at {span:?}"
            ),
            Self::OpaqueReference { instance, ty, span } => write!(
                f,
                "instance {instance:?} has the safe reference {ty:?} to opaque storage at {span:?}"
            ),
            Self::UnsupportedRawViewPointee { instance, ty, span } => write!(
                f,
                "instance {instance:?} has the raw view {ty:?} with an unsupported concrete \
                 pointee at {span:?}"
            ),
            Self::UnsupportedOwnedViewPointee { instance, ty, span } => write!(
                f,
                "instance {instance:?} has the owned view {ty:?} with an unsupported concrete \
                 pointee at {span:?}"
            ),
            Self::SymbolicCall { instance, span } => write!(
                f,
                "instance {instance:?} still contains a symbolic trait call at {span:?}"
            ),
            Self::UnknownInstance { instance } => {
                write!(f, "instance {instance:?} was never collected")
            }
            Self::MissingVtable { instance, span } => write!(
                f,
                "instance {instance:?} coerces to a trait object without a vtable at {span:?}"
            ),
            Self::MissingDropGlue { ty } => {
                write!(f, "drop glue for {ty:?} was never collected")
            }
            Self::MalformedTraitObject { instance, span } => write!(
                f,
                "instance {instance:?} has a malformed trait-object coercion at {span:?}"
            ),
            Self::MalformedCoerceUnsized { instance, span } => write!(
                f,
                "instance {instance:?} has a malformed owning unsizing conversion at {span:?}"
            ),
            Self::VtableParameter { vtable } => {
                write!(f, "vtable {vtable:?} still contains a type parameter")
            }
            Self::VtableInferenceVariable { vtable } => {
                write!(f, "vtable {vtable:?} still contains an inference variable")
            }
            Self::VtableConcreteNotSized { vtable } => {
                write!(f, "vtable {vtable:?} has an unsized concrete type")
            }
            Self::VtableSelfMismatch { vtable } => write!(
                f,
                "vtable {vtable:?} keys its trait on a different self type"
            ),
            Self::VtableLayout { vtable } => {
                write!(f, "vtable {vtable:?} has a malformed layout")
            }
            Self::VtableEntryCount {
                vtable,
                expected,
                found,
            } => write!(
                f,
                "vtable {vtable:?} has {found} entries, but its layout needs {expected}"
            ),
            Self::MissingStatic { def } => {
                write!(f, "static {def:?} was collected without evaluated data")
            }
            Self::MissingConstAllocation { alloc } => {
                write!(
                    f,
                    "const allocation {alloc:?} was not produced by evaluation"
                )
            }
            Self::MissingConstVtable {
                concrete,
                trait_ref,
            } => write!(
                f,
                "constant trait object {concrete:?} / {trait_ref:?} has no collected vtable"
            ),
        }
    }
}

impl std::error::Error for MonoValidationError {}

/// A concrete instance whose types cannot be stored or addressed.
///
/// Collection and validation share this walk, but consume the result
/// differently: a defect that a source program can cause becomes a diagnostic
/// with the instance chain, while every other defect is an internal invariant
/// violation. Only the first kind is reachable from a program the checker
/// accepted, because substitution removes every parameter and stores only
/// sized values, except for the two cases that need the concrete argument: a
/// pointer whose metadata depended on a relaxed parameter, and a safe
/// reference to opaque storage named through a generic argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConcreteDefect {
    /// A value local has a type with no compile-time size.
    Unsized {
        /// The unsized local type.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A pointer's metadata still depends on a relaxed parameter.
    Dependent {
        /// The pointer type.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A safe reference points at an opaque type or C function signature.
    OpaqueReference {
        /// The safe reference type.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A type still contains a declared parameter.
    Parameter {
        /// The type that names the parameter.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A type still contains an inference variable.
    Inference {
        /// The type that names the inference variable.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A type still contains an associated-type projection.
    ///
    /// Every projection is resolved before a body reaches this phase: the
    /// checker normalizes signatures and records, and specialization normalizes
    /// after substitution. A surviving projection means no implementation or
    /// bound chose the type, and code generation would have to invent a layout.
    Projection {
        /// The type that names the projection.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
    /// A type still carries a region contract.
    ///
    /// Specialization erases every region, because a region names a set of
    /// loans and never a machine value. A surviving region means a phase forgot
    /// to erase at the boundary; code generation would otherwise distinguish two
    /// types that one layout must serve.
    Region {
        /// The type that names the region.
        ty: TyId,
        /// The local's declaration span.
        span: Span,
    },
}

impl ConcreteDefect {
    /// Maps this defect to the validation error for `instance`.
    pub(crate) fn into_validation(self, instance: Instance) -> MonoValidationError {
        match self {
            Self::Unsized { ty, span } => MonoValidationError::UnsizedValue { instance, ty, span },
            Self::Dependent { ty, span } => {
                MonoValidationError::DependentPointer { instance, ty, span }
            }
            Self::OpaqueReference { ty, span } => {
                MonoValidationError::OpaqueReference { instance, ty, span }
            }
            Self::Parameter { .. } => MonoValidationError::TypeParameter { instance },
            Self::Inference { .. } => MonoValidationError::InferenceVariable { instance },
            Self::Projection { ty, .. } => MonoValidationError::ProjectionType { instance, ty },
            Self::Region { ty, .. } => MonoValidationError::RegionType { instance, ty },
        }
    }
}

/// Checks every local of one specialized body.
///
/// A local is stored in a frame slot, so it must be sized. A pointer inside a
/// local must also have known metadata, and a safe reference may not point at
/// storage Seal cannot lay out: both questions are answered here, after
/// substitution, because the generic body can see neither.
pub(crate) fn check_concrete_body(hir: &Hir, body: &Body) -> Result<(), ConcreteDefect> {
    let tcx = hir.ty_ctxt();
    let mut visited = FxHashSet::default();
    for declaration in &body.locals {
        if !tcx.is_sized(declaration.ty) {
            return Err(ConcreteDefect::Unsized {
                ty: declaration.ty,
                span: declaration.span,
            });
        }
        check_concrete_type(tcx, declaration.ty, declaration.span, &mut visited)?;
    }
    Ok(())
}

/// Walks one type looking for dependent metadata, opaque pointees, and
/// parameters.
///
/// `visited` breaks the cycle a recursive declaration such as
/// `struct Node { next: *Node }` would otherwise create. Aggregate fields are
/// substituted here so a pointer inside `Holder<Handle>` is inspected as the
/// concrete `*Handle` the instance actually stores.
fn check_concrete_type(
    tcx: &TyCtxt,
    ty: TyId,
    span: Span,
    visited: &mut FxHashSet<TyId>,
) -> Result<(), ConcreteDefect> {
    if !visited.insert(ty) {
        return Ok(());
    }
    if !tcx.is_region_erased(ty) {
        return Err(ConcreteDefect::Region { ty, span });
    }
    match tcx.kind(ty) {
        TyKind::Param(_) => Err(ConcreteDefect::Parameter { ty, span }),
        TyKind::Infer(_) => Err(ConcreteDefect::Inference { ty, span }),
        // A projection the implementation already resolves is not a residue: the
        // definition is the type this instance stores, and an aggregate field can
        // name one. What cannot pass is a projection still waiting for an
        // argument, which is exactly what `concrete_definition` rejects.
        TyKind::Projection { .. } => match tcx.concrete_definition(ty) {
            Some(definition) => check_concrete_type(tcx, definition, span, visited),
            None => Err(ConcreteDefect::Projection { ty, span }),
        },
        TyKind::Ref { pointee, .. } => {
            check_pointee_metadata(tcx, ty, pointee, span)?;
            if matches!(tcx.kind(pointee), TyKind::Opaque { .. } | TyKind::FnSig(_)) {
                return Err(ConcreteDefect::OpaqueReference { ty, span });
            }
            check_concrete_type(tcx, pointee, span, visited)
        }
        TyKind::RawPtr { pointee, .. } => {
            check_pointee_metadata(tcx, ty, pointee, span)?;
            check_concrete_type(tcx, pointee, span, visited)
        }
        TyKind::Slice { element } => check_concrete_type(tcx, element, span, visited),
        TyKind::Array { element, length } => {
            check_concrete_type(tcx, element, span, visited)?;
            check_concrete_generic_arg(tcx, seal_ty::GenericArg::Const(length), span, visited)
        }
        TyKind::Tuple(tuple) => {
            for element in tcx.tuple_elements(tuple) {
                check_concrete_type(tcx, element, span, visited)?;
            }
            Ok(())
        }
        TyKind::Adt { adt, args, .. } => {
            for argument in tcx.substs_args(args) {
                check_concrete_generic_arg(tcx, argument, span, visited)?;
            }
            let definition = tcx.adt(adt);
            // This instance carries no contract, so neither does a field: the
            // declared field type names the declaration's regions, and a
            // monomorphic instance has none left to name.
            let field_ty = |ty| tcx.erase_regions(tcx.substitute(ty, args));
            for field in &definition.fields {
                check_concrete_type(tcx, field_ty(field.ty), span, visited)?;
            }
            for variant in &definition.variants {
                for field in &variant.fields {
                    check_concrete_type(tcx, field_ty(field.ty), span, visited)?;
                }
            }
            Ok(())
        }
        TyKind::Dyn { args, .. } => {
            for argument in tcx.substs_args(args) {
                check_concrete_generic_arg(tcx, argument, span, visited)?;
            }
            Ok(())
        }
        TyKind::FnPtr(_) => {
            let Some(definition) = tcx.fn_ptr_parts(ty) else {
                return Ok(());
            };
            for parameter in definition.params {
                check_concrete_type(tcx, parameter, span, visited)?;
            }
            check_concrete_type(tcx, definition.ret, span, visited)
        }
        TyKind::FnSig(id) => {
            let signature = tcx.fn_sig(id);
            for parameter in signature.params {
                check_concrete_type(tcx, parameter, span, visited)?;
            }
            check_concrete_type(tcx, signature.ret, span, visited)
        }
        _ => Ok(()),
    }
}

/// Rejects one generic argument that is not fully concrete.
fn check_concrete_generic_arg(
    tcx: &TyCtxt,
    argument: seal_ty::GenericArg,
    span: Span,
    visited: &mut FxHashSet<TyId>,
) -> Result<(), ConcreteDefect> {
    match argument {
        seal_ty::GenericArg::Type(ty) => check_concrete_type(tcx, ty, span, visited),
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Value { ty, .. }) => {
            check_concrete_type(tcx, ty, span, visited)
        }
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(param)) => {
            let data = tcx.const_param_data(param);
            Err(ConcreteDefect::Parameter { ty: data.ty, span })
        }
        seal_ty::GenericArg::Const(
            seal_ty::ConstArg::Infer(_) | seal_ty::ConstArg::Hole { .. },
        ) => Err(ConcreteDefect::Inference {
            ty: tcx.error_ty(),
            span,
        }),
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Unevaluated { .. }) => {
            Err(ConcreteDefect::Parameter {
                ty: tcx.error_ty(),
                span,
            })
        }
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Error) => Ok(()),
    }
}

/// Rejects a pointer whose metadata is still a relaxed parameter.
fn check_pointee_metadata(
    tcx: &TyCtxt,
    pointer: TyId,
    pointee: TyId,
    span: Span,
) -> Result<(), ConcreteDefect> {
    if let PointerMetadata::Dependent(_) = tcx.pointer_metadata(pointee) {
        return Err(ConcreteDefect::Dependent { ty: pointer, span });
    }
    Ok(())
}

impl crate::MonoMir {
    /// Checks this instance against the program that produced it.
    pub fn validate(&self, hir: &Hir, program: &MonoProgram) -> Result<(), MonoValidationError> {
        let instance = self.instance;
        self.body
            .validate_with(hir)
            .map_err(MonoValidationError::Body)?;
        let body = &self.body;
        check_concrete_body(hir, body).map_err(|defect| defect.into_validation(instance))?;
        let tcx = hir.ty_ctxt();
        for declaration in &body.locals {
            check_type(tcx, instance, declaration.ty)?;
        }
        for block in &body.blocks {
            for statement in &block.statements {
                match &statement.kind {
                    StatementKind::Assign { rvalue, .. } => {
                        check_rvalue(hir, tcx, instance, body, program, statement.span, rvalue)?;
                    }
                    StatementKind::Drop { place, .. } => {
                        check_drop_site(hir, body, program, place)?;
                    }
                    StatementKind::Forget { .. } => {
                        // Forgetting has no glue to look up; the place and the
                        // local types were validated with the body.
                    }
                    StatementKind::DropInPlace { pointer, ty } => {
                        check_operand(hir, instance, pointer)?;
                        check_type(tcx, instance, *ty)?;
                        if tcx.needs_drop(*ty) && program.drop_glue_id_for(tcx, *ty).is_none() {
                            return Err(MonoValidationError::MissingDropGlue { ty: *ty });
                        }
                    }
                    StatementKind::DropRemaining { place, from } => {
                        check_drop_site(hir, body, program, place)?;
                        check_operand(hir, instance, from)?;
                    }
                }
            }
            match &block.terminator.kind {
                TerminatorKind::SwitchInt { discriminant, .. } => {
                    check_operand(hir, instance, discriminant)?;
                }
                TerminatorKind::PanicValue { message } => {
                    check_operand(hir, instance, message)?;
                }
                TerminatorKind::IndexOutOfBounds { length } => {
                    check_operand(hir, instance, length)?;
                }
                TerminatorKind::Exit { code } => check_operand(hir, instance, code)?,
                TerminatorKind::Goto(_)
                | TerminatorKind::Return
                | TerminatorKind::Panic { .. }
                | TerminatorKind::Unreachable => {}
            }
        }
        Ok(())
    }
}

/// Requires a collected glue for a drop site whose type needs one.
///
/// A drop of a trivially disposable type has nothing to call and needs no
/// glue. Skipping those is what lets a specialized body keep the drop site of a
/// generic parameter that resolved to such a type.
fn check_drop_site(
    hir: &Hir,
    body: &seal_mir::Body,
    program: &MonoProgram,
    place: &seal_mir::Place,
) -> Result<(), MonoValidationError> {
    let ty = seal_mir::place_ty(hir, body, place);
    if hir.ty_ctxt().needs_drop(ty) && program.drop_glue_id_for(hir.ty_ctxt(), ty).is_none() {
        return Err(MonoValidationError::MissingDropGlue { ty });
    }
    Ok(())
}

fn check_rvalue(
    hir: &Hir,
    tcx: &seal_ty::TyCtxt,
    instance: Instance,
    body: &Body,
    program: &MonoProgram,
    span: Span,
    rvalue: &Rvalue,
) -> Result<(), MonoValidationError> {
    match rvalue {
        Rvalue::Use(operand) => check_operand(hir, instance, operand),
        Rvalue::HostCall { args, .. } => {
            for arg in args {
                check_operand(hir, instance, arg)?;
            }
            Ok(())
        }
        Rvalue::Cast {
            operand, from, to, ..
        } => {
            check_operand(hir, instance, operand)?;
            check_type(tcx, instance, *from)?;
            check_type(tcx, instance, *to)
        }
        Rvalue::MakeTraitObject {
            source,
            source_ty,
            target_ty,
        } => {
            check_operand(hir, instance, source)?;
            check_type(tcx, instance, *source_ty)?;
            check_type(tcx, instance, *target_ty)?;
            let key = key_of(tcx, *source_ty, *target_ty)
                .ok_or(MonoValidationError::MalformedTraitObject { instance, span })?;
            if program.vtable_id(key).is_none() {
                return Err(MonoValidationError::MissingVtable { instance, span });
            }
            Ok(())
        }
        Rvalue::MakeUnsized {
            source,
            source_ty,
            target_ty,
        } => {
            check_operand(hir, instance, source)?;
            check_type(tcx, instance, *source_ty)?;
            check_type(tcx, instance, *target_ty)?;
            if let Some(key) = key_of_unsize(tcx, *source_ty, *target_ty)
                && program.vtable_id(key).is_none()
            {
                return Err(MonoValidationError::MissingVtable { instance, span });
            }
            Ok(())
        }
        Rvalue::CoerceUnsized {
            source,
            source_ty,
            target_ty,
        } => {
            check_operand(hir, instance, source)?;
            check_type(tcx, instance, *source_ty)?;
            check_type(tcx, instance, *target_ty)?;
            let plan = tcx
                .coerce_unsized_plan(*source_ty, *target_ty)
                .map_err(|_| MonoValidationError::MalformedCoerceUnsized { instance, span })?;
            if let seal_ty::UnsizeTerminal::ConcreteToDyn {
                concrete,
                trait_ref,
            } = plan.terminal
            {
                let key = VtableKey {
                    concrete,
                    trait_ref,
                };
                if program.vtable_id(key).is_none() {
                    return Err(MonoValidationError::MissingVtable { instance, span });
                }
            }
            Ok(())
        }
        Rvalue::DynamicCall {
            object_trait_ref,
            receiver,
            args,
            arg_tys,
            ret_ty,
            ..
        } => {
            check_type(tcx, instance, object_trait_ref.self_ty)?;
            for argument in tcx.substs_args(object_trait_ref.args) {
                check_generic_arg(tcx, instance, argument)?;
            }
            check_operand(hir, instance, receiver)?;
            for argument in args {
                check_operand(hir, instance, argument)?;
            }
            for ty in arg_tys {
                check_type(tcx, instance, *ty)?;
            }
            check_type(tcx, instance, *ret_ty)
        }
        Rvalue::Ref { .. } | Rvalue::Discriminant(_) => Ok(()),
        Rvalue::OwnedView { source, ty, .. } => {
            check_operand(hir, instance, source)?;
            check_type(tcx, instance, *ty)?;
            let Some((_, pointee)) = tcx.ref_parts(*ty) else {
                return Err(MonoValidationError::UnsupportedOwnedViewPointee {
                    instance,
                    ty: *ty,
                    span,
                });
            };
            if matches!(tcx.kind(pointee), TyKind::Opaque { .. } | TyKind::FnSig(_)) {
                return Err(MonoValidationError::OpaqueReference {
                    instance,
                    ty: *ty,
                    span,
                });
            }
            if !tcx.reference_pointee_supported(pointee) {
                return Err(MonoValidationError::UnsupportedOwnedViewPointee {
                    instance,
                    ty: *ty,
                    span,
                });
            }
            Ok(())
        }
        Rvalue::RawView {
            source, place, ty, ..
        } => {
            check_operand(hir, instance, source)?;
            if let Some(source_place) = source.place() {
                let source_ty = seal_mir::place_ty(hir, body, &source_place);
                check_type(tcx, instance, source_ty)?;
            }
            let place_ty = seal_mir::place_ty(hir, body, place);
            check_type(tcx, instance, place_ty)?;
            check_type(tcx, instance, *ty)?;
            if let Some((_, pointee)) = tcx.ref_parts(*ty) {
                if matches!(tcx.kind(pointee), TyKind::Opaque { .. } | TyKind::FnSig(_)) {
                    return Err(MonoValidationError::OpaqueReference {
                        instance,
                        ty: *ty,
                        span,
                    });
                }
                if !tcx.reference_pointee_supported(pointee) {
                    return Err(MonoValidationError::UnsupportedRawViewPointee {
                        instance,
                        ty: *ty,
                        span,
                    });
                }
            }
            Ok(())
        }
        Rvalue::SliceRef { start, end, ty, .. } | Rvalue::StrView { start, end, ty, .. } => {
            check_type(tcx, instance, *ty)?;
            for operand in start.iter().chain(end.iter()) {
                check_operand(hir, instance, operand)?;
            }
            Ok(())
        }
        Rvalue::Len { slice } => check_operand(hir, instance, slice),
        Rvalue::CallerLocation { result_ty, .. } | Rvalue::ModulePath { result_ty, .. } => {
            check_type(tcx, instance, *result_ty)
        }
        Rvalue::TypeInfo {
            ty, arg, result_ty, ..
        } => {
            check_type(tcx, instance, *ty)?;
            check_type(tcx, instance, *result_ty)?;
            if let Some(arg) = arg {
                check_operand(hir, instance, arg)?;
            }
            Ok(())
        }
        Rvalue::Binary { lhs, rhs, .. } => {
            check_operand(hir, instance, lhs)?;
            check_operand(hir, instance, rhs)
        }
        Rvalue::Unary { operand, .. } => check_operand(hir, instance, operand),
        Rvalue::Intrinsic { receiver, args, .. } => {
            if let IntrinsicReceiver::Value(operand) = receiver {
                check_operand(hir, instance, operand)?;
            }
            for argument in args {
                check_operand(hir, instance, argument)?;
            }
            Ok(())
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            check_operand(hir, instance, callee)?;
            for argument in args {
                check_operand(hir, instance, argument)?;
            }
            Ok(())
        }
        Rvalue::Call { target, args, .. } => {
            match *target {
                CallTarget::Direct {
                    instance: callee, ..
                } => {
                    if program.id_of(callee).is_none() {
                        return Err(MonoValidationError::UnknownInstance { instance: callee });
                    }
                    for argument in tcx.substs_args(callee.args) {
                        check_generic_arg(tcx, instance, argument)?;
                    }
                }
                CallTarget::TraitMethod { .. } | CallTarget::FnTrait { .. } => {
                    return Err(MonoValidationError::SymbolicCall { instance, span });
                }
                CallTarget::Extern { .. } => {}
                CallTarget::FnPtr { ty, .. } => {
                    check_type(tcx, instance, ty)?;
                }
                CallTarget::Closure { instance: closure } => {
                    if program.id_of(closure).is_none() {
                        return Err(MonoValidationError::UnknownInstance { instance: closure });
                    }
                    for argument in tcx.substs_args(closure.args) {
                        check_generic_arg(tcx, instance, argument)?;
                    }
                }
            }
            for argument in args {
                check_operand(hir, instance, argument)?;
            }
            Ok(())
        }
        Rvalue::Aggregate { kind, fields } => {
            let arguments = match *kind {
                AggregateKind::Struct { args, .. }
                | AggregateKind::Variant { args, .. }
                | AggregateKind::Union { args, .. } => args,
            };
            for argument in tcx.substs_args(arguments) {
                check_generic_arg(tcx, instance, argument)?;
            }
            for (_, operand) in fields {
                check_operand(hir, instance, operand)?;
            }
            Ok(())
        }
        Rvalue::Tuple { elements, ty } | Rvalue::Array { elements, ty } => {
            check_type(tcx, instance, *ty)?;
            for element in elements {
                check_operand(hir, instance, element)?;
            }
            Ok(())
        }
        Rvalue::Repeat { value, ty, .. } => {
            check_type(tcx, instance, *ty)?;
            check_operand(hir, instance, value)
        }
    }
}

fn check_operand(
    hir: &Hir,
    instance: Instance,
    operand: &Operand,
) -> Result<(), MonoValidationError> {
    let tcx = hir.ty_ctxt();
    // A constant read must name the initializer that produced its value. A
    // projection that survived substitution means no implementation was
    // selected, and the value has no definition to evaluate or emit.
    if let Operand::Const(reference) = operand {
        if hir.const_instance(*reference).is_none() {
            let constant = match reference {
                seal_ty::ConstRef::Def { def, .. } => *def,
                seal_ty::ConstRef::Projection { constant, .. } => *constant,
            };
            return Err(MonoValidationError::ProjectionConst { instance, constant });
        }
        if let seal_ty::ConstRef::Def { substs, .. } = reference {
            for argument in tcx.substs_args(*substs) {
                check_generic_arg(tcx, instance, argument)?;
            }
        }
        return Ok(());
    }
    let Operand::Constant(constant) = operand else {
        return Ok(());
    };
    match constant {
        Constant::Int { ty, .. }
        | Constant::Float { ty, .. }
        | Constant::Str { ty, .. }
        | Constant::CStr { ty, .. } => check_type(tcx, instance, *ty),
        Constant::FunctionAddr {
            instance: function,
            ty,
        }
        | Constant::ClosureFnPtr {
            instance: function,
            ty,
        } => {
            check_type(tcx, instance, *ty)?;
            for argument in tcx.substs_args(function.args) {
                check_generic_arg(tcx, instance, argument)?;
            }
            Ok(())
        }
        Constant::Bool(_) | Constant::Char(_) | Constant::Unit => Ok(()),
        Constant::ConstParam { .. } => Err(MonoValidationError::TypeParameter { instance }),
        Constant::ConstArg(argument) => match argument {
            seal_ty::ConstArg::Value { ty, .. } => check_type(tcx, instance, *ty),
            seal_ty::ConstArg::Infer(_) | seal_ty::ConstArg::Hole { .. } => {
                Err(MonoValidationError::InferenceVariable { instance })
            }
            seal_ty::ConstArg::Unevaluated { .. } | seal_ty::ConstArg::Param(_) => {
                Err(MonoValidationError::TypeParameter { instance })
            }
            seal_ty::ConstArg::Error => Ok(()),
        },
    }
}

/// Checks one collected vtable and its method instances.
pub(crate) fn validate_vtable(
    hir: &Hir,
    program: &MonoProgram,
    id: VtableId,
    table: &MonoVTable,
) -> Result<(), MonoValidationError> {
    let tcx = hir.ty_ctxt();
    check_vtable_type(tcx, id, table.key.concrete)?;
    if matches!(tcx.kind(table.key.concrete), TyKind::Dyn { .. })
        || !tcx.is_sized(table.key.concrete)
    {
        return Err(MonoValidationError::VtableConcreteNotSized { vtable: id });
    }
    if table.key.trait_ref.self_ty != table.key.concrete {
        return Err(MonoValidationError::VtableSelfMismatch { vtable: id });
    }
    if program.drop_glue_id(table.key.concrete).is_none() {
        return Err(MonoValidationError::MissingDropGlue {
            ty: table.key.concrete,
        });
    }
    for argument in tcx.substs_args(table.key.trait_ref.args) {
        check_vtable_generic_arg(tcx, id, argument)?;
    }
    let layout = VtableLayout::new(tcx, table.key.trait_ref)
        .map_err(|_| MonoValidationError::VtableLayout { vtable: id })?;
    let expected = layout.method_count();
    if table.entries.len() != expected {
        return Err(MonoValidationError::VtableEntryCount {
            vtable: id,
            expected,
            found: table.entries.len(),
        });
    }
    for entry in &table.entries {
        if program.id_of(*entry).is_none() {
            return Err(MonoValidationError::UnknownInstance { instance: *entry });
        }
    }
    Ok(())
}

/// Rejects a vtable generic argument that is not fully concrete.
fn check_vtable_generic_arg(
    tcx: &TyCtxt,
    vtable: VtableId,
    argument: seal_ty::GenericArg,
) -> Result<(), MonoValidationError> {
    match argument {
        seal_ty::GenericArg::Type(ty) => check_vtable_type(tcx, vtable, ty),
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Value { ty, .. }) => {
            check_vtable_type(tcx, vtable, ty)
        }
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(_)) => {
            Err(MonoValidationError::VtableParameter { vtable })
        }
        seal_ty::GenericArg::Const(
            seal_ty::ConstArg::Infer(_) | seal_ty::ConstArg::Hole { .. },
        ) => Err(MonoValidationError::VtableInferenceVariable { vtable }),
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Unevaluated { .. }) => {
            Err(MonoValidationError::VtableParameter { vtable })
        }
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Error) => Ok(()),
    }
}

/// Rejects a vtable type that is not fully concrete.
fn check_vtable_type(tcx: &TyCtxt, vtable: VtableId, ty: TyId) -> Result<(), MonoValidationError> {
    match tcx.kind(ty) {
        TyKind::Param(_) => Err(MonoValidationError::VtableParameter { vtable }),
        TyKind::Infer(_) => Err(MonoValidationError::VtableInferenceVariable { vtable }),
        TyKind::Ref { pointee, .. } => check_vtable_type(tcx, vtable, pointee),
        TyKind::Slice { element } => check_vtable_type(tcx, vtable, element),
        TyKind::Array { element, length } => {
            check_vtable_type(tcx, vtable, element)?;
            check_vtable_generic_arg(tcx, vtable, seal_ty::GenericArg::Const(length))
        }
        TyKind::Tuple(tuple) => {
            for element in tcx.tuple_elements(tuple) {
                check_vtable_type(tcx, vtable, element)?;
            }
            Ok(())
        }
        TyKind::Adt { args, .. } => {
            for argument in tcx.substs_args(args) {
                check_vtable_generic_arg(tcx, vtable, argument)?;
            }
            Ok(())
        }
        TyKind::Dyn { args, .. } => {
            for argument in tcx.substs_args(args) {
                check_vtable_generic_arg(tcx, vtable, argument)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Checks that global items match the evaluated constants.
pub(crate) fn validate_globals(
    program: &MonoProgram,
    constants: &ConstProgram,
) -> Result<(), MonoValidationError> {
    for def in program.statics() {
        let data = constants
            .static_data(*def)
            .ok_or(MonoValidationError::MissingStatic { def: *def })?;
        check_allocation_reference(program, constants, data.alloc)?;
        let allocation = &constants.allocations()[data.alloc];
        check_const_value(program, constants, &allocation.value)?;
    }
    for id in program.const_allocations() {
        if !allocation_exists(constants, *id) {
            return Err(MonoValidationError::MissingConstAllocation { alloc: *id });
        }
        let allocation = &constants.allocations()[*id];
        check_const_value(program, constants, &allocation.value)?;
    }
    for instance in program.instances() {
        check_body_globals(program, constants, &instance.body)?;
    }
    Ok(())
}

fn check_body_globals(
    program: &MonoProgram,
    constants: &ConstProgram,
    body: &seal_mir::Body,
) -> Result<(), MonoValidationError> {
    for block in body.blocks.iter() {
        for statement in &block.statements {
            match &statement.kind {
                StatementKind::Assign { place, rvalue } => {
                    check_place_global(program, constants, place)?;
                    check_rvalue_globals(program, constants, rvalue)?;
                }
                StatementKind::Drop { place, .. } | StatementKind::Forget { place } => {
                    check_place_global(program, constants, place)?;
                }
                StatementKind::DropInPlace { pointer, .. } => {
                    check_operand_global(program, constants, pointer)?;
                }
                StatementKind::DropRemaining { place, from } => {
                    check_place_global(program, constants, place)?;
                    check_operand_global(program, constants, from)?;
                }
            }
        }
        match &block.terminator.kind {
            TerminatorKind::SwitchInt { discriminant, .. } => {
                check_operand_global(program, constants, discriminant)?;
            }
            TerminatorKind::PanicValue { message } => {
                check_operand_global(program, constants, message)?;
            }
            TerminatorKind::IndexOutOfBounds { length } => {
                check_operand_global(program, constants, length)?;
            }
            TerminatorKind::Exit { code } => check_operand_global(program, constants, code)?,
            TerminatorKind::Goto(_)
            | TerminatorKind::Return
            | TerminatorKind::Panic { .. }
            | TerminatorKind::Unreachable => {}
        }
    }
    Ok(())
}

fn check_rvalue_globals(
    program: &MonoProgram,
    constants: &ConstProgram,
    rvalue: &Rvalue,
) -> Result<(), MonoValidationError> {
    match rvalue {
        Rvalue::Use(operand) | Rvalue::Cast { operand, .. } => {
            check_operand_global(program, constants, operand)
        }
        Rvalue::MakeTraitObject { source, .. }
        | Rvalue::MakeUnsized { source, .. }
        | Rvalue::CoerceUnsized { source, .. } => check_operand_global(program, constants, source),
        Rvalue::Ref { place, .. } => check_place_global(program, constants, place),
        Rvalue::OwnedView { owner, source, .. } => {
            check_place_global(program, constants, owner)?;
            check_operand_global(program, constants, source)
        }
        Rvalue::RawView { source, place, .. } => {
            check_operand_global(program, constants, source)?;
            check_place_global(program, constants, place)
        }
        Rvalue::SliceRef {
            base, start, end, ..
        }
        | Rvalue::StrView {
            base, start, end, ..
        } => {
            check_place_global(program, constants, base)?;
            for operand in start.iter().chain(end.iter()) {
                check_operand_global(program, constants, operand)?;
            }
            Ok(())
        }
        Rvalue::Discriminant(place) => check_place_global(program, constants, place),
        Rvalue::Len { slice } => check_operand_global(program, constants, slice),
        Rvalue::CallerLocation { .. } | Rvalue::ModulePath { .. } => Ok(()),
        Rvalue::TypeInfo { arg, .. } => {
            if let Some(arg) = arg {
                check_operand_global(program, constants, arg)?;
            }
            Ok(())
        }
        Rvalue::Binary { lhs, rhs, .. } => {
            check_operand_global(program, constants, lhs)?;
            check_operand_global(program, constants, rhs)
        }
        Rvalue::Unary { operand, .. } => check_operand_global(program, constants, operand),
        Rvalue::Intrinsic { receiver, args, .. } => {
            match receiver {
                IntrinsicReceiver::Place(place) => {
                    check_place_global(program, constants, place)?;
                }
                IntrinsicReceiver::Value(operand) => {
                    check_operand_global(program, constants, operand)?;
                }
            }
            for arg in args {
                check_operand_global(program, constants, arg)?;
            }
            Ok(())
        }
        Rvalue::DynamicCall { receiver, args, .. } => {
            check_operand_global(program, constants, receiver)?;
            for arg in args {
                check_operand_global(program, constants, arg)?;
            }
            Ok(())
        }
        Rvalue::Call { args, .. } | Rvalue::HostCall { args, .. } => {
            for arg in args {
                check_operand_global(program, constants, arg)?;
            }
            Ok(())
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            check_operand_global(program, constants, callee)?;
            for arg in args {
                check_operand_global(program, constants, arg)?;
            }
            Ok(())
        }
        Rvalue::Aggregate { fields, .. } => {
            for (_, operand) in fields {
                check_operand_global(program, constants, operand)?;
            }
            Ok(())
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for operand in elements {
                check_operand_global(program, constants, operand)?;
            }
            Ok(())
        }
        Rvalue::Repeat { value, .. } => check_operand_global(program, constants, value),
    }
}

fn check_operand_global(
    program: &MonoProgram,
    constants: &ConstProgram,
    operand: &Operand,
) -> Result<(), MonoValidationError> {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => {
            check_place_global(program, constants, place)
        }
        Operand::Const(seal_ty::ConstRef::Def { def, substs }) => {
            match constants.const_value(Instance::new(*def, *substs)) {
                Some(value) => check_const_value(program, constants, value),
                None => Ok(()),
            }
        }
        // A read that still names a declaration is reported by the pass that
        // resolves associated-constant instances, which owns its span.
        Operand::Const(seal_ty::ConstRef::Projection { .. }) => Ok(()),
        Operand::Constant(_) => Ok(()),
    }
}

fn check_place_global(
    program: &MonoProgram,
    constants: &ConstProgram,
    place: &seal_mir::Place,
) -> Result<(), MonoValidationError> {
    match place.root {
        seal_mir::PlaceRoot::Local(_) => Ok(()),
        seal_mir::PlaceRoot::Static(def) => {
            if program.statics().contains(&def) || program.extern_statics().contains(&def) {
                Ok(())
            } else {
                Err(MonoValidationError::MissingStatic { def })
            }
        }
        seal_mir::PlaceRoot::Const(def) => {
            if let Some(id) = constants.const_allocation(def) {
                check_allocation_reference(program, constants, id)
            } else if let Some(value) = constants.value(def) {
                check_const_value(program, constants, value)
            } else {
                Ok(())
            }
        }
    }
}

fn allocation_exists(constants: &ConstProgram, id: AllocId) -> bool {
    (id.index() as usize) < constants.allocations().len()
}

fn check_allocation_reference(
    program: &MonoProgram,
    constants: &ConstProgram,
    id: AllocId,
) -> Result<(), MonoValidationError> {
    if !allocation_exists(constants, id) {
        return Err(MonoValidationError::MissingConstAllocation { alloc: id });
    }
    match constants.allocations()[id].source {
        AllocSource::Static(def) if !program.statics().contains(&def) => {
            Err(MonoValidationError::MissingStatic { def })
        }
        AllocSource::Static(_) => Ok(()),
        AllocSource::Const(_) | AllocSource::Promoted { .. } | AllocSource::ConstFnLocal { .. } => {
            if program.const_allocations().contains(&id) {
                Ok(())
            } else {
                Err(MonoValidationError::MissingConstAllocation { alloc: id })
            }
        }
    }
}

fn check_const_value(
    program: &MonoProgram,
    constants: &ConstProgram,
    value: &ConstValue,
) -> Result<(), MonoValidationError> {
    match value {
        ConstValue::Ref { target, .. }
        | ConstValue::Slice { target, .. }
        | ConstValue::RawPtr { target, .. }
        | ConstValue::RawSlice { target, .. } => {
            check_allocation_reference(program, constants, *target)
        }
        ConstValue::Dyn {
            data,
            concrete,
            trait_ref,
            ..
        }
        | ConstValue::RawDyn {
            data,
            concrete,
            trait_ref,
            ..
        } => {
            check_allocation_reference(program, constants, *data)?;
            let key = VtableKey {
                concrete: *concrete,
                trait_ref: *trait_ref,
            };
            if program.vtable_id(key).is_some() {
                Ok(())
            } else {
                Err(MonoValidationError::MissingConstVtable {
                    concrete: *concrete,
                    trait_ref: *trait_ref,
                })
            }
        }
        ConstValue::Tuple(elements) | ConstValue::Array(elements) => {
            for element in elements {
                check_const_value(program, constants, element)?;
            }
            Ok(())
        }
        ConstValue::Struct { fields, .. } | ConstValue::Variant { fields, .. } => {
            for (_, field) in fields {
                check_const_value(program, constants, field)?;
            }
            Ok(())
        }
        ConstValue::Union { value, .. } => check_const_value(program, constants, value),
        ConstValue::Int { .. }
        | ConstValue::Float { .. }
        | ConstValue::Bool(_)
        | ConstValue::Char(_)
        | ConstValue::Unit
        | ConstValue::Str { .. }
        | ConstValue::RawStr { .. }
        | ConstValue::RawStrData { .. } => Ok(()),
    }
}

/// Rejects one generic argument that is not fully concrete.
fn check_generic_arg(
    tcx: &seal_ty::TyCtxt,
    instance: Instance,
    argument: seal_ty::GenericArg,
) -> Result<(), MonoValidationError> {
    match argument {
        seal_ty::GenericArg::Type(ty) => check_type(tcx, instance, ty),
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Value { ty, .. }) => {
            check_type(tcx, instance, ty)
        }
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Param(_)) => {
            Err(MonoValidationError::TypeParameter { instance })
        }
        seal_ty::GenericArg::Const(
            seal_ty::ConstArg::Infer(_) | seal_ty::ConstArg::Hole { .. },
        ) => Err(MonoValidationError::InferenceVariable { instance }),
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Unevaluated { .. }) => {
            Err(MonoValidationError::TypeParameter { instance })
        }
        seal_ty::GenericArg::Const(seal_ty::ConstArg::Error) => Ok(()),
    }
}

/// Rejects a type that is not fully concrete.
fn check_type(
    tcx: &seal_ty::TyCtxt,
    instance: Instance,
    ty: TyId,
) -> Result<(), MonoValidationError> {
    match tcx.kind(ty) {
        TyKind::Param(_) => Err(MonoValidationError::TypeParameter { instance }),
        TyKind::Infer(_) => Err(MonoValidationError::InferenceVariable { instance }),
        TyKind::Projection { .. } => match tcx.concrete_definition(ty) {
            Some(definition) => check_type(tcx, instance, definition),
            None => Err(MonoValidationError::ProjectionType { instance, ty }),
        },
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
            check_type(tcx, instance, pointee)
        }
        TyKind::Slice { element } => check_type(tcx, instance, element),
        TyKind::Array { element, length } => {
            check_type(tcx, instance, element)?;
            check_generic_arg(tcx, instance, seal_ty::GenericArg::Const(length))
        }
        TyKind::FnPtr(_) => {
            let Some(definition) = tcx.fn_ptr_parts(ty) else {
                return Ok(());
            };
            for parameter in definition.params {
                check_type(tcx, instance, parameter)?;
            }
            check_type(tcx, instance, definition.ret)
        }
        TyKind::FnSig(id) => {
            let signature = tcx.fn_sig(id);
            for parameter in signature.params {
                check_type(tcx, instance, parameter)?;
            }
            check_type(tcx, instance, signature.ret)
        }
        TyKind::Tuple(tuple) => {
            for element in tcx.tuple_elements(tuple) {
                check_type(tcx, instance, element)?;
            }
            Ok(())
        }
        TyKind::Adt { args, .. } | TyKind::Dyn { args, .. } => {
            for argument in tcx.substs_args(args) {
                check_generic_arg(tcx, instance, argument)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}
