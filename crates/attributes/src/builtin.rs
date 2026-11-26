//! The compiler-owned attribute table.

use seal_ast::Attribute as AstAttribute;

use crate::LowerContext;
use crate::kind::AttributeKind;
use crate::spec::{
    ArgumentSpec, AttributePhase, AttributeSpec, AttributeTarget, ConfigGate, DuplicatePolicy,
};

/// The `test` attribute specification.
pub static BUILTIN_ATTRIBUTES: &[AttributeSpec] = &[AttributeSpec {
    name: "test",
    targets: &[AttributeTarget::FreeFunction],
    arguments: ArgumentSpec::None,
    duplicate: DuplicatePolicy::Error,
    gate: Some(ConfigGate::Test),
    phase: AttributePhase::Inert,
    lower: lower_test,
}];

/// Looks up a built-in attribute by its source name.
pub fn lookup(name: &str) -> Option<&'static AttributeSpec> {
    BUILTIN_ATTRIBUTES
        .iter()
        .find(|attribute| attribute.name == name)
}

/// Lowers a validated `@test` attribute.
pub fn lower_test(_context: &LowerContext<'_>, _attribute: &AstAttribute) -> Option<AttributeKind> {
    Some(AttributeKind::Test)
}
