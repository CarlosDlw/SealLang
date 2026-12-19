//! Declared function signatures.
//!
//! A body is lowered on demand: the header phase records the declaration, and the
//! body follows later. Type checking a macro definition runs between those two
//! phases — the definition must exist before any body that calls it can expand —
//! so a callee's body is not available when the macro body calls it. Reading the
//! signature from the body would make every such call a compiler bug.
//!
//! The signature is therefore recorded with the declaration, in the owner's
//! generic scope, and every consumer reads the same types: the declaration pass
//! that runs before the bodies, the body check, and the macro definition check.

use seal_span::Span;
use seal_symbol::Symbol;
use seal_ty::TyId;

/// The signature a function declaration promises.
///
/// A parameter's type and the return type are lowered once, when the declaration
/// is collected, so a body that is lowered later reuses them instead of reading
/// the source again. `None` for the return type is `()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionSignature {
    /// Parameter types, in source order.
    pub params: Vec<TyId>,
    /// The source span of each parameter, in the same order.
    ///
    /// A declaration is checked before its body is lowered, so the parameter
    /// definitions do not exist yet; the span is what lets a diagnostic about a
    /// declared type point at the parameter that wrote it.
    pub param_spans: Vec<Span>,
    /// The declared name of each parameter, in the same order.
    ///
    /// The names are part of the declaration, so consumers that render or
    /// describe a signature read them from the header phase without lowering
    /// the body.
    pub param_names: Vec<Symbol>,
    /// The return type; `None` means `()`.
    pub ret: Option<TyId>,
    /// Whether the declaration is `unsafe func`.
    pub is_unsafe: bool,
    /// Whether the declaration is `const func`.
    pub is_const: bool,
}
