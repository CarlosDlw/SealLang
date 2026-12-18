//! The Seal abstract syntax tree.
//!
//! Nodes live in typed arenas ([`IndexVec`](seal_index::IndexVec)) and refer to
//! each other through [`ItemId`], [`BlockId`], [`StmtId`], [`ExprId`],
//! [`TypeId`], and [`ParamId`]. IDs are four-byte, copyable handles: later phases
//! can keep side tables keyed by them without borrowing the tree, and adding an
//! analysis does not require another lifetime parameter.
//!
//! Every node carries its source [`Span`](seal_span::Span). Identifiers and
//! literal payloads are interned [`Symbol`](seal_symbol::Symbol)s. The parser
//! builds the tree through [`AstBuilder`], which is the only type that can add
//! nodes; consumers only read.
//!
//! # Partial trees
//!
//! Parsing is resilient: an invalid construct becomes an `Error` node with the
//! span of the offending syntax, so consumers always see a complete tree with
//! valid IDs. The driver stops after syntax errors, but an editor can traverse
//! the partial tree to provide highlighting and navigation around errors.

#![warn(missing_docs)]

mod attribute;
mod block;
mod cfg;
mod expr;
mod extent;
mod extern_item;
mod generics;
mod id;
mod item;
mod macro_syntax;
mod modifiers;
mod module;
mod pattern;
mod program;
mod region;
mod ty;

pub use attribute::{
    Attribute, AttributeArg, AttributeArgs, AttributeCall, AttributeName, AttributePath,
    AttributePathSegment, AttributeSignature, AttributeSignatureEntry, AttributeValue,
    AttributeValueKind, SignatureMarker,
};
pub use block::{BindingName, Block, ForSource, LetStmt, Stmt, StmtKind};
pub use cfg::{CfgCmpOp, CfgExpr, CfgExprKind, CfgLiteral};
pub use expr::{
    AssignOp, BinaryOp, ClosureParam, Expr, ExprKind, FieldInit, Literal, UnaryOp, UpdateOp,
};
pub use extent::{ExtentKey, Extents, TokenRange};
pub use extern_item::{ExternBlockDecl, ExternFnDecl, ExternStaticDecl, LinkDirective, LinkName};
pub use generics::{
    AssocBinding, Bound, BoundKind, GenericArg, GenericArgs, GenericParamDecl, GenericParamKind,
    GenericParams, PathSegment, RegionParamDecl, TraitPath, TypePath, WhereClause, WherePredicate,
};
pub use id::{
    BlockId, BoundId, CfgExprId, ExprId, FieldDeclId, GenericParamId, ItemId, ParamId, PatternId,
    StmtId, TupleFieldDeclId, TypeId, VariantDeclId,
};
pub use item::{
    AssocConstDecl, AssocTypeDecl, ConstDecl, EnumDecl, FieldDecl, FnDecl, ImplDecl, Item,
    ItemKind, OpaqueTypeDecl, Param, StaticDecl, StructDecl, TraitDecl, TraitMethodDecl,
    TupleFieldDecl, TypeAliasDecl, UnionDecl, VariantDecl, VariantFieldList,
};
pub use macro_syntax::{
    CaptureKind, Delimiter, MacroCall, MacroDecl, MacroKind, MacroPath, MacroPathSegment,
    MacroRule, PathFragment, TokenTree,
};
pub use modifiers::{Modifiers, Visibility};
pub use module::{ModuleDecl, UseDecl, UseItem, UsePath, UseRoot, UseSegment};
pub use pattern::{
    BindingRef, MatchArm, NamedPatternField, Pattern, PatternKind, PatternLiteral,
    VariantPatternFields,
};
pub use program::{Ast, AstBuilder, Program};
pub use region::{Region, RegionOutlives};
pub use seal_def::Deprecation;
pub use ty::{PrimitiveType, Type, TypeKind};
