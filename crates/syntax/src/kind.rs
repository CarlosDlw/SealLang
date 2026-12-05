//! What a syntax-tree node is.
//!
//! The kinds are a stable, append-only vocabulary: a tag crosses the host
//! boundary as a `usize`, so the numbers below are part of the supermacro
//! contract and a test pins them. A new construct adds a tag at the end; it
//! never renumbers an existing one.

use std::fmt;

use seal_symbol::Symbol;

/// One kind of syntax-tree node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKind {
    /// `struct`
    Struct,
    /// `enum`
    Enum,
    /// `union`
    Union,
    /// `func`
    Func,
    /// `trait`
    Trait,
    /// `impl`
    Impl,
    /// `const`
    Const,
    /// `static`
    Static,
    /// `type Name = Type;`
    TypeAlias,
    /// `use`
    Use,
    /// `module`
    Module,
    /// `extern type`
    OpaqueType,
    /// `extern "c" { ... }`
    ExternBlock,
    /// `extern "c" func`
    ExternFunc,
    /// `extern "c" static`
    ExternStatic,
    /// A declarative `macro!` definition.
    MacroDef,
    /// A macro call in item position.
    MacroCall,
    /// An associated type declaration or definition.
    AssocType,
    /// An associated constant declaration or definition.
    AssocConst,
    /// A method signature inside a trait.
    TraitMethod,
    /// A named struct, union, or variant field.
    Field,
    /// A positional tuple field.
    TupleField,
    /// An enum variant.
    Variant,
    /// A function parameter.
    Param,
    /// A generic parameter.
    GenericParam,
    /// The `<...>` list on a declaration.
    Generics,
    /// A `where` clause.
    WhereClause,
    /// The trait path of an `impl Trait for Type`.
    TraitRef,
    /// An attribute in a declaration or member prefix.
    Attribute,
    /// A block, braces included.
    Block,
    /// A statement.
    Stmt,
    /// An expression; [`NodeData::detail`] names the form.
    Expr,
    /// A type; [`NodeData::detail`] names the form.
    Type,
    /// A pattern; [`NodeData::detail`] names the form.
    Pattern,
    /// Syntax the parser could not turn into a construct.
    Error,
    /// A path on its own, parsed as a path fragment.
    Path,
    /// A construct a later language version added.
    ///
    /// The symbol names it. An older compiler reports this kind and still
    /// traverses the node, so a new construct is additive rather than a hard
    /// error at the boundary.
    Other(Symbol),
}

impl NodeKind {
    /// Returns the stable tag that crosses the host boundary.
    pub const fn tag(self) -> u64 {
        match self {
            Self::Struct => 1,
            Self::Enum => 2,
            Self::Union => 3,
            Self::Func => 4,
            Self::Trait => 5,
            Self::Impl => 6,
            Self::Const => 7,
            Self::Static => 8,
            Self::TypeAlias => 9,
            Self::Use => 10,
            Self::Module => 11,
            Self::OpaqueType => 12,
            Self::ExternBlock => 13,
            Self::ExternFunc => 14,
            Self::ExternStatic => 15,
            Self::MacroDef => 16,
            Self::MacroCall => 17,
            Self::AssocType => 18,
            Self::AssocConst => 19,
            Self::TraitMethod => 20,
            Self::Field => 21,
            Self::TupleField => 22,
            Self::Variant => 23,
            Self::Param => 24,
            Self::GenericParam => 25,
            Self::Generics => 26,
            Self::WhereClause => 27,
            Self::TraitRef => 28,
            Self::Attribute => 29,
            Self::Block => 30,
            Self::Stmt => 31,
            Self::Expr => 32,
            Self::Type => 33,
            Self::Pattern => 34,
            Self::Error => 35,
            Self::Path => 36,
            Self::Other(_) => 37,
        }
    }

    /// Returns whether the kind is a declaration root.
    pub const fn is_declaration(self) -> bool {
        matches!(
            self,
            Self::Struct
                | Self::Enum
                | Self::Union
                | Self::Func
                | Self::Trait
                | Self::Impl
                | Self::Const
                | Self::Static
                | Self::TypeAlias
                | Self::Use
                | Self::Module
                | Self::OpaqueType
                | Self::ExternBlock
                | Self::ExternFunc
                | Self::ExternStatic
                | Self::MacroDef
                | Self::MacroCall
                | Self::AssocType
                | Self::AssocConst
                | Self::TraitMethod
                | Self::Error
                | Self::Other(_)
        )
    }
}

impl fmt::Display for NodeKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Union => "union",
            Self::Func => "func",
            Self::Trait => "trait",
            Self::Impl => "impl",
            Self::Const => "const",
            Self::Static => "static",
            Self::TypeAlias => "type",
            Self::Use => "use",
            Self::Module => "module",
            Self::OpaqueType => "extern type",
            Self::ExternBlock => "extern block",
            Self::ExternFunc => "extern func",
            Self::ExternStatic => "extern static",
            Self::MacroDef => "macro",
            Self::MacroCall => "macro call",
            Self::AssocType => "associated type",
            Self::AssocConst => "associated constant",
            Self::TraitMethod => "trait method",
            Self::Field => "field",
            Self::TupleField => "tuple field",
            Self::Variant => "variant",
            Self::Param => "parameter",
            Self::GenericParam => "generic parameter",
            Self::Generics => "generic list",
            Self::WhereClause => "where clause",
            Self::TraitRef => "trait path",
            Self::Attribute => "attribute",
            Self::Block => "block",
            Self::Stmt => "statement",
            Self::Expr => "expression",
            Self::Type => "type",
            Self::Pattern => "pattern",
            Self::Error => "error",
            Self::Path => "path",
            Self::Other(_) => "other",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::NodeKind;

    #[test]
    fn tags_are_stable_and_unique() {
        let kinds = [
            NodeKind::Struct,
            NodeKind::Enum,
            NodeKind::Union,
            NodeKind::Func,
            NodeKind::Trait,
            NodeKind::Impl,
            NodeKind::Const,
            NodeKind::Static,
            NodeKind::TypeAlias,
            NodeKind::Use,
            NodeKind::Module,
            NodeKind::OpaqueType,
            NodeKind::ExternBlock,
            NodeKind::ExternFunc,
            NodeKind::ExternStatic,
            NodeKind::MacroDef,
            NodeKind::MacroCall,
            NodeKind::AssocType,
            NodeKind::AssocConst,
            NodeKind::TraitMethod,
            NodeKind::Field,
            NodeKind::TupleField,
            NodeKind::Variant,
            NodeKind::Param,
            NodeKind::GenericParam,
            NodeKind::Generics,
            NodeKind::WhereClause,
            NodeKind::TraitRef,
            NodeKind::Attribute,
            NodeKind::Block,
            NodeKind::Stmt,
            NodeKind::Expr,
            NodeKind::Type,
            NodeKind::Pattern,
            NodeKind::Error,
            NodeKind::Path,
        ];
        let mut tags: Vec<u64> = kinds.iter().map(|kind| kind.tag()).collect();
        let count = tags.len();
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), count);
        assert_eq!(NodeKind::Struct.tag(), 1);
        assert_eq!(NodeKind::Error.tag(), 35);
        assert!(NodeKind::Other(seal_symbol::Symbol::EMPTY).tag() > NodeKind::Error.tag());
    }

    #[test]
    fn a_declaration_is_not_a_part() {
        assert!(NodeKind::Struct.is_declaration());
        assert!(NodeKind::Use.is_declaration());
        assert!(NodeKind::Other(seal_symbol::Symbol::EMPTY).is_declaration());
        assert!(!NodeKind::Field.is_declaration());
        assert!(!NodeKind::Expr.is_declaration());
        assert!(!NodeKind::Attribute.is_declaration());
    }
}
