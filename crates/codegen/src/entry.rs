//! Entry point validation and the C `main` wrapper.

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Linkage;
use inkwell::module::Module;
use inkwell::values::{
    BasicMetadataValueEnum, BasicValueEnum, CallSiteValue, FunctionValue, IntValue, ValueKind,
};
use seal_def::{DefId, DefKind};
use seal_hash::FxHashMap;
use seal_hir::{Hir, MainDefinition};
use seal_mir::{Body, LocalId};
use seal_mono::MonoProgram;
use seal_ty::{Instance, IntTy, TyKind};

use crate::debug::DebugContext;
use crate::error::{CodegenError, EntryPointError};
use crate::names;
use crate::types::TypeMapper;

/// How the entry point's return value becomes the process exit status.
///
/// This is a code-generation descriptor, not a trait reference: the driver
/// resolves the contract during type checking and hands code generation a
/// decision it never has to re-derive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryExit {
    /// The entry returns `()`; the process exits with `0`.
    Unit,
    /// The entry returns `i32`; the process exits with that value.
    I32,
    /// The entry returns a value converted by this `into_exit_code` instance.
    Convert(Instance),
}

/// The validated entry point and its exit-status contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EntryPoint {
    /// The monomorphized entry instance the wrapper calls.
    pub(crate) instance: Instance,
    /// How the returned value becomes the exit status.
    pub(crate) exit: EntryExit,
}

/// The declared functions a process wrapper calls.
///
/// Resolving them once keeps the wrapper free of lookups and of the instance
/// table it no longer needs: the wrapper calls two values, whatever their
/// symbols are.
pub(crate) struct WrapperTarget<'ctx> {
    /// The monomorphized entry body.
    entry: FunctionValue<'ctx>,
    /// The resolved `into_exit_code` function, when the contract converts.
    conversion: Option<FunctionValue<'ctx>>,
    /// How the returned value becomes the exit status.
    exit: EntryExit,
}

impl<'ctx> WrapperTarget<'ctx> {
    /// Resolves the entry body and its conversion from the declared functions.
    pub(crate) fn resolve(
        entry: &EntryPoint,
        functions: &FxHashMap<Instance, FunctionValue<'ctx>>,
    ) -> Result<Self, CodegenError> {
        let body = functions
            .get(&entry.instance)
            .copied()
            .ok_or_else(|| CodegenError::internal("the entry point function was not declared"))?;
        let conversion = match entry.exit {
            EntryExit::Convert(instance) => {
                Some(functions.get(&instance).copied().ok_or_else(|| {
                    CodegenError::internal("the entry conversion function was not declared")
                })?)
            }
            EntryExit::Unit | EntryExit::I32 => None,
        };
        Ok(Self {
            entry: body,
            conversion,
            exit: entry.exit,
        })
    }
}

/// Validates the program's entry point and resolves its exit contract.
///
/// Only executables need an entry point; object and assembly output can be
/// produced for a file with no `main`. The generic check runs before looking at
/// the monomorphized body, so a generic `main` is rejected with the entry-point
/// diagnostic instead of the monomorphizer's instance diagnostic.
///
/// `entry_exit` is the contract the driver resolved. `None` keeps the legacy
/// rule, which accepts `i32` and `()` and rejects every other return type; it
/// never treats an aggregate as zero.
pub(crate) fn validate(
    hir: &Hir,
    mono: &MonoProgram,
    entry_exit: Option<EntryExit>,
) -> Result<EntryPoint, CodegenError> {
    let definition = match hir.main_definition() {
        MainDefinition::Found(definition) => definition,
        MainDefinition::Missing => return Err(CodegenError::EntryPoint(EntryPointError::Missing)),
        MainDefinition::Multiple(count) => {
            return Err(CodegenError::EntryPoint(EntryPointError::Multiple(count)));
        }
    };
    validate_selected(hir, mono, definition, entry_exit)
}

/// Validates a function explicitly selected by a project entry path.
///
/// The project layer already resolved the path and reported `E2087` when it
/// did not name a function, so this only checks the entry-point signature.
pub(crate) fn validate_selected(
    hir: &Hir,
    mono: &MonoProgram,
    definition: DefId,
    entry_exit: Option<EntryExit>,
) -> Result<EntryPoint, CodegenError> {
    if hir.definitions().get(definition).kind != DefKind::Function {
        return Err(CodegenError::internal(
            "the selected entry point is not a function",
        ));
    }
    let generics = hir.flattened_generics(definition).len();
    if generics != 0 {
        return Err(CodegenError::EntryPoint(EntryPointError::Generic(generics)));
    }
    let instance = Instance::new(definition, hir.ty_ctxt().empty_substs());
    let body = mono
        .instances()
        .iter()
        .find(|mono| mono.instance == instance)
        .map(|mono| &mono.body)
        .ok_or_else(|| {
            CodegenError::internal(
                "the entry point has no monomorphized body; collection is incomplete",
            )
        })?;
    if body.arg_count != 0 {
        return Err(CodegenError::EntryPoint(EntryPointError::Parameters(
            body.arg_count,
        )));
    }
    let returns = body.local(Body::return_local()).ty;
    let exit = match entry_exit {
        None => match hir.ty_ctxt().kind(returns) {
            TyKind::Unit => EntryExit::Unit,
            TyKind::Int(IntTy::I32) => EntryExit::I32,
            other => {
                return Err(CodegenError::EntryPoint(EntryPointError::ReturnType(
                    describe(other),
                )));
            }
        },
        // A descriptor that disagrees with the body means type checking and
        // code generation resolved different contracts. That is a compiler
        // bug, never a status the user could have written.
        Some(EntryExit::Unit) => {
            if !matches!(hir.ty_ctxt().kind(returns), TyKind::Unit) {
                return Err(CodegenError::internal(
                    "the entry exit descriptor says `()`, but the entry point returns another type",
                ));
            }
            EntryExit::Unit
        }
        Some(EntryExit::I32) => {
            if !matches!(hir.ty_ctxt().kind(returns), TyKind::Int(IntTy::I32)) {
                return Err(CodegenError::internal(
                    "the entry exit descriptor says `i32`, but the entry point returns another type",
                ));
            }
            EntryExit::I32
        }
        Some(EntryExit::Convert(conversion)) => {
            validate_conversion(hir, mono, returns, conversion)?
        }
    };
    Ok(EntryPoint { instance, exit })
}

/// Validates a resolved `into_exit_code` conversion against the entry body.
///
/// The conversion must be present in the monomorphized program, take exactly
/// the entry point's return value, and produce `i32`. The trait declaration
/// guarantees the last two for a valid impl; checking them here turns any
/// divergence into an internal error instead of a malformed call.
fn validate_conversion(
    hir: &Hir,
    mono: &MonoProgram,
    returns: seal_ty::TyId,
    conversion: Instance,
) -> Result<EntryExit, CodegenError> {
    if matches!(
        hir.ty_ctxt().kind(returns),
        TyKind::Unit | TyKind::Int(IntTy::I32)
    ) {
        return Err(CodegenError::internal(
            "the entry conversion descriptor names a scalar entry return",
        ));
    }
    let id = mono.id_of(conversion).ok_or_else(|| {
        CodegenError::internal(
            "the entry conversion instance is missing from the monomorphized program",
        )
    })?;
    let body = &mono.instance(id).body;
    if body.arg_count != 1 {
        return Err(CodegenError::internal(
            "the entry conversion must take exactly one value",
        ));
    }
    let parameter = body
        .local(LocalId::from_u32(1).expect("the first parameter is index one"))
        .ty;
    if parameter != returns {
        return Err(CodegenError::internal(
            "the entry conversion does not take the entry point's return type",
        ));
    }
    if !matches!(
        hir.ty_ctxt().kind(body.local(Body::return_local()).ty),
        TyKind::Int(IntTy::I32)
    ) {
        return Err(CodegenError::internal(
            "the entry conversion does not return `i32`",
        ));
    }
    Ok(EntryExit::Convert(conversion))
}

fn describe(kind: TyKind) -> String {
    match kind {
        TyKind::Bool => "bool".to_owned(),
        TyKind::Char => "char".to_owned(),
        TyKind::Str => "str".to_owned(),
        TyKind::Slice { .. } => "a slice".to_owned(),
        TyKind::Dyn { .. } => "a trait object".to_owned(),
        TyKind::Int(int) => int.as_str().to_owned(),
        TyKind::Uint(uint) => uint.as_str().to_owned(),
        TyKind::Float(float) => float.as_str().to_owned(),
        TyKind::Ref { kind, .. } => format!("{}T", kind.prefix()),
        TyKind::RawPtr { kind, .. } => format!("{}T", kind.prefix()),
        TyKind::Array { .. } => "an array".to_owned(),
        TyKind::Tuple(_) => "a tuple".to_owned(),
        TyKind::Adt { .. } => "a struct".to_owned(),
        TyKind::Opaque { .. } => "an opaque type".to_owned(),
        TyKind::FnSig(_) => "a C function signature".to_owned(),
        TyKind::FnPtr(_) => "a function pointer".to_owned(),
        TyKind::Unit => "()".to_owned(),
        TyKind::Never => "!".to_owned(),
        TyKind::Error => "an error type".to_owned(),
        TyKind::Infer(_) => "an inferred type".to_owned(),
        TyKind::Param(_) => "a type parameter".to_owned(),
        TyKind::Projection { .. } => "an associated type".to_owned(),
    }
}

/// The freestanding process entry symbol.
pub(crate) const FREESTANDING_ENTRY: &str = "_start";

/// Emits the C `main` wrapper that calls the Seal entry point.
///
/// The wrapper always returns `i32`. The status comes from the entry point's
/// own `i32` result, from zero for a unit entry, or from the resolved
/// `into_exit_code` conversion. It receives `argc` and `argv` so it can record
/// the process arguments before any Seal code runs.
pub(crate) fn emit_wrapper<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    target: &WrapperTarget<'ctx>,
    mapper: &TypeMapper<'ctx>,
    track_caller: bool,
    debug: Option<&DebugContext<'_, 'ctx>>,
) -> Result<(), CodegenError> {
    let i32_type = context.i32_type();
    let pointer_type = context.ptr_type(inkwell::AddressSpace::default());
    let wrapper_type = i32_type.fn_type(&[i32_type.into(), pointer_type.into()], false);
    let wrapper = module.add_function(names::ENTRY_POINT, wrapper_type, Some(Linkage::External));
    let entry_block = context.append_basic_block(wrapper, "entry");
    builder.position_at_end(entry_block);
    if let Some(debug) = debug {
        debug.declare_entry_wrapper(builder, wrapper)?;
    }
    init_process_arguments(context, module, builder, &wrapper)?;
    let arguments = entry_arguments(context, module, mapper, track_caller)?;
    let call = builder
        .build_call(target.entry, &arguments, "seal_main_result")
        .map_err(|error| {
            CodegenError::internal(format!("cannot build the entry point call: {error:?}"))
        })?;
    let status = exit_status(context, builder, call, target)?;
    builder.build_return(Some(&status)).map_err(|error| {
        CodegenError::internal(format!("cannot build the entry point return: {error:?}"))
    })?;
    Ok(())
}

/// Records the process arguments before the Seal entry runs.
///
/// A process wrapper is the only code that sees `argc` and `argv`. Handing them
/// to the runtime here keeps `std::env` exact on every platform without a
/// second parse of the command line, and the runtime keeps them for as long as
/// the process lives. The call is emitted only for a hosted entry: a
/// freestanding link has no runtime and no arguments.
pub(crate) fn init_process_arguments<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    wrapper: &FunctionValue<'ctx>,
) -> Result<(), CodegenError> {
    let argc = wrapper
        .get_nth_param(0)
        .ok_or_else(|| CodegenError::internal("the process wrapper has no argument count"))?
        .into_int_value();
    let argv = wrapper
        .get_nth_param(1)
        .ok_or_else(|| CodegenError::internal("the process wrapper has no argument vector"))?
        .into_pointer_value();
    let pointer_type = context.ptr_type(inkwell::AddressSpace::default());
    let init_type = context
        .void_type()
        .fn_type(&[context.i32_type().into(), pointer_type.into()], false);
    let init = match module.get_function(names::ARGS_INIT) {
        Some(function) => function,
        None => module.add_function(names::ARGS_INIT, init_type, None),
    };
    builder
        .build_call(init, &[argc.into(), argv.into()], "seal.args")
        .map_err(|error| {
            CodegenError::internal(format!(
                "cannot build the argument initialization call: {error:?}"
            ))
        })?;
    Ok(())
}

/// Builds the process exit status from a finished entry point call.
///
/// A unit entry exits with zero, an `i32` entry uses its result unchanged, and
/// a converted entry calls its resolved conversion exactly once with the
/// returned value. No branch substitutes zero for a value it could not read:
/// an unexpected shape is an internal error.
fn exit_status<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    call: CallSiteValue<'ctx>,
    target: &WrapperTarget<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i32_type = context.i32_type();
    match target.exit {
        EntryExit::Unit => Ok(i32_type.const_zero()),
        EntryExit::I32 => match call.try_as_basic_value() {
            ValueKind::Basic(BasicValueEnum::IntValue(value)) => Ok(value),
            _ => Err(CodegenError::internal(
                "the `i32` entry point did not return an integer",
            )),
        },
        EntryExit::Convert(_) => {
            let ValueKind::Basic(value) = call.try_as_basic_value() else {
                return Err(CodegenError::internal(
                    "the entry point returned no value to convert",
                ));
            };
            let function = target.conversion.ok_or_else(|| {
                CodegenError::internal("the entry conversion function was not declared")
            })?;
            let converted = builder
                .build_call(function, &[value.into()], "seal_exit_status")
                .map_err(|error| {
                    CodegenError::internal(format!(
                        "cannot build the entry conversion call: {error:?}"
                    ))
                })?;
            match converted.try_as_basic_value() {
                ValueKind::Basic(BasicValueEnum::IntValue(value)) => Ok(value),
                _ => Err(CodegenError::internal(
                    "the entry conversion did not return an integer",
                )),
            }
        }
    }
}

/// Returns the hidden caller-location arguments of an entry point call.
///
/// A process entry point has no Seal caller, so a tracked entry forwards the
/// synthetic `<entry>` position. Every other entry receives no extra argument.
fn entry_arguments<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    mapper: &TypeMapper<'ctx>,
    track_caller: bool,
) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
    if !track_caller {
        return Ok(Vec::new());
    }
    Ok(crate::caller::Location::entry_arguments(context, module, mapper)?.to_vec())
}

/// Returns the attribute that realigns the process entry's stack.
///
/// The value doubles the ABI's sixteen-byte alignment so the backend cannot
/// treat the requirement as already met; see [`emit_freestanding_wrapper`].
fn stack_realignment_attribute(context: &Context) -> Option<Attribute> {
    let kind = Attribute::get_named_enum_kind_id("alignstack");
    (kind != 0).then(|| context.create_enum_attribute(kind, u64::from(PROCESS_STACK_ALIGNMENT) * 2))
}

/// The stack alignment every supported process entry receives from the system.
const PROCESS_STACK_ALIGNMENT: u32 = 16;

/// Emits the freestanding `_start` wrapper.
///
/// The wrapper calls the selected Seal entry and terminates through `exit`.
/// The link action provides a freestanding `exit` implementation, so no C
/// runtime, `main`, or Seal runtime archive is involved.
pub(crate) fn emit_freestanding_wrapper<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    target: &WrapperTarget<'ctx>,
    mapper: &TypeMapper<'ctx>,
    track_caller: bool,
) -> Result<(), CodegenError> {
    let i32_type = context.i32_type();
    let exit_type = context.void_type().fn_type(&[i32_type.into()], false);
    let exit = match module.get_function("exit") {
        Some(function) => function,
        None => {
            let function = module.add_function("exit", exit_type, Some(Linkage::External));
            for name in ["noreturn", "nounwind"] {
                let kind = Attribute::get_named_enum_kind_id(name);
                function.add_attribute(
                    AttributeLoc::Function,
                    context.create_enum_attribute(kind, 0),
                );
            }
            function
        }
    };
    let wrapper_type = context.void_type().fn_type(&[], false);
    let wrapper = module.add_function(FREESTANDING_ENTRY, wrapper_type, Some(Linkage::External));
    // The process entry is not called: the platform hands it a stack aligned
    // to sixteen bytes, not the `call`-shaped stack the ABI describes, so every
    // frame this wrapper builds is off by eight and a sixteen-byte stack slot
    // faults on the first aligned load. Asking for double the ABI alignment is
    // what makes the prologue realign the stack: at that point the backend can
    // no longer assume the incoming alignment, and every callee then sees the
    // stack the ABI promises.
    if let Some(attribute) = stack_realignment_attribute(context) {
        wrapper.add_attribute(AttributeLoc::Function, attribute);
    }
    let entry_block = context.append_basic_block(wrapper, "entry");
    builder.position_at_end(entry_block);
    let arguments = entry_arguments(context, module, mapper, track_caller)?;
    let call = builder
        .build_call(target.entry, &arguments, "seal_entry_result")
        .map_err(|error| {
            CodegenError::internal(format!(
                "cannot build the freestanding entry call: {error:?}"
            ))
        })?;
    let status = exit_status(context, builder, call, target)?;
    builder
        .build_call(exit, &[status.into()], "seal_exit")
        .map_err(|error| {
            CodegenError::internal(format!(
                "cannot build the freestanding exit call: {error:?}"
            ))
        })?;
    builder.build_unreachable().map_err(|error| {
        CodegenError::internal(format!(
            "cannot terminate the freestanding entry: {error:?}"
        ))
    })?;
    Ok(())
}
