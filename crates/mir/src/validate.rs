//! Structural validation for MIR.

use std::fmt;

use seal_def::{DefId, DefKind};
use seal_hir::Hir;
use seal_layout::VtableLayout;
use seal_methods::ReceiverMode;
use seal_ty::{CastKind, RawPtrKind, RefKind, TraitRef, TyId, TyKind, UintTy};

use crate::body::{Body, BodyKind, GuardRegion, LocalKind};
use crate::id::{BasicBlockId, LocalId};
use crate::operand::Operand;
use crate::place::{Place, PlaceRoot};
use crate::rvalue::{CallTarget, IntrinsicReceiver, Rvalue, StrViewKind, TypeInfoKind};
use crate::statement::{DropKind, StatementKind};
use crate::terminator::TerminatorKind;

/// A broken MIR invariant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationError {
    /// The body has no basic blocks.
    NoBlocks,
    /// The entry block is not in the body.
    EntryOutOfRange {
        /// The recorded entry.
        entry: BasicBlockId,
        /// The number of blocks.
        blocks: usize,
    },
    /// The body has no locals at all.
    MissingReturnLocal,
    /// Local zero is not the return place.
    ReturnLocalHasWrongKind {
        /// The kind found at local zero.
        kind: LocalKind,
    },
    /// The argument count does not leave room for the return local.
    ArgCountOutOfRange {
        /// The recorded argument count.
        arg_count: usize,
        /// The number of locals.
        locals: usize,
    },
    /// A parameter local has the wrong kind.
    ArgLocalHasWrongKind {
        /// The local.
        local: LocalId,
        /// The kind found.
        kind: LocalKind,
    },
    /// An argument-kind local sits outside the argument range.
    UnexpectedArg {
        /// The local.
        local: LocalId,
    },
    /// A constant or static body declares parameters.
    ValueBodyHasArguments {
        /// The recorded argument count.
        arg_count: usize,
    },
    /// A constant or static body is marked as a `const func`.
    ConstFlagOnValueBody,
    /// A body that is not a macro body calls a host operation.
    ///
    /// Host operations exist only while a macro executes, so a call anywhere else
    /// would have no kernel to dispatch it and no capability to check.
    HostCallOutsideMacro {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A drop statement names a global.
    ///
    /// Only frame storage can be dropped: a `static` lives for the whole
    /// program and a constant is not storage at all.
    DropOfGlobal {
        /// The block containing the drop.
        block: BasicBlockId,
        /// The static or constant the drop names.
        def: DefId,
    },
    /// A statement drops the remaining elements of something that is not an
    /// array.
    DropRemainingOnNonArray {
        /// The block containing the statement.
        block: BasicBlockId,
    },
    /// A place root names a definition of the wrong kind.
    PlaceRootKindMismatch {
        /// The block containing the place.
        block: BasicBlockId,
        /// The root definition.
        def: DefId,
    },
    /// A place names a local that is not in the body.
    PlaceOutOfRange {
        /// The block containing the place.
        block: BasicBlockId,
        /// The invalid local.
        local: LocalId,
    },
    /// A control-flow edge names a block that is not in the body.
    BlockTargetOutOfRange {
        /// The block containing the edge.
        block: BasicBlockId,
        /// The invalid target.
        target: BasicBlockId,
    },
    /// A call's argument spans do not match its operands.
    CallSpansMismatch {
        /// The number of operands.
        args: usize,
        /// The number of recorded spans.
        spans: usize,
    },
    /// A local still has an inference-variable type.
    InferredType {
        /// The local with the unresolved type.
        local: LocalId,
    },
    /// A literal still has an inference-variable type.
    InferredConstant {
        /// The block containing the literal.
        block: BasicBlockId,
    },
    /// A call passes a different number of arguments than the target expects.
    CallArityMismatch {
        /// The operands supplied.
        args: usize,
        /// The parameters the target declares.
        parameters: usize,
    },
    /// A symbolic call carries the wrong number of type arguments.
    ///
    /// A trait method instance must be flattened as
    /// `[Self, trait args, method args]`, because monomorphization uses exactly
    /// that order to select the implementing function.
    CallInstanceArityMismatch {
        /// The referenced function or method.
        def: DefId,
        /// The number of generic parameters the declaration takes.
        expected: usize,
        /// The number of type arguments recorded on the instance.
        found: usize,
    },
    /// An aggregate literal supplies the wrong number of type arguments.
    AggregateArgsMismatch {
        /// The aggregate definition.
        adt: DefId,
        /// The number of parameters the declaration takes.
        expected: u32,
        /// The number of type arguments recorded on the literal.
        found: usize,
    },
    /// A union aggregate does not initialize exactly one field.
    UnionAggregateFieldCount {
        /// The block holding the aggregate.
        block: BasicBlockId,
        /// The number of fields recorded on the aggregate.
        found: usize,
    },
    /// A union aggregate names a field the union does not declare.
    UnionAggregateFieldMissing {
        /// The block holding the aggregate.
        block: BasicBlockId,
        /// The field recorded on the aggregate.
        field: DefId,
    },
    /// A union aggregate's kind names a non-union definition.
    UnionAggregateNotUnion {
        /// The block holding the aggregate.
        block: BasicBlockId,
        /// The definition recorded on the aggregate.
        adt: DefId,
    },
    /// A union aggregate's field list disagrees with its kind.
    UnionAggregateFieldMismatch {
        /// The block holding the aggregate.
        block: BasicBlockId,
    },
    /// A known method receives a type parameter by value.
    ///
    /// Such a receiver only exists behind a bound: the implementation is
    /// unknown until monomorphization, so the call must stay symbolic.
    ParamReceiverOnDirectCall {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A trait-object conversion does not start from a thin pointer.
    TraitObjectSourceNotThin {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// A trait-object conversion does not produce a trait-object pointer.
    TraitObjectTargetNotObject {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// A trait-object conversion changes sharedness of the pointer.
    TraitObjectKindMismatch {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// A custom DST conversion does not start from a thin pointer.
    UnsizedSourceNotThin {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// A custom DST conversion does not produce a custom DST pointer.
    UnsizedTargetNotDst {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// A custom DST conversion has no structural unsizing plan.
    UnsizedPlanMissing {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// An owning unsizing conversion has an unsized source wrapper.
    CoerceUnsizedSourceNotSized {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// An owning unsizing conversion has an unsized target wrapper.
    CoerceUnsizedTargetNotSized {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// An owning unsizing conversion has no structural wrapper plan.
    CoerceUnsizedPlanMissing {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// An owning unsizing conversion writes a different destination type.
    CoerceUnsizedDestinationTypeMismatch {
        /// The block containing the conversion.
        block: BasicBlockId,
    },
    /// An operand's type differs from the type recorded on its rvalue.
    RvalueOperandTypeMismatch {
        /// The block containing the rvalue.
        block: BasicBlockId,
    },
    /// A string view reads a pointer of the wrong type or sharedness.
    StrViewBaseTypeMismatch {
        /// The block containing the view.
        block: BasicBlockId,
        /// The view being built.
        kind: StrViewKind,
    },
    /// A string view produces a pointer of the wrong type or sharedness.
    StrViewTargetTypeMismatch {
        /// The block containing the view.
        block: BasicBlockId,
        /// The view being built.
        kind: StrViewKind,
    },
    /// A string view records bounds that do not belong to it.
    StrViewRangeMismatch {
        /// The block containing the view.
        block: BasicBlockId,
        /// The view being built.
        kind: StrViewKind,
    },
    /// An owned view borrows a place reached through a raw pointer.
    OwnedViewRawDerefOwner {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// An owned view names a constant as its owner.
    OwnedViewConstOwner {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// An owned view source is not a raw pointer.
    OwnedViewSourceNotRaw {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// An owned view result is not a reference.
    OwnedViewTargetNotReference {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// An owned view records a reference kind that disagrees with its source.
    OwnedViewKindMismatch {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// An owned view changes the pointee type or uses an unsupported pointee.
    OwnedViewPointeeMismatch {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// A raw view's loan place is not a raw dereference.
    RawViewPlaceNotRawDeref {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// A raw view source is not a raw pointer or has no place.
    RawViewSourceNotRaw {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// A raw view source place does not match the recorded loan place.
    RawViewSourcePlaceMismatch {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// A raw view result is not a reference.
    RawViewTargetNotReference {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// A raw view records a reference kind that disagrees with its source.
    RawViewKindMismatch {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// A raw view changes the pointee type.
    RawViewPointeeMismatch {
        /// The block containing the view.
        block: BasicBlockId,
    },
    /// A cast operand's type differs from its recorded source type.
    CastOperandTypeMismatch {
        /// The block containing the cast.
        block: BasicBlockId,
    },
    /// A cast destination does not have the recorded target type.
    CastDestinationTypeMismatch {
        /// The block containing the cast.
        block: BasicBlockId,
    },
    /// A cast records a kind that does not match its source and target types.
    CastKindMismatch {
        /// The block containing the cast.
        block: BasicBlockId,
    },
    /// A cast endpoint is not a concrete numeric type.
    CastTypeNotConcrete {
        /// The block containing the cast.
        block: BasicBlockId,
    },
    /// A dynamic call receiver is not a trait-object pointer.
    DynamicReceiverNotObject {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A dynamic call receiver names a different principal trait.
    DynamicReceiverTraitMismatch {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A dynamic call names a method or slot missing from its vtable.
    DynamicSlotMismatch {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A dynamic call records a different number of argument types than values.
    DynamicArityMismatch {
        /// The number of arguments, excluding the receiver.
        args: usize,
        /// The number of recorded argument types.
        arg_tys: usize,
    },
    /// A dynamic call does not match the trait method's signature.
    DynamicSignatureMismatch {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// An indirect call's callee is not a read-only raw C function pointer.
    IndirectCalleeNotFunctionPointer {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A function pointer call target does not name a Seal function pointer.
    FnPtrTargetNotFunctionPointer {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A function pointer call target still contains an inference variable.
    FnPtrTargetHasInference {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A function pointer call records a receiver this phase cannot lower.
    FnPtrReceiverUnsupported {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// The first argument of a function pointer call is not the pointer value.
    FnPtrCalleeTypeMismatch {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A move reads an unsized place by value.
    MoveFromUnsizedPlace {
        /// The block containing the move.
        block: BasicBlockId,
    },
    /// A drop-in-place statement's operand is not the expected `*mut T`.
    DropInPlaceTypeMismatch {
        /// The block containing the statement.
        block: BasicBlockId,
    },
    /// A drop-in-place statement names a pointee with no runtime layout.
    DropInPlacePointeeInvalid {
        /// The block containing the statement.
        block: BasicBlockId,
    },
    /// A trait-object rvalue keeps an inference-variable type.
    InferredRvalueType {
        /// The block containing the rvalue.
        block: BasicBlockId,
    },
    /// A closure body has no environment local.
    ClosureWithoutEnvironment,
    /// A closure environment has the wrong shape for its aggregate.
    ClosureEnvironmentMismatch {
        /// The environment local.
        local: LocalId,
    },
    /// A closure body selects a field that is not one of its captures.
    CaptureFieldMismatch {
        /// The block containing the place.
        block: BasicBlockId,
        /// The selected field.
        field: DefId,
    },
    /// A closure call does not name a closure body.
    ClosureTargetInvalid {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A symbolic function-trait call keeps an inference variable.
    FnTraitHasInference {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A symbolic function-trait call has the wrong arity or self type.
    FnTraitTargetMismatch {
        /// The block containing the call.
        block: BasicBlockId,
    },
    /// A closure function-pointer constant names an invalid closure or type.
    ClosureFnPtrMismatch {
        /// The block containing the constant.
        block: BasicBlockId,
    },
    /// A guard region names a block outside the body.
    GuardRegionBlockOutOfRange {
        /// The region index.
        region: usize,
        /// The invalid block.
        block: BasicBlockId,
    },
    /// A guard region's entry and exit blocks are not distinct.
    GuardRegionEntryConflict {
        /// The region index.
        region: usize,
    },
    /// A guard region lists a binding local outside the body.
    GuardRegionBindingOutOfRange {
        /// The region index.
        region: usize,
        /// The invalid local.
        local: LocalId,
    },
    /// A guard region's binding and source lists have different lengths.
    GuardRegionBindingMismatch {
        /// The region index.
        region: usize,
        /// The number of binding locals.
        bindings: usize,
        /// The number of source places.
        sources: usize,
    },
    /// A guard region's source and exclusive-reference lists have different lengths.
    GuardRegionSourceModeMismatch {
        /// The region index.
        region: usize,
        /// The number of source places.
        sources: usize,
        /// The number of exclusive-reference entries.
        modes: usize,
    },
    /// Guard evaluation touches a binding local before the success block.
    GuardBindingUsedBeforeSuccess {
        /// The region index.
        region: usize,
        /// The block containing the use.
        block: BasicBlockId,
        /// The binding local used before assignment.
        binding: LocalId,
    },
    /// The success block does not assign every binding local of a guard region.
    GuardBindingMissingOnSuccess {
        /// The region index.
        region: usize,
        /// The success block.
        success: BasicBlockId,
        /// The binding local left unassigned.
        binding: LocalId,
    },
    /// Guard evaluation moves or drops a source place.
    GuardSourceMoved {
        /// The region index.
        region: usize,
        /// The block performing the move.
        block: BasicBlockId,
    },
    /// Guard evaluation writes to a source place.
    GuardSourceWritten {
        /// The region index.
        region: usize,
        /// The block performing the write.
        block: BasicBlockId,
    },
    /// Guard evaluation borrows a source place exclusively.
    GuardSourceBorrowedExclusively {
        /// The region index.
        region: usize,
        /// The block performing the borrow.
        block: BasicBlockId,
    },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoBlocks => f.write_str("MIR body has no basic blocks"),
            Self::EntryOutOfRange { entry, blocks } => {
                write!(
                    f,
                    "entry block {entry:?} is out of range for {blocks} blocks"
                )
            }
            Self::MissingReturnLocal => f.write_str("MIR body has no return local"),
            Self::ReturnLocalHasWrongKind { kind } => {
                write!(f, "local zero has kind {kind:?}, expected the return place")
            }
            Self::ArgCountOutOfRange { arg_count, locals } => write!(
                f,
                "body declares {arg_count} arguments but has only {locals} locals"
            ),
            Self::ArgLocalHasWrongKind { local, kind } => {
                write!(f, "local {local:?} is an argument but has kind {kind:?}")
            }
            Self::UnexpectedArg { local } => {
                write!(
                    f,
                    "local {local:?} has argument kind outside the argument range"
                )
            }
            Self::PlaceOutOfRange { block, local } => {
                write!(f, "block {block:?} refers to missing local {local:?}")
            }
            Self::ValueBodyHasArguments { arg_count } => write!(
                f,
                "a constant or static body declares {arg_count} argument(s)"
            ),
            Self::ConstFlagOnValueBody => {
                f.write_str("a constant or static body is marked as a const function")
            }
            Self::HostCallOutsideMacro { block } => write!(
                f,
                "block {} calls a host operation from a body that is not a macro",
                block.index()
            ),
            Self::DropOfGlobal { block, def } => write!(
                f,
                "a drop statement in block {} names global {def:?}",
                block.index()
            ),
            Self::DropRemainingOnNonArray { block } => write!(
                f,
                "a drop-remaining statement in block {} names a non-array place",
                block.index()
            ),
            Self::PlaceRootKindMismatch { block, def } => write!(
                f,
                "block {block:?} roots a place at {def:?}, which has the wrong kind"
            ),
            Self::BlockTargetOutOfRange { block, target } => {
                write!(f, "block {block:?} jumps to missing block {target:?}")
            }
            Self::CallSpansMismatch { args, spans } => write!(
                f,
                "call has {args} argument(s) but {spans} argument span(s)"
            ),
            Self::InferredType { local } => {
                write!(f, "local {local:?} still has an inference-variable type")
            }
            Self::InferredConstant { block } => write!(
                f,
                "block {block:?} holds a literal with an inference-variable type"
            ),
            Self::CallArityMismatch { args, parameters } => write!(
                f,
                "call passes {args} argument(s) but the target takes {parameters}"
            ),
            Self::CallInstanceArityMismatch {
                def,
                expected,
                found,
            } => write!(
                f,
                "call instance for {def:?} has {found} type argument(s) but the declaration takes {expected}"
            ),
            Self::AggregateArgsMismatch {
                adt,
                expected,
                found,
            } => write!(
                f,
                "aggregate {adt:?} takes {expected} type argument(s) but {found} were recorded"
            ),
            Self::UnionAggregateFieldCount { block, found } => write!(
                f,
                "block {block:?} builds a union with {found} field(s), but exactly one is active"
            ),
            Self::UnionAggregateFieldMissing { block, field } => write!(
                f,
                "block {block:?} builds a union with field {field:?}, which the union does not declare"
            ),
            Self::UnionAggregateNotUnion { block, adt } => write!(
                f,
                "block {block:?} builds a union aggregate for the non-union definition {adt:?}"
            ),
            Self::UnionAggregateFieldMismatch { block } => write!(
                f,
                "block {block:?} builds a union whose field list disagrees with its aggregate kind"
            ),
            Self::ParamReceiverOnDirectCall { block } => write!(
                f,
                "block {block:?} passes a type parameter by value to a known callee"
            ),
            Self::TraitObjectSourceNotThin { block } => write!(
                f,
                "block {block:?} builds a trait object from a non-thin pointer"
            ),
            Self::TraitObjectTargetNotObject { block } => write!(
                f,
                "block {block:?} coerces to a type that is not a trait-object pointer"
            ),
            Self::TraitObjectKindMismatch { block } => write!(
                f,
                "block {block:?} changes pointer sharedness in a trait-object conversion"
            ),
            Self::UnsizedSourceNotThin { block } => write!(
                f,
                "block {block:?} unsizes a pointer whose pointee is not sized"
            ),
            Self::UnsizedTargetNotDst { block } => write!(
                f,
                "block {block:?} unsizes to a pointee that is not a custom DST"
            ),
            Self::UnsizedPlanMissing { block } => write!(
                f,
                "block {block:?} has no structural plan for its unsizing conversion"
            ),
            Self::CoerceUnsizedSourceNotSized { block } => write!(
                f,
                "block {block:?} starts an owning unsizing conversion from an unsized wrapper"
            ),
            Self::CoerceUnsizedTargetNotSized { block } => {
                write!(f, "block {block:?} produces an unsized owning wrapper")
            }
            Self::CoerceUnsizedPlanMissing { block } => write!(
                f,
                "block {block:?} has no structural plan for its owning unsizing conversion"
            ),
            Self::CoerceUnsizedDestinationTypeMismatch { block } => write!(
                f,
                "block {block:?} writes an owning unsizing conversion to the wrong type"
            ),
            Self::RvalueOperandTypeMismatch { block } => write!(
                f,
                "block {block:?} uses an operand whose type differs from the recorded rvalue type"
            ),
            Self::StrViewBaseTypeMismatch { block, kind } => write!(
                f,
                "block {block:?} builds `{}` from a pointer with the wrong type or sharedness",
                kind.as_str()
            ),
            Self::StrViewTargetTypeMismatch { block, kind } => write!(
                f,
                "block {block:?} builds `{}` with a result type it does not produce",
                kind.as_str()
            ),
            Self::StrViewRangeMismatch { block, kind } => write!(
                f,
                "block {block:?} records invalid bounds for `{}`",
                kind.as_str()
            ),
            Self::OwnedViewRawDerefOwner { block } => write!(
                f,
                "block {block:?} creates an owned view whose owner is reached through a raw pointer"
            ),
            Self::OwnedViewConstOwner { block } => write!(
                f,
                "block {block:?} creates an owned view with a constant owner"
            ),
            Self::OwnedViewSourceNotRaw { block } => write!(
                f,
                "block {block:?} creates an owned view from a non-raw source"
            ),
            Self::OwnedViewTargetNotReference { block } => write!(
                f,
                "block {block:?} creates an owned view with a non-reference target"
            ),
            Self::OwnedViewKindMismatch { block } => write!(
                f,
                "block {block:?} creates an owned view with a reference kind that disagrees with its source"
            ),
            Self::OwnedViewPointeeMismatch { block } => write!(
                f,
                "block {block:?} creates an owned view that changes its pointee or uses an unsupported pointee"
            ),
            Self::RawViewPlaceNotRawDeref { block } => write!(
                f,
                "block {block:?} creates a raw view whose loan place is not a raw dereference"
            ),
            Self::RawViewSourceNotRaw { block } => write!(
                f,
                "block {block:?} creates a raw view from a non-raw source or a source with no place"
            ),
            Self::RawViewSourcePlaceMismatch { block } => write!(
                f,
                "block {block:?} creates a raw view whose source place does not match its loan place"
            ),
            Self::RawViewTargetNotReference { block } => write!(
                f,
                "block {block:?} creates a raw view with a non-reference target"
            ),
            Self::RawViewKindMismatch { block } => write!(
                f,
                "block {block:?} creates a raw view with a reference kind that disagrees with its source"
            ),
            Self::RawViewPointeeMismatch { block } => write!(
                f,
                "block {block:?} creates a raw view that changes its pointee"
            ),
            Self::CastOperandTypeMismatch { block } => write!(
                f,
                "block {block:?} casts an operand whose type differs from the recorded source type"
            ),
            Self::CastDestinationTypeMismatch { block } => write!(
                f,
                "block {block:?} casts into a destination with a different type"
            ),
            Self::CastKindMismatch { block } => write!(
                f,
                "block {block:?} records a cast kind that does not match its endpoint types"
            ),
            Self::CastTypeNotConcrete { block } => write!(
                f,
                "block {block:?} casts a type that is not concrete and numeric"
            ),
            Self::DynamicReceiverNotObject { block } => write!(
                f,
                "block {block:?} dispatches on a receiver that is not a trait-object pointer"
            ),
            Self::DynamicReceiverTraitMismatch { block } => write!(
                f,
                "block {block:?} dispatches through a different principal trait"
            ),
            Self::DynamicSlotMismatch { block } => write!(
                f,
                "block {block:?} names a method or slot missing from the vtable"
            ),
            Self::DynamicArityMismatch { args, arg_tys } => write!(
                f,
                "dynamic call has {args} argument(s) but {arg_tys} argument type(s)"
            ),
            Self::DynamicSignatureMismatch { block } => write!(
                f,
                "block {block:?} has a dynamic call that does not match the trait method"
            ),
            Self::IndirectCalleeNotFunctionPointer { block } => write!(
                f,
                "block {block:?} calls through a value that is not a C function pointer"
            ),
            Self::FnPtrTargetNotFunctionPointer { block } => write!(
                f,
                "block {block:?} calls through a target that is not a Seal function pointer"
            ),
            Self::FnPtrTargetHasInference { block } => write!(
                f,
                "block {block:?} calls through a function pointer with an inference-variable type"
            ),
            Self::FnPtrReceiverUnsupported { block } => write!(
                f,
                "block {block:?} records a function pointer receiver that this phase cannot lower"
            ),
            Self::FnPtrCalleeTypeMismatch { block } => write!(
                f,
                "block {block:?} passes a callee whose type differs from the function pointer target"
            ),
            Self::MoveFromUnsizedPlace { block } => {
                write!(f, "block {block:?} moves out of an unsized place")
            }
            Self::DropInPlaceTypeMismatch { block } => write!(
                f,
                "block {block:?} drops in place through a pointer with the wrong type"
            ),
            Self::DropInPlacePointeeInvalid { block } => write!(
                f,
                "block {block:?} drops in place a pointee with no runtime layout"
            ),
            Self::InferredRvalueType { block } => write!(
                f,
                "block {block:?} holds a trait-object rvalue with an inference-variable type"
            ),
            Self::ClosureWithoutEnvironment => {
                f.write_str("a closure body has no environment local")
            }
            Self::ClosureEnvironmentMismatch { local } => {
                write!(f, "local {local:?} is not a valid closure environment")
            }
            Self::CaptureFieldMismatch { block, field } => write!(
                f,
                "block {block:?} selects {field:?}, which is not a capture of this closure"
            ),
            Self::ClosureTargetInvalid { block } => {
                write!(f, "block {block:?} calls an invalid closure target")
            }
            Self::FnTraitHasInference { block } => {
                write!(
                    f,
                    "block {block:?} keeps an inference variable in a function-trait call"
                )
            }
            Self::FnTraitTargetMismatch { block } => {
                write!(f, "block {block:?} has a malformed function-trait call")
            }
            Self::ClosureFnPtrMismatch { block } => {
                write!(
                    f,
                    "block {block:?} has a malformed closure function pointer"
                )
            }
            Self::GuardRegionBlockOutOfRange { region, block } => {
                write!(f, "guard region {region} names missing block {block:?}")
            }
            Self::GuardRegionEntryConflict { region } => write!(
                f,
                "guard region {region} shares its entry block with an exit block"
            ),
            Self::GuardRegionBindingOutOfRange { region, local } => write!(
                f,
                "guard region {region} names missing binding local {local:?}"
            ),
            Self::GuardRegionBindingMismatch {
                region,
                bindings,
                sources,
            } => write!(
                f,
                "guard region {region} lists {bindings} binding(s) but {sources} source place(s)"
            ),
            Self::GuardRegionSourceModeMismatch {
                region,
                sources,
                modes,
            } => write!(
                f,
                "guard region {region} lists {sources} source place(s) but {modes} exclusive-reference mode(s)"
            ),
            Self::GuardBindingUsedBeforeSuccess {
                region,
                block,
                binding,
            } => write!(
                f,
                "guard region {region} uses binding {binding:?} before success in block {block:?}"
            ),
            Self::GuardBindingMissingOnSuccess {
                region,
                success,
                binding,
            } => write!(
                f,
                "guard region {region} leaves binding {binding:?} unassigned in success block {success:?}"
            ),
            Self::GuardSourceMoved { region, block } => write!(
                f,
                "guard region {region} moves a source place in block {block:?}"
            ),
            Self::GuardSourceWritten { region, block } => write!(
                f,
                "guard region {region} writes a source place in block {block:?}"
            ),
            Self::GuardSourceBorrowedExclusively { region, block } => write!(
                f,
                "guard region {region} borrows a source place exclusively in block {block:?}"
            ),
        }
    }
}

impl std::error::Error for ValidationError {}

/// Checks one body.
///
/// The structural invariants always apply. When `hir` is provided, the type
/// invariants apply too: no local may keep an inference variable, a call must
/// match its target's parameter count, an aggregate must carry the declared
/// number of type arguments, and a by-value type-parameter receiver may only
/// reach a symbolic trait call.
pub(crate) fn validate_body(body: &Body, hir: Option<&Hir>) -> Result<(), ValidationError> {
    if body.blocks.is_empty() {
        return Err(ValidationError::NoBlocks);
    }
    if body.entry.index() as usize >= body.blocks.len() {
        return Err(ValidationError::EntryOutOfRange {
            entry: body.entry,
            blocks: body.blocks.len(),
        });
    }
    if body.locals.is_empty() {
        return Err(ValidationError::MissingReturnLocal);
    }
    if body.arg_count >= body.locals.len() {
        return Err(ValidationError::ArgCountOutOfRange {
            arg_count: body.arg_count,
            locals: body.locals.len(),
        });
    }
    if body.kind == BodyKind::Closure && body.arg_count == 0 {
        return Err(ValidationError::ClosureWithoutEnvironment);
    }
    if matches!(body.kind, BodyKind::Const | BodyKind::Static { .. }) && body.arg_count != 0 {
        return Err(ValidationError::ValueBodyHasArguments {
            arg_count: body.arg_count,
        });
    }
    if body.kind != BodyKind::Function && body.is_const {
        return Err(ValidationError::ConstFlagOnValueBody);
    }
    if body.kind == BodyKind::Closure
        && let Some(hir) = hir
    {
        let environment = LocalId::from_u32(1).expect("one is a valid local index");
        let Some(declaration) = body.locals.get(environment) else {
            return Err(ValidationError::ClosureWithoutEnvironment);
        };
        let Some(adt) = closure_environment_adt(hir, declaration.ty) else {
            return Err(ValidationError::ClosureEnvironmentMismatch { local: environment });
        };
        if hir.closure_for_adt(adt) != Some(body.owner) {
            return Err(ValidationError::ClosureEnvironmentMismatch { local: environment });
        }
    }

    for (local, declaration) in body.locals.iter_enumerated() {
        let index = local.index() as usize;
        let kind = declaration.kind;
        if index == 0 {
            if kind != LocalKind::Return {
                return Err(ValidationError::ReturnLocalHasWrongKind { kind });
            }
        } else if index <= body.arg_count {
            if kind != LocalKind::Arg {
                return Err(ValidationError::ArgLocalHasWrongKind { local, kind });
            }
        } else if kind == LocalKind::Arg {
            return Err(ValidationError::UnexpectedArg { local });
        }
        if let Some(hir) = hir
            && contains_infer(hir, declaration.ty)
        {
            return Err(ValidationError::InferredType { local });
        }
    }

    for (block, data) in body.blocks.iter_enumerated() {
        for statement in &data.statements {
            match &statement.kind {
                StatementKind::Assign { place, rvalue } => {
                    check_place(hir, body, block, place.clone())?;
                    check_rvalue(body, block, place, rvalue, hir)?;
                }
                StatementKind::Drop { place, .. } => check_drop(hir, body, block, place)?,
                StatementKind::Forget { place } => {
                    check_forget(hir, body, block, place)?;
                }
                StatementKind::DropInPlace { pointer, ty } => {
                    check_operand(body, block, pointer, hir)?;
                    if let Some(hir) = hir {
                        let expected = hir.ty_ctxt().ref_ty_with(RefKind::Exclusive, *ty);
                        if operand_ty(hir, body, pointer).is_some_and(|found| found != expected) {
                            return Err(ValidationError::DropInPlaceTypeMismatch { block });
                        }
                        if !hir.ty_ctxt().reference_pointee_supported(*ty) {
                            return Err(ValidationError::DropInPlacePointeeInvalid { block });
                        }
                    }
                }
                StatementKind::DropRemaining { place, from } => {
                    check_place(hir, body, block, place.clone())?;
                    check_droppable_root(block, place)?;
                    if let Some(hir) = hir {
                        let ty = place_ty(hir, body, place);
                        if !matches!(hir.ty_ctxt().kind(ty), TyKind::Array { .. }) {
                            return Err(ValidationError::DropRemainingOnNonArray { block });
                        }
                    }
                    check_operand(body, block, from, hir)?;
                }
            }
        }
        match &data.terminator.kind {
            TerminatorKind::Goto(target) => check_target(body, block, *target)?,
            TerminatorKind::SwitchInt {
                discriminant,
                targets,
                otherwise,
            } => {
                check_operand(body, block, discriminant, hir)?;
                for target in targets {
                    check_target(body, block, target.target)?;
                }
                check_target(body, block, *otherwise)?;
            }
            TerminatorKind::PanicValue { message } => check_operand(body, block, message, hir)?,
            TerminatorKind::IndexOutOfBounds { length } => {
                check_operand(body, block, length, hir)?;
            }
            TerminatorKind::Exit { code } => check_operand(body, block, code, hir)?,
            TerminatorKind::Return | TerminatorKind::Panic { .. } | TerminatorKind::Unreachable => {
            }
        }
    }

    validate_guard_regions(hir, body)?;
    Ok(())
}

/// What one MIR operation does to a place.
#[derive(Clone, Copy)]
enum GuardPlaceAccess {
    /// Reads the place without moving or borrowing it.
    Read,
    /// Assigns to the place.
    Write,
    /// Moves or consumes the place.
    Move,
    /// Borrows the place with the given kind.
    Borrow(RefKind),
}

/// Returns whether two places overlap: one is a prefix of the other.
fn guard_places_overlap(left: &Place, right: &Place) -> bool {
    left.root == right.root
        && left
            .projections
            .iter()
            .zip(&right.projections)
            .all(|(a, b)| a == b)
}

/// Checks one access inside a guard evaluation path.
fn check_guard_place(
    region_index: usize,
    region: &GuardRegion,
    block: BasicBlockId,
    place: &Place,
    access: GuardPlaceAccess,
) -> Result<(), ValidationError> {
    if let PlaceRoot::Local(local) = place.root
        && region.bindings.contains(&local)
    {
        return Err(ValidationError::GuardBindingUsedBeforeSuccess {
            region: region_index,
            block,
            binding: local,
        });
    }
    if !region
        .sources
        .iter()
        .any(|source| guard_places_overlap(source, place))
    {
        return Ok(());
    }
    match access {
        GuardPlaceAccess::Read | GuardPlaceAccess::Borrow(RefKind::Shared) => Ok(()),
        GuardPlaceAccess::Write => Err(ValidationError::GuardSourceWritten {
            region: region_index,
            block,
        }),
        GuardPlaceAccess::Move => Err(ValidationError::GuardSourceMoved {
            region: region_index,
            block,
        }),
        GuardPlaceAccess::Borrow(RefKind::Exclusive) => {
            let materializes_reference_binding = region
                .sources
                .iter()
                .zip(&region.exclusive_reference_sources)
                .filter(|(source, _)| guard_places_overlap(source, place))
                .all(|(_, exclusive)| *exclusive);
            if materializes_reference_binding {
                Ok(())
            } else {
                Err(ValidationError::GuardSourceBorrowedExclusively {
                    region: region_index,
                    block,
                })
            }
        }
    }
}

/// Checks one operand inside a guard evaluation path.
fn check_guard_operand(
    region_index: usize,
    region: &GuardRegion,
    block: BasicBlockId,
    operand: &Operand,
) -> Result<(), ValidationError> {
    match operand {
        Operand::Copy(place) => {
            check_guard_place(region_index, region, block, place, GuardPlaceAccess::Read)
        }
        Operand::Move(place) => {
            check_guard_place(region_index, region, block, place, GuardPlaceAccess::Move)
        }
        Operand::Constant(_) | Operand::Const(_) => Ok(()),
    }
}

/// Checks every place and operand of one rvalue inside a guard path.
fn check_guard_rvalue(
    region_index: usize,
    region: &GuardRegion,
    block: BasicBlockId,
    rvalue: &Rvalue,
) -> Result<(), ValidationError> {
    match rvalue {
        Rvalue::Use(operand)
        | Rvalue::Cast { operand, .. }
        | Rvalue::MakeTraitObject {
            source: operand, ..
        }
        | Rvalue::MakeUnsized {
            source: operand, ..
        }
        | Rvalue::CoerceUnsized {
            source: operand, ..
        }
        | Rvalue::Unary { operand, .. }
        | Rvalue::Repeat { value: operand, .. } => {
            check_guard_operand(region_index, region, block, operand)
        }
        Rvalue::Ref { place, kind } => check_guard_place(
            region_index,
            region,
            block,
            place,
            GuardPlaceAccess::Borrow(*kind),
        ),
        Rvalue::OwnedView {
            owner,
            source,
            kind,
            ..
        } => {
            check_guard_place(
                region_index,
                region,
                block,
                owner,
                GuardPlaceAccess::Borrow(*kind),
            )?;
            check_guard_operand(region_index, region, block, source)
        }
        Rvalue::RawView {
            source,
            place,
            kind,
            ..
        } => {
            check_guard_place(
                region_index,
                region,
                block,
                place,
                GuardPlaceAccess::Borrow(*kind),
            )?;
            check_guard_operand(region_index, region, block, source)
        }
        Rvalue::SliceRef {
            base,
            start,
            end,
            kind,
            ..
        } => {
            check_guard_place(
                region_index,
                region,
                block,
                base,
                GuardPlaceAccess::Borrow(*kind),
            )?;
            for bound in [start, end].into_iter().flatten() {
                check_guard_operand(region_index, region, block, bound)?;
            }
            Ok(())
        }
        Rvalue::StrView {
            base, start, end, ..
        } => {
            check_guard_place(
                region_index,
                region,
                block,
                base,
                GuardPlaceAccess::Borrow(RefKind::Shared),
            )?;
            for bound in [start, end].into_iter().flatten() {
                check_guard_operand(region_index, region, block, bound)?;
            }
            Ok(())
        }
        Rvalue::HostCall { args, .. } | Rvalue::Call { args, .. } => {
            for arg in args {
                check_guard_operand(region_index, region, block, arg)?;
            }
            Ok(())
        }
        Rvalue::DynamicCall { receiver, args, .. } => {
            check_guard_operand(region_index, region, block, receiver)?;
            for arg in args {
                check_guard_operand(region_index, region, block, arg)?;
            }
            Ok(())
        }
        Rvalue::IndirectCall { callee, args, .. } => {
            check_guard_operand(region_index, region, block, callee)?;
            for arg in args {
                check_guard_operand(region_index, region, block, arg)?;
            }
            Ok(())
        }
        Rvalue::Discriminant(place) => {
            check_guard_place(region_index, region, block, place, GuardPlaceAccess::Read)
        }
        Rvalue::Len { slice } => check_guard_operand(region_index, region, block, slice),
        Rvalue::CallerLocation { .. } | Rvalue::ModulePath { .. } => Ok(()),
        Rvalue::TypeInfo { arg, .. } => {
            if let Some(arg) = arg {
                check_guard_operand(region_index, region, block, arg)?;
            }
            Ok(())
        }
        Rvalue::Binary { lhs, rhs, .. } => {
            check_guard_operand(region_index, region, block, lhs)?;
            check_guard_operand(region_index, region, block, rhs)
        }
        Rvalue::Intrinsic {
            method,
            receiver,
            args,
            ..
        } => {
            let exclusive = method.def().receiver == ReceiverMode::Exclusive;
            match receiver {
                IntrinsicReceiver::Place(place) => {
                    let access = if exclusive {
                        GuardPlaceAccess::Borrow(RefKind::Exclusive)
                    } else {
                        GuardPlaceAccess::Read
                    };
                    check_guard_place(region_index, region, block, place, access)?;
                }
                IntrinsicReceiver::Value(operand) => {
                    if exclusive && let Some(place) = operand.place() {
                        check_guard_place(
                            region_index,
                            region,
                            block,
                            &place,
                            GuardPlaceAccess::Borrow(RefKind::Exclusive),
                        )?;
                    } else {
                        check_guard_operand(region_index, region, block, operand)?;
                    }
                }
            }
            for arg in args {
                check_guard_operand(region_index, region, block, arg)?;
            }
            Ok(())
        }
        Rvalue::Aggregate { fields, .. } => {
            for (_, operand) in fields {
                check_guard_operand(region_index, region, block, operand)?;
            }
            Ok(())
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for element in elements {
                check_guard_operand(region_index, region, block, element)?;
            }
            Ok(())
        }
    }
}

/// Checks one statement inside a guard evaluation path.
fn check_guard_statement(
    region_index: usize,
    region: &GuardRegion,
    block: BasicBlockId,
    statement: &crate::statement::Statement,
) -> Result<(), ValidationError> {
    match &statement.kind {
        StatementKind::Assign { place, rvalue } => {
            check_guard_place(region_index, region, block, place, GuardPlaceAccess::Write)?;
            check_guard_rvalue(region_index, region, block, rvalue)
        }
        StatementKind::Drop { place, kind } => check_guard_place(
            region_index,
            region,
            block,
            place,
            if *kind == DropKind::Overwrite {
                GuardPlaceAccess::Write
            } else {
                GuardPlaceAccess::Move
            },
        ),
        StatementKind::Forget { place } | StatementKind::DropRemaining { place, .. } => {
            check_guard_place(region_index, region, block, place, GuardPlaceAccess::Move)
        }
        StatementKind::DropInPlace { pointer, .. } => {
            check_guard_operand(region_index, region, block, pointer)
        }
    }
}

/// Validates every recorded guard region.
///
/// A guard path may read or share-borrow source places, but it may not move,
/// write, or exclusively borrow them because a failed guard must leave the
/// scrutinee untouched for the next arm. The one exception is an exclusive
/// reference binding: copying its pointer value materializes that binding's
/// reference to the source place, which reads the pointer without changing the
/// scrutinee. Binding locals are not assigned until the success block, so the
/// guard path may not reference them, and every binding must be assigned in
/// the success block.
fn validate_guard_regions(hir: Option<&Hir>, body: &Body) -> Result<(), ValidationError> {
    for (region_index, region) in body.guard_regions.iter().enumerate() {
        for block in [region.start, region.success, region.failure] {
            if block.index() as usize >= body.blocks.len() {
                return Err(ValidationError::GuardRegionBlockOutOfRange {
                    region: region_index,
                    block,
                });
            }
        }
        if region.start == region.success || region.start == region.failure {
            return Err(ValidationError::GuardRegionEntryConflict {
                region: region_index,
            });
        }
        if region.bindings.len() != region.sources.len() {
            return Err(ValidationError::GuardRegionBindingMismatch {
                region: region_index,
                bindings: region.bindings.len(),
                sources: region.sources.len(),
            });
        }
        if region.exclusive_reference_sources.len() != region.sources.len() {
            return Err(ValidationError::GuardRegionSourceModeMismatch {
                region: region_index,
                sources: region.sources.len(),
                modes: region.exclusive_reference_sources.len(),
            });
        }
        for &local in &region.bindings {
            if local.index() as usize >= body.locals.len() {
                return Err(ValidationError::GuardRegionBindingOutOfRange {
                    region: region_index,
                    local,
                });
            }
        }
        for source in &region.sources {
            check_place(hir, body, region.start, source.clone())?;
        }
        for &binding in &region.bindings {
            let assigned = body.blocks[region.success]
                .statements
                .iter()
                .any(|statement| {
                    matches!(&statement.kind, StatementKind::Assign { place, .. } if place == &Place::local(binding))
                });
            if !assigned {
                return Err(ValidationError::GuardBindingMissingOnSuccess {
                    region: region_index,
                    success: region.success,
                    binding,
                });
            }
        }

        let mut visited = vec![false; body.blocks.len()];
        let mut pending = vec![region.start];
        while let Some(block) = pending.pop() {
            if block == region.success || block == region.failure {
                continue;
            }
            if visited[block.index() as usize] {
                continue;
            }
            visited[block.index() as usize] = true;
            let data = &body.blocks[block];
            for statement in &data.statements {
                check_guard_statement(region_index, region, block, statement)?;
            }
            match &data.terminator.kind {
                TerminatorKind::SwitchInt { discriminant, .. } => {
                    check_guard_operand(region_index, region, block, discriminant)?
                }
                TerminatorKind::IndexOutOfBounds { length } => {
                    check_guard_operand(region_index, region, block, length)?;
                }
                TerminatorKind::PanicValue { message } => {
                    check_guard_operand(region_index, region, block, message)?;
                }
                TerminatorKind::Exit { code } => {
                    check_guard_operand(region_index, region, block, code)?;
                }
                TerminatorKind::Goto(_)
                | TerminatorKind::Return
                | TerminatorKind::Panic { .. }
                | TerminatorKind::Unreachable => {}
            }
            for target in data.terminator.kind.successors() {
                if target != region.success && target != region.failure {
                    pending.push(target);
                }
            }
        }
    }
    Ok(())
}

fn check_place(
    hir: Option<&Hir>,
    body: &Body,
    block: BasicBlockId,
    place: Place,
) -> Result<(), ValidationError> {
    match place.root {
        crate::place::PlaceRoot::Local(local) => {
            if local.index() as usize >= body.locals.len() {
                return Err(ValidationError::PlaceOutOfRange { block, local });
            }
        }
        crate::place::PlaceRoot::Static(def) => {
            if let Some(hir) = hir
                && !matches!(
                    hir.definitions().kind(def),
                    DefKind::Static | DefKind::ExternStatic
                )
            {
                return Err(ValidationError::PlaceRootKindMismatch { block, def });
            }
        }
        crate::place::PlaceRoot::Const(def) => {
            if let Some(hir) = hir
                && hir.definitions().kind(def) != DefKind::Const
            {
                return Err(ValidationError::PlaceRootKindMismatch { block, def });
            }
        }
    }
    for projection in &place.projections {
        if let crate::place::Projection::Index { local, .. } = projection
            && local.index() as usize >= body.locals.len()
        {
            return Err(ValidationError::PlaceOutOfRange {
                block,
                local: *local,
            });
        }
    }
    if let Some(hir) = hir
        && body.kind == BodyKind::Closure
        && place.root == crate::place::PlaceRoot::Local(LocalId::from_u32(1).expect("one is valid"))
    {
        let mut projections = place.projections.iter();
        if matches!(projections.next(), Some(crate::place::Projection::Deref)) {
            // A by-reference environment is dereferenced before its fields.
        }
        if let Some(crate::place::Projection::Field(field)) = projections.next() {
            let environment = body.local(LocalId::from_u32(1).expect("one is valid")).ty;
            let Some(adt) = closure_environment_adt(hir, environment) else {
                return Err(ValidationError::ClosureEnvironmentMismatch {
                    local: LocalId::from_u32(1).expect("one is valid"),
                });
            };
            if hir.ty_ctxt().adt(adt).field(*field).is_none() {
                return Err(ValidationError::CaptureFieldMismatch {
                    block,
                    field: *field,
                });
            }
        }
    }
    Ok(())
}

fn closure_environment_adt(hir: &Hir, ty: TyId) -> Option<seal_ty::AdtId> {
    let ty = match hir.ty_ctxt().kind(ty) {
        TyKind::Ref { pointee, .. } => pointee,
        _ => ty,
    };
    let TyKind::Adt { adt, .. } = hir.ty_ctxt().kind(ty) else {
        return None;
    };
    hir.ty_ctxt().adt(adt).is_closure().then_some(adt)
}

/// Checks a drop statement's place.
///
/// Whether the type needs a destructor is deliberately not checked: which
/// values get a drop site is lowering's policy, and repeating `needs_drop` here
/// would let the two disagree. A drop through a reference names the pointee;
/// whether that pointee may be consumed is a type-checking question (`E3018`),
/// not a structural one, because the place itself is well formed either way.
fn check_drop(
    hir: Option<&Hir>,
    body: &Body,
    block: BasicBlockId,
    place: &Place,
) -> Result<(), ValidationError> {
    check_place(hir, body, block, place.clone())?;
    check_droppable_root(block, place)
}

/// Checks a forget statement's place.
///
/// Forgetting is a move from frame storage, so it follows the same root rule as
/// a drop. It also requires a sized value: moving an unsized place by value is
/// what [`ValidationError::MoveFromUnsizedPlace`] already rejects for operands.
fn check_forget(
    hir: Option<&Hir>,
    body: &Body,
    block: BasicBlockId,
    place: &Place,
) -> Result<(), ValidationError> {
    check_place(hir, body, block, place.clone())?;
    check_droppable_root(block, place)?;
    if let Some(hir) = hir
        && !hir.ty_ctxt().is_sized(place_ty(hir, body, place))
    {
        return Err(ValidationError::MoveFromUnsizedPlace { block });
    }
    Ok(())
}

/// Requires a dropped place to name frame storage.
///
/// A `static` lives for the whole program, so a drop site for it would run a
/// destructor on memory the frame does not own; a constant is not storage at
/// all, because lowering materializes its value into a temporary.
fn check_droppable_root(block: BasicBlockId, place: &Place) -> Result<(), ValidationError> {
    match place.root {
        crate::place::PlaceRoot::Local(_) => Ok(()),
        crate::place::PlaceRoot::Static(def) | crate::place::PlaceRoot::Const(def) => {
            Err(ValidationError::DropOfGlobal { block, def })
        }
    }
}

fn check_operand(
    body: &Body,
    block: BasicBlockId,
    operand: &Operand,
    hir: Option<&Hir>,
) -> Result<(), ValidationError> {
    if let Some(place) = operand.place() {
        check_place(hir, body, block, place.clone())?;
        if let (Some(hir), Operand::Move(_)) = (hir, operand)
            && !hir.ty_ctxt().is_sized(place_ty(hir, body, &place))
        {
            return Err(ValidationError::MoveFromUnsizedPlace { block });
        }
    }
    if let Some(hir) = hir {
        if let Some(ty) = constant_ty(hir.ty_ctxt(), operand)
            && contains_infer(hir, ty)
        {
            return Err(ValidationError::InferredConstant { block });
        }
        if let Operand::Constant(crate::operand::Constant::ClosureFnPtr { instance, ty }) = operand
        {
            let Some(definition) = hir.closure(instance.def) else {
                return Err(ValidationError::ClosureFnPtrMismatch { block });
            };
            if !definition.captures.is_empty()
                || hir.ty_ctxt().fn_ptr_parts(*ty).is_none()
                || hir.ty_ctxt().substs_args(instance.args).len()
                    != hir.flattened_generics(instance.def).len()
            {
                return Err(ValidationError::ClosureFnPtrMismatch { block });
            }
        }
    }
    Ok(())
}

/// Checks that a string view's base and result use the pointer types its
/// method contract requires.
fn check_str_view_types(
    body: &Body,
    block: BasicBlockId,
    kind: StrViewKind,
    base: &Place,
    target: TyId,
    hir: &Hir,
) -> Result<(), ValidationError> {
    let tcx = hir.ty_ctxt();
    if contains_infer(hir, target) {
        return Err(ValidationError::InferredRvalueType { block });
    }
    let base_ty = place_ty(hir, body, base);
    let Some((base_kind, base_pointee)) = tcx.ref_parts(base_ty) else {
        return Err(ValidationError::StrViewBaseTypeMismatch { block, kind });
    };
    let Some((target_kind, target_pointee)) = tcx.ref_parts(target) else {
        return Err(ValidationError::StrViewTargetTypeMismatch { block, kind });
    };
    if !matches!(base_kind, RefKind::Shared) || !matches!(target_kind, RefKind::Shared) {
        return Err(ValidationError::StrViewBaseTypeMismatch { block, kind });
    }
    let base_ok = match kind {
        StrViewKind::Substring | StrViewKind::Bytes => {
            matches!(tcx.kind(base_pointee), TyKind::Str)
        }
        StrViewKind::FromBytes => matches!(
            tcx.kind(base_pointee),
            TyKind::Slice { element } if matches!(tcx.kind(element), TyKind::Uint(UintTy::U8))
        ),
    };
    let target_ok = match kind {
        StrViewKind::Substring | StrViewKind::FromBytes => {
            matches!(tcx.kind(target_pointee), TyKind::Str)
        }
        StrViewKind::Bytes => matches!(
            tcx.kind(target_pointee),
            TyKind::Slice { element } if matches!(tcx.kind(element), TyKind::Uint(UintTy::U8))
        ),
    };
    if !base_ok {
        return Err(ValidationError::StrViewBaseTypeMismatch { block, kind });
    }
    if !target_ok {
        return Err(ValidationError::StrViewTargetTypeMismatch { block, kind });
    }
    Ok(())
}

fn check_trait_object_conversion(
    body: &Body,
    block: BasicBlockId,
    source: &Operand,
    source_ty: TyId,
    target_ty: TyId,
    hir: &Hir,
) -> Result<(), ValidationError> {
    let tcx = hir.ty_ctxt();
    if contains_infer(hir, source_ty) || contains_infer(hir, target_ty) {
        return Err(ValidationError::InferredRvalueType { block });
    }
    let Some((source_kind, pointee)) = pointer_family(tcx, source_ty) else {
        return Err(ValidationError::TraitObjectSourceNotThin { block });
    };
    if !tcx.is_sized(pointee) || matches!(tcx.kind(pointee), TyKind::Dyn { .. }) {
        return Err(ValidationError::TraitObjectSourceNotThin { block });
    }
    if operand_ty(hir, body, source).is_some_and(|ty| !tcx.same_type(ty, source_ty)) {
        return Err(ValidationError::RvalueOperandTypeMismatch { block });
    }
    let Some((target_exclusive, ..)) = dyn_pointer(tcx, target_ty) else {
        return Err(ValidationError::TraitObjectTargetNotObject { block });
    };
    // An implicit coercion preserves the family, and type checking enforces
    // that. Validation also accepts an explicit cast from a checked reference
    // to a raw pointer, which shares the data word; the mutability still may
    // not increase.
    if source_kind.is_exclusive() != target_exclusive {
        return Err(ValidationError::TraitObjectKindMismatch { block });
    }
    Ok(())
}

/// Checks that `source_ty` is a thin pointer and `target_ty` is a custom DST
/// pointer with a structural plan.
fn check_unsize_conversion(
    body: &Body,
    block: BasicBlockId,
    source: &Operand,
    source_ty: TyId,
    target_ty: TyId,
    hir: &Hir,
) -> Result<(), ValidationError> {
    let tcx = hir.ty_ctxt();
    if contains_infer(hir, source_ty) || contains_infer(hir, target_ty) {
        return Err(ValidationError::InferredRvalueType { block });
    }
    let source_pointee =
        pointer_parts(tcx, source_ty).ok_or(ValidationError::UnsizedSourceNotThin { block })?;
    let target_pointee =
        pointer_parts(tcx, target_ty).ok_or(ValidationError::UnsizedTargetNotDst { block })?;
    if !tcx.is_sized(source_pointee) {
        return Err(ValidationError::UnsizedSourceNotThin { block });
    }
    if !tcx.is_custom_dst(target_pointee) {
        return Err(ValidationError::UnsizedTargetNotDst { block });
    }
    if operand_ty(hir, body, source).is_some_and(|ty| !tcx.same_type(ty, source_ty)) {
        return Err(ValidationError::RvalueOperandTypeMismatch { block });
    }
    if tcx.unsize_plan(source_pointee, target_pointee).is_none() {
        return Err(ValidationError::UnsizedPlanMissing { block });
    }
    Ok(())
}

/// Checks a sized owning-wrapper conversion and its destination type.
fn check_coerce_unsized_conversion(
    body: &Body,
    block: BasicBlockId,
    destination: &Place,
    source: &Operand,
    source_ty: TyId,
    target_ty: TyId,
    hir: &Hir,
) -> Result<(), ValidationError> {
    let tcx = hir.ty_ctxt();
    if contains_infer(hir, source_ty) || contains_infer(hir, target_ty) {
        return Err(ValidationError::InferredRvalueType { block });
    }
    if !tcx.is_sized(source_ty) {
        return Err(ValidationError::CoerceUnsizedSourceNotSized { block });
    }
    if !tcx.is_sized(target_ty) {
        return Err(ValidationError::CoerceUnsizedTargetNotSized { block });
    }
    if operand_ty(hir, body, source).is_some_and(|ty| !tcx.same_type(ty, source_ty)) {
        return Err(ValidationError::RvalueOperandTypeMismatch { block });
    }
    if !tcx.same_type(place_ty(hir, body, destination), target_ty) {
        return Err(ValidationError::CoerceUnsizedDestinationTypeMismatch { block });
    }
    if tcx.coerce_unsized_plan(source_ty, target_ty).is_err() {
        return Err(ValidationError::CoerceUnsizedPlanMissing { block });
    }
    Ok(())
}

/// Returns the pointee of a reference or raw pointer.
/// The family and mutability of one pointer type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PointerFamily {
    /// A checked reference.
    Reference(RefKind),
    /// A raw pointer.
    Raw(RawPtrKind),
}

impl PointerFamily {
    /// Returns whether the pointer permits writes.
    fn is_exclusive(self) -> bool {
        match self {
            Self::Reference(kind) => kind.is_exclusive(),
            Self::Raw(kind) => kind.is_mut(),
        }
    }
}

/// Returns the family, mutability, and pointee of a pointer type.
fn pointer_family(tcx: &seal_ty::TyCtxt, ty: TyId) -> Option<(PointerFamily, TyId)> {
    match tcx.kind(ty) {
        TyKind::Ref { kind, pointee, .. } => Some((PointerFamily::Reference(kind), pointee)),
        TyKind::RawPtr { kind, pointee } => Some((PointerFamily::Raw(kind), pointee)),
        _ => None,
    }
}

fn pointer_parts(tcx: &seal_ty::TyCtxt, ty: TyId) -> Option<TyId> {
    match tcx.kind(ty) {
        TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => Some(pointee),
        _ => None,
    }
}

/// The parts of a dynamic call that validation compares with the trait layout.
struct DynamicCallParts<'a> {
    receiver: &'a Operand,
    args: &'a [Operand],
    object_trait_ref: TraitRef,
    method: DefId,
    slot: seal_layout::VtableSlot,
    arg_tys: &'a [TyId],
    ret_ty: TyId,
}

fn check_dynamic_call(
    body: &Body,
    block: BasicBlockId,
    call: DynamicCallParts<'_>,
    hir: &Hir,
) -> Result<(), ValidationError> {
    let DynamicCallParts {
        receiver,
        args,
        object_trait_ref,
        method,
        slot,
        arg_tys,
        ret_ty,
    } = call;
    let tcx = hir.ty_ctxt();
    let Some(receiver_ty) = operand_ty(hir, body, receiver) else {
        return Err(ValidationError::DynamicReceiverNotObject { block });
    };
    let Some((_, _, receiver_ref)) = dyn_pointer(tcx, receiver_ty) else {
        return Err(ValidationError::DynamicReceiverNotObject { block });
    };
    if receiver_ref != object_trait_ref {
        return Err(ValidationError::DynamicReceiverTraitMismatch { block });
    }
    let layout = VtableLayout::new(tcx, object_trait_ref)
        .map_err(|_| ValidationError::DynamicSlotMismatch { block })?;
    let Some(entry) = layout.entries().iter().find(|entry| entry.slot == slot) else {
        return Err(ValidationError::DynamicSlotMismatch { block });
    };
    if entry.method() != Some(method) || layout.slot_of(method) != Some(slot) {
        return Err(ValidationError::DynamicSlotMismatch { block });
    }
    let Some(declaring_trait) = entry.declaring_trait() else {
        return Err(ValidationError::DynamicSlotMismatch { block });
    };
    let Some(definition) = hir.trait_definition(declaring_trait.trait_def) else {
        return Err(ValidationError::DynamicSlotMismatch { block });
    };
    let Some(method_def) = definition
        .methods
        .iter()
        .find(|declared| declared.def == method)
    else {
        return Err(ValidationError::DynamicSlotMismatch { block });
    };
    if hir
        .generics(method)
        .is_some_and(|generics| !generics.params.is_empty())
    {
        return Err(ValidationError::DynamicSignatureMismatch { block });
    }
    let mut parameters = vec![seal_ty::GenericArg::Type(declaring_trait.self_ty)];
    parameters.extend(tcx.substs_args(declaring_trait.args));
    let substs = tcx.generic_substs(&parameters);
    let expected_params = &method_def.signature.params;
    if expected_params.len() != arg_tys.len() {
        return Err(ValidationError::DynamicSignatureMismatch { block });
    }
    // A method may declare `Self::Name`, and the virtual call records the type
    // the object's bindings choose. Normalizing the substituted declaration is
    // what makes the two comparable: with `Self` replaced by the object type, a
    // projection rooted there resolves through the object's own bindings.
    let env = seal_ty::ParamEnv::new();
    for (expected, found) in expected_params.iter().zip(arg_tys) {
        let expected = tcx.normalize(tcx.substitute(*expected, substs), &env).ty;
        // The declaration names the trait's regions and the call site names the
        // object's, so the comparison erases them, as every structural
        // comparison does.
        if !tcx.same_type(expected, *found) {
            return Err(ValidationError::DynamicSignatureMismatch { block });
        }
    }
    let expected_ret = tcx
        .normalize(tcx.substitute(method_def.signature.ret, substs), &env)
        .ty;
    if !tcx.same_type(expected_ret, ret_ty) {
        return Err(ValidationError::DynamicSignatureMismatch { block });
    }
    for (expected, argument) in arg_tys.iter().zip(args) {
        if operand_ty(hir, body, argument).is_some_and(|ty| !tcx.same_type(ty, *expected)) {
            return Err(ValidationError::RvalueOperandTypeMismatch { block });
        }
    }
    Ok(())
}

fn dyn_pointer(tcx: &seal_ty::TyCtxt, ty: TyId) -> Option<(bool, TyId, TraitRef)> {
    let (exclusive, pointee) = match tcx.kind(ty) {
        TyKind::Ref { kind, pointee, .. } => (kind.is_exclusive(), pointee),
        TyKind::RawPtr { kind, pointee } => (kind.is_mut(), pointee),
        _ => return None,
    };
    if !matches!(tcx.kind(pointee), TyKind::Dyn { .. }) {
        return None;
    }
    let (trait_def, args) = tcx.dyn_parts(pointee)?;
    Some((exclusive, pointee, TraitRef::new(trait_def, pointee, args)))
}

fn operand_ty(hir: &Hir, body: &Body, operand: &Operand) -> Option<TyId> {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => Some(place_ty(hir, body, place)),
        Operand::Constant(constant) => constant_ty(hir.ty_ctxt(), &Operand::Constant(*constant)),
        Operand::Const(reference) => Some(
            hir.const_ref_ty(*reference)
                .unwrap_or_else(|| hir.ty_ctxt().error_ty()),
        ),
    }
}

/// Returns the type of the storage `place` names.
///
/// Drop elaboration walks the same place a statement names, so it resolves the
/// type through this function instead of duplicating the projection rules.
pub fn place_ty(hir: &Hir, body: &Body, place: &Place) -> TyId {
    place_ty_with(hir, place, |local| body.local(local).ty)
}

/// Returns the type of a place before the body that owns it is built.
///
/// Lowering tracks the type of every local it declares, so it resolves a
/// place's type through the same projection rules as [`place_ty`] without an
/// assembled [`Body`].
pub(crate) fn place_ty_with(hir: &Hir, place: &Place, local_ty: impl Fn(LocalId) -> TyId) -> TyId {
    let tcx = hir.ty_ctxt();
    let mut ty = match place.root {
        crate::place::PlaceRoot::Local(local) => local_ty(local),
        crate::place::PlaceRoot::Static(def) | crate::place::PlaceRoot::Const(def) => {
            hir.body_ret(def).unwrap_or_else(|| tcx.error_ty())
        }
    };
    for projection in &place.projections {
        ty = match projection {
            crate::place::Projection::Deref => match tcx.kind(ty) {
                TyKind::Ref { pointee, .. } => pointee,
                _ => ty,
            },
            crate::place::Projection::RawDeref => match tcx.kind(ty) {
                TyKind::RawPtr { pointee, .. } => pointee,
                _ => ty,
            },
            crate::place::Projection::Field(field)
            | crate::place::Projection::UnionField(field) => match tcx.kind(ty) {
                TyKind::Adt { adt, args, regions } => tcx
                    .field_ty_with_regions(adt, args, regions, *field)
                    .unwrap_or(ty),
                _ => ty,
            },
            crate::place::Projection::VariantField { variant, field } => match tcx.kind(ty) {
                TyKind::Adt { adt, args, regions } => tcx
                    .variant_field_ty_with_regions(adt, args, regions, *variant, *field)
                    .unwrap_or(ty),
                _ => ty,
            },
            crate::place::Projection::TupleField(index) => match tcx.kind(ty) {
                TyKind::Tuple(tuple) => tcx.tuple_element(tuple, *index as usize).unwrap_or(ty),
                _ => ty,
            },
            crate::place::Projection::Index { .. } => match tcx.kind(ty) {
                TyKind::Array { element, .. } | TyKind::Slice { element } => element,
                _ => ty,
            },
        };
    }
    ty
}

/// Returns the type of a literal operand, when it carries one.
fn constant_ty(tcx: &seal_ty::TyCtxt, operand: &Operand) -> Option<seal_ty::TyId> {
    match operand {
        Operand::Constant(
            crate::operand::Constant::Int { ty, .. }
            | crate::operand::Constant::Float { ty, .. }
            | crate::operand::Constant::Str { ty, .. }
            | crate::operand::Constant::CStr { ty, .. }
            | crate::operand::Constant::FunctionAddr { ty, .. }
            | crate::operand::Constant::ClosureFnPtr { ty, .. }
            | crate::operand::Constant::ConstParam { ty, .. },
        ) => Some(*ty),
        Operand::Constant(crate::operand::Constant::Bool(_)) => Some(tcx.bool_ty()),
        Operand::Constant(crate::operand::Constant::Char(_)) => Some(tcx.char_ty()),
        Operand::Constant(crate::operand::Constant::Unit) => Some(tcx.unit_ty()),
        _ => None,
    }
}

/// The pieces of one cast statement under validation.
struct CastCheck<'a> {
    block: BasicBlockId,
    destination: &'a Place,
    kind: CastKind,
    operand: &'a Operand,
    from: TyId,
    to: TyId,
}

fn check_cast(body: &Body, cast: &CastCheck<'_>, hir: &Hir) -> Result<(), ValidationError> {
    let tcx = hir.ty_ctxt();
    let block = cast.block;
    if contains_infer(hir, cast.from)
        || contains_infer(hir, cast.to)
        || matches!(tcx.kind(cast.from), TyKind::Param(_) | TyKind::Error)
        || matches!(tcx.kind(cast.to), TyKind::Param(_) | TyKind::Error)
    {
        return Err(ValidationError::CastTypeNotConcrete { block });
    }
    if operand_ty(hir, body, cast.operand) != Some(cast.from) {
        return Err(ValidationError::CastOperandTypeMismatch { block });
    }
    if place_ty(hir, body, cast.destination) != cast.to {
        return Err(ValidationError::CastDestinationTypeMismatch { block });
    }
    let expected = tcx
        .cast_kind(cast.from, cast.to)
        .or_else(|| tcx.variadic_cast_kind(cast.from, cast.to));
    if expected != Some(cast.kind) {
        return Err(ValidationError::CastKindMismatch { block });
    }
    Ok(())
}

fn check_rvalue(
    body: &Body,
    block: BasicBlockId,
    destination: &Place,
    rvalue: &Rvalue,
    hir: Option<&Hir>,
) -> Result<(), ValidationError> {
    match rvalue {
        Rvalue::Use(operand) => check_operand(body, block, operand, hir),
        Rvalue::HostCall { args, .. } => {
            // A host operation is not callable from ordinary code: it exists only
            // while a macro body runs, so a call inside any other body is a
            // declaration that reached a place it does not belong.
            if hir.is_some_and(|hir| {
                hir.supermacro_spec(body.owner).is_none() && !hir.is_macro_helper(body.owner)
            }) {
                return Err(ValidationError::HostCallOutsideMacro { block });
            }
            for arg in args {
                check_operand(body, block, arg, hir)?;
            }
            Ok(())
        }
        Rvalue::Cast {
            kind,
            operand,
            from,
            to,
        } => {
            check_operand(body, block, operand, hir)?;
            if let Some(hir) = hir {
                let cast = CastCheck {
                    block,
                    destination,
                    kind: *kind,
                    operand,
                    from: *from,
                    to: *to,
                };
                check_cast(body, &cast, hir)?;
            }
            Ok(())
        }
        Rvalue::MakeTraitObject {
            source,
            source_ty,
            target_ty,
        } => {
            check_operand(body, block, source, hir)?;
            if let Some(hir) = hir {
                check_trait_object_conversion(body, block, source, *source_ty, *target_ty, hir)?;
            }
            Ok(())
        }
        Rvalue::MakeUnsized {
            source,
            source_ty,
            target_ty,
        } => {
            check_operand(body, block, source, hir)?;
            if let Some(hir) = hir {
                check_unsize_conversion(body, block, source, *source_ty, *target_ty, hir)?;
            }
            Ok(())
        }
        Rvalue::CoerceUnsized {
            source,
            source_ty,
            target_ty,
        } => {
            check_operand(body, block, source, hir)?;
            if let Some(hir) = hir {
                check_coerce_unsized_conversion(
                    body,
                    block,
                    destination,
                    source,
                    *source_ty,
                    *target_ty,
                    hir,
                )?;
            }
            Ok(())
        }
        Rvalue::DynamicCall {
            object_trait_ref,
            method,
            slot,
            receiver,
            args,
            arg_spans,
            arg_tys,
            ret_ty,
        } => {
            if args.len() + 1 != arg_spans.len() {
                return Err(ValidationError::CallSpansMismatch {
                    args: args.len() + 1,
                    spans: arg_spans.len(),
                });
            }
            if args.len() != arg_tys.len() {
                return Err(ValidationError::DynamicArityMismatch {
                    args: args.len(),
                    arg_tys: arg_tys.len(),
                });
            }
            check_operand(body, block, receiver, hir)?;
            for arg in args {
                check_operand(body, block, arg, hir)?;
            }
            if let Some(hir) = hir {
                check_dynamic_call(
                    body,
                    block,
                    DynamicCallParts {
                        receiver,
                        args,
                        object_trait_ref: *object_trait_ref,
                        method: *method,
                        slot: *slot,
                        arg_tys,
                        ret_ty: *ret_ty,
                    },
                    hir,
                )?;
            }
            Ok(())
        }
        Rvalue::Discriminant(place) => check_place(hir, body, block, place.clone()),
        Rvalue::Ref { place, .. } => check_place(hir, body, block, place.clone()),
        Rvalue::SliceRef {
            base, start, end, ..
        } => {
            check_place(hir, body, block, base.clone())?;
            if let Some(start) = start {
                check_operand(body, block, start, hir)?;
            }
            if let Some(end) = end {
                check_operand(body, block, end, hir)?;
            }
            Ok(())
        }
        Rvalue::RawView {
            source,
            place,
            kind,
            ty,
        } => {
            check_operand(body, block, source, hir)?;
            check_place(hir, body, block, place.clone())?;
            if !place.is_raw_deref() {
                return Err(ValidationError::RawViewPlaceNotRawDeref { block });
            }
            if let Some(hir) = hir {
                if contains_infer(hir, *ty) {
                    return Err(ValidationError::InferredRvalueType { block });
                }
                let Some(source_ty) = operand_ty(hir, body, source) else {
                    return Err(ValidationError::RawViewSourceNotRaw { block });
                };
                if contains_infer(hir, source_ty) {
                    return Err(ValidationError::InferredRvalueType { block });
                }
                let Some(source_place) = source.place() else {
                    return Err(ValidationError::RawViewSourceNotRaw { block });
                };
                if source_place.raw_deref() != *place {
                    return Err(ValidationError::RawViewSourcePlaceMismatch { block });
                }
                let tcx = hir.ty_ctxt();
                let Some((source_kind, pointee)) = tcx.raw_parts(source_ty) else {
                    return Err(ValidationError::RawViewSourceNotRaw { block });
                };
                let Some((target_kind, target_pointee)) = tcx.ref_parts(*ty) else {
                    return Err(ValidationError::RawViewTargetNotReference { block });
                };
                let expected_kind = match source_kind {
                    seal_ty::RawPtrKind::Const => RefKind::Shared,
                    seal_ty::RawPtrKind::Mut => RefKind::Exclusive,
                };
                if expected_kind != *kind || target_kind != *kind {
                    return Err(ValidationError::RawViewKindMismatch { block });
                }
                if pointee != target_pointee {
                    return Err(ValidationError::RawViewPointeeMismatch { block });
                }
            }
            Ok(())
        }
        Rvalue::OwnedView {
            owner,
            source,
            kind,
            ty,
        } => {
            check_place(hir, body, block, owner.clone())?;
            if owner.is_raw_deref() {
                return Err(ValidationError::OwnedViewRawDerefOwner { block });
            }
            if matches!(owner.root, crate::place::PlaceRoot::Const(_)) {
                return Err(ValidationError::OwnedViewConstOwner { block });
            }
            check_operand(body, block, source, hir)?;
            if let Some(hir) = hir {
                if contains_infer(hir, *ty) {
                    return Err(ValidationError::InferredRvalueType { block });
                }
                let Some(source_ty) = operand_ty(hir, body, source) else {
                    return Err(ValidationError::OwnedViewSourceNotRaw { block });
                };
                if contains_infer(hir, source_ty) {
                    return Err(ValidationError::InferredRvalueType { block });
                }
                let tcx = hir.ty_ctxt();
                let Some((source_kind, pointee)) = tcx.raw_parts(source_ty) else {
                    return Err(ValidationError::OwnedViewSourceNotRaw { block });
                };
                let Some((target_kind, target_pointee)) = tcx.ref_parts(*ty) else {
                    return Err(ValidationError::OwnedViewTargetNotReference { block });
                };
                let expected_kind = match source_kind {
                    seal_ty::RawPtrKind::Const => RefKind::Shared,
                    seal_ty::RawPtrKind::Mut => RefKind::Exclusive,
                };
                if expected_kind != *kind || target_kind != *kind {
                    return Err(ValidationError::OwnedViewKindMismatch { block });
                }
                if pointee != target_pointee || !tcx.reference_pointee_supported(pointee) {
                    return Err(ValidationError::OwnedViewPointeeMismatch { block });
                }
            }
            Ok(())
        }
        Rvalue::StrView {
            kind,
            base,
            start,
            end,
            ty,
        } => {
            check_place(hir, body, block, base.clone())?;
            if let Some(start) = start {
                check_operand(body, block, start, hir)?;
            }
            if let Some(end) = end {
                check_operand(body, block, end, hir)?;
            }
            let bounds_match = match kind {
                StrViewKind::Substring => start.is_some() && end.is_some(),
                StrViewKind::Bytes | StrViewKind::FromBytes => start.is_none() && end.is_none(),
            };
            if !bounds_match {
                return Err(ValidationError::StrViewRangeMismatch { block, kind: *kind });
            }
            if let Some(hir) = hir {
                check_str_view_types(body, block, *kind, base, *ty, hir)?;
            }
            Ok(())
        }
        Rvalue::Len { slice } => check_operand(body, block, slice, hir),
        Rvalue::CallerLocation { result_ty, .. } | Rvalue::ModulePath { result_ty, .. } => {
            if let Some(hir) = hir
                && contains_infer(hir, *result_ty)
            {
                return Err(ValidationError::InferredRvalueType { block });
            }
            Ok(())
        }
        Rvalue::TypeInfo {
            query,
            ty,
            arg,
            result_ty,
            ..
        } => {
            if let Some(hir) = hir {
                if contains_infer(hir, *ty) || contains_infer(hir, *result_ty) {
                    return Err(ValidationError::InferredRvalueType { block });
                }
            }
            if let Some(arg) = arg {
                check_operand(body, block, arg, hir)?;
                if let Some(hir) = hir
                    && operand_ty(hir, body, arg).is_some_and(|operand_ty| {
                        let expected = if matches!(
                            query,
                            TypeInfoKind::SizeOfVal | TypeInfoKind::AlignOfVal
                        ) {
                            match hir.ty_ctxt().kind(operand_ty) {
                                TyKind::Ref { pointee, .. } | TyKind::RawPtr { pointee, .. } => {
                                    pointee
                                }
                                _ => return true,
                            }
                        } else {
                            *ty
                        };
                        !hir.ty_ctxt().same_type(expected, *ty)
                    })
                {
                    return Err(ValidationError::RvalueOperandTypeMismatch { block });
                }
            }
            Ok(())
        }
        Rvalue::Binary { lhs, rhs, .. } => {
            check_operand(body, block, lhs, hir)?;
            check_operand(body, block, rhs, hir)
        }
        Rvalue::Unary { operand, .. } => check_operand(body, block, operand, hir),
        Rvalue::Intrinsic { receiver, args, .. } => {
            match receiver {
                IntrinsicReceiver::Place(place) => check_place(hir, body, block, place.clone())?,
                IntrinsicReceiver::Value(operand) => check_operand(body, block, operand, hir)?,
            }
            for arg in args {
                check_operand(body, block, arg, hir)?;
            }
            Ok(())
        }
        Rvalue::IndirectCall {
            callee,
            args,
            arg_spans,
        } => {
            if args.len() != arg_spans.len() {
                return Err(ValidationError::CallSpansMismatch {
                    args: args.len(),
                    spans: arg_spans.len(),
                });
            }
            check_operand(body, block, callee, hir)?;
            if let Some(hir) = hir {
                let callee_ty = operand_ty(hir, body, callee)
                    .ok_or(ValidationError::IndirectCalleeNotFunctionPointer { block })?;
                let Some((kind, signature)) = hir.ty_ctxt().c_fn_ptr_parts(callee_ty) else {
                    return Err(ValidationError::IndirectCalleeNotFunctionPointer { block });
                };
                if kind.is_mut() {
                    return Err(ValidationError::IndirectCalleeNotFunctionPointer { block });
                }
                let arity_mismatch = if signature.variadic {
                    args.len() < signature.params.len()
                } else {
                    args.len() != signature.params.len()
                };
                if arity_mismatch {
                    return Err(ValidationError::CallArityMismatch {
                        args: args.len(),
                        parameters: signature.params.len(),
                    });
                }
                for (expected, argument) in signature.params.iter().zip(args) {
                    // The callee declares its own regions and the call site names
                    // the body's, so the comparison erases them, as every
                    // structural comparison does.
                    if operand_ty(hir, body, argument)
                        .is_some_and(|ty| !hir.ty_ctxt().same_type(ty, *expected))
                    {
                        return Err(ValidationError::RvalueOperandTypeMismatch { block });
                    }
                }
            }
            for arg in args {
                check_operand(body, block, arg, hir)?;
            }
            Ok(())
        }
        Rvalue::Call {
            target,
            args,
            arg_spans,
            ..
        } => {
            if args.len() != arg_spans.len() {
                return Err(ValidationError::CallSpansMismatch {
                    args: args.len(),
                    spans: arg_spans.len(),
                });
            }
            if let Some(hir) = hir {
                match *target {
                    CallTarget::Closure { instance } => {
                        let Some(closure) = hir.closure(instance.def) else {
                            return Err(ValidationError::ClosureTargetInvalid { block });
                        };
                        if hir.definitions().kind(instance.def) != DefKind::Closure {
                            return Err(ValidationError::ClosureTargetInvalid { block });
                        }
                        let expected = hir.flattened_generics(instance.def).len();
                        let found = hir.ty_ctxt().substs_args(instance.args).len();
                        if found != expected {
                            return Err(ValidationError::CallInstanceArityMismatch {
                                def: instance.def,
                                expected,
                                found,
                            });
                        }
                        let Some(closure_body) = hir.body_of(instance.def) else {
                            return Err(ValidationError::ClosureTargetInvalid { block });
                        };
                        let parameters = closure_body.params.len() + 1;
                        if args.len() != parameters {
                            return Err(ValidationError::CallArityMismatch {
                                args: args.len().saturating_sub(1),
                                parameters: parameters.saturating_sub(1),
                            });
                        }
                        let first = args
                            .first()
                            .and_then(|argument| operand_ty(hir, body, argument));
                        let environment_matches = first.is_some_and(|ty| {
                            let ty = match hir.ty_ctxt().kind(ty) {
                                TyKind::Ref { pointee, .. } => pointee,
                                _ => ty,
                            };
                            matches!(
                                hir.ty_ctxt().kind(ty),
                                TyKind::Adt { adt, .. } if adt == closure.adt
                            )
                        });
                        if !environment_matches {
                            return Err(ValidationError::ClosureTargetInvalid { block });
                        }
                    }
                    CallTarget::FnTrait {
                        trait_ref,
                        kind,
                        parameters,
                    } => {
                        if hir.fn_trait_kind(trait_ref.trait_def) != Some(kind) {
                            return Err(ValidationError::FnTraitTargetMismatch { block });
                        }
                        let parameters = hir.ty_ctxt().type_args(parameters);
                        if args.len() != parameters.len() + 1 {
                            return Err(ValidationError::FnTraitTargetMismatch { block });
                        }
                        if contains_infer(hir, trait_ref.self_ty)
                            || hir
                                .ty_ctxt()
                                .substs_args(trait_ref.args)
                                .iter()
                                .any(|argument| contains_infer_generic(hir, *argument))
                            || parameters
                                .iter()
                                .any(|parameter| contains_infer(hir, *parameter))
                        {
                            return Err(ValidationError::FnTraitHasInference { block });
                        }
                        let expected_receiver = match kind {
                            seal_ty::ClosureKind::Fn => hir
                                .ty_ctxt()
                                .ref_ty_with(seal_ty::RefKind::Shared, trait_ref.self_ty),
                            seal_ty::ClosureKind::FnMut => hir
                                .ty_ctxt()
                                .ref_ty_with(seal_ty::RefKind::Exclusive, trait_ref.self_ty),
                            seal_ty::ClosureKind::FnOnce => trait_ref.self_ty,
                        };
                        if args
                            .first()
                            .and_then(|argument| operand_ty(hir, body, argument))
                            .is_none_or(|ty| ty != expected_receiver)
                        {
                            return Err(ValidationError::FnTraitTargetMismatch { block });
                        }
                        for (expected, argument) in parameters.iter().zip(&args[1..]) {
                            if operand_ty(hir, body, argument)
                                .is_some_and(|ty| !hir.ty_ctxt().same_type(ty, *expected))
                            {
                                return Err(ValidationError::RvalueOperandTypeMismatch { block });
                            }
                        }
                    }
                    CallTarget::FnPtr { ty, receiver } => {
                        let Some(definition) = hir.ty_ctxt().fn_ptr_parts(ty) else {
                            return Err(ValidationError::FnPtrTargetNotFunctionPointer { block });
                        };
                        if receiver.is_some() {
                            return Err(ValidationError::FnPtrReceiverUnsupported { block });
                        }
                        if contains_infer(hir, ty) {
                            return Err(ValidationError::FnPtrTargetHasInference { block });
                        }
                        // The pointer is the first argument, so the real
                        // arguments start at index one.
                        if args.len() != definition.params.len() + 1 {
                            return Err(ValidationError::CallArityMismatch {
                                args: args.len().saturating_sub(1),
                                parameters: definition.params.len(),
                            });
                        }
                        if args
                            .first()
                            .and_then(|callee| operand_ty(hir, body, callee))
                            .is_none_or(|callee_ty| !hir.ty_ctxt().same_type(callee_ty, ty))
                        {
                            return Err(ValidationError::FnPtrCalleeTypeMismatch { block });
                        }
                        // A universal pointer declares its own regions and the
                        // call site names the body's, so the comparison erases
                        // them, as every structural comparison does.
                        for (expected, argument) in definition.params.iter().zip(&args[1..]) {
                            if operand_ty(hir, body, argument)
                                .is_some_and(|ty| !hir.ty_ctxt().same_type(ty, *expected))
                            {
                                return Err(ValidationError::RvalueOperandTypeMismatch { block });
                            }
                        }
                    }
                    CallTarget::Direct { .. }
                    | CallTarget::TraitMethod { .. }
                    | CallTarget::Extern { .. } => {
                        let variadic = matches!(target, CallTarget::Extern { variadic: true, .. });
                        let arity_mismatch = if variadic {
                            args.len() < target.parameters()
                        } else {
                            args.len() != target.parameters()
                        };
                        if arity_mismatch {
                            return Err(ValidationError::CallArityMismatch {
                                args: args.len(),
                                parameters: target.parameters(),
                            });
                        }
                        if matches!(target, CallTarget::Direct { .. })
                            && has_receiver(hir, target.instance().def)
                            && first_argument_is_param(hir, body, args)
                        {
                            return Err(ValidationError::ParamReceiverOnDirectCall { block });
                        }
                        if let CallTarget::TraitMethod { instance, .. } = target {
                            let expected = hir.flattened_generics(instance.def).len();
                            let found = hir.ty_ctxt().substs_args(instance.args).len();
                            if found != expected {
                                return Err(ValidationError::CallInstanceArityMismatch {
                                    def: instance.def,
                                    expected,
                                    found,
                                });
                            }
                        }
                    }
                }
            }
            for arg in args {
                check_operand(body, block, arg, hir)?;
            }
            Ok(())
        }
        Rvalue::Aggregate { kind, fields } => {
            if let Some(hir) = hir {
                let (adt, args) = match kind {
                    crate::rvalue::AggregateKind::Struct { adt, args } => (*adt, *args),
                    crate::rvalue::AggregateKind::Variant { adt, args, .. } => (*adt, *args),
                    crate::rvalue::AggregateKind::Union { adt, args, .. } => (*adt, *args),
                };
                if let crate::rvalue::AggregateKind::Union { field, .. } = kind {
                    if fields.len() != 1 {
                        return Err(ValidationError::UnionAggregateFieldCount {
                            block,
                            found: fields.len(),
                        });
                    }
                    if fields[0].0 != *field {
                        return Err(ValidationError::UnionAggregateFieldMismatch { block });
                    }
                    let Some(adt_id) = hir.adt(adt) else {
                        return Err(ValidationError::UnionAggregateNotUnion { block, adt });
                    };
                    let definition = hir.ty_ctxt().adt(adt_id);
                    if !definition.is_union() {
                        return Err(ValidationError::UnionAggregateNotUnion { block, adt });
                    }
                    if definition.field(*field).is_none() {
                        return Err(ValidationError::UnionAggregateFieldMissing {
                            block,
                            field: *field,
                        });
                    }
                }
                if let Some(adt_id) = hir.adt(adt) {
                    let expected = hir.ty_ctxt().adt_generic_count(adt_id);
                    let found = hir.ty_ctxt().substs_args(args).len();
                    if found != expected as usize {
                        return Err(ValidationError::AggregateArgsMismatch {
                            adt,
                            expected,
                            found,
                        });
                    }
                }
            }
            for (_, operand) in fields {
                check_operand(body, block, operand, hir)?;
            }
            Ok(())
        }
        Rvalue::Tuple { elements, .. } | Rvalue::Array { elements, .. } => {
            for element in elements {
                check_operand(body, block, element, hir)?;
            }
            Ok(())
        }
        Rvalue::Repeat { value, .. } => check_operand(body, block, value, hir),
    }
}

/// Returns `true` when `argument` is, or contains, an inference variable.
fn contains_infer_generic(hir: &Hir, argument: seal_ty::GenericArg) -> bool {
    match argument {
        seal_ty::GenericArg::Type(ty) => contains_infer(hir, ty),
        seal_ty::GenericArg::Const(
            seal_ty::ConstArg::Infer(_) | seal_ty::ConstArg::Hole { .. },
        ) => true,
        seal_ty::GenericArg::Const(
            seal_ty::ConstArg::Param(_)
            | seal_ty::ConstArg::Value { .. }
            | seal_ty::ConstArg::Unevaluated { .. }
            | seal_ty::ConstArg::Error,
        ) => false,
    }
}

/// Returns `true` when `ty` is, or contains, an inference variable.
fn contains_infer(hir: &Hir, ty: seal_ty::TyId) -> bool {
    let tcx = hir.ty_ctxt();
    match tcx.kind(ty) {
        TyKind::Infer(_) => true,
        TyKind::Ref { pointee, .. } => contains_infer(hir, pointee),
        TyKind::Slice { element } => contains_infer(hir, element),
        TyKind::Array { element, length } => {
            contains_infer(hir, element)
                || matches!(
                    length,
                    seal_ty::ConstArg::Infer(_) | seal_ty::ConstArg::Hole { .. }
                )
        }
        TyKind::Tuple(tuple) => tcx
            .tuple_elements(tuple)
            .iter()
            .any(|element| contains_infer(hir, *element)),
        TyKind::Adt { args, .. } | TyKind::Dyn { args, .. } => tcx
            .substs_args(args)
            .iter()
            .any(|argument| contains_infer_generic(hir, *argument)),
        TyKind::FnSig(id) => {
            let signature = tcx.fn_sig(id);
            signature
                .params
                .iter()
                .any(|parameter| contains_infer(hir, *parameter))
                || contains_infer(hir, signature.ret)
        }
        TyKind::FnPtr(id) => {
            let definition = tcx.fn_ptr_def(id);
            definition
                .params
                .iter()
                .any(|parameter| contains_infer(hir, *parameter))
                || contains_infer(hir, definition.ret)
        }
        _ => false,
    }
}

/// Returns `true` when `def` is a method with a receiver.
///
/// A trait method declaration has no entry in the impl receiver registry, but a
/// direct call can never target one: bound calls stay symbolic. An impl
/// function that declares no receiver is an associated function and its first
/// argument is an ordinary parameter.
fn has_receiver(hir: &Hir, def: DefId) -> bool {
    hir.definitions().kind(def) == DefKind::TraitMethod || hir.receiver(def).is_some()
}

/// Returns `true` when the first operand is a whole local of type `Param`.
fn first_argument_is_param(hir: &Hir, body: &Body, args: &[Operand]) -> bool {
    args.first().and_then(Operand::place).is_some_and(|place| {
        place.is_whole()
            && place.local_id().is_some_and(|local| {
                matches!(hir.ty_ctxt().kind(body.local(local).ty), TyKind::Param(_))
            })
    })
}

fn check_target(
    body: &Body,
    block: BasicBlockId,
    target: BasicBlockId,
) -> Result<(), ValidationError> {
    if target.index() as usize >= body.blocks.len() {
        return Err(ValidationError::BlockTargetOutOfRange { block, target });
    }
    Ok(())
}
