//! The kinds of definition.

/// What a definition introduces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DefKind {
    /// A function item.
    Function,
    /// A constant item or block-scope constant declaration.
    Const,
    /// An anonymous const expression lowered from a type-level argument, array
    /// length, or const default.
    ConstExpr,
    /// A constant declared by a trait or defined by an implementation.
    AssocConst,
    /// A static item or block-scope static declaration.
    Static,
    /// A function declared in an `extern` declaration.
    ExternFunction,
    /// A static declared in an `extern` declaration.
    ExternStatic,
    /// A host operation declared by `@host("namespace.op")`.
    ///
    /// A host operation has a signature and no body: the compiler supplies the
    /// implementation, and the declaration is what the operation manifest is
    /// checked against.
    HostFunction,
    /// A struct item.
    Struct,
    /// A native union item.
    Union,
    /// An opaque type declared by `extern type`.
    OpaqueType,
    /// A transparent type alias.
    TypeAlias,
    /// An enum item.
    Enum,
    /// An enum variant declaration.
    Variant,
    /// A trait item.
    Trait,
    /// A method signature declared by a trait.
    TraitMethod,
    /// An associated type declared by a trait.
    AssocType,
    /// An implementation block.
    Impl,
    /// A generic type parameter declaration.
    GenericParam,
    /// A closure expression.
    Closure,
    /// The environment slot and place root of one captured value.
    Capture,
    /// A struct field declaration or one field of a closure environment.
    Field,
    /// A function parameter.
    Param,
    /// A `let` binding.
    Binding,
    /// A declarative macro definition.
    Macro,
}

impl DefKind {
    /// Returns `true` for definitions that live inside a function body.
    #[inline]
    pub const fn is_local(self) -> bool {
        matches!(self, Self::Param | Self::Binding)
    }

    /// Returns a human-readable description for diagnostics.
    #[inline]
    pub const fn description(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Const => "constant",
            Self::ConstExpr => "const expression",
            Self::AssocConst => "associated constant",
            Self::Static => "static",
            Self::ExternFunction => "external function",
            Self::ExternStatic => "external static",
            Self::HostFunction => "host operation",
            Self::Struct => "struct",
            Self::Union => "union",
            Self::OpaqueType => "opaque type",
            Self::TypeAlias => "type alias",
            Self::Enum => "enum",
            Self::Variant => "variant",
            Self::Trait => "trait",
            Self::TraitMethod => "trait method",
            Self::AssocType => "associated type",
            Self::Impl => "implementation",
            Self::GenericParam => "type parameter",
            Self::Closure => "closure",
            Self::Capture => "capture",
            Self::Field => "field",
            Self::Param => "parameter",
            Self::Binding => "binding",
            Self::Macro => "macro",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DefKind;

    #[test]
    fn only_parameters_and_bindings_are_local() {
        assert!(!DefKind::Function.is_local());
        assert!(!DefKind::OpaqueType.is_local());
        assert!(!DefKind::TypeAlias.is_local());
        assert!(!DefKind::Enum.is_local());
        assert!(!DefKind::Union.is_local());
        assert!(!DefKind::Variant.is_local());
        assert!(!DefKind::Trait.is_local());
        assert!(!DefKind::Const.is_local());
        assert!(!DefKind::AssocConst.is_local());
        assert!(!DefKind::Static.is_local());
        assert!(!DefKind::ExternFunction.is_local());
        assert!(!DefKind::ExternStatic.is_local());
        assert!(!DefKind::HostFunction.is_local());
        assert!(!DefKind::Closure.is_local());
        assert!(!DefKind::Capture.is_local());
        assert!(!DefKind::Macro.is_local());
        assert!(DefKind::Param.is_local());
        assert!(DefKind::Binding.is_local());
    }

    #[test]
    fn descriptions_are_distinct() {
        let descriptions = [
            DefKind::Function.description(),
            DefKind::Const.description(),
            DefKind::AssocConst.description(),
            DefKind::Static.description(),
            DefKind::ExternFunction.description(),
            DefKind::ExternStatic.description(),
            DefKind::HostFunction.description(),
            DefKind::Struct.description(),
            DefKind::Union.description(),
            DefKind::OpaqueType.description(),
            DefKind::TypeAlias.description(),
            DefKind::Enum.description(),
            DefKind::Variant.description(),
            DefKind::Trait.description(),
            DefKind::TraitMethod.description(),
            DefKind::AssocType.description(),
            DefKind::Impl.description(),
            DefKind::GenericParam.description(),
            DefKind::Closure.description(),
            DefKind::Capture.description(),
            DefKind::Field.description(),
            DefKind::Param.description(),
            DefKind::Binding.description(),
            DefKind::Macro.description(),
        ];
        let mut sorted = descriptions.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), descriptions.len());
    }
}
