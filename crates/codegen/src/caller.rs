//! The hidden caller location of a `@track_caller` function.
//!
//! A tracked function is compiled with four extra parameters appended after
//! its declared ones: the file name bytes, their length, the line, and the
//! column. Every direct call fills them, so a panic inside the callee reports
//! the caller's source position instead of the panic expression's own. The
//! runtime already receives the same four values through `seal_panic`, so this
//! module only decides which values travel.
//!
//! The hidden parameters stay out of MIR: they are an ABI detail between a call
//! site and a definition, not a value the language can name.

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::{BasicMetadataValueEnum, FunctionValue, IntValue, PointerValue};
use seal_span::{SourceMap, Span};

use crate::constant::Constants;
use crate::error::CodegenError;
use crate::types::TypeMapper;

/// The number of hidden parameters appended to a tracked function.
pub(crate) const PARAMETER_COUNT: usize = 4;

/// The global that holds the file name of a process entry point call.
const ENTRY_FILE_GLOBAL: &str = "seal.caller.entry";

/// The source position a process entry point reports as its caller.
const ENTRY_FILE: &str = "<entry>";

/// The caller position one tracked function receives.
pub(crate) struct Location<'ctx> {
    file: PointerValue<'ctx>,
    length: IntValue<'ctx>,
    line: IntValue<'ctx>,
    column: IntValue<'ctx>,
}

/// Returns the hidden parameter types of a tracked function.
pub(crate) fn parameter_types<'ctx>(
    context: &'ctx Context,
    mapper: &TypeMapper<'ctx>,
) -> Result<[BasicMetadataTypeEnum<'ctx>; PARAMETER_COUNT], CodegenError> {
    Ok([
        mapper.pointer().into(),
        mapper.usize_type()?.into(),
        context.i32_type().into(),
        context.i32_type().into(),
    ])
}

/// Returns the position of `span` as a file name and zero-based line and column.
///
/// A span that does not belong to a loaded source file reports `<unknown>` and
/// zero, which is what the runtime prints for a missing location.
pub(crate) fn source_position(source_map: &SourceMap, span: Span) -> (String, u32, u32) {
    let Some(file_id) = source_map.file_of(span) else {
        return ("<unknown>".to_owned(), 0, 0);
    };
    let file = source_map
        .display_name(file_id)
        .unwrap_or_else(|| "<unknown>".to_owned());
    let position = source_map
        .file(file_id)
        .and_then(|source| source.line_col(span.lo()).ok())
        .map(|position| (position.line, position.column))
        .unwrap_or((0, 0));
    (file, position.0, position.1)
}

impl<'ctx> Location<'ctx> {
    /// Binds the hidden parameters that start at `first` in `function`.
    pub(crate) fn bind(function: FunctionValue<'ctx>, first: u32) -> Result<Self, CodegenError> {
        let parameter = |index: u32| {
            function.get_nth_param(first + index).ok_or_else(|| {
                CodegenError::internal(format!(
                    "a tracked function is missing hidden parameter {index}"
                ))
            })
        };
        Ok(Self {
            file: parameter(0)?.into_pointer_value(),
            length: parameter(1)?.into_int_value(),
            line: parameter(2)?.into_int_value(),
            column: parameter(3)?.into_int_value(),
        })
    }

    /// Returns the bound parameters as call arguments.
    pub(crate) fn arguments(&self) -> [BasicMetadataValueEnum<'ctx>; PARAMETER_COUNT] {
        [
            self.file.into(),
            self.length.into(),
            self.line.into(),
            self.column.into(),
        ]
    }

    /// Returns the arguments that report `span` as the caller position.
    pub(crate) fn arguments_at(
        context: &'ctx Context,
        constants: &Constants<'_, 'ctx>,
        source_map: &SourceMap,
        span: Span,
    ) -> Result<[BasicMetadataValueEnum<'ctx>; PARAMETER_COUNT], CodegenError> {
        let (file, line, column) = source_position(source_map, span);
        let (data, length) = constants.string_global(&file)?;
        Ok([
            data.into(),
            length.into(),
            context.i32_type().const_int(u64::from(line), false).into(),
            context
                .i32_type()
                .const_int(u64::from(column), false)
                .into(),
        ])
    }

    /// Returns the arguments of a process entry point, which has no Seal caller.
    ///
    /// A program entry is invoked by the process launcher, so the position that
    /// reaches a panic inside it is the synthetic `<entry>` file. Reporting the
    /// function's own span instead would claim a Seal caller that never existed.
    pub(crate) fn entry_arguments(
        context: &'ctx Context,
        module: &Module<'ctx>,
        mapper: &TypeMapper<'ctx>,
    ) -> Result<[BasicMetadataValueEnum<'ctx>; PARAMETER_COUNT], CodegenError> {
        let file = match module.get_global(ENTRY_FILE_GLOBAL) {
            Some(global) => global.as_pointer_value(),
            None => {
                let data = context.const_string(ENTRY_FILE.as_bytes(), true);
                let global = module.add_global(data.get_type(), None, ENTRY_FILE_GLOBAL);
                global.set_initializer(&data);
                global.set_constant(true);
                global.set_unnamed_addr(true);
                global.as_pointer_value()
            }
        };
        let length = mapper
            .usize_type()?
            .const_int(ENTRY_FILE.len() as u64, false);
        let zero = context.i32_type().const_zero();
        Ok([file.into(), length.into(), zero.into(), zero.into()])
    }
}
