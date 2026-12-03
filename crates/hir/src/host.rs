//! Lowered host-operation declarations.
//!
//! A host operation is declared with `@host("namespace.op")` on a function that
//! ends with `;`. The declaration is the contract: the operation name, the
//! parameter types in source order, and the return type. The compiler keeps the
//! handler table, and a test asserts the two sides agree, so a declaration that
//! drifts from the handler is a build failure rather than a runtime surprise.

use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::TyId;

/// One `@host("namespace.op")` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostFunction {
    /// The stable operation name, as written in the attribute.
    pub op: Symbol,
    /// The span of the operation string, so a diagnostic can point at it.
    pub op_span: Span,
    /// Parameter types in source order.
    pub params: Vec<TyId>,
    /// The return type; `None` means the operation returns `()`.
    pub ret: Option<TyId>,
    /// The span of the declaration.
    pub span: Span,
}
