//! Items: the top level of a program.

use seal_def::Deprecation;
use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};

use crate::attribute::Attribute;
use crate::extern_item::{ExternBlockDecl, ExternFnDecl, ExternStaticDecl};
use crate::generics::{GenericParams, TraitPath, WhereClause};
use crate::id::{
    BlockId, BoundId, CfgExprId, ExprId, FieldDeclId, ItemId, ParamId, TupleFieldDeclId, TypeId,
    VariantDeclId,
};
use crate::modifiers::{Modifiers, Visibility};
use crate::module::{ModuleDecl, UseDecl};

/// A top-level item.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// What the item is.
    pub kind: ItemKind,
    /// Visibility, `cfg`, and `bench` modifiers written before the item.
    pub modifiers: Modifiers,
    /// Attributes written in the item prefix, in source order.
    pub attributes: Vec<Attribute>,
    /// The source range of the outer doc comments attached to the item.
    pub docs: Option<Span>,
    /// The item's full source range.
    pub span: Span,
}

/// The kinds of top-level item.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemKind {
    /// A module path declaration at the start of a file.
    Module(ModuleDecl),
    /// An absolute, file-scoped import.
    Use(UseDecl),
    /// A function declaration.
    Func(FnDecl),
    /// A constant declaration.
    Const(ConstDecl),
    /// A static declaration, immutable or mutable.
    Static(StaticDecl),
    /// A struct declaration.
    Struct(StructDecl),
    /// A native union declaration.
    Union(UnionDecl),
    /// An opaque type declared by `extern type Name;`.
    OpaqueType(OpaqueTypeDecl),
    /// A transparent type alias declared by `type Name = Type;`.
    TypeAlias(TypeAliasDecl),
    /// An enum declaration.
    Enum(EnumDecl),
    /// An inherent implementation block for a nominal struct, or a trait
    /// implementation for one.
    Impl(ImplDecl),
    /// A trait declaration.
    Trait(TraitDecl),
    /// One method signature inside a trait declaration.
    TraitMethod(TraitMethodDecl),
    /// One associated-type declaration or definition.
    ///
    /// The same node covers `type Name;` and `type Name = Type;`: a declaration
    /// written in a trait body has no definition, and one written in an impl
    /// body has no bounds. Lowering enforces which form belongs where.
    AssocTypeDecl(AssocTypeDecl),
    /// One associated-constant declaration or definition.
    ///
    /// The same node covers `const Name: Type;` and `const Name: Type = value;`:
    /// a trait declaration may omit the value, and an implementation must supply
    /// it. Lowering enforces which form belongs where.
    AssocConst(AssocConstDecl),
    /// A block of declarations sharing one ABI.
    ExternBlock(ExternBlockDecl),
    /// An external function declaration.
    ExternFunc(ExternFnDecl),
    /// An external static declaration.
    ExternStatic(ExternStaticDecl),
    /// A declarative macro definition.
    Macro(crate::macro_syntax::MacroDecl),
    /// A macro call in item position.
    ///
    /// The call expands to zero or more items in the invocation module. The
    /// node owns its path and argument tree, exactly like a call in another
    /// position; the items it produces are not part of the AST.
    MacroCall(crate::macro_syntax::MacroCall),
    /// Syntax the parser could not turn into an item.
    Error,
}

/// A struct declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct StructDecl {
    /// The struct name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token.
    ///
    /// A name written in source carries `ROOT`. A name an expansion emitted
    /// carries that expansion's context, which is what keeps a generated
    /// private name invisible outside the expansion that wrote it.
    pub name_ctx: SyntaxContextId,
    /// Whether the declaration was written with `extern struct`.
    ///
    /// An external struct has the C representation: fields keep declaration
    /// order and C alignment, and the type is only a valid FFI boundary type
    /// when every field is FFI-safe.
    pub is_extern: bool,
    /// Declared type parameters.
    pub generics: GenericParams,
    /// Bounds written after the header.
    pub where_clause: WhereClause,
    /// Fields in declaration order.
    pub fields: Vec<FieldDeclId>,
}

/// A native union declaration.
///
/// Every field starts at offset zero and the fields overlap. The declaration is
/// nominal: construction, access, layout, and drop rules are those of a union,
/// not those of a struct or an enum.
#[derive(Clone, Debug, PartialEq)]
pub struct UnionDecl {
    /// The union name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// Declared type parameters.
    pub generics: GenericParams,
    /// Bounds written after the header.
    pub where_clause: WhereClause,
    /// Fields in declaration order. They are named and all share offset zero.
    pub fields: Vec<FieldDeclId>,
}

/// An opaque type declared by `extern type Name;`.
///
/// The type has no size, alignment, fields, or destructor. It only appears
/// behind a raw pointer, where it names storage that C owns.
#[derive(Clone, Debug, PartialEq)]
pub struct OpaqueTypeDecl {
    /// The type name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
}

/// A transparent type alias declared by `type Name = Type;`.
///
/// The target is ordinary type syntax. Lowering substitutes the alias
/// parameters into the target and uses the resulting type directly, so the
/// alias has no identity of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct TypeAliasDecl {
    /// The alias name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// Declared type parameters.
    pub generics: GenericParams,
    /// A rejected `where` clause, retained so recovery can diagnose it.
    pub where_clause: WhereClause,
    /// The target type written after `=`.
    pub ty: TypeId,
}

/// An enum declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct EnumDecl {
    /// The enum name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// Declared type parameters.
    pub generics: GenericParams,
    /// Bounds written after the header.
    pub where_clause: WhereClause,
    /// Variants in declaration order (also discriminant order).
    pub variants: Vec<VariantDeclId>,
}

/// One variant in an enum declaration.
///
/// A variant carries no fields (`Variant`), positional fields
/// (`Variant(Type, ...)`), or named fields (`Variant { name: Type, ... }`).
/// The three forms are exclusive: mixing positional and named fields would make
/// construction and pattern matching depend on two orders, so the parser
/// rejects it.
#[derive(Clone, Debug, PartialEq)]
pub struct VariantDecl {
    /// The variant name.
    pub name: Symbol,
    /// The span of the variant name.
    pub name_span: Span,
    /// The source range of the outer doc comments attached to the variant.
    pub docs: Option<Span>,
    /// Attributes written in the variant prefix, in source order.
    pub attributes: Vec<Attribute>,
    /// The declared field list.
    pub fields: VariantFieldList,
    /// A `cfg(...)` condition written on the variant, retained so the rejected
    /// syntax still has a reachable node.
    pub cfg: Option<CfgExprId>,
    /// Deprecation metadata written on the variant, when present.
    pub deprecated: Option<Deprecation>,
    /// The span from the variant name through the closing delimiter.
    pub span: Span,
}

/// The fields declared by one enum variant.
#[derive(Clone, Debug, PartialEq)]
pub enum VariantFieldList {
    /// The variant carries no payload.
    Unit,
    /// Positional fields, in declaration order.
    Tuple(Vec<TupleFieldDeclId>),
    /// Named fields, in declaration order.
    Named(Vec<FieldDeclId>),
}

/// One positional field in an enum variant declaration.
///
/// The field has no name; its position in the variant is its identity. The
/// type's span is also the field's span, because there is no name to point at.
#[derive(Clone, Debug, PartialEq)]
pub struct TupleFieldDecl {
    /// The declared field type.
    pub ty: TypeId,
    /// The span of the field type.
    pub span: Span,
}

/// One field in a struct or variant declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDecl {
    /// The field name.
    pub name: Symbol,
    /// The span of the field name.
    pub name_span: Span,
    /// The source range of the outer doc comments attached to the field.
    pub docs: Option<Span>,
    /// Attributes written in the field prefix, in source order.
    pub attributes: Vec<Attribute>,
    /// The declared field type.
    pub ty: TypeId,
    /// The field's declared visibility.
    pub visibility: Visibility,
    /// A `cfg(...)` condition written on the field, retained so the rejected
    /// syntax still has a reachable node.
    pub cfg: Option<CfgExprId>,
    /// Deprecation metadata written on the field, when present.
    pub deprecated: Option<Deprecation>,
    /// The span from the name through the type.
    pub span: Span,
}

/// An implementation block.
///
/// `impl Type { ... }` attaches functions directly to a nominal struct, while
/// `impl Trait for Type { ... }` implements a trait declared in the same file.
/// A function whose first parameter is named `self` is an instance method;
/// every other function is an associated function.
#[derive(Clone, Debug, PartialEq)]
pub struct ImplDecl {
    /// Declared type parameters.
    pub generics: GenericParams,
    /// The type receiving the functions.
    pub self_ty: TypeId,
    /// The trait being implemented, when the block has the `Trait for Type`
    /// form.
    pub trait_ref: Option<TraitPath>,
    /// Bounds written after the header.
    pub where_clause: WhereClause,
    /// The functions declared in source order.
    pub functions: Vec<ItemId>,
    /// The associated-type items declared in source order.
    pub assoc_types: Vec<ItemId>,
    /// The associated-constant items declared in source order.
    pub assoc_consts: Vec<ItemId>,
}

/// A trait declaration.
///
/// A trait is a list of method signatures, some of which may carry a default
/// body. Implementing the trait attaches one concrete function per signature,
/// so a call on a concrete type or a type parameter is static; an object-safe
/// trait can also be used behind `dyn`, where dispatch goes through a vtable. A
/// signature writes `Self` wherever the implementing type appears, including in
/// the receiver type.
#[derive(Clone, Debug, PartialEq)]
pub struct TraitDecl {
    /// The trait name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// Declared type parameters.
    pub generics: GenericParams,
    /// Traits every implementor must also implement, in source order.
    pub supertraits: Vec<TraitPath>,
    /// Bounds written after the header.
    pub where_clause: WhereClause,
    /// Method signatures in declaration order.
    pub methods: Vec<ItemId>,
    /// Associated-type declarations in declaration order.
    pub assoc_types: Vec<ItemId>,
    /// Associated-constant declarations in declaration order.
    pub assoc_consts: Vec<ItemId>,
}

/// One method signature inside a trait declaration.
///
/// A trait method either ends with `;`, leaving the body to each implementation,
/// or carries a default body that implementations may use unchanged. The parser
/// stores methods as items so the arena and its reachability invariants cover
/// them.
#[derive(Clone, Debug, PartialEq)]
pub struct TraitMethodDecl {
    /// The method name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// Whether the method is declared `unsafe func`.
    pub is_unsafe: bool,
    /// Declared method type parameters.
    pub generics: GenericParams,
    /// Parameters in source order, including the receiver when present.
    pub params: Vec<ParamId>,
    /// The declared return type; `None` means unit.
    pub ret: Option<TypeId>,
    /// Bounds written after the return type.
    pub where_clause: WhereClause,
    /// The default body, or `None` for a signature-only declaration.
    pub body: Option<BlockId>,
    /// A `cfg(...)` condition written on the method, retained so the rejected
    /// syntax still has a reachable node.
    pub cfg: Option<CfgExprId>,
    /// Deprecation metadata written on the method, when present.
    pub deprecated: Option<Deprecation>,
}

/// One associated-type declaration or definition.
///
/// A trait declares `type Name;` with optional bounds, and an implementation
/// supplies `type Name = Type;`. Both are recorded here: the declaration's form
/// is the one without a definition, and the definition's form is the one without
/// bounds. The parser keeps the invalid combinations represented so lowering can
/// report them where they were written instead of cascading.
#[derive(Clone, Debug, PartialEq)]
pub struct AssocTypeDecl {
    /// The associated type name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// Parameters written on the declaration, reserved for generic associated
    /// types; the parser reports a non-empty list and lowering rejects it.
    pub generics: GenericParams,
    /// Bounds written after `:`, in source order.
    pub bounds: Vec<BoundId>,
    /// The definition written after `=`, or `None` for a declaration.
    pub default: Option<TypeId>,
}

/// One associated-constant declaration or definition.
///
/// A trait declares `const Name: Type;` with an optional default value, and an
/// implementation supplies `const Name: Type = value;`. Both are recorded here:
/// a declaration without a value is the required form, and the node keeps the
/// illegal combinations represented so lowering can report them where they were
/// written instead of cascading. Visibility, `cfg`, and `deprecated` live in the
/// item's modifiers and attributes, exactly as they do for an associated type.
#[derive(Clone, Debug, PartialEq)]
pub struct AssocConstDecl {
    /// The associated constant name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// The declared type.
    pub ty: TypeId,
    /// The value written after `=`, or `None` for a required declaration.
    pub value: Option<ExprId>,
}

/// A function declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct FnDecl {
    /// The function name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// Whether the declaration is a `const func`.
    pub is_const: bool,
    /// Whether the declaration is an `unsafe func`.
    pub is_unsafe: bool,
    /// Declared function type parameters.
    pub generics: GenericParams,
    /// Parameters in source order.
    pub params: Vec<ParamId>,
    /// The declared return type; `None` means unit.
    pub ret: Option<TypeId>,
    /// Bounds written after the return type.
    pub where_clause: WhereClause,
    /// The function body, or `None` for a declaration that ends with `;`.
    ///
    /// A bodyless function is a declaration, not a definition: a `@host`
    /// operation is declared this way, because the compiler, not the source,
    /// supplies the implementation. Every other bodyless function is rejected
    /// when the declaration is lowered.
    pub body: Option<BlockId>,
}

/// A constant declaration.
///
/// A constant has no storage of its own: its value is evaluated at compile time
/// and every use is replaced by that value. Both the type and the initializer
/// are required.
#[derive(Clone, Debug, PartialEq)]
pub struct ConstDecl {
    /// The constant name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// The declared type.
    pub ty: TypeId,
    /// The constant expression.
    pub init: ExprId,
}

/// A static declaration.
///
/// A static owns one allocation with program lifetime, initialized at compile
/// time. Only `static mut` is writable, and every access to it requires an
/// enclosing `unsafe` block.
#[derive(Clone, Debug, PartialEq)]
pub struct StaticDecl {
    /// The static name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// Whether the declaration is `static mut`.
    pub mutable: bool,
    /// The declared type.
    pub ty: TypeId,
    /// The initializer.
    pub init: ExprId,
}

/// A function parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    /// The parameter name.
    pub name: Symbol,
    /// The span of the name.
    pub name_span: Span,
    /// The syntax context of the name token; `ROOT` for source syntax.
    pub name_ctx: SyntaxContextId,
    /// The declared parameter type.
    pub ty: TypeId,
    /// The span from the name through the type.
    pub span: Span,
}
