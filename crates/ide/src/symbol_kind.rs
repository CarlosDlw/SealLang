/// The editor-neutral kind of a document symbol.
///
/// The set is deliberately smaller than the protocol's: a kind is added when a
/// feature can produce it, and the protocol layer maps each one to its wire
/// value. A catch-all [`SymbolKind::Other`] keeps the mapping total for
/// compiler items that have no editor equivalent yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    /// A module or namespace.
    Module,
    /// A function or method.
    Function,
    /// A constant or static.
    Constant,
    /// A struct or union.
    Struct,
    /// An enum.
    Enum,
    /// A trait.
    Interface,
    /// A type alias or opaque type.
    TypeAlias,
    /// A declarative macro.
    Macro,
    /// Anything without a closer editor equivalent.
    Other,
}

impl From<seal_ide_db::DefKind> for SymbolKind {
    fn from(kind: seal_ide_db::DefKind) -> Self {
        match kind {
            seal_ide_db::DefKind::Function
            | seal_ide_db::DefKind::ExternFunction
            | seal_ide_db::DefKind::TraitMethod => Self::Function,
            seal_ide_db::DefKind::Const
            | seal_ide_db::DefKind::AssocConst
            | seal_ide_db::DefKind::Static
            | seal_ide_db::DefKind::ExternStatic => Self::Constant,
            seal_ide_db::DefKind::Struct | seal_ide_db::DefKind::Union => Self::Struct,
            seal_ide_db::DefKind::Enum | seal_ide_db::DefKind::Variant => Self::Enum,
            seal_ide_db::DefKind::Trait => Self::Interface,
            seal_ide_db::DefKind::TypeAlias
            | seal_ide_db::DefKind::OpaqueType
            | seal_ide_db::DefKind::AssocType => Self::TypeAlias,
            seal_ide_db::DefKind::Macro => Self::Macro,
            _ => Self::Other,
        }
    }
}

impl SymbolKind {
    /// Returns the lowercase name used in tests and logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Module => "module",
            Self::Function => "function",
            Self::Constant => "constant",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Interface => "interface",
            Self::TypeAlias => "type_alias",
            Self::Macro => "macro",
            Self::Other => "other",
        }
    }
}
