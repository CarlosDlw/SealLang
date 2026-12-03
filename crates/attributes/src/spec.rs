//! Metadata that describes one compiler-owned attribute.

use crate::LowerContext;
use crate::kind::AttributeKind;

/// A declaration context that can carry attributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributeTarget {
    /// A file's module declaration.
    Module,
    /// A file-scoped import.
    Import,
    /// A function declared at file scope.
    FreeFunction,
    /// A function declared inside an impl block.
    ImplFunction,
    /// A method declared inside a trait.
    TraitMethod,
    /// A struct declaration.
    Struct,
    /// A union declaration.
    Union,
    /// An enum declaration.
    Enum,
    /// An enum variant.
    Variant,
    /// A named struct, union, or variant field.
    Field,
    /// A trait declaration.
    Trait,
    /// An associated type declared by a trait or defined by an implementation.
    AssociatedType,
    /// An associated constant declared by a trait or defined by an implementation.
    AssociatedConst,
    /// An impl declaration.
    Impl,
    /// A constant declaration.
    Const,
    /// A static declaration.
    Static,
    /// A transparent type alias.
    TypeAlias,
    /// An opaque external type.
    OpaqueType,
    /// An external block.
    ExternBlock,
    /// An external function.
    ExternFunction,
    /// An external static.
    ExternStatic,
    /// A function or static declared inside an `extern` block.
    ExternBlockMember,
    /// A declarative macro definition.
    ///
    /// A definition accepts `@cfg` and `@deprecated`; the function-only
    /// attributes (`@test`, `@bench`, `@track_caller`) are rejected because a
    /// macro is never called at run time.
    Macro,
    /// A macro call in item position.
    ///
    /// A call accepts only `@cfg`: every other attribute describes an item, and
    /// the items a call produces carry their own prefixes. The parser reports
    /// the others as `E2079` and drops them, so this target exists for the
    /// `@cfg` that survives.
    MacroCall,
}

/// The value shape accepted by an attribute argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    /// A string literal.
    String,
    /// An integer literal.
    Integer,
    /// A boolean literal.
    Boolean,
    /// A path such as `Copy` or `core::cmp::Eq`.
    Path,
    /// A typed configuration expression, used only by `@cfg`.
    Cfg,
    /// A nested call such as `capabilities(query)`.
    Call,
    /// A bare `@name` such as the `@rename_all` in `helper(@rename_all)`.
    AttributeName,
}

/// One named argument in an attribute's contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamedArgument {
    /// The argument key.
    pub name: &'static str,
    /// The accepted value kind.
    pub kind: ValueKind,
    /// Whether the argument must be present.
    pub required: bool,
}

/// The argument shape accepted by an attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgumentSpec {
    /// The attribute is word-only; even empty parentheses are invalid.
    None,
    /// Positional arguments with exactly these kinds.
    Positional(&'static [ValueKind]),
    /// Named arguments with these contracts.
    Named(&'static [NamedArgument]),
    /// Any one of several argument shapes.
    OneOf(&'static [ArgumentSpec]),
    /// The arguments are parsed by a dedicated routine.
    ///
    /// A structured attribute owns a grammar that a positional or named shape
    /// cannot describe: nested calls, `@name` values, per-argument errors, and
    /// a typed payload. The registry still owns targets, duplicates, and the
    /// gate; it only delegates the argument grammar.
    Structured(&'static StructuredSpec),
}

/// The argument parser of one structured attribute.
#[derive(Debug)]
pub struct StructuredSpec {
    /// Parses the complete argument list.
    ///
    /// The routine reports every offending argument it finds, in source order,
    /// and returns the typed attribute only when the whole list is valid. A
    /// partially valid payload is never produced, so no later phase has to
    /// re-check the arguments.
    pub parse: fn(&LowerContext<'_>, &seal_ast::Attribute) -> StructuredOutcome,
}

impl PartialEq for StructuredSpec {
    fn eq(&self, other: &Self) -> bool {
        // A structured attribute is identified by its parser; two entries are
        // the same contract exactly when they share one.
        std::ptr::eq(self.parse as *const (), other.parse as *const ())
    }
}

impl Eq for StructuredSpec {}

/// The result of parsing a structured attribute's arguments.
#[derive(Debug, Default)]
pub struct StructuredOutcome {
    /// The typed attribute, when the complete argument list is valid.
    pub attribute: Option<AttributeKind>,
    /// Every argument error, in source order.
    pub errors: Vec<crate::ArgumentError>,
}

/// How repeated occurrences of one attribute are handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuplicatePolicy {
    /// A second occurrence is an error.
    Error,
    /// Occurrences are kept and combined by the attribute's lowering.
    Combine,
}

/// A build configuration selected by an attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigGate {
    /// The attribute exists only in the test build.
    Test,
    /// The attribute exists only in the benchmark build.
    Bench,
}

/// When an attribute is processed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributePhase {
    /// The attribute is metadata and has no expansion pass.
    Inert,
    /// The attribute expands into generated declarations in a later phase.
    Expand,
}

/// One registry entry for a compiler-owned attribute.
pub struct AttributeSpec {
    /// The source name, without `@`.
    pub name: &'static str,
    /// The declaration targets that accept this attribute.
    pub targets: &'static [AttributeTarget],
    /// The accepted argument shape.
    pub arguments: ArgumentSpec,
    /// The duplicate policy.
    pub duplicate: DuplicatePolicy,
    /// The configuration gate, when the attribute selects one.
    pub gate: Option<ConfigGate>,
    /// When the attribute is processed.
    pub phase: AttributePhase,
    /// Converts validated syntax into the typed attribute value.
    ///
    /// Returning an error is reserved for semantic constraints that the
    /// argument shape alone cannot express, such as a malformed version string.
    pub lower:
        fn(&LowerContext<'_>, &seal_ast::Attribute) -> Result<AttributeKind, crate::ArgumentError>,
}
