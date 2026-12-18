//! Local extension trait that lets integer builder results be treated uniformly.

use inkwell::values::IntValue;

/// Converts an integer value to itself.
pub(crate) trait IntValueExt<'ctx> {
    fn into_int_value(self) -> IntValue<'ctx>;
}

impl<'ctx> IntValueExt<'ctx> for IntValue<'ctx> {
    fn into_int_value(self) -> IntValue<'ctx> {
        self
    }
}
