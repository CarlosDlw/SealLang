//! Entry point validation and the C `main` wrapper.

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Linkage;
use inkwell::module::Module;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue, ValueKind};
use seal_def::{DefId, DefKind};
use seal_hir::Hir;
use seal_mir::Body;
use seal_mono::MonoProgram;
use seal_symbol::PredefinedSymbol;
use seal_ty::{Instance, IntTy, TyKind};

use crate::debug::DebugContext;
use crate::error::{CodegenError, EntryPointError};
use crate::names;
use crate::types::TypeMapper;

/// Validates the program's entry point and returns its instance.
///
/// Only executables need an entry point; object and assembly output can be
/// produced for a file with no `main`. The generic check runs before looking at
/// the monomorphized body, so a generic `main` is rejected with the entry-point
/// diagnostic instead of the monomorphizer's instance diagnostic.
pub(crate) fn validate(hir: &Hir, mono: &MonoProgram) -> Result<Instance, CodegenError> {
    let main = PredefinedSymbol::Main.symbol();
    let candidates: Vec<DefId> = hir
        .definitions()
        .iter_enumerated()
        .filter(|(_, definition)| {
            definition.kind == DefKind::Function
                && definition.parent.is_none()
                && definition.name == main
        })
        .map(|(id, _)| id)
        .collect();
    let definition = match candidates.len() {
        0 => return Err(CodegenError::EntryPoint(EntryPointError::Missing)),
        1 => candidates[0],
        count => return Err(CodegenError::EntryPoint(EntryPointError::Multiple(count))),
    };
    validate_selected(hir, mono, definition)
}

/// Validates a function explicitly selected by a project entry path.
///
/// The project layer already resolved the path and reported `E2087` when it
/// did not name a function, so this only checks the entry-point signature.
pub(crate) fn validate_selected(
    hir: &Hir,
    mono: &MonoProgram,
    definition: DefId,
) -> Result<Instance, CodegenError> {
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
    match hir.ty_ctxt().kind(returns) {
        TyKind::Unit | TyKind::Int(IntTy::I32) => Ok(instance),
        other => Err(CodegenError::EntryPoint(EntryPointError::ReturnType(
            describe(other),
        ))),
    }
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
/// A Seal `main` returns `i32` or `()`. The wrapper always returns `i32`, so the
/// process exit status is the language-level result and a unit `main` exits with
/// zero.
pub(crate) fn emit_wrapper<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    user_main: FunctionValue<'ctx>,
    mapper: &TypeMapper<'ctx>,
    track_caller: bool,
    debug: Option<&DebugContext<'_, 'ctx>>,
) -> Result<(), CodegenError> {
    let i32_type = context.i32_type();
    let wrapper_type = i32_type.fn_type(&[], false);
    let wrapper = module.add_function(names::ENTRY_POINT, wrapper_type, Some(Linkage::External));
    let entry = context.append_basic_block(wrapper, "entry");
    builder.position_at_end(entry);
    if let Some(debug) = debug {
        debug.declare_entry_wrapper(builder, wrapper)?;
    }
    let arguments = entry_arguments(context, module, mapper, track_caller)?;
    let call = builder
        .build_call(user_main, &arguments, "seal_main_result")
        .map_err(|error| {
            CodegenError::internal(format!("cannot build the entry point call: {error:?}"))
        })?;
    let status = match call.try_as_basic_value() {
        ValueKind::Basic(BasicValueEnum::IntValue(value)) => value,
        ValueKind::Basic(_) | ValueKind::Instruction(_) => i32_type.const_zero(),
    };
    builder.build_return(Some(&status)).map_err(|error| {
        CodegenError::internal(format!("cannot build the entry point return: {error:?}"))
    })?;
    Ok(())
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

/// Emits the freestanding `_start` wrapper.
///
/// The wrapper calls the selected Seal entry and terminates through `exit`.
/// The link action provides a freestanding `exit` implementation, so no C
/// runtime, `main`, or Seal runtime archive is involved.
pub(crate) fn emit_freestanding_wrapper<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    user_entry: FunctionValue<'ctx>,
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
    let entry = context.append_basic_block(wrapper, "entry");
    builder.position_at_end(entry);
    let arguments = entry_arguments(context, module, mapper, track_caller)?;
    let call = builder
        .build_call(user_entry, &arguments, "seal_entry_result")
        .map_err(|error| {
            CodegenError::internal(format!(
                "cannot build the freestanding entry call: {error:?}"
            ))
        })?;
    let status = match call.try_as_basic_value() {
        ValueKind::Basic(BasicValueEnum::IntValue(value)) => value,
        ValueKind::Basic(_) | ValueKind::Instruction(_) => i32_type.const_zero(),
    };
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
